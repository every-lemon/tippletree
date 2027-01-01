use tipple_config::Permission;
use tipple_tools::approval_telemetry;

use crate::{load_config, ApprovalsArgs, Output};

pub fn approvals_command(args: ApprovalsArgs) -> Output {
    let state_dir = tipple_config::paths().state_dir;
    if args.clear {
        let path = approval_telemetry::approvals_path(&state_dir);
        return match std::fs::remove_file(&path) {
            Ok(_) => Output::ok(format!("cleared approval log at {}\n", path.display())),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                Output::ok("no approval log to clear\n".to_string())
            }
            Err(err) => Output::error(format!("tipple: cannot remove {}: {err}", path.display())),
        };
    }
    let config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    let records = approval_telemetry::load_approvals(&state_dir);
    let threshold = args
        .threshold
        .unwrap_or(approval_telemetry::DEFAULT_THRESHOLD);
    let suggestions =
        approval_telemetry::pending_suggestions(&records, threshold, &config.tools.rules);
    if args.json {
        let value = approval_telemetry::report_json(&records, &suggestions);
        return Output::ok(format!(
            "{}\n",
            serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string())
        ));
    }
    if args.apply {
        if suggestions.is_empty() {
            return Output::ok(approval_telemetry::format_report(
                &records,
                &suggestions,
                threshold,
            ));
        }
        let mut updated = config.clone();
        for suggestion in &suggestions {
            updated
                .tools
                .rules
                .entry(suggestion.tool.clone())
                .or_default()
                .insert(suggestion.pattern.clone(), Permission::Allow);
        }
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
