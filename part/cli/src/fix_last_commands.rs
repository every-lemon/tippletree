use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use tipple_provider::Provider;
use tipple_tools::last_error::{self, LastError};

use crate::run::{
    apply_agent_instructions, apply_agent_tools, loop_config, resolve_agent, select_model,
    select_provider, stream_agent_with_history_images, tool_registry_in,
};
use crate::{load_config, FixLastArgs, Output, RecordLastArgs};

pub const FIX_LAST_AGENT: &str = "general";
pub const FIX_LAST_MAX_TURNS: usize = 4;

pub fn format_last_error(error: &LastError) -> String {
    let mut text = format!(
        "last error:\n  command: {}\n  exit code: {}\n",
        error.command, error.exit_code
    );
    if !error.cwd.trim().is_empty() {
        text.push_str(&format!("  cwd: {}\n", error.cwd));
    }
    if error.output.trim().is_empty() {
        text.push_str("  output: (not captured)\n");
    } else {
        text.push_str("  output:\n");
        for line in error.output.lines().take(40) {
            text.push_str(&format!("    {line}\n"));
        }
    }
    text
}

pub fn build_prompt(error: &LastError) -> String {
    let mut prompt = String::new();
    prompt.push_str("A shell command failed and the user wants to know how to fix it.\n\n");
    prompt.push_str(&format!("Command: {}\n", error.command));
    prompt.push_str(&format!("Exit code: {}\n", error.exit_code));
    if !error.cwd.trim().is_empty() {
        prompt.push_str(&format!("Directory: {}\n", error.cwd));
    }
    if error.output.trim().is_empty() {
        prompt.push_str("Output: (not captured)\n");
    } else {
        prompt.push_str("Output:\n");
        for line in error.output.lines().take(60) {
            prompt.push_str(&format!("{line}\n"));
        }
    }
    prompt.push_str(
        "\nExplain what went wrong in one or two sentences, in plain terms. Then propose a single corrected command the user can run as-is. If the fix depends on the workspace files, inspect them with the available tools first. End your reply with exactly one line of the form:\nCOMMAND: <corrected command>\n",
    );
    prompt
}

pub fn extract_suggestion(text: &str) -> Option<String> {
    for line in text.lines().rev() {
        let trimmed = line.trim().trim_matches('`').trim();
        if let Some(rest) = trimmed.strip_prefix("COMMAND:") {
            let command = rest.trim().trim_matches('`').trim();
            if !command.is_empty() {
                return Some(command.to_string());
            }
        }
    }
    None
}

pub fn strip_command_line(text: &str) -> String {
    text.lines()
        .filter(|line| {
            let trimmed = line.trim().trim_matches('`').trim();
            !trimmed.starts_with("COMMAND:")
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

pub fn record_last_command(args: RecordLastArgs) -> Output {
    let command = args.command.join(" ");
    if command.trim().is_empty() {
        return Output::error("tipple: record-last requires a command after --".to_string());
    }
    let cwd = args
        .cwd
        .or_else(|| {
            std::env::current_dir()
                .ok()
                .map(|path| path.display().to_string())
        })
        .unwrap_or_default();
    let error = LastError::new(
        command,
        args.exit_code,
        args.output.unwrap_or_default(),
        cwd,
    );
    match last_error::record_last_error(&tipple_config::paths().state_dir, &error) {
        Ok(path) => Output::ok(format!("recorded last error at {}\n", path.display())),
        Err(message) => Output::error(format!("tipple: {message}")),
    }
}

pub fn shell_hook_command(shell: &str) -> Output {
    match last_error::shell_hook(shell) {
        Ok(snippet) => Output::ok(format!(
            "# Add to your shell profile (bash: ~/.bashrc, zsh: ~/.zshrc, fish: ~/.config/fish/config.fish):\n#   eval \"$(tipple shell-hook {shell})\"\n{snippet}"
        )),
        Err(message) => Output::error(format!("tipple: {message}")),
    }
}

pub async fn fix_last_command(args: FixLastArgs, demo: bool) -> Output {
    let state_dir = tipple_config::paths().state_dir;
    let error = match last_error::load_last_error(&state_dir) {
        Ok(error) => error,
        Err(message) => {
            return Output::error(format!(
                "tipple: fix-last: {message}. Run a failing command through the shell tool, or add `eval \"$(tipple shell-hook bash)\"` to your shell profile."
            ))
        }
    };
    let prompt = build_prompt(&error);
    if args.dry_run {
        return Output::ok(format!("{}\nprompt:\n{prompt}", format_last_error(&error)));
    }
    let config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    let recorded_cwd = PathBuf::from(error.cwd.trim());
    let cwd = if recorded_cwd.is_dir() {
        recorded_cwd
    } else {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    };
    let selection = match resolve_agent(&cwd, Some(FIX_LAST_AGENT)) {
        Ok(selection) => selection,
        Err(err) => return Output::error(format!("tipple: {err}")),
    };
    let (provider_name, provider, model): (String, Arc<dyn Provider>, String) = if demo {
        (
            tipple_tui::demo::DEMO_PROVIDER.to_string(),
            Arc::new(tipple_tui::demo::DemoProvider),
            tipple_tui::demo::DEMO_MODEL.to_string(),
        )
    } else {
        let registry = tipple_provider::ProviderRegistry::from_config(&config);
        let available = registry.names();
        let provider_name = select_provider(
            &config,
            &available,
            args.provider.as_deref().or(selection.provider.as_deref()),
        );
        let provider = match registry.resolve(&provider_name) {
            Ok(provider) => provider,
            Err(err) => {
                return crate::friendly_error_output(&err.to_string(), Some(&provider_name), false)
            }
        };
        let model = select_model(
            &config,
            &provider_name,
            args.model.as_deref().or(selection.model.as_deref()),
        );
        (provider_name, provider, model)
    };
    let tools = apply_agent_tools(tool_registry_in(&config, &cwd), &selection);
    let loop_cfg = apply_agent_instructions(
        loop_config(&provider_name, &model, FIX_LAST_MAX_TURNS)
            .with_model_roles(&config.roles)
            .with_fallback_models(config.general.fallback_models.clone()),
        &tools,
        &selection,
    );
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = stream_agent_with_history_images(
        provider,
        tools,
        loop_cfg,
        cwd.clone(),
        Vec::new(),
        prompt,
        Vec::new(),
        false,
        false,
        None,
        None,
        &mut out,
        &mut err,
    )
    .await;
    let mut stderr = String::from_utf8_lossy(&err).into_owned();
    if code != 0 {
        return Output {
            stdout: String::from_utf8_lossy(&out).into_owned(),
            stderr,
            code,
        };
    }
    let answer = String::from_utf8_lossy(&out).trim().to_string();
    let suggestion = extract_suggestion(&answer);
    let explanation = strip_command_line(&answer);
    if args.json {
        let value = serde_json::json!({
            "command": error.command,
            "exit_code": error.exit_code,
            "cwd": error.cwd,
            "output": error.output,
            "explanation": explanation,
            "suggested_command": suggestion,
        });
        return Output::ok(format!(
            "{}\n",
            serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string())
        ));
    }
    let mut stdout = String::new();
    if !explanation.is_empty() {
        stdout.push_str(&explanation);
        stdout.push_str("\n\n");
    }
    match &suggestion {
        Some(command) => stdout.push_str(&format!("suggested command:\n  {command}\n")),
        None => stdout.push_str("no corrected command was proposed\n"),
    }
    if args.run {
        let Some(command) = suggestion else {
            return Output {
                stdout,
                stderr,
                code: 1,
            };
        };
        if !stderr.is_empty() && !stderr.ends_with('\n') {
            stderr.push('\n');
        }
        match Command::new("bash")
            .arg("-c")
            .arg(&command)
            .current_dir(&cwd)
            .output()
        {
            Ok(output) => {
                stdout.push_str(&format!("\nrunning: {command}\n"));
                stdout.push_str(&String::from_utf8_lossy(&output.stdout));
                let run_stderr = String::from_utf8_lossy(&output.stderr);
                if !run_stderr.is_empty() {
                    if !stderr.is_empty() {
                        stderr.push('\n');
                    }
                    stderr.push_str(&run_stderr);
                }
                let run_code = output.status.code().unwrap_or(1);
                stdout.push_str(&format!("\nexit code: {run_code}\n"));
                return Output {
                    stdout,
                    stderr,
                    code: run_code,
                };
            }
            Err(message) => {
                stderr.push_str(&format!(
                    "tipple: cannot run suggested command: {message}\n"
                ));
                return Output {
                    stdout,
                    stderr,
                    code: 1,
                };
            }
        }
    }
    Output {
        stdout,
        stderr,
        code: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_and_strips_command_line() {
        let answer = "The subcommand is misspelled.\n\nCOMMAND: cargo build\n";
        assert_eq!(extract_suggestion(answer).as_deref(), Some("cargo build"));
        assert_eq!(strip_command_line(answer), "The subcommand is misspelled.");
        assert_eq!(extract_suggestion("no command here"), None);
        assert_eq!(
            extract_suggestion("Try this.\nCOMMAND: `npm install`"),
            Some("npm install".to_string())
        );
    }

    #[test]
    fn prompt_includes_failure_details() {
        let error = LastError::new("cargo biuld", 101, "error: no such subcommand", "/repo");
        let prompt = build_prompt(&error);
        assert!(prompt.contains("Command: cargo biuld"));
        assert!(prompt.contains("Exit code: 101"));
        assert!(prompt.contains("Directory: /repo"));
        assert!(prompt.contains("error: no such subcommand"));
        assert!(prompt.contains("COMMAND: <corrected command>"));
        let text = format_last_error(&error);
        assert!(text.contains("command: cargo biuld"));
        assert!(text.contains("exit code: 101"));
    }
}
