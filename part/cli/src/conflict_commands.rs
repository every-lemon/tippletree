use std::path::PathBuf;

use tipple_tools::conflicts::{
    apply_resolution, list_conflicts, parse_conflicts, render_report, verify, Resolution,
};

use crate::{ConflictsAction, ConflictsArgs, Output};

pub fn conflicts_command(args: ConflictsArgs, cwd: Option<PathBuf>) -> Output {
    let cwd = cwd.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    match args.action.unwrap_or(ConflictsAction::List { json: false }) {
        ConflictsAction::List { json } => {
            let files = match list_conflicts(&cwd) {
                Ok(files) => files,
                Err(err) => return Output::error(format!("tipple: {err}")),
            };
            if json {
                return Output::ok(format!(
                    "{}\n",
                    serde_json::to_string_pretty(&files).unwrap_or_default()
                ));
            }
            if files.is_empty() {
                return Output::ok("no conflicted files\n".to_string());
            }
            let lines: Vec<String> = files
                .iter()
                .map(|file| format!("{} ({} conflict(s))", file.path, file.hunks.len()))
                .collect();
            Output::ok(format!("{}\n", lines.join("\n")))
        }
        ConflictsAction::Show { file, json } => {
            let files = match list_conflicts(&cwd) {
                Ok(files) => files,
                Err(err) => return Output::error(format!("tipple: {err}")),
            };
            let selected: Vec<_> = match &file {
                Some(path) => files.into_iter().filter(|f| &f.path == path).collect(),
                None => files,
            };
            if selected.is_empty() {
                return Output::ok("no conflicted files\n".to_string());
            }
            if json {
                return Output::ok(format!(
                    "{}\n",
                    serde_json::to_string_pretty(&selected).unwrap_or_default()
                ));
            }
            Output::ok(render_report(&cwd, &selected))
        }
        ConflictsAction::Resolve {
            file,
            choose,
            dry_run,
            verify: run_verify,
        } => {
            let resolution = match Resolution::parse(&choose) {
                Ok(resolution) => resolution,
                Err(err) => return Output::error(format!("tipple: {err}")),
            };
            let path = cwd.join(&file);
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(err) => return Output::error(format!("tipple: failed to read {file}: {err}")),
            };
            let hunks = match parse_conflicts(&text) {
                Ok(hunks) => hunks,
                Err(err) => return Output::error(format!("tipple: {err}")),
            };
            if hunks.is_empty() {
                return Output::error(format!("tipple: {file} has no conflict markers"));
            }
            let resolutions = vec![resolution; hunks.len()];
            let (resolved, log) = match apply_resolution(&path, &text, &resolutions) {
                Ok(result) => result,
                Err(err) => return Output::error(format!("tipple: {err}")),
            };
            let mut report = log.join("\n");
            report.push('\n');
            if dry_run {
                report.push_str("dry run: file not modified\n");
                return Output::ok(report);
            }
            if let Err(err) = std::fs::write(&path, resolved) {
                return Output::error(format!("tipple: failed to write {file}: {err}"));
            }
            report.push_str(&format!("wrote {file}\n"));
            if run_verify {
                report.push_str(&verify(&cwd, &file));
                report.push('\n');
            }
            Output::ok(report)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tipple-conflicts-commands-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    const CONFLICTED: &str =
        "head\n<<<<<<< HEAD\nours line\n=======\ntheirs line\n>>>>>>> main\ntail\n";

    fn resolve_args(file: &str, choose: &str, dry_run: bool, verify: bool) -> ConflictsArgs {
        ConflictsArgs {
            action: Some(ConflictsAction::Resolve {
                file: file.to_string(),
                choose: choose.to_string(),
                dry_run,
                verify,
            }),
        }
    }

    #[test]
    fn resolve_dry_run_reports_without_touching_the_file() {
        let dir = temp_dir("dry");
        let path = dir.join("f.txt");
        std::fs::write(&path, CONFLICTED).unwrap();
        let output = conflicts_command(
            resolve_args("f.txt", "ours", true, false),
            Some(dir.clone()),
        );
        assert_eq!(output.code, 0, "stderr: {}", output.stderr);
        assert!(output.stdout.contains("dry run: file not modified"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), CONFLICTED);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_writes_the_chosen_side() {
        let dir = temp_dir("write");
        let path = dir.join("f.txt");
        std::fs::write(&path, CONFLICTED).unwrap();
        let output = conflicts_command(
            resolve_args("f.txt", "theirs", false, false),
            Some(dir.clone()),
        );
        assert_eq!(output.code, 0, "stderr: {}", output.stderr);
        assert!(output.stdout.contains("wrote f.txt"));
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.contains("theirs line"));
        assert!(!written.contains("ours line"));
        assert!(!written.contains("<<<<<<<"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_rejects_unknown_choice_before_reading_the_file() {
        let dir = temp_dir("choice");
        let output = conflicts_command(
            resolve_args("missing.txt", "mine", false, false),
            Some(dir.clone()),
        );
        assert_eq!(output.code, 1);
        assert!(output.stdout.is_empty());
        assert!(output.stderr.contains("unknown resolution"));
        assert!(output.stderr.contains("use ours, theirs, or union"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_reports_files_without_conflict_markers() {
        let dir = temp_dir("clean");
        std::fs::write(dir.join("clean.txt"), "nothing to see\n").unwrap();
        let output = conflicts_command(
            resolve_args("clean.txt", "ours", false, false),
            Some(dir.clone()),
        );
        assert_eq!(output.code, 1);
        assert!(output.stderr.contains("clean.txt has no conflict markers"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_reports_missing_file() {
        let dir = temp_dir("missing");
        let output = conflicts_command(
            resolve_args("gone.txt", "union", false, false),
            Some(dir.clone()),
        );
        assert_eq!(output.code, 1);
        assert!(output.stderr.contains("failed to read gone.txt"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
