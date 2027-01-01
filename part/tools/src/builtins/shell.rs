use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::sync::Mutex;

use crate::container::TaskContainer;
use crate::registry::Tool;
use crate::shell_session::ShellSession;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use crate::util::{first_lines, truncate_output};
use tipple_sandbox::{kill_process_group, PathMode};

pub const DEFAULT_TIMEOUT_MS: u64 = 120_000;
const MAX_OUTPUT_CHARS: usize = 100_000;

fn with_triage(mut output: ToolOutput, command: &str, exit_code: i32) -> ToolOutput {
    if output.is_error {
        let triage = crate::failure_triage::classify_failure(
            &output.content,
            Some(command),
            Some(exit_code),
        );
        let line = crate::failure_triage::triage_line(&triage);
        if !output.content.trim().is_empty() {
            if !output.content.ends_with('\n') {
                output.content.push('\n');
            }
            output.content.push_str(&line);
        } else {
            output.content = line;
        }
    }
    output
}

pub struct ShellTool {
    session: Arc<Mutex<Option<ShellSession>>>,
    container: Arc<Mutex<Option<TaskContainer>>>,
}

impl ShellTool {
    pub fn new() -> Self {
        Self {
            session: Arc::new(Mutex::new(None)),
            container: Arc::new(Mutex::new(None)),
        }
    }
}

impl ShellTool {
    async fn run_in_container(
        &self,
        file: tipple_config::EnvironmentFile,
        cwd: &Path,
        command: &str,
        timeout_ms: u64,
    ) -> ToolOutput {
        let mut guard = self.container.lock().await;
        let needs_start = match guard.as_ref() {
            Some(existing) => existing.workspace() != file.root,
            None => true,
        };
        if needs_start {
            *guard = None;
            match TaskContainer::start(&file, cwd, "shell").await {
                Ok(container) => *guard = Some(container),
                Err(err) => {
                    return ToolOutput::error(ToolKind::Shell, "shell", err.to_string());
                }
            }
        }
        let run = match guard.as_ref() {
            Some(container) => container.exec(command, Some(cwd), Some(timeout_ms)).await,
            None => return ToolOutput::error(ToolKind::Shell, "shell", "container unavailable"),
        };
        let run = match run {
            Ok(run) => run,
            Err(err) => return ToolOutput::error(ToolKind::Shell, "shell", err.to_string()),
        };
        let mut content = truncate_output(&run.output, MAX_OUTPUT_CHARS);
        if content.is_empty() {
            content = format!("exited with status {}", run.exit_code);
        }
        if run.exit_code != 0 && !run.timed_out {
            record_failure(cwd, command, run.exit_code, &content);
        }
        let preview = first_lines(&content, 12);
        let output = ToolOutput {
            content,
            is_error: run.exit_code != 0 || run.timed_out,
            display: ToolDisplay::new(ToolKind::Shell, command.to_string()).with_preview(preview),
            images: Vec::new(),
            usage: None,
            cost_usd: None,
        };
        with_triage(output, command, run.exit_code)
    }
}

impl Default for ShellTool {
    fn default() -> Self {
        Self::new()
    }
}

fn record_failure(cwd: &Path, command: &str, exit_code: i32, output: &str) {
    if exit_code == 0 {
        return;
    }
    let state_dir = tipple_config::paths().state_dir;
    let error =
        crate::last_error::LastError::new(command, exit_code, output, cwd.display().to_string());
    let _ = crate::last_error::record_last_error(&state_dir, &error);
}

#[async_trait::async_trait]
impl Tool for ShellTool {
    fn name(&self) -> &str {
        "shell"
    }

    fn description(&self) -> &str {
        "Run a shell command in the working directory; persistent mode keeps cwd, env, and shell state between calls"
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
        let loaded_config = tipple_config::load().unwrap_or_default();
        let remote_config = loaded_config.remote.clone();
        let remote_target = crate::remote::normalize_target(&remote_config.target);
        if !remote_target.is_empty() && remote_target != "local" {
            let workspace = remote_config
                .workspace
                .as_deref()
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| cwd.clone()));
            return match crate::remote::run_command(
                &remote_config,
                Some(&remote_target),
                &workspace,
                &cwd,
                command,
                Some(timeout_ms),
            )
            .await
            {
                Ok(run) => {
                    let mut content = truncate_output(&run.output, MAX_OUTPUT_CHARS);
                    if content.is_empty() {
                        content = format!("exited with status {}", run.exit_code);
                    }
                    let preview = first_lines(&content, 12);
                    Ok(ToolOutput {
                        content,
                        is_error: run.exit_code != 0 || run.timed_out,
                        display: ToolDisplay::new(ToolKind::Shell, command.to_string())
                            .with_preview(preview),
                        images: Vec::new(),
                        usage: None,
                        cost_usd: None,
                    })
                }
                Err(err) => Ok(ToolOutput::error(ToolKind::Shell, "shell", err.to_string())),
            };
        }
        match tipple_config::discover_environment(&cwd) {
            Ok(Some(file)) => {
                return Ok(self.run_in_container(file, &cwd, command, timeout_ms).await);
            }
            Ok(None) => {}
            Err(err) => {
                return Ok(ToolOutput::error(
                    ToolKind::Shell,
                    "shell",
                    format!("container sandbox: {err}"),
                ));
            }
        }
        let persistent = loaded_config.tools.shell.persistent;
        if persistent {
            let mut guard = self.session.lock().await;
            if guard.is_none() {
                match ShellSession::start(&cwd, ctx.sandbox.as_deref()).await {
                    Ok(session) => *guard = Some(session),
                    Err(message) => {
                        return Ok(ToolOutput::error(ToolKind::Shell, "shell", message));
                    }
                }
            }
            let cwd_override = input
                .get("cwd")
                .and_then(Value::as_str)
                .map(|_| cwd.as_path());
            let result = match guard.as_mut() {
                Some(session) => session.run(command, cwd_override, timeout_ms).await,
                None => Err("persistent shell unavailable".to_string()),
            };
            match result {
                Ok(result) if result.timed_out => {
                    if let Some(session) = guard.take() {
                        session.shutdown().await;
                    }
                    let message = format!("command timed out after {timeout_ms} ms");
                    let output = ToolOutput {
                        content: message.clone(),
                        is_error: true,
                        display: ToolDisplay::new(ToolKind::Shell, command.to_string())
                            .with_preview(message),
                        images: Vec::new(),
                        usage: None,
                        cost_usd: None,
                    };
                    return Ok(with_triage(output, command, -1));
                }
                Ok(result) => {
                    let mut content = truncate_output(&result.output, MAX_OUTPUT_CHARS);
                    if content.is_empty() {
                        content = format!("exited with status {}", result.exit_code);
                    }
                    record_failure(&cwd, command, result.exit_code, &content);
                    let preview = first_lines(&content, 12);
                    let output = ToolOutput {
                        content,
                        is_error: result.exit_code != 0,
                        display: ToolDisplay::new(ToolKind::Shell, command.to_string())
                            .with_preview(preview),
                        images: Vec::new(),
                        usage: None,
                        cost_usd: None,
                    };
                    return Ok(with_triage(output, command, result.exit_code));
                }
                Err(message) => {
                    if let Some(session) = guard.take() {
                        session.shutdown().await;
                    }
                    return Ok(ToolOutput::error(ToolKind::Shell, "shell", message));
                }
            }
        }

        let mut command_builder = tokio::process::Command::new("bash");
        command_builder
            .arg("-c")
            .arg(command)
            .current_dir(&cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        tipple_sandbox::isolate_process_group(&mut command_builder);
        if let Some(sandbox) = &ctx.sandbox {
            command_builder.env_clear();
            for (key, value) in sandbox.scrubbed_env() {
                command_builder.env(key, value);
            }
            let limits = *sandbox.limits();
            tipple_sandbox::apply_start_limits(&mut command_builder, &limits);
        }

        let child = command_builder
            .spawn()
            .map_err(|err| ToolError::Io(err.to_string()))?;
        let process_id = child.id();
        let mut process_group = ProcessGroup::new(process_id);

        let output =
            match tokio::time::timeout(Duration::from_millis(timeout_ms), child.wait_with_output())
                .await
            {
                Ok(Ok(output)) => {
                    process_group.disarm();
                    output
                }
                Ok(Err(err)) => {
                    process_group.disarm();
                    return Err(ToolError::Io(err.to_string()));
                }
                Err(_) => {
                    process_group.disarm();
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
        if is_error {
            record_failure(&cwd, command, exit_code, &content);
        }
        let preview = first_lines(&content, 12);
        let output = ToolOutput {
            content,
            is_error,
            display: ToolDisplay::new(ToolKind::Shell, command.to_string()).with_preview(preview),
            images: Vec::new(),
            usage: None,
            cost_usd: None,
        };
        Ok(with_triage(output, command, exit_code))
    }
}

struct ProcessGroup {
    pid: Option<u32>,
}

impl ProcessGroup {
    fn new(pid: Option<u32>) -> Self {
        Self { pid }
    }

    fn disarm(&mut self) {
        self.pid = None;
    }
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        if let Some(pid) = self.pid.take() {
            kill_process_group(pid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn process_group_guard_kills_children_when_dropped() {
        use std::os::unix::process::CommandExt;
        let mut command = std::process::Command::new("bash");
        command
            .arg("-c")
            .arg("sleep 30 & wait")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        command.process_group(0);
        let mut child = command.spawn().unwrap();
        let pid = child.id();
        {
            let _group = ProcessGroup::new(Some(pid));
        }
        for _ in 0..100 {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(!status.success());
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = child.kill();
        panic!("process group {pid} survived the guard drop");
    }

    #[tokio::test]
    async fn persistent_shell_keeps_state_between_tool_calls() {
        let dir = std::env::temp_dir().join(format!("tipple-shell-tool-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = ToolContext::new(dir.clone());
        let tool = ShellTool::new();
        let first = tool
            .execute(
                json!({"command": "export TIPPLE_PERSIST=ok; mkdir -p sub && cd sub"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!first.is_error);
        let second = tool
            .execute(
                json!({"command": "printf '%s:%s' \"$TIPPLE_PERSIST\" \"$PWD\""}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!second.is_error);
        assert!(second.content.contains("ok:"));
        assert!(second.content.contains("sub"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn failed_command_appends_failure_triage() {
        let dir = std::env::temp_dir().join(format!("tipple-shell-triage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = ToolContext::new(dir.clone());
        let tool = ShellTool::new();
        let output = tool
            .execute(
                json!({"command": "sh -c 'echo error[E0425]: missing value >&2; exit 101'"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(output.is_error);
        assert!(
            output.content.contains("[failure triage] build:"),
            "content: {}",
            output.content
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
