use serde_json::{json, Value};
use tipple_jobs::{now_ms, JobRecord, JobRegistry};
use tipple_sandbox::PathMode;

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

const MAX_OUTPUT_CHARS: usize = 20_000;
const DEFAULT_WAIT_MS: u64 = 60_000;
const MAX_WAIT_MS: u64 = 600_000;
const DEFAULT_TAIL_LINES: usize = 40;

pub struct BackgroundJobsTool {
    registry: JobRegistry,
}

impl BackgroundJobsTool {
    pub fn new() -> Self {
        Self {
            registry: JobRegistry::from_env(),
        }
    }

    pub fn with_registry(registry: JobRegistry) -> Self {
        Self { registry }
    }
}

impl Default for BackgroundJobsTool {
    fn default() -> Self {
        Self::new()
    }
}

fn status_text(record: &JobRecord) -> String {
    match record.status {
        tipple_jobs::JobStatus::Running => "running".to_string(),
        tipple_jobs::JobStatus::Killed => "killed".to_string(),
        tipple_jobs::JobStatus::Lost => "lost".to_string(),
        tipple_jobs::JobStatus::Exited => match record.exit_code {
            Some(code) => format!("exited({code})"),
            None => "exited".to_string(),
        },
    }
}

fn format_record(record: &JobRecord, include_output: Option<&str>) -> String {
    let mut text = format!(
        "{}  status={} pid={} elapsed={}ms cwd={}\ncommand: {}",
        record.id,
        status_text(record),
        record.pid,
        record.elapsed_ms(now_ms()),
        record.cwd,
        record.command
    );
    if let Some(output) = include_output {
        if output.is_empty() {
            text.push_str("\noutput: (empty)");
        } else {
            text.push_str("\noutput:\n");
            text.push_str(output.trim_end_matches('\n'));
        }
    }
    text
}

fn format_list(records: &[JobRecord]) -> String {
    if records.is_empty() {
        return "no background jobs".to_string();
    }
    let now = now_ms();
    records
        .iter()
        .map(|record| {
            format!(
                "{}  {}  pid={}  {}ms  {}",
                record.id,
                status_text(record),
                record.pid,
                record.elapsed_ms(now),
                record.command
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn tail_lines(text: String, lines: usize) -> String {
    let lines = lines.max(1);
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(lines);
    let joined = all[start..].join("\n");
    if joined.len() > MAX_OUTPUT_CHARS {
        let mut start_index = joined.len() - MAX_OUTPUT_CHARS;
        while start_index < joined.len() && !joined.is_char_boundary(start_index) {
            start_index += 1;
        }
        joined[start_index..].to_string()
    } else {
        joined
    }
}

#[async_trait::async_trait]
impl Tool for BackgroundJobsTool {
    fn name(&self) -> &str {
        "background_jobs"
    }

    fn description(&self) -> &str {
        "Start and manage shell commands that keep running after the turn: start a job, list jobs, read its output tail, wait for completion, or kill it"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["start", "list", "output", "wait", "kill"],
                    "description": "Operation to perform"
                },
                "command": {"type": "string", "description": "Shell command for action=start"},
                "cwd": {"type": "string", "description": "Working directory override for start"},
                "id": {"type": "string", "description": "Background job id"},
                "lines": {"type": "integer", "description": "Output tail lines for output (default 40)"},
                "timeout_ms": {"type": "integer", "description": "Wait timeout in milliseconds for wait (default 60000)"}
            },
            "required": ["action"]
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("missing action".to_string()))?;
        match action {
            "start" => {
                let command = input
                    .get("command")
                    .and_then(Value::as_str)
                    .filter(|value| !value.trim().is_empty())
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
                let record = self
                    .registry
                    .start(command, &cwd)
                    .map_err(|err| ToolError::Io(err.to_string()))?;
                let content = format_record(&record, None);
                Ok(ToolOutput::new(
                    content.clone(),
                    ToolDisplay::new(ToolKind::Shell, format!("background {command}"))
                        .with_preview(content),
                ))
            }
            "list" => {
                let records = self
                    .registry
                    .list()
                    .map_err(|err| ToolError::Io(err.to_string()))?;
                let content = format_list(&records);
                let preview = if records.is_empty() {
                    "no background jobs".to_string()
                } else {
                    format!("{} background job(s)", records.len())
                };
                Ok(ToolOutput::new(
                    content,
                    ToolDisplay::new(ToolKind::Shell, "background jobs").with_preview(preview),
                ))
            }
            "output" => {
                let id = require_id(&input)?;
                let record = self
                    .registry
                    .get(id)
                    .map_err(|err| ToolError::Io(err.to_string()))?
                    .ok_or_else(|| {
                        ToolError::InvalidArgs(format!("no background job with id {id}"))
                    })?;
                let lines = input
                    .get("lines")
                    .and_then(Value::as_u64)
                    .unwrap_or(DEFAULT_TAIL_LINES as u64) as usize;
                let raw = self
                    .registry
                    .tail(id, 256 * 1024)
                    .map_err(|err| ToolError::Io(err.to_string()))?;
                let content = format_record(&record, Some(&tail_lines(raw, lines)));
                Ok(ToolOutput::new(
                    content.clone(),
                    ToolDisplay::new(ToolKind::Shell, format!("background output {id}"))
                        .with_preview(content),
                ))
            }
            "wait" => {
                let id = require_id(&input)?.to_string();
                let timeout_ms = input
                    .get("timeout_ms")
                    .and_then(Value::as_u64)
                    .unwrap_or(DEFAULT_WAIT_MS)
                    .min(MAX_WAIT_MS);
                let registry = self.registry.clone();
                let wait_id = id.clone();
                let record =
                    tokio::task::spawn_blocking(move || registry.wait(&wait_id, timeout_ms))
                        .await
                        .map_err(|err| ToolError::Io(err.to_string()))?
                        .map_err(|err| ToolError::Io(err.to_string()))?;
                let lines = input
                    .get("lines")
                    .and_then(Value::as_u64)
                    .unwrap_or(DEFAULT_TAIL_LINES as u64) as usize;
                let raw = self
                    .registry
                    .tail(&id, 256 * 1024)
                    .map_err(|err| ToolError::Io(err.to_string()))?;
                let content = format_record(&record, Some(&tail_lines(raw, lines)));
                Ok(ToolOutput::new(
                    content.clone(),
                    ToolDisplay::new(ToolKind::Shell, format!("background wait {id}"))
                        .with_preview(content),
                ))
            }
            "kill" => {
                let id = require_id(&input)?;
                let record = self
                    .registry
                    .kill(id)
                    .map_err(|err| ToolError::Io(err.to_string()))?;
                let content = format_record(&record, None);
                Ok(ToolOutput::new(
                    content.clone(),
                    ToolDisplay::new(ToolKind::Shell, format!("background kill {id}"))
                        .with_preview(content),
                ))
            }
            other => Err(ToolError::InvalidArgs(format!(
                "unknown background_jobs action: {other}"
            ))),
        }
    }
}

fn require_id(input: &Value) -> Result<&str, ToolError> {
    input
        .get("id")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ToolError::InvalidArgs("missing id".to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_registry(label: &str) -> (JobRegistry, std::path::PathBuf) {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "tipple-jobs-tool-{label}-{}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        (JobRegistry::new(&root), root)
    }

    #[tokio::test]
    async fn starts_lists_reads_waits_and_kills_jobs() {
        let (registry, root) = temp_registry("lifecycle");
        let tool = BackgroundJobsTool::with_registry(registry);
        let ctx = ToolContext::new(&root);
        let started = tool
            .execute(
                json!({"action": "start", "command": "echo started; sleep 0.2; echo finished"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!started.is_error);
        let id = started
            .content
            .split_whitespace()
            .next()
            .unwrap()
            .to_string();
        assert!(id.starts_with("job-"));
        let listed = tool.execute(json!({"action": "list"}), &ctx).await.unwrap();
        assert!(listed.content.contains(&id));
        let waited = tool
            .execute(
                json!({"action": "wait", "id": id, "timeout_ms": 4000}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(waited.content.contains("status=exited(0)"));
        assert!(waited.content.contains("started"));
        assert!(waited.content.contains("finished"));
        let output = tool
            .execute(json!({"action": "output", "id": id, "lines": 1}), &ctx)
            .await
            .unwrap();
        assert!(output.content.contains("finished"));
        let long = tool
            .execute(json!({"action": "start", "command": "sleep 30"}), &ctx)
            .await
            .unwrap();
        let long_id = long.content.split_whitespace().next().unwrap().to_string();
        let waited = tool
            .execute(
                json!({"action": "wait", "id": long_id, "timeout_ms": 100}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(waited.content.contains("status=running"));
        let killed = tool
            .execute(json!({"action": "kill", "id": long_id}), &ctx)
            .await
            .unwrap();
        assert!(killed.content.contains("status=killed"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn reports_missing_ids_and_bad_actions() {
        let (registry, root) = temp_registry("errors");
        let tool = BackgroundJobsTool::with_registry(registry);
        let ctx = ToolContext::new(&root);
        let missing = tool.execute(json!({"action": "kill"}), &ctx).await;
        assert!(missing.is_err());
        let unknown = tool
            .execute(json!({"action": "output", "id": "job-none"}), &ctx)
            .await;
        assert!(unknown.is_err());
        let action = tool.execute(json!({"action": "bogus"}), &ctx).await;
        assert!(action.is_err());
        let empty = tool.execute(json!({"action": "list"}), &ctx).await.unwrap();
        assert!(empty.content.contains("no background jobs"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
