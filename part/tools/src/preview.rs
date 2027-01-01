use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tipple_config::{Permission, PreviewConfig};
use tipple_jobs::{now_ms, JobRegistry};
use tipple_sandbox::PathMode;
use tokio::net::TcpStream;

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

const POLL_MS: u64 = 200;
const LOG_TAIL_BYTES: usize = 16_000;
const DEFAULT_OUTPUT_LINES: usize = 40;
const MAX_OUTPUT_LINES: usize = 200;
const MAX_OUTPUT_CHARS: usize = 12_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewRecord {
    pub id: String,
    pub name: String,
    pub command: String,
    pub cwd: String,
    pub port: u16,
    pub url: String,
    pub job_id: String,
    pub status: String,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone)]
pub struct PreviewRegistry {
    root: PathBuf,
    jobs: JobRegistry,
}

impl PreviewRegistry {
    pub fn new(root: impl Into<PathBuf>, jobs: JobRegistry) -> Self {
        Self {
            root: root.into(),
            jobs,
        }
    }

    pub fn from_env() -> Self {
        if let Ok(dir) = std::env::var("TIPPLE_PREVIEWS_DIR") {
            if !dir.trim().is_empty() {
                return Self::new(dir, JobRegistry::from_env());
            }
        }
        Self::new(
            tipple_config::paths().state_dir.join("previews"),
            JobRegistry::from_env(),
        )
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn jobs(&self) -> &JobRegistry {
        &self.jobs
    }

    fn record_path(&self, id: &str) -> PathBuf {
        self.root.join(format!("{id}.json"))
    }

    fn next_id(&self) -> String {
        let base = format!("preview-{:x}-{:x}", now_ms(), std::process::id());
        if !self.record_path(&base).exists() {
            return base;
        }
        let mut suffix = 1u32;
        loop {
            let candidate = format!("{base}-{suffix}");
            if !self.record_path(&candidate).exists() {
                return candidate;
            }
            suffix += 1;
        }
    }

    fn write_record(&self, record: &PreviewRecord) -> Result<(), String> {
        fs::create_dir_all(&self.root).map_err(|err| err.to_string())?;
        let path = self.record_path(&record.id);
        let body = serde_json::to_string_pretty(record).map_err(|err| err.to_string())?;
        fs::write(&path, body).map_err(|err| err.to_string())
    }

    fn reconcile(&self, record: &mut PreviewRecord) -> bool {
        if record.status != "running" {
            return false;
        }
        let running = match self.jobs.get(&record.job_id) {
            Ok(Some(job)) => job.status.is_running(),
            _ => false,
        };
        if !running {
            record.status = "stopped".to_string();
            return true;
        }
        false
    }

    pub fn get(&self, id: &str) -> Result<Option<PreviewRecord>, String> {
        let path = self.record_path(id);
        let body = match fs::read_to_string(&path) {
            Ok(body) => body,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err.to_string()),
        };
        let mut record: PreviewRecord =
            serde_json::from_str(&body).map_err(|err| err.to_string())?;
        if self.reconcile(&mut record) {
            let _ = self.write_record(&record);
        }
        Ok(Some(record))
    }

    pub fn list(&self) -> Result<Vec<PreviewRecord>, String> {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(err.to_string()),
        };
        let mut records = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if let Some(record) = self.get(id)? {
                records.push(record);
            }
        }
        records.sort_by(|left, right| right.created_at_ms.cmp(&left.created_at_ms));
        Ok(records)
    }

    pub async fn start(
        &self,
        command: &str,
        cwd: &Path,
        port_hint: Option<u16>,
        name: Option<&str>,
        host: &str,
        ready_timeout: Duration,
    ) -> Result<PreviewRecord, String> {
        let job = self
            .jobs
            .start(command, cwd)
            .map_err(|err| format!("failed to start preview job: {err}"))?;
        let deadline = tokio::time::Instant::now() + ready_timeout;
        let mut observed = String::new();
        loop {
            let output = self.jobs.tail(&job.id, LOG_TAIL_BYTES).unwrap_or_default();
            observed = output;
            let port = port_hint.or_else(|| detect_port(&observed));
            if let Some(port) = port {
                if port_ready(port).await {
                    let id = self.next_id();
                    let record = PreviewRecord {
                        id,
                        name: name
                            .map(str::trim)
                            .filter(|value| !value.is_empty())
                            .map(str::to_string)
                            .unwrap_or_else(|| default_name(command)),
                        command: command.to_string(),
                        cwd: cwd.to_string_lossy().to_string(),
                        port,
                        url: preview_url(host, port),
                        job_id: job.id.clone(),
                        status: "running".to_string(),
                        created_at_ms: now_ms(),
                    };
                    self.write_record(&record)?;
                    return Ok(record);
                }
            }
            if let Ok(Some(current)) = self.jobs.get(&job.id) {
                if !current.status.is_running() {
                    return Err(format!(
                        "preview server exited before it listened (exit {:?})\n{}",
                        current.exit_code,
                        visible_output(&observed)
                    ));
                }
            }
            if tokio::time::Instant::now() >= deadline {
                let _ = self.jobs.kill(&job.id);
                return Err(format!(
                    "preview server did not listen within {}s\n{}",
                    ready_timeout.as_secs(),
                    visible_output(&observed)
                ));
            }
            tokio::time::sleep(Duration::from_millis(POLL_MS)).await;
        }
    }

    pub fn stop(&self, id: &str) -> Result<PreviewRecord, String> {
        let mut record = self
            .get(id)?
            .ok_or_else(|| format!("no preview with id {id}"))?;
        if record.status == "running" {
            let _ = self.jobs.kill(&record.job_id);
            record.status = "stopped".to_string();
            self.write_record(&record)?;
        }
        Ok(record)
    }

    pub fn output(&self, id: &str, lines: usize) -> Result<(PreviewRecord, String), String> {
        let record = self
            .get(id)?
            .ok_or_else(|| format!("no preview with id {id}"))?;
        let raw = self
            .jobs
            .tail(&record.job_id, 256 * 1024)
            .unwrap_or_default();
        Ok((record, tail_lines(&raw, lines)))
    }
}

pub fn preview_url(host: &str, port: u16) -> String {
    let trimmed = host.trim();
    let host = if trimmed.is_empty() || trimmed == "0.0.0.0" || trimmed == "::" {
        "127.0.0.1"
    } else {
        trimmed
    };
    if host.starts_with("http://") || host.starts_with("https://") {
        format!("{}/", host.trim_end_matches('/'))
    } else {
        format!("http://{host}:{port}")
    }
}

pub fn detect_port(text: &str) -> Option<u16> {
    let indicators = [
        "http://",
        "https://",
        "localhost:",
        "127.0.0.1:",
        "0.0.0.0:",
        "[::]:",
        "[::1]:",
    ];
    let mut best: Option<(usize, u16)> = None;
    for indicator in indicators {
        let mut search_from = 0;
        while let Some(offset) = text[search_from..].find(indicator) {
            let start = search_from + offset + indicator.len();
            if let Some(port) = port_from_rest(&text[start..]) {
                if best.map(|(at, _)| start >= at).unwrap_or(true) {
                    best = Some((start, port));
                }
            }
            search_from = start;
            if search_from >= text.len() {
                break;
            }
        }
    }
    best.map(|(_, port)| port)
}

fn port_from_rest(rest: &str) -> Option<u16> {
    let authority: String = rest
        .chars()
        .take_while(|character| {
            !character.is_whitespace()
                && *character != '/'
                && *character != '"'
                && *character != '\''
                && *character != ','
                && *character != ')'
        })
        .collect();
    let port_text = authority
        .rsplit_once(':')
        .map(|(_, port)| port)
        .unwrap_or(authority.as_str());
    let digits: String = port_text
        .chars()
        .take_while(|character| character.is_ascii_digit())
        .collect();
    digits.parse::<u16>().ok().filter(|port| *port > 0)
}

async fn port_ready(port: u16) -> bool {
    matches!(
        tokio::time::timeout(
            Duration::from_millis(300),
            TcpStream::connect(("127.0.0.1", port)),
        )
        .await,
        Ok(Ok(_))
    )
}

fn default_name(command: &str) -> String {
    command
        .split_whitespace()
        .next()
        .unwrap_or("preview")
        .to_string()
}

fn visible_output(output: &str) -> String {
    let trimmed = output.trim();
    if trimmed.is_empty() {
        "output: (empty)".to_string()
    } else {
        format!("output:\n{}", tail_lines(trimmed, 20))
    }
}

fn tail_lines(text: &str, lines: usize) -> String {
    let lines = lines.max(1).min(MAX_OUTPUT_LINES);
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(lines);
    let joined = all[start..].join("\n");
    if joined.chars().count() > MAX_OUTPUT_CHARS {
        let mut truncated: String = joined.chars().take(MAX_OUTPUT_CHARS).collect();
        truncated.push('…');
        truncated
    } else {
        joined
    }
}

fn format_record(record: &PreviewRecord) -> String {
    format!(
        "Preview: {}\nid: {}\nname: {}\nstatus: {}\nport: {}\ncommand: {}\ncwd: {}\njob: {}",
        record.url,
        record.id,
        record.name,
        record.status,
        record.port,
        record.command,
        record.cwd,
        record.job_id
    )
}

fn format_list(records: &[PreviewRecord]) -> String {
    if records.is_empty() {
        return "no previews".to_string();
    }
    records
        .iter()
        .map(|record| {
            format!(
                "{}  {}  {}  {}  port={}  {}",
                record.id, record.status, record.name, record.url, record.port, record.command
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub struct PreviewTool {
    registry: PreviewRegistry,
    config: PreviewConfig,
}

impl PreviewTool {
    pub fn new() -> Self {
        Self::with_config(PreviewConfig::default())
    }

    pub fn with_config(config: PreviewConfig) -> Self {
        Self {
            registry: PreviewRegistry::from_env(),
            config,
        }
    }

    pub fn with_registry(config: PreviewConfig, registry: PreviewRegistry) -> Self {
        Self { registry, config }
    }
}

impl Default for PreviewTool {
    fn default() -> Self {
        Self::new()
    }
}

fn require_id(input: &Value) -> Result<String, ToolError> {
    input
        .get("id")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_string)
        .ok_or_else(|| ToolError::InvalidArgs("missing preview id".to_string()))
}

#[async_trait::async_trait]
impl Tool for PreviewTool {
    fn name(&self) -> &str {
        "preview"
    }

    fn description(&self) -> &str {
        "Start a dev server as a live preview and return its URL, list previews, read server output, or stop one"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["start", "list", "stop", "output"],
                    "description": "Preview operation"
                },
                "command": {
                    "type": "string",
                    "description": "Dev server command to run for start, such as \"npm run dev\""
                },
                "port": {
                    "type": "integer",
                    "description": "Port the server listens on; detected from output when omitted"
                },
                "name": {
                    "type": "string",
                    "description": "Optional label for the preview"
                },
                "cwd": {
                    "type": "string",
                    "description": "Working directory relative to the workspace"
                },
                "timeout_secs": {
                    "type": "integer",
                    "description": "How long to wait for the server to listen (default 20)"
                },
                "id": {
                    "type": "string",
                    "description": "Preview id for stop and output"
                },
                "lines": {
                    "type": "integer",
                    "description": "Output lines to return for output (default 40)"
                }
            },
            "required": ["action"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Ask)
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
                let port_hint = input
                    .get("port")
                    .and_then(Value::as_u64)
                    .map(|port| port as u16)
                    .filter(|port| *port > 0);
                let timeout_secs = input
                    .get("timeout_secs")
                    .and_then(Value::as_u64)
                    .unwrap_or(self.config.ready_timeout_secs.max(1))
                    .min(MAX_READY_TIMEOUT_SECS);
                let name = input.get("name").and_then(Value::as_str);
                let record = self
                    .registry
                    .start(
                        command,
                        &cwd,
                        port_hint,
                        name,
                        &self.config.host,
                        Duration::from_secs(timeout_secs),
                    )
                    .await
                    .map_err(ToolError::Other)?;
                let content = format_record(&record);
                Ok(ToolOutput::new(
                    content,
                    ToolDisplay::new(ToolKind::Shell, format!("preview {command}"))
                        .with_preview(format!("Live preview: {}", record.url)),
                ))
            }
            "list" => {
                let records = self.registry.list().map_err(ToolError::Io)?;
                let content = format_list(&records);
                let preview = if records.is_empty() {
                    "no previews".to_string()
                } else {
                    format!("{} preview(s)", records.len())
                };
                Ok(ToolOutput::new(
                    content,
                    ToolDisplay::new(ToolKind::Other, "previews").with_preview(preview),
                ))
            }
            "stop" => {
                let id = require_id(&input)?;
                let record = self.registry.stop(&id).map_err(ToolError::InvalidArgs)?;
                let content = format!("Stopped preview {}\n{}", record.id, format_record(&record));
                Ok(ToolOutput::new(
                    content.clone(),
                    ToolDisplay::new(ToolKind::Shell, format!("preview stop {id}"))
                        .with_preview(content),
                ))
            }
            "output" => {
                let id = require_id(&input)?;
                let lines = input
                    .get("lines")
                    .and_then(Value::as_u64)
                    .unwrap_or(DEFAULT_OUTPUT_LINES as u64) as usize;
                let (record, output) = self.registry.output(&id, lines).map_err(ToolError::Io)?;
                let content = format!(
                    "{}\noutput:\n{}",
                    format_record(&record),
                    if output.is_empty() {
                        "(empty)"
                    } else {
                        &output
                    }
                );
                Ok(ToolOutput::new(
                    content.clone(),
                    ToolDisplay::new(ToolKind::Shell, format!("preview output {id}"))
                        .with_preview(content),
                ))
            }
            other => Err(ToolError::InvalidArgs(format!(
                "unknown preview action: {other}"
            ))),
        }
    }
}

const MAX_READY_TIMEOUT_SECS: u64 = 120;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_ports_from_common_dev_server_output() {
        assert_eq!(
            detect_port("  ➜  Local:   http://localhost:5173/\n  ➜  Network: use --host"),
            Some(5173)
        );
        assert_eq!(
            detect_port("listening on http://127.0.0.1:3000\n"),
            Some(3000)
        );
        assert_eq!(
            detect_port("VITE v5 ready\n  Local: http://localhost:4173/\n  Network: http://192.168.1.2:4173/"),
            Some(4173)
        );
        assert_eq!(detect_port("Serving at 0.0.0.0:8080"), Some(8080));
        assert_eq!(detect_port("Listening on [::]:9000"), Some(9000));
        assert_eq!(detect_port("no url here"), None);
    }

    #[test]
    fn preview_url_normalizes_wildcard_hosts() {
        assert_eq!(preview_url("127.0.0.1", 5173), "http://127.0.0.1:5173");
        assert_eq!(preview_url("0.0.0.0", 3000), "http://127.0.0.1:3000");
        assert_eq!(
            preview_url("https://preview.example.com/", 3000),
            "https://preview.example.com/"
        );
    }

    #[tokio::test]
    async fn starts_lists_reads_and_stops_a_preview_server() {
        let dir = std::env::temp_dir().join(format!(
            "tipple-preview-test-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let registry =
            PreviewRegistry::new(dir.join("previews"), JobRegistry::new(dir.join("jobs")));
        let command = format!("python3 -m http.server {port} --bind 127.0.0.1");
        let record = registry
            .start(
                &command,
                &dir,
                Some(port),
                Some("docs"),
                "127.0.0.1",
                Duration::from_secs(15),
            )
            .await
            .expect("preview should start");
        assert_eq!(record.port, port);
        assert_eq!(record.url, format!("http://127.0.0.1:{port}"));
        assert_eq!(record.name, "docs");
        assert_eq!(record.status, "running");
        assert_eq!(registry.list().unwrap().len(), 1);
        let fetched = TcpStream::connect(("127.0.0.1", port)).await;
        assert!(fetched.is_ok(), "preview port should accept connections");
        let (_, output) = registry.output(&record.id, 10).unwrap();
        assert!(output.len() < 12_000);
        let stopped = registry.stop(&record.id).unwrap();
        assert_eq!(stopped.status, "stopped");
        let _ = tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!port_ready(port).await);
        let _ = fs::remove_dir_all(&dir);
    }
}
