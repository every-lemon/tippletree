use std::path::Path;

use tipple_config::{Config, Permission};
use tipple_tools::approval_telemetry::{self, ApprovalRecord, RuleSuggestion};

use crate::{load_config, ApprovalsArgs, Output};

pub fn approvals_command(args: ApprovalsArgs) -> Output {
    let state_dir = tipple_config::paths().state_dir;
    if args.clear {
        return clear_log(&state_dir);
    }
    let config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    let records = approval_telemetry::load_approvals(&state_dir);
    let threshold = args.threshold;
    let suggestions =
        approval_telemetry::pending_suggestions(&records, threshold, &config.tools.rules);
    if args.json {
        return json_output(&records, &suggestions);
    }
    if args.apply {
        if suggestions.is_empty() {
            return Output::ok(approval_telemetry::format_report(
                &records,
                &suggestions,
                threshold,
            ));
        }
        let updated = apply_suggestions(&config, &suggestions);
        return match tipple_config::save(&updated) {
            Ok(_) => Output::ok(format!(
                "applied {} policy rule(s) to the config:\n{}",
                suggestions.len(),
                approval_telemetry::suggestions_toml(&suggestions)
            )),
            Err(err) => Output::error(format!("tipple: cannot save config: {err}")),
        };
    }
    Output::ok(approval_telemetry::format_report(
        &records,
        &suggestions,
        threshold,
    ))
}

fn clear_log(state_dir: &Path) -> Output {
    let path = approval_telemetry::approvals_path(state_dir);
    match std::fs::remove_file(&path) {
        Ok(_) => Output::ok(format!("cleared approval log at {}\n", path.display())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Output::ok("no approval log to clear\n".to_string())
        }
        Err(err) => Output::error(format!("tipple: cannot remove {}: {err}", path.display())),
    }
}

fn apply_suggestions(config: &Config, suggestions: &[RuleSuggestion]) -> Config {
    let mut updated = config.clone();
    for suggestion in suggestions {
        updated
            .tools
            .rules
            .entry(suggestion.tool.clone())
            .or_default()
            .insert(suggestion.pattern.clone(), Permission::Allow);
    }
    updated
}

fn json_output(records: &[ApprovalRecord], suggestions: &[RuleSuggestion]) -> Output {
    let value = approval_telemetry::report_json(records, suggestions);
    Output::ok(format!(
        "{}\n",
        serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string())
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::path::PathBuf;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-approvals-cli-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn record(tool: &str, pattern: &str, decision: &str) -> ApprovalRecord {
        ApprovalRecord {
            timestamp_ms: 1,
            tool: tool.to_string(),
            pattern: pattern.to_string(),
            decision: decision.to_string(),
            source: String::new(),
        }
    }

    fn suggestion(tool: &str, pattern: &str) -> RuleSuggestion {
        RuleSuggestion {
            tool: tool.to_string(),
            pattern: pattern.to_string(),
            approvals: 4,
            denials: 0,
        }
    }

    #[test]
    fn clear_log_reports_missing_and_removes_existing_file() {
        let dir = temp_dir("clear");
        let missing = clear_log(&dir);
        assert_eq!(missing.code, 0);
        assert!(missing.stdout.contains("no approval log to clear"));
        let path = approval_telemetry::approvals_path(&dir);
        std::fs::write(&path, "{}\n").unwrap();
        let cleared = clear_log(&dir);
        assert_eq!(cleared.code, 0);
        assert!(cleared.stdout.contains("cleared approval log at"));
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_suggestions_adds_allow_rules_and_keeps_existing_entries() {
        let mut config = Config::default();
        config
            .tools
            .rules
            .entry("write".to_string())
            .or_default()
            .insert("src/**".to_string(), Permission::Allow);
        let updated = apply_suggestions(
            &config,
            &[
                suggestion("shell", "cargo *"),
                suggestion("read", "docs/**"),
            ],
        );
        assert_eq!(
            updated
                .tools
                .rules
                .get("shell")
                .and_then(|rules| rules.get("cargo *")),
            Some(&Permission::Allow)
        );
        assert_eq!(
            updated
                .tools
                .rules
                .get("read")
                .and_then(|rules| rules.get("docs/**")),
            Some(&Permission::Allow)
        );
        assert_eq!(
            updated
                .tools
                .rules
                .get("write")
                .and_then(|rules| rules.get("src/**")),
            Some(&Permission::Allow)
        );
        assert!(config.tools.rules.get("shell").is_none());
    }

    #[test]
    fn json_output_serializes_records_and_suggestions() {
        let records = vec![
            record("shell", "cargo *", "always_allow"),
            record("shell", "cargo *", "always_allow"),
            record("read", "README.md", "deny"),
        ];
        let suggestions = vec![suggestion("shell", "cargo *")];
        let output = json_output(&records, &suggestions);
        assert_eq!(output.code, 0);
        let value: Value = serde_json::from_str(&output.stdout).unwrap();
        assert_eq!(value["total"], 3);
        assert_eq!(value["always_allowed"], 2);
        assert_eq!(value["denied"], 1);
        assert_eq!(value["suggestions"][0]["tool"], "shell");
        assert_eq!(value["suggestions"][0]["approvals"], 4);
    }
}
