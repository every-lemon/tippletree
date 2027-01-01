use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustDiagnostic {
    pub level: String,
    pub message: String,
    pub code: Option<String>,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub rendered: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RustProjectInfo {
    pub root: Option<String>,
    pub edition: Option<String>,
    pub workspace_members: Vec<String>,
    pub packages: Vec<String>,
    pub targets: Vec<String>,
}

pub fn detect_project(cwd: &Path) -> Option<RustProjectInfo> {
    let manifest = cwd.join("Cargo.toml");
    if !manifest.exists() && find_manifest(cwd).is_none() {
        return None;
    }
    let mut info = RustProjectInfo::default();
    if let Ok(output) = Command::new("cargo")
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .current_dir(cwd)
        .output()
    {
        if output.status.success() {
            if let Ok(metadata) = serde_json::from_slice::<Value>(&output.stdout) {
                info.root = metadata
                    .get("workspace_root")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                info.workspace_members = metadata
                    .get("workspace_members")
                    .and_then(Value::as_array)
                    .map(|items| items.iter().filter_map(Value::as_str).map(str::to_string).collect())
                    .unwrap_or_default();
                if let Some(packages) = metadata.get("packages").and_then(Value::as_array) {
                    for package in packages {
                        if let Some(name) = package.get("name").and_then(Value::as_str) {
                            info.packages.push(name.to_string());
                        }
                        if let Some(edition) = package.get("edition").and_then(Value::as_str) {
                            if info.edition.is_none() {
                                info.edition = Some(edition.to_string());
                            }
                        }
                        if let Some(targets) = package.get("targets").and_then(Value::as_array) {
                            for target in targets {
                                let kind = target
                                    .get("kind")
                                    .and_then(Value::as_array)
                                    .and_then(|kinds| kinds.first())
                                    .and_then(Value::as_str)
                                    .unwrap_or("lib");
                                let name = target.get("name").and_then(Value::as_str).unwrap_or("");
                                if !name.is_empty() {
                                    info.targets.push(format!("{kind}:{name}"));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if info.root.is_none() {
        info.root = find_manifest(cwd).map(|path| path.display().to_string());
    }
    if info.edition.is_none() {
        if let Ok(text) = std::fs::read_to_string(find_manifest(cwd).unwrap_or(manifest)) {
            info.edition = extract_edition(&text);
        }
    }
    Some(info)
}

fn find_manifest(cwd: &Path) -> Option<PathBuf> {
    for directory in cwd.ancestors() {
        let manifest = directory.join("Cargo.toml");
        if manifest.exists() {
            return Some(manifest);
        }
    }
    None
}

fn extract_edition(manifest: &str) -> Option<String> {
    manifest.lines().find_map(|line| {
        let trimmed = line.trim();
        let rest = trimmed.strip_prefix("edition")?.trim();
        let value = rest.strip_prefix('=')?.trim().trim_matches('"');
        (!value.is_empty()).then(|| value.to_string())
    })
}

pub fn parse_cargo_messages(output: &str) -> Vec<RustDiagnostic> {
    let mut diagnostics = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        if !line.starts_with('{') {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if value.get("reason").and_then(Value::as_str) != Some("compiler-message") {
            continue;
        }
        let Some(message) = value.get("message") else { continue };
        let level = message
            .get("level")
            .and_then(Value::as_str)
            .unwrap_or("error")
            .to_string();
        let text = message
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let rendered = message
            .get("rendered")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let code = message
            .get("code")
            .and_then(|code| code.get("code"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let span = message
            .get("spans")
            .and_then(Value::as_array)
            .and_then(|spans| spans.first());
        let file = span
            .and_then(|span| span.get("file_name"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let line = span
            .and_then(|span| span.get("line_start"))
            .and_then(Value::as_u64)
            .map(|value| value as u32);
        let column = span
            .and_then(|span| span.get("column_start"))
            .and_then(Value::as_u64)
            .map(|value| value as u32);
        diagnostics.push(RustDiagnostic {
            level,
            message: text,
            code,
            file,
            line,
            column,
            rendered,
        });
    }
    diagnostics
}

pub fn diagnostics_json(diagnostics: &[RustDiagnostic]) -> Value {
    json!({
        "count": diagnostics.len(),
        "errors": diagnostics.iter().filter(|item| item.level == "error").count(),
        "warnings": diagnostics.iter().filter(|item| item.level == "warning").count(),
        "diagnostics": diagnostics.iter().map(|item| json!({
            "level": item.level,
            "message": item.message,
            "code": item.code,
            "file": item.file,
            "line": item.line,
            "column": item.column,
        })).collect::<Vec<_>>()
    })
}

pub fn run_cargo(cwd: &Path, args: &[String]) -> Result<(bool, String, String), String> {
    let output = Command::new("cargo")
        .args(args)
        .current_dir(cwd)
        .env("CARGO_TERM_COLOR", "never")
        .env("CARGO_TERM_PROGRESS_WHEN", "never")
        .output()
        .map_err(|err| format!("cargo failed to start: {err}"))?;
    Ok((
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    ))
}

pub struct LspClient {
    child: Child,
    stdin: ChildStdin,
    reader: BufReader<ChildStdout>,
    next_id: i64,
}

impl LspClient {
    pub async fn start(cwd: &Path) -> Result<Self, String> {
        let mut child = tokio::process::Command::new("rust-analyzer")
            .current_dir(cwd)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|err| format!("rust-analyzer is not available: {err}"))?;
        let stdin = child.stdin.take().ok_or_else(|| "rust-analyzer stdin unavailable".to_string())?;
        let stdout = child.stdout.take().ok_or_else(|| "rust-analyzer stdout unavailable".to_string())?;
        let mut client = Self {
            child,
            stdin,
            reader: BufReader::new(stdout),
            next_id: 1,
        };
        let root_uri = format!("file://{}", cwd.display());
        client
            .request(
                "initialize",
                json!({
                    "processId": std::process::id(),
                    "rootUri": root_uri,
                    "capabilities": {
                        "textDocument": {
                            "publishDiagnostics": {},
                            "hover": {"contentFormat": ["plaintext"]},
                            "definition": {},
                            "documentSymbol": {}
                        }
                    }
                }),
            )
            .await?;
        client.notify("initialized", json!({})).await?;
        Ok(client)
    }

    pub async fn stop(mut self) {
        let _ = self.notify("shutdown", Value::Null).await;
        let _ = self.notify("exit", Value::Null).await;
        let _ = self.child.kill().await;
    }

    async fn send(&mut self, value: &Value) -> Result<(), String> {
        let body = serde_json::to_vec(value).map_err(|err| err.to_string())?;
        let header = format!("Content-Length: {}\r\n\r\n", body.len());
        self.stdin
            .write_all(header.as_bytes())
            .await
            .map_err(|err| err.to_string())?;
        self.stdin
            .write_all(&body)
            .await
            .map_err(|err| err.to_string())?;
        self.stdin.flush().await.map_err(|err| err.to_string())
    }

    pub async fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
            .await
    }

    pub async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await?;
        loop {
            let message = self.read_message().await?;
            if message.get("id").and_then(Value::as_i64) == Some(id) {
                if let Some(error) = message.get("error") {
                    return Err(error.to_string());
                }
                return Ok(message.get("result").cloned().unwrap_or(Value::Null));
            }
        }
    }

    async fn read_message(&mut self) -> Result<Value, String> {
        let mut length = None;
        loop {
            let mut line = String::new();
            let read = self
                .reader
                .read_line(&mut line)
                .await
                .map_err(|err| err.to_string())?;
            if read == 0 {
                return Err("rust-analyzer closed stdout".to_string());
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                break;
            }
            if let Some(value) = trimmed.strip_prefix("Content-Length:") {
                length = value.trim().parse::<usize>().ok();
            }
        }
        let length = length.ok_or_else(|| "missing Content-Length".to_string())?;
        let mut buffer = vec![0u8; length];
        self.reader
            .read_exact(&mut buffer)
            .await
            .map_err(|err| err.to_string())?;
        serde_json::from_slice(&buffer).map_err(|err| err.to_string())
    }

    pub async fn open_document(&mut self, path: &Path, text: &str) -> Result<String, String> {
        let uri = format!("file://{}", path.display());
        self.notify(
            "textDocument/didOpen",
            json!({
                "textDocument": {
                    "uri": uri,
                    "languageId": "rust",
                    "version": 1,
                    "text": text
                }
            }),
        )
        .await?;
        Ok(uri)
    }

    pub async fn diagnostics(&mut self, uri: &str) -> Result<Vec<Value>, String> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err("rust-analyzer diagnostics timed out".to_string());
            }
            let message = tokio::time::timeout(remaining, self.read_message())
                .await
                .map_err(|_| "rust-analyzer diagnostics timed out".to_string())??;
            if message.get("method").and_then(Value::as_str) == Some("textDocument/publishDiagnostics") {
                if let Some(params) = message.get("params") {
                    if params.get("uri").and_then(Value::as_str) == Some(uri) {
                        return Ok(params
                            .get("diagnostics")
                            .and_then(Value::as_array)
                            .cloned()
                            .unwrap_or_default());
                    }
                }
            }
        }
    }

    pub async fn hover(&mut self, uri: &str, line: u32, character: u32) -> Result<Value, String> {
        self.request(
            "textDocument/hover",
            json!({
                "textDocument": {"uri": uri},
                "position": {"line": line, "character": character}
            }),
        )
        .await
    }

    pub async fn definition(&mut self, uri: &str, line: u32, character: u32) -> Result<Value, String> {
        self.request(
            "textDocument/definition",
            json!({
                "textDocument": {"uri": uri},
                "position": {"line": line, "character": character}
            }),
        )
        .await
    }

    pub async fn symbols(&mut self, uri: &str) -> Result<Value, String> {
        self.request(
            "textDocument/documentSymbol",
            json!({"textDocument": {"uri": uri}}),
        )
        .await
    }
}

pub async fn lsp_action(
    cwd: &Path,
    action: &str,
    path: &Path,
    line: Option<u32>,
    character: Option<u32>,
) -> Result<Value, String> {
    let text = std::fs::read_to_string(path).map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    let mut client = LspClient::start(cwd).await?;
    let result = async {
        let uri = client.open_document(path, &text).await?;
        match action {
            "diagnostics" => {
                let diagnostics = client.diagnostics(&uri).await?;
                Ok(json!({"uri": uri, "diagnostics": diagnostics}))
            }
            "hover" => client.hover(&uri, line.unwrap_or(0), character.unwrap_or(0)).await,
            "definition" => client.definition(&uri, line.unwrap_or(0), character.unwrap_or(0)).await,
            "symbols" => client.symbols(&uri).await,
            other => Err(format!("unknown rust-analyzers action `{other}`")),
        }
    }
    .await;
    client.stop().await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cargo_compiler_messages() {
        let output = r#"{"reason":"compiler-message","message":{"level":"error","message":"mismatched types","code":{"code":"E0308"},"rendered":"error[E0308]: mismatched types\n","spans":[{"file_name":"src/main.rs","line_start":4,"column_start":9}]}}
{"reason":"build-finished","success":false}
"#;
        let diagnostics = parse_cargo_messages(output);
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code.as_deref(), Some("E0308"));
        assert_eq!(diagnostics[0].file.as_deref(), Some("src/main.rs"));
        assert_eq!(diagnostics[0].line, Some(4));
        let payload = diagnostics_json(&diagnostics);
        assert_eq!(payload["errors"], 1);
    }

    #[test]
    fn detects_project_edition_and_manifest() {
        let dir = std::env::temp_dir().join(format!("tipple-rust-detect-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"demo\"\nedition = \"2021\"\n").unwrap();
        let info = detect_project(&dir).unwrap();
        assert_eq!(info.edition.as_deref(), Some("2021"));
        assert!(info.root.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
