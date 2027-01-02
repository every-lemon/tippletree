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
                if json {
                    return Output::ok("[]\n".to_string());
                }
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

    fn temp_dir(label: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "tipple-conflicts-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn conflict_text() -> String {
        [
            "before",
            "<<<<<<< HEAD",
            "ours line",
            "=======",
            "theirs line",
            ">>>>>>> feature",
            "after",
            "",
        ]
        .join("\n")
    }

    fn resolve_args(file: &str, choose: &str, dry_run: bool) -> ConflictsArgs {
        ConflictsArgs {
            action: Some(ConflictsAction::Resolve {
                file: file.to_string(),
                choose: choose.to_string(),
                dry_run,
                verify: false,
            }),
        }
    }

    #[test]
    fn resolve_rejects_an_unknown_resolution_before_touching_the_file() {
        let dir = temp_dir("unknown-resolution");
        std::fs::write(dir.join("a.txt"), conflict_text()).unwrap();
        let output = conflicts_command(resolve_args("a.txt", "mine", false), Some(dir.clone()));
        assert_eq!(output.code, 1);
        assert!(output.stdout.is_empty());
        assert!(
            output.stderr.contains("unknown resolution \"mine\""),
            "{}",
            output.stderr
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("a.txt")).unwrap(),
            conflict_text()
        );
    }

    #[test]
    fn resolve_reports_a_missing_file() {
        let dir = temp_dir("missing-file");
        let output = conflicts_command(resolve_args("nope.txt", "ours", false), Some(dir));
        assert_eq!(output.code, 1);
        assert!(
            output.stderr.starts_with("tipple: failed to read nope.txt"),
            "{}",
            output.stderr
        );
    }

    #[test]
    fn resolve_rejects_a_file_without_conflict_markers() {
        let dir = temp_dir("no-markers");
        std::fs::write(dir.join("a.txt"), "clean\n").unwrap();
        let output = conflicts_command(resolve_args("a.txt", "ours", false), Some(dir.clone()));
        assert_eq!(output.code, 1);
        assert_eq!(output.stderr, "tipple: a.txt has no conflict markers\n");
        assert_eq!(
            std::fs::read_to_string(dir.join("a.txt")).unwrap(),
            "clean\n"
        );
    }

    #[test]
    fn resolve_dry_run_reports_the_choice_and_leaves_the_file_alone() {
        let dir = temp_dir("dry-run");
        std::fs::write(dir.join("a.txt"), conflict_text()).unwrap();
        let output = conflicts_command(resolve_args("a.txt", "theirs", true), Some(dir.clone()));
        assert_eq!(output.code, 0);
        assert!(
            output
                .stdout
                .contains("a.txt:2 chose theirs (1 lines, ours=1 theirs=1)"),
            "{}",
            output.stdout
        );
        assert!(
            output.stdout.ends_with("dry run: file not modified\n"),
            "{}",
            output.stdout
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("a.txt")).unwrap(),
            conflict_text()
        );
    }

    #[test]
    fn resolve_writes_the_chosen_side() {
        let dir = temp_dir("write-ours");
        std::fs::write(dir.join("a.txt"), conflict_text()).unwrap();
        let output = conflicts_command(resolve_args("a.txt", "ours", false), Some(dir.clone()));
        assert_eq!(output.code, 0);
        assert!(
            output.stdout.ends_with("wrote a.txt\n"),
            "{}",
            output.stdout
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("a.txt")).unwrap(),
            "before\nours line\nafter\n"
        );
    }

    #[test]
    fn resolve_union_keeps_both_sides() {
        let dir = temp_dir("union");
        std::fs::write(dir.join("a.txt"), conflict_text()).unwrap();
        let output = conflicts_command(resolve_args("a.txt", "union", false), Some(dir.clone()));
        assert_eq!(output.code, 0);
        assert_eq!(
            std::fs::read_to_string(dir.join("a.txt")).unwrap(),
            "before\nours line\ntheirs line\nafter\n"
        );
    }

    #[test]
    fn list_in_a_clean_repository_reports_no_conflicts() {
        let dir = temp_dir("clean-repo");
        assert!(std::process::Command::new("git")
            .arg("init")
            .arg("-q")
            .current_dir(&dir)
            .status()
            .unwrap()
            .success());
        let output = conflicts_command(
            ConflictsArgs {
                action: Some(ConflictsAction::List { json: false }),
            },
            Some(dir),
        );
        assert_eq!(output.code, 0, "{}", output.stderr);
        assert_eq!(output.stdout, "no conflicted files\n");
    }

    #[test]
    fn list_json_in_a_clean_repository_prints_an_empty_array() {
        let dir = temp_dir("clean-repo-json");
        assert!(std::process::Command::new("git")
            .arg("init")
            .arg("-q")
            .current_dir(&dir)
            .status()
            .unwrap()
            .success());
        let output = conflicts_command(
            ConflictsArgs {
                action: Some(ConflictsAction::List { json: true }),
            },
            Some(dir),
        );
        assert_eq!(output.code, 0, "{}", output.stderr);
        let payload: serde_json::Value = serde_json::from_str(&output.stdout).unwrap();
        assert!(payload.as_array().unwrap().is_empty());
    }

    #[test]
    fn show_in_a_clean_repository_reports_no_conflicts() {
        let dir = temp_dir("clean-repo-show");
        assert!(std::process::Command::new("git")
            .arg("init")
            .arg("-q")
            .current_dir(&dir)
            .status()
            .unwrap()
            .success());
        let output = conflicts_command(
            ConflictsArgs {
                action: Some(ConflictsAction::Show {
                    file: None,
                    json: false,
                }),
            },
            Some(dir.clone()),
        );
        assert_eq!(output.code, 0, "{}", output.stderr);
        assert_eq!(output.stdout, "no conflicted files\n");

        let filtered = conflicts_command(
            ConflictsArgs {
                action: Some(ConflictsAction::Show {
                    file: Some("other.txt".to_string()),
                    json: false,
                }),
            },
            Some(dir.clone()),
        );
        assert_eq!(filtered.code, 0, "{}", filtered.stderr);
        assert_eq!(filtered.stdout, "no conflicted files\n");

        let empty_json = conflicts_command(
            ConflictsArgs {
                action: Some(ConflictsAction::Show {
                    file: None,
                    json: true,
                }),
            },
            Some(dir.clone()),
        );
        assert_eq!(empty_json.code, 0, "{}", empty_json.stderr);
        assert_eq!(empty_json.stdout, "[]\n");
    }

    #[test]
    fn list_outside_a_git_repository_reports_the_git_error() {
        let dir = temp_dir("not-a-repo");
        let output = conflicts_command(
            ConflictsArgs {
                action: Some(ConflictsAction::List { json: false }),
            },
            Some(dir),
        );
        assert_eq!(output.code, 1);
        assert!(output.stderr.starts_with("tipple: "), "{}", output.stderr);
        assert!(output.stdout.is_empty());
    }
}
