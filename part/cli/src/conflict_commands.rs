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
