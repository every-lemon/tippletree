use std::process::Stdio;
use std::time::Duration;

use serde_json::{json, Value};

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use crate::util::{first_lines, truncate_output};
use tipple_sandbox::{apply_limits, kill_process_group, PathMode};

pub const DEFAULT_TIMEOUT_MS: u64 = 120_000;
const MAX_OUTPUT_CHARS: usize = 100_000;

pub struct ShellTool;

#[async_trait::async_trait]
impl Tool for ShellTool {
    fn name(&self) -> &str {
        "shell"
    }

    fn description(&self) -> &str {
        "Run a shell command with bash -c in the working directory"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "command": {"type": "string", "description": "Command passed to bash -c"},
                "cwd": {"type": "string", "description": "Working directory override"},
                "timeout_ms": {"type": "integer", "description": "Timeout in milliseconds"}
            },
            "required": ["command"]
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let command = input
            .get("command")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("missing command".to_string()))?;
        let requested_cwd = input
            .get("cwd")
            .and_then(Value::as_str)
            .map(|path| ctx.resolve(path))
            .unwrap_or_else(|| ctx.cwd.clone());
        let cwd = match &ctx.sandbox {
            Some(sandbox) => sandbox
                .check_path(&requested_cwd.to_string_lossy(), PathMode::Read)
                .map_err(|err| ToolError::Denied(err.to_string()))?,
            None => requested_cwd,
        };
        let timeout_ms = input
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_TIMEOUT_MS);

        let mut command_builder = tokio::process::Command::new("bash");
        command_builder
            .arg("-c")
            .arg(command)
            .current_dir(&cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .process_group(0);
        if let Some(sandbox) = &ctx.sandbox {
            command_builder.env_clear();
            for (key, value) in sandbox.scrubbed_env() {
                command_builder.env(key, value);
            }
            let limits = *sandbox.limits();
            if !limits.is_empty() {
                unsafe {
                    command_builder.pre_exec(move || {
                        apply_limits(&limits);
                        Ok(())
                    });
                }
            }
        }

        let child = command_builder
            .spawn()
            .map_err(|err| ToolError::Io(err.to_string()))?;
        let process_id = child.id();

        let output = match tokio::time::timeout(
            Duration::from_millis(timeout_ms),
            child.wait_with_output(),
        )
        .await
        {
            Ok(Ok(output)) => output,
            Ok(Err(err)) => return Err(ToolError::Io(err.to_string())),
            Err(_) => {
                if let Some(pid) = process_id {
                    kill_process_group(pid);
                }
                let message = format!("command timed out after {timeout_ms} ms");
                return Ok(ToolOutput {
                    content: message.clone(),
                    is_error: true,
                    display: ToolDisplay::new(ToolKind::Shell, command.to_string())
                        .with_preview(message),
                    images: Vec::new(),
                    usage: None,
                    cost_usd: None,
                });
            }
        };

        let mut content = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !stderr.is_empty() {
            if !content.is_empty() && !content.ends_with('\n') {
                content.push('\n');
            }
            content.push_str(&stderr);
        }
        let exit_code = output.status.code().unwrap_or(-1);
        let is_error = !output.status.success();
        let mut content = truncate_output(&content, MAX_OUTPUT_CHARS);
        if content.is_empty() {
            content = format!("exited with status {exit_code}");
        }
        let preview = first_lines(&content, 12);
        Ok(ToolOutput {
            content,
            is_error,
            display: ToolDisplay::new(ToolKind::Shell, command.to_string()).with_preview(preview),
            images: Vec::new(),
            usage: None,
            cost_usd: None,
        })
    }
}
