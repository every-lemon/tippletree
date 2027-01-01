use std::path::PathBuf;

use serde_json::json;

use crate::{AuditLogArgs, Output};

fn audit_path(config: &tipple_config::Config) -> PathBuf {
    config
        .audit
        .path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            tipple_config::paths()
                .state_dir
                .join("audit")
                .join("tool-calls.jsonl")
        })
}

pub fn audit_command(args: AuditLogArgs) -> Output {
    let config = match tipple_config::load() {
        Ok(config) => config,
        Err(err) => return Output::error(format!("tipple: {err}")),
    };
    let path = audit_path(&config);
    {
        let AuditLogArgs {
            tail,
            json,
            tool,
            verify,
            export,
        } = args;
        let report = tipple_loop::audit::verify(&path);
        let problems: Vec<serde_json::Value> = report
            .problems
            .iter()
            .map(|problem| json!({"line": problem.line, "reason": problem.reason}))
            .collect();
        if let Some(target) = export.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            let mut lines = String::new();
            for entry in &report.entries {
                match serde_json::to_string(entry) {
                    Ok(line) => {
                        lines.push_str(&line);
                        lines.push('\n');
                    }
                    Err(err) => return Output::error(format!("tipple audit-log: {err}")),
                }
            }
            if target == "-" {
                return Output::ok(lines);
            }
            let target_path = PathBuf::from(target);
            if let Some(parent) = target_path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
            {
                if let Err(err) = std::fs::create_dir_all(parent) {
                    return Output::error(format!("tipple audit-log: {err}"));
                }
            }
            return match std::fs::write(&target_path, lines) {
                Ok(()) => Output::ok(format!(
                    "wrote {} entries to {}\n",
                    report.entries.len(),
                    target_path.display()
                )),
                Err(err) => Output::error(format!("tipple audit-log: {err}")),
            };
        }
        if verify {
            if report.problems.is_empty() {
                return Output::ok(format!(
                    "audit chain intact ({} entries, {} legacy)\n",
                    report.entries.len(),
                    report.legacy_entries
                ));
            }
            let mut out = String::new();
            for problem in &report.problems {
                out.push_str(&format!("line {}: {}\n", problem.line, problem.reason));
            }
            return Output {
                stdout: out,
                stderr: String::new(),
                code: 1,
            };
        }
        let mut entries = report.entries;
        if let Some(filter) = tool.as_deref().map(str::trim).filter(|f| !f.is_empty()) {
            entries.retain(|entry| entry.tool == filter);
        }
        if tail > 0 && entries.len() > tail {
            entries = entries.split_off(entries.len() - tail);
        }
        if json {
            let payload = json!({
                "path": path.display().to_string(),
                "intact": report.problems.is_empty(),
                "problems": problems,
                "entries": entries,
            });
            return Output::ok(format!("{payload}\n"));
        }
        if entries.is_empty() && problems.is_empty() {
            return Output::ok(format!("no audit entries at {}\n", path.display()));
        }
        let mut out = String::new();
        for problem in &report.problems {
            out.push_str(&format!(
                "warning: audit chain broken at line {}: {}\n",
                problem.line, problem.reason
            ));
        }
        for entry in &entries {
            out.push_str(&format!(
                "{}\t{}\t{}",
                entry.ts_ms, entry.decision, entry.tool
            ));
            if let Some(session) = &entry.session_id {
                out.push_str(&format!("\tsession={session}"));
            }
            if !entry.args.is_empty() {
                out.push_str(&format!("\t{}", entry.args));
            }
            if let Some(error) = &entry.error {
                out.push_str(&format!("\terror={error}"));
            }
            out.push('\n');
        }
        Output::ok(out)
    }
}
