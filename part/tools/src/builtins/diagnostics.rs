use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use glob::Pattern;
use serde_json::{json, Value};

type MatchedEntry = (String, String, u64, Option<String>);
use tipple_config::{split_arguments, DiagnosticsConfig, Permission};
use tipple_sandbox::{kill_process_group, PathMode, Sandbox};

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

pub struct DiagnosticsTool {
    config: DiagnosticsConfig,
    sandbox: Arc<Sandbox>,
}

impl DiagnosticsTool {
    pub fn new(config: DiagnosticsConfig, sandbox: Arc<Sandbox>) -> Self {
        Self { config, sandbox }
    }

    fn matched_entries(&self, files: &[String]) -> Result<Vec<MatchedEntry>, ToolError> {
        let normalized: Vec<String> = files
            .iter()
            .map(|file| normalize_file(file, self.sandbox.workspace_root()))
            .collect();
        let mut matched = Vec::new();
        for entry in &self.config.entries {
            if entry.glob.trim().is_empty() {
                return Err(ToolError::InvalidArgs(
                    "diagnostics entry is missing a glob".to_string(),
                ));
            }
            if entry.command.trim().is_empty() {
                return Err(ToolError::InvalidArgs(
                    "diagnostics entry is missing a command".to_string(),
                ));
            }
            let pattern = Pattern::new(&entry.glob).map_err(|err| {
                ToolError::InvalidArgs(format!("invalid diagnostics glob: {err}"))
            })?;
            if normalized.iter().any(|file| pattern.matches(file)) {
                matched.push((
                    entry.command.trim().to_string(),
                    entry.glob.clone(),
                    entry.timeout,
                    entry.cwd.clone(),
                ));
            }
        }
        Ok(matched)
    }

    async fn run_command(
        &self,
        argv: &[String],
        timeout_ms: u64,
        cwd: Option<&str>,
    ) -> Result<(String, bool), ToolError> {
        if argv.is_empty() {
            return Err(ToolError::InvalidArgs(
                "diagnostics command is empty".to_string(),
            ));
        }
        let working_dir = match cwd {
            Some(cwd) => self
                .sandbox
                .check_path(cwd, PathMode::Read)
                .map_err(|err| ToolError::InvalidArgs(err.to_string()))?,
            None => self.sandbox.workspace_root().to_path_buf(),
        };
        let mut command = tokio::process::Command::new(&argv[0]);
        command
            .args(&argv[1..])
            .current_dir(&working_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .env_clear();
        crate::process::isolate_process_group(&mut command);
        for (key, value) in self.sandbox.scrubbed_env() {
            command.env(key, value);
        }
        let child = command
            .spawn()
            .map_err(|err| ToolError::Io(format!("failed to start diagnostics command: {err}")))?;
        let pid = child.id();
        let timeout = if timeout_ms == 0 { 60_000 } else { timeout_ms };
        let output =
            match tokio::time::timeout(Duration::from_millis(timeout), child.wait_with_output())
                .await
            {
                Ok(Ok(output)) => output,
                Ok(Err(err)) => {
                    return Ok((format!("diagnostics command failed: {err}"), true));
                }
                Err(_) => {
                    if let Some(pid) = pid {
                        kill_process_group(pid);
                    }
                    return Ok((
                        format!("diagnostics command timed out after {timeout} ms"),
                        true,
                    ));
                }
            };
        let mut content = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !stderr.trim().is_empty() {
            if !content.is_empty() && !content.ends_with('\n') {
                content.push('\n');
            }
            content.push_str(&stderr);
        }
        let cleaned = clean_output(&content);
        let is_error = !output.status.success();
        if cleaned.is_empty() {
            if is_error {
                let code = output.status.code().unwrap_or(-1);
                return Ok((format!("exited with status {code}"), true));
            }
            return Ok(("ok".to_string(), false));
        }
        Ok((cleaned, is_error))
    }
}

fn normalize_file(file: &str, root: &std::path::Path) -> String {
    let path = PathBuf::from(file);
    let relative = if path.is_absolute() {
        path.strip_prefix(root).unwrap_or(&path).to_path_buf()
    } else {
        path
    };
    relative
        .to_string_lossy()
        .trim_start_matches("./")
        .replace('\\', "/")
}

pub fn clean_output(text: &str) -> String {
    let mut cleaned = String::new();
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        if character == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for next in chars.by_ref() {
                    if next.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        if character == '\r' {
            continue;
        }
        cleaned.push(character);
    }
    cleaned.trim().to_string()
}

pub fn truncate_bytes(text: &str, max_bytes: usize) -> String {
    if max_bytes == 0 || text.len() <= max_bytes {
        return text.to_string();
    }
    let marker = "\n[output truncated]";
    let budget = max_bytes.saturating_sub(marker.len());
    let mut end = budget.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut truncated = text[..end].to_string();
    truncated.push_str(marker);
    truncated
}

#[async_trait::async_trait]
impl Tool for DiagnosticsTool {
    fn name(&self) -> &str {
        "diagnostics"
    }

    fn description(&self) -> &str {
        "Run configured diagnostics commands for changed files"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "files": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "Changed file paths to match against diagnostics rules"
                }
            },
            "required": ["files"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        if self.config.entries.is_empty() {
            return Ok(ToolOutput::error(
                ToolKind::Other,
                "diagnostics",
                "no diagnostics configured; add [[tools.diagnostics.entries]] with a glob and command",
            ));
        }
        let files: Vec<String> = input
            .get("files")
            .and_then(Value::as_array)
            .map(|values| {
                values
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        if files.is_empty() {
            return Ok(ToolOutput::error(
                ToolKind::Other,
                "diagnostics",
                "no changed files provided",
            ));
        }
        let entries = self.matched_entries(&files)?;
        if entries.is_empty() {
            let content = "no diagnostics matched the changed files".to_string();
            let display =
                ToolDisplay::new(ToolKind::Other, "diagnostics").with_preview(content.clone());
            return Ok(ToolOutput::new(content, display));
        }
        let mut sections = Vec::new();
        let mut is_error = false;
        for (command, _glob, timeout, cwd) in entries {
            let argv = split_arguments(&command);
            let (content, command_error) =
                match self.run_command(&argv, timeout, cwd.as_deref()).await {
                    Ok(result) => result,
                    Err(err) => (err.to_string(), true),
                };
            is_error = is_error || command_error;
            let status = if command_error { "failed" } else { "ok" };
            sections.push(format!("$ {command} ({status})\n{content}"));
        }
        let cap = if self.config.max_output_bytes == 0 {
            8192
        } else {
            self.config.max_output_bytes
        };
        let content = truncate_bytes(&sections.join("\n\n"), cap);
        let preview = content.lines().take(12).collect::<Vec<_>>().join("\n");
        let display = ToolDisplay::new(ToolKind::Other, "diagnostics").with_preview(preview);
        let mut output = ToolOutput::new(content, display);
        output.is_error = is_error;
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tipple_config::DiagnosticsEntryConfig;

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tipple-diagnostics-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_tool(
        dir: &std::path::Path,
        entries: Vec<DiagnosticsEntryConfig>,
        max_output_bytes: usize,
    ) -> DiagnosticsTool {
        let sandbox = Arc::new(Sandbox::new(dir));
        DiagnosticsTool::new(
            DiagnosticsConfig {
                entries,
                auto_after_edit: false,
                max_output_bytes,
            },
            sandbox,
        )
    }

    fn entry(glob: &str, command: &str, timeout: u64) -> DiagnosticsEntryConfig {
        DiagnosticsEntryConfig {
            glob: glob.to_string(),
            command: command.to_string(),
            timeout,
            cwd: None,
        }
    }

    #[tokio::test]
    async fn matches_glob_and_cleans_output() {
        let dir = temp_dir("match");
        let tool = make_tool(
            &dir,
            vec![entry(
                "**/*.rs",
                "sh -c 'printf \"\\033[31msrc/lib.rs:1: error\\033[0m\\n\"'",
                2_000,
            )],
            1024,
        );
        let ctx = ToolContext::new(&dir);
        let output = tool
            .execute(json!({"files": ["src/lib.rs", "README.md"]}), &ctx)
            .await
            .unwrap();
        assert!(output.content.contains("src/lib.rs:1: error"));
        assert!(!output.content.contains("\u{1b}"));
        assert_eq!(output.display.title, "diagnostics");
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn caps_output_bytes() {
        let dir = temp_dir("cap");
        let tool = make_tool(
            &dir,
            vec![entry(
                "**/*.rs",
                "sh -c 'printf \"abcdefghijklmnopqrstuvwxyz\\n\"'",
                2_000,
            )],
            40,
        );
        let ctx = ToolContext::new(&dir);
        let output = tool
            .execute(json!({"files": ["src/lib.rs"]}), &ctx)
            .await
            .unwrap();
        assert!(output.content.len() <= 40);
        assert!(output.content.contains("[output truncated]") || output.content.len() <= 40);
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn times_out_command() {
        let dir = temp_dir("timeout");
        let tool = make_tool(&dir, vec![entry("**/*.rs", "sh -c 'sleep 2'", 100)], 1024);
        let ctx = ToolContext::new(&dir);
        let output = tool
            .execute(json!({"files": ["src/lib.rs"]}), &ctx)
            .await
            .unwrap();
        assert!(output.is_error);
        assert!(output.content.contains("timed out"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn errors_when_not_configured() {
        let dir = temp_dir("none");
        let tool = make_tool(&dir, Vec::new(), 1024);
        let ctx = ToolContext::new(&dir);
        let output = tool
            .execute(json!({"files": ["src/lib.rs"]}), &ctx)
            .await
            .unwrap();
        assert!(output.is_error);
        assert!(output.content.contains("no diagnostics configured"));
        let _ = fs::remove_dir_all(&dir);
    }
}
