use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};

const TYPESCRIPT_SERVERS: &[(&str, &[&str])] = &[("typescript-language-server", &["--stdio"])];
const PYTHON_SERVERS: &[(&str, &[&str])] = &[
    ("pyright-langserver", &["--stdio"]),
    ("pyright", &["--langserver"]),
    ("pylsp", &[]),
];
const GO_SERVERS: &[(&str, &[&str])] = &[("gopls", &[])];
const RUST_SERVERS: &[(&str, &[&str])] = &[("rust-analyzer", &[])];

const DIAGNOSTICS_TIMEOUT: Duration = Duration::from_secs(15);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_HEADER_LINE_BYTES: usize = 8 * 1024;
const MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    TypeScript,
    Python,
    Go,
    Rust,
    Custom,
}

impl Language {
    pub fn from_path(path: &Path) -> Option<Self> {
        let extension = path
            .extension()
            .and_then(|value| value.to_str())?
            .to_ascii_lowercase();
        match extension.as_str() {
            "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" => Some(Self::TypeScript),
            "py" | "pyi" => Some(Self::Python),
            "go" => Some(Self::Go),
            "rs" => Some(Self::Rust),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::TypeScript => "typescript",
            Self::Python => "python",
            Self::Go => "go",
            Self::Rust => "rust",
            Self::Custom => "custom",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::TypeScript => "TypeScript",
            Self::Python => "Python",
            Self::Go => "Go",
            Self::Rust => "Rust",
            Self::Custom => "configured server",
        }
    }

    pub fn language_id(self, path: &Path) -> &'static str {
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        match (self, extension.as_str()) {
            (Self::TypeScript, "tsx") => "typescriptreact",
            (Self::TypeScript, "jsx") => "javascriptreact",
            (Self::TypeScript, "js" | "mjs" | "cjs") => "javascript",
            (Self::TypeScript, _) => "typescript",
            (Self::Python, _) => "python",
            (Self::Go, _) => "go",
            (Self::Rust, _) => "rust",
            (Self::Custom, _) => "plaintext",
        }
    }

    pub fn servers(self) -> &'static [(&'static str, &'static [&'static str])] {
        match self {
            Self::TypeScript => TYPESCRIPT_SERVERS,
            Self::Python => PYTHON_SERVERS,
            Self::Go => GO_SERVERS,
            Self::Rust => RUST_SERVERS,
            Self::Custom => &[],
        }
    }

    pub fn candidates(self) -> Vec<&'static str> {
        self.servers().iter().map(|(command, _)| *command).collect()
    }

    pub fn install_hint(self) -> &'static str {
        match self {
            Self::TypeScript => "npm install -g typescript-language-server typescript",
            Self::Python => "pip install pyright (or python-lsp-server for pylsp)",
            Self::Go => "go install golang.org/x/tools/gopls@latest",
            Self::Rust => "rustup component add rust-analyzer",
            Self::Custom => {
                "configure [[lsp.server]] with a command, args, and extensions in config.toml"
            }
        }
    }
}

pub fn language_for_path(path: &Path) -> Option<Language> {
    Language::from_path(path)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerSpec {
    pub language: Language,
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

impl ServerSpec {
    pub fn name(&self) -> &str {
        &self.command
    }
}

pub fn find_executable(command: &str) -> Option<PathBuf> {
    if command.contains('/') {
        let path = PathBuf::from(command);
        return is_executable(&path).then_some(path);
    }
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|directory| directory.join(command))
        .find(|candidate| is_executable(candidate))
}

fn is_executable(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

pub fn detect_server(language: Language) -> Option<ServerSpec> {
    for (command, args) in language.servers() {
        if find_executable(command).is_some() {
            return Some(ServerSpec {
                language,
                command: command.to_string(),
                args: args.iter().map(|arg| arg.to_string()).collect(),
                env: Vec::new(),
            });
        }
    }
    None
}

pub fn server_spec_for_path(path: &Path, config: &tipple_config::LspConfig) -> Option<ServerSpec> {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.trim_start_matches('.').to_ascii_lowercase())?;
    for server in &config.servers {
        let command = server.command.trim();
        if command.is_empty() {
            continue;
        }
        let matches = server.extensions.iter().any(|item| {
            item.trim()
                .trim_start_matches('.')
                .eq_ignore_ascii_case(&extension)
        });
        if matches {
            return Some(ServerSpec {
                language: Language::Custom,
                command: command.to_string(),
                args: server.args.clone(),
                env: server
                    .env
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect(),
            });
        }
    }
    let language = Language::from_path(path)?;
    detect_server(language)
}

pub fn missing_server_for_path(path: &Path) -> String {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| format!(".{value}"))
        .unwrap_or_else(|| "this file".to_string());
    match language_for_path(path) {
        Some(language) => format!(
            "{}; or configure [[lsp.server]] for {extension} files in config.toml",
            missing_server_message(language)
        ),
        None => format!(
            "no language server configured for {extension} files; add [[lsp.server]] with command, args, and extensions to config.toml"
        ),
    }
}

pub fn resolve_server_for_path(path: &Path) -> Result<ServerSpec, String> {
    let config = tipple_config::load().unwrap_or_default();
    server_spec_for_path(path, &config.lsp).ok_or_else(|| missing_server_for_path(path))
}

pub fn missing_server_message(language: Language) -> String {
    format!(
        "no {} language server found (tried {}); install with: {}",
        language.label(),
        language.candidates().join(", "),
        language.install_hint()
    )
}

pub(crate) fn checked_content_length(raw: &str) -> Result<usize, String> {
    let length = raw
        .trim()
        .parse::<usize>()
        .map_err(|_| format!("invalid Content-Length: {raw}"))?;
    if length > MAX_MESSAGE_BYTES {
        return Err(format!(
            "language server Content-Length {length} exceeds the {MAX_MESSAGE_BYTES} byte limit"
        ));
    }
    Ok(length)
}

pub(crate) async fn read_header_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
) -> Result<Option<String>, String> {
    let mut line = Vec::new();
    loop {
        let (chunk, consumed, done) = {
            let available = reader.fill_buf().await.map_err(|err| err.to_string())?;
            if available.is_empty() {
                if line.is_empty() {
                    return Ok(None);
                }
                return Ok(Some(String::from_utf8_lossy(&line).into_owned()));
            }
            match available.iter().position(|byte| *byte == b'\n') {
                Some(position) => (available[..=position].to_vec(), position + 1, true),
                None => (available.to_vec(), available.len(), false),
            }
        };
        reader.consume(consumed);
        if line.len() + chunk.len() > MAX_HEADER_LINE_BYTES {
            return Err("language server header line too large".to_string());
        }
        line.extend_from_slice(&chunk);
        if done {
            return Ok(Some(String::from_utf8_lossy(&line).into_owned()));
        }
    }
}

pub struct LspClient {
    child: Child,
    stdin: ChildStdin,
    reader: BufReader<ChildStdout>,
    next_id: i64,
    versions: HashMap<String, i32>,
    spec: ServerSpec,
    timeout: Duration,
}

impl LspClient {
    pub async fn start(cwd: &Path, language: Language) -> Result<Self, String> {
        let spec = detect_server(language).ok_or_else(|| missing_server_message(language))?;
        Self::start_with(cwd, spec).await
    }

    pub async fn start_with(cwd: &Path, spec: ServerSpec) -> Result<Self, String> {
        let config = tipple_config::load().unwrap_or_default();
        let timeout = config
            .lsp
            .timeout_secs
            .filter(|seconds| *seconds > 0)
            .map(Duration::from_secs)
            .unwrap_or(REQUEST_TIMEOUT);
        let mut command = tokio::process::Command::new(&spec.command);
        command
            .args(&spec.args)
            .current_dir(cwd)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        for (key, value) in &spec.env {
            command.env(key, value);
        }
        let mut child = command
            .spawn()
            .map_err(|err| format!("{} is not available: {err}", spec.command))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| format!("{} stdin unavailable", spec.command))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| format!("{} stdout unavailable", spec.command))?;
        let mut client = Self {
            child,
            stdin,
            reader: BufReader::new(stdout),
            next_id: 1,
            versions: HashMap::new(),
            spec,
            timeout,
        };
        let root_uri = format!("file://{}", cwd.display());
        let root_name = cwd
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("workspace")
            .to_string();
        client
            .request(
                "initialize",
                json!({
                    "processId": std::process::id(),
                    "rootUri": root_uri,
                    "workspaceFolders": [{"uri": root_uri, "name": root_name}],
                    "capabilities": {
                        "textDocument": {
                            "synchronization": {"didSave": false},
                            "publishDiagnostics": {},
                            "hover": {"contentFormat": ["plaintext", "markdown"]},
                            "definition": {},
                            "references": {},
                            "documentSymbol": {"hierarchicalDocumentSymbolSupport": true},
                            "rename": {"prepareSupport": true},
                            "codeAction": {
                                "codeActionLiteralSupport": {
                                    "codeActionKind": {
                                        "valueSet": [
                                            "quickfix",
                                            "source.organizeImports",
                                            "source.fixAll"
                                        ]
                                    }
                                }
                            }
                        },
                        "workspace": {"workspaceFolders": true, "applyEdit": true}
                    }
                }),
            )
            .await?;
        client.notify("initialized", json!({})).await?;
        Ok(client)
    }

    pub fn server_name(&self) -> &str {
        self.spec.name()
    }

    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    pub async fn stop(mut self) {
        let _ = self
            .request_with_timeout("shutdown", Value::Null, Duration::from_secs(2))
            .await;
        let _ = self.notify("exit", Value::Null).await;
        let exited = tokio::time::timeout(Duration::from_secs(2), self.child.wait())
            .await
            .map(|result| result.is_ok())
            .unwrap_or(false);
        if !exited {
            let _ = self.child.kill().await;
        }
    }

    pub async fn cancel_request(&mut self, id: i64) -> Result<(), String> {
        self.notify("$/cancelRequest", json!({"id": id})).await
    }

    async fn send(&mut self, value: &Value) -> Result<(), String> {
        let body = serde_json::to_vec(value).map_err(|err| err.to_string())?;
        let header = format!("Content-Length: {}\r\n\r\n", body.len());
        let command = self.spec.command.clone();
        let timeout = self.timeout;
        let write = async {
            self.stdin.write_all(header.as_bytes()).await?;
            self.stdin.write_all(&body).await?;
            self.stdin.flush().await
        };
        match tokio::time::timeout(timeout, write).await {
            Ok(result) => result.map_err(|err| err.to_string()),
            Err(_) => Err(format!(
                "lsp server {command} did not accept the request within {}ms",
                timeout.as_millis()
            )),
        }
    }

    pub async fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
            .await
    }

    pub async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let timeout = self.timeout;
        self.request_with_timeout(method, params, timeout).await
    }

    pub async fn request_with_timeout(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await?;
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                let _ = self.cancel_request(id).await;
                return Err(format!("{method} timed out"));
            }
            match tokio::time::timeout(remaining, self.read_message()).await {
                Ok(Ok(message)) => {
                    if message.get("id").and_then(Value::as_i64) == Some(id) {
                        if let Some(error) = message.get("error") {
                            return Err(error.to_string());
                        }
                        return Ok(message.get("result").cloned().unwrap_or(Value::Null));
                    }
                }
                Ok(Err(err)) => return Err(err),
                Err(_) => {
                    let _ = self.cancel_request(id).await;
                    return Err(format!("{method} timed out"));
                }
            }
        }
    }

    async fn read_message_timeout(
        &mut self,
        timeout: Duration,
        context: &str,
    ) -> Result<Value, String> {
        match tokio::time::timeout(timeout, self.read_message()).await {
            Ok(result) => result,
            Err(_) => Err(format!("{context} timed out")),
        }
    }

    async fn read_message(&mut self) -> Result<Value, String> {
        loop {
            let message = self.read_raw().await?;
            if message.get("id").is_some() && message.get("method").is_some() {
                let id = message.get("id").cloned().unwrap_or(Value::Null);
                let method = message
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let result = match method {
                    "workspace/configuration" => {
                        let count = message
                            .pointer("/params/items")
                            .and_then(Value::as_array)
                            .map(Vec::len)
                            .unwrap_or(0);
                        json!(vec![Value::Null; count])
                    }
                    _ => Value::Null,
                };
                self.send(&json!({"jsonrpc": "2.0", "id": id, "result": result}))
                    .await?;
                continue;
            }
            return Ok(message);
        }
    }

    async fn read_raw(&mut self) -> Result<Value, String> {
        let mut length = None;
        loop {
            let line = match read_header_line(&mut self.reader).await? {
                Some(line) => line,
                None => return Err(format!("{} closed stdout", self.spec.command)),
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                break;
            }
            if let Some(value) = trimmed.strip_prefix("Content-Length:") {
                length = Some(checked_content_length(value)?);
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
                    "languageId": self.spec.language.language_id(path),
                    "version": 1,
                    "text": text
                }
            }),
        )
        .await?;
        self.versions.insert(uri.clone(), 1);
        Ok(uri)
    }

    pub async fn change_document(&mut self, uri: &str, text: &str) -> Result<(), String> {
        let version = self.versions.get(uri).copied().unwrap_or(0) + 1;
        self.versions.insert(uri.to_string(), version);
        self.notify(
            "textDocument/didChange",
            json!({
                "textDocument": {"uri": uri, "version": version},
                "contentChanges": [{"text": text}]
            }),
        )
        .await
    }

    pub async fn close_document(&mut self, uri: &str) -> Result<(), String> {
        self.versions.remove(uri);
        self.notify(
            "textDocument/didClose",
            json!({"textDocument": {"uri": uri}}),
        )
        .await
    }

    pub async fn diagnostics(&mut self, uri: &str) -> Result<Vec<Value>, String> {
        let deadline = tokio::time::Instant::now() + DIAGNOSTICS_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(format!("{} diagnostics timed out", self.spec.command));
            }
            let message = self
                .read_message_timeout(remaining, &format!("{} diagnostics", self.spec.command))
                .await?;
            if message.get("method").and_then(Value::as_str)
                == Some("textDocument/publishDiagnostics")
            {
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

    pub async fn definition(
        &mut self,
        uri: &str,
        line: u32,
        character: u32,
    ) -> Result<Value, String> {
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

    pub async fn references(
        &mut self,
        uri: &str,
        line: u32,
        character: u32,
        include_declaration: bool,
    ) -> Result<Value, String> {
        self.request(
            "textDocument/references",
            json!({
                "textDocument": {"uri": uri},
                "position": {"line": line, "character": character},
                "context": {"includeDeclaration": include_declaration}
            }),
        )
        .await
    }

    pub async fn rename(
        &mut self,
        uri: &str,
        line: u32,
        character: u32,
        new_name: &str,
    ) -> Result<Value, String> {
        self.request(
            "textDocument/rename",
            json!({
                "textDocument": {"uri": uri},
                "position": {"line": line, "character": character},
                "newName": new_name
            }),
        )
        .await
    }

    pub async fn code_actions(
        &mut self,
        uri: &str,
        line: u32,
        character: u32,
    ) -> Result<Value, String> {
        let position = json!({"line": line, "character": character});
        self.request(
            "textDocument/codeAction",
            json!({
                "textDocument": {"uri": uri},
                "range": {"start": position, "end": position},
                "context": {"diagnostics": []}
            }),
        )
        .await
    }

    pub async fn resolve_code_action(&mut self, action: Value) -> Result<Value, String> {
        self.request("codeAction/resolve", action).await
    }
}

pub fn format_diagnostics(diagnostics: &[Value]) -> Vec<Value> {
    diagnostics.iter().map(format_diagnostic).collect()
}

fn format_diagnostic(item: &Value) -> Value {
    let severity = item.get("severity").and_then(Value::as_u64).unwrap_or(1);
    let level = match severity {
        2 => "warning",
        3 => "info",
        4 => "hint",
        _ => "error",
    };
    let code = item.get("code").map(|code| match code {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    });
    let start = item.pointer("/range/start");
    let line = start
        .and_then(|value| value.get("line"))
        .and_then(Value::as_u64)
        .map(|value| value + 1);
    let character = start
        .and_then(|value| value.get("character"))
        .and_then(Value::as_u64);
    json!({
        "level": level,
        "message": item.get("message").and_then(Value::as_str).unwrap_or(""),
        "code": code,
        "source": item.get("source").and_then(Value::as_str),
        "line": line,
        "character": character,
    })
}

pub async fn lsp_action(
    cwd: &Path,
    action: &str,
    path: &Path,
    line: Option<u32>,
    character: Option<u32>,
) -> Result<Value, String> {
    let spec = resolve_server_for_path(path)?;
    let language = spec.language;
    let text = std::fs::read_to_string(path)
        .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    let mut client = LspClient::start_with(cwd, spec).await?;
    let server = client.server_name().to_string();
    let result = async {
        let uri = client.open_document(path, &text).await?;
        match action {
            "diagnostics" => {
                let raw = client.diagnostics(&uri).await?;
                let diagnostics = format_diagnostics(&raw);
                Ok(summarize(language, &server, &diagnostics))
            }
            "hover" => {
                client
                    .hover(&uri, line.unwrap_or(0), character.unwrap_or(0))
                    .await
            }
            "definition" => {
                client
                    .definition(&uri, line.unwrap_or(0), character.unwrap_or(0))
                    .await
            }
            "symbols" => client.symbols(&uri).await,
            other => Err(format!("unknown lsp action `{other}`")),
        }
    }
    .await;
    client.stop().await;
    result
}

pub async fn lsp_refactor(
    cwd: &Path,
    action: &str,
    path: &Path,
    line: Option<u32>,
    character: Option<u32>,
    new_name: Option<&str>,
    apply: bool,
    write_check: Option<&(dyn Fn(&Path) -> Result<(), String> + Send + Sync)>,
) -> Result<Value, String> {
    let spec = resolve_server_for_path(path)?;
    let language = spec.language;
    let text = std::fs::read_to_string(path)
        .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    let mut client = LspClient::start_with(cwd, spec).await?;
    let server = client.server_name().to_string();
    let result = async {
        let uri = client.open_document(path, &text).await?;
        match action {
            "references" => {
                let raw = client
                    .references(&uri, line.unwrap_or(0), character.unwrap_or(0), true)
                    .await?;
                let locations = normalize_locations(cwd, &raw);
                Ok(json!({
                    "language": language.id(),
                    "server": server,
                    "count": locations.len(),
                    "locations": locations,
                }))
            }
            "rename" => {
                let new_name = new_name
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .ok_or_else(|| "new_name is required for rename".to_string())?;
                let edit = client
                    .rename(&uri, line.unwrap_or(0), character.unwrap_or(0), new_name)
                    .await?;
                if apply {
                    let plan = plan_workspace_edit(cwd, &edit)?;
                    apply_workspace_edit(cwd, &plan, write_check)?;
                    let files: Vec<Value> = plan
                        .iter()
                        .map(|file| {
                            json!({
                                "file": relative_display(cwd, &file.path),
                                "edits": file.edits.len(),
                            })
                        })
                        .collect();
                    let total: usize = plan.iter().map(|file| file.edits.len()).sum();
                    Ok(json!({
                        "language": language.id(),
                        "server": server,
                        "applied": true,
                        "total_edits": total,
                        "files": files,
                    }))
                } else {
                    Ok(json!({
                        "language": language.id(),
                        "server": server,
                        "applied": false,
                        "edit": edit,
                    }))
                }
            }
            other => Err(format!("unknown lsp action `{other}`")),
        }
    }
    .await;
    client.stop().await;
    result
}

pub async fn lsp_code_action(
    cwd: &Path,
    path: &Path,
    line: Option<u32>,
    character: Option<u32>,
    title: Option<&str>,
    index: Option<usize>,
    apply: bool,
    write_check: Option<&(dyn Fn(&Path) -> Result<(), String> + Send + Sync)>,
) -> Result<Value, String> {
    let spec = resolve_server_for_path(path)?;
    let language = spec.language;
    let text = std::fs::read_to_string(path)
        .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    let mut client = LspClient::start_with(cwd, spec).await?;
    let server = client.server_name().to_string();
    let result = async {
        let uri = client.open_document(path, &text).await?;
        let raw = client
            .code_actions(&uri, line.unwrap_or(0), character.unwrap_or(0))
            .await?;
        let actions = raw.as_array().cloned().unwrap_or_default();
        let Some(selected) = select_code_action(&actions, title, index)? else {
            let listing: Vec<Value> = actions
                .iter()
                .enumerate()
                .map(|(position, action)| {
                    json!({
                        "index": position,
                        "title": action.get("title").cloned().unwrap_or(Value::Null),
                        "kind": action.get("kind").cloned().unwrap_or(Value::Null),
                        "preferred": action.get("isPreferred").and_then(Value::as_bool).unwrap_or(false),
                        "has_edit": action.get("edit").is_some(),
                    })
                })
                .collect();
            return Ok(json!({
                "language": language.id(),
                "server": server,
                "count": listing.len(),
                "actions": listing,
            }));
        };
        let mut action = selected;
        if action.get("edit").is_none() && action.get("data").is_some() {
            action = client.resolve_code_action(action).await?;
        }
        let action_title = action
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let Some(edit) = action.get("edit").filter(|edit| edit.is_object()) else {
            if let Some(command) = action.get("command") {
                return Ok(json!({
                    "language": language.id(),
                    "server": server,
                    "title": action_title,
                    "applied": false,
                    "command": command,
                    "note": "code action returns a command instead of an edit; run it manually",
                }));
            }
            return Err(format!("code action `{action_title}` returned no edit"));
        };
        if !apply {
            return Ok(json!({
                "language": language.id(),
                "server": server,
                "title": action_title,
                "applied": false,
                "edit": edit,
            }));
        }
        let plan = plan_workspace_edit(cwd, edit)?;
        apply_workspace_edit(cwd, &plan, write_check)?;
        let files: Vec<Value> = plan
            .iter()
            .map(|file| {
                json!({
                    "file": relative_display(cwd, &file.path),
                    "edits": file.edits.len(),
                })
            })
            .collect();
        let total: usize = plan.iter().map(|file| file.edits.len()).sum();
        Ok(json!({
            "language": language.id(),
            "server": server,
            "title": action_title,
            "applied": true,
            "total_edits": total,
            "files": files,
        }))
    }
    .await;
    client.stop().await;
    result
}

fn select_code_action(
    actions: &[Value],
    title: Option<&str>,
    index: Option<usize>,
) -> Result<Option<Value>, String> {
    if let Some(index) = index {
        let action = actions
            .get(index)
            .cloned()
            .ok_or_else(|| format!("code action index {index} is out of range"))?;
        return Ok(Some(action));
    }
    let Some(title) = title.map(str::trim).filter(|title| !title.is_empty()) else {
        return Ok(None);
    };
    if let Some(action) = actions
        .iter()
        .find(|action| action.get("title").and_then(Value::as_str) == Some(title))
    {
        return Ok(Some(action.clone()));
    }
    let lowered = title.to_lowercase();
    let matches: Vec<&Value> = actions
        .iter()
        .filter(|action| {
            action
                .get("title")
                .and_then(Value::as_str)
                .map(|candidate| candidate.to_lowercase().contains(&lowered))
                .unwrap_or(false)
        })
        .collect();
    match matches.len() {
        0 => {
            let available: Vec<&str> = actions
                .iter()
                .filter_map(|action| action.get("title").and_then(Value::as_str))
                .collect();
            Err(format!(
                "no code action matching `{title}`; available: {}",
                available.join(", ")
            ))
        }
        1 => Ok(Some(matches[0].clone())),
        _ => {
            let names: Vec<&str> = matches
                .iter()
                .filter_map(|action| action.get("title").and_then(Value::as_str))
                .collect();
            Err(format!(
                "several code actions match `{title}`: {}; pass index or the exact title",
                names.join(", ")
            ))
        }
    }
}

fn relative_display(cwd: &Path, path: &Path) -> String {
    path.strip_prefix(cwd).unwrap_or(path).display().to_string()
}

fn normalize_locations(cwd: &Path, raw: &Value) -> Vec<Value> {
    let mut locations = Vec::new();
    let Some(items) = raw.as_array() else {
        return locations;
    };
    for item in items {
        let uri = item
            .get("uri")
            .or_else(|| item.get("targetUri"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let range = item
            .get("range")
            .or_else(|| item.get("targetSelectionRange"))
            .or_else(|| item.get("targetRange"));
        let Some(range) = range else { continue };
        let file = uri
            .strip_prefix("file://")
            .map(|path| relative_display(cwd, Path::new(path)))
            .unwrap_or_else(|| uri.to_string());
        let start = range.get("start");
        locations.push(json!({
            "file": file,
            "line": start.and_then(|value| value.get("line")).and_then(Value::as_u64).map(|line| line + 1),
            "character": start.and_then(|value| value.get("character")).and_then(Value::as_u64),
        }));
    }
    locations
}

#[derive(Debug)]
pub struct PlannedEdit {
    pub path: PathBuf,
    pub edits: Vec<Value>,
}

fn uri_path(cwd: &Path, uri: &str) -> Result<PathBuf, String> {
    let raw = uri
        .strip_prefix("file://")
        .ok_or_else(|| format!("unsupported edit uri: {uri}"))?;
    let decoded = percent_decode(raw);
    let path = PathBuf::from(&decoded);
    let root = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    if path.is_absolute() {
        let canonical = path
            .canonicalize()
            .map_err(|err| format!("cannot resolve {}: {err}", path.display()))?;
        if !canonical.starts_with(&root) {
            return Err(format!(
                "rename would edit a file outside the workspace: {}",
                path.display()
            ));
        }
        return Ok(canonical);
    }
    if path.components().any(|component| {
        matches!(
            component,
            std::path::Component::ParentDir | std::path::Component::RootDir
        )
    }) {
        return Err(format!("unsafe edit path: {}", path.display()));
    }
    Ok(root.join(path))
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let Ok(value) = u8::from_str_radix(&text[index + 1..index + 3], 16) {
                out.push(value);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn plan_workspace_edit(cwd: &Path, edit: &Value) -> Result<Vec<PlannedEdit>, String> {
    if let Some(changes) = edit.get("changes").and_then(Value::as_object) {
        let mut plan = Vec::new();
        for (uri, edits) in changes {
            let edits = edits
                .as_array()
                .cloned()
                .ok_or_else(|| "invalid workspace edit".to_string())?;
            if edits.is_empty() {
                continue;
            }
            plan.push(PlannedEdit {
                path: uri_path(cwd, uri)?,
                edits,
            });
        }
        return Ok(plan);
    }
    if let Some(changes) = edit.get("documentChanges").and_then(Value::as_array) {
        let mut plan = Vec::new();
        for change in changes {
            if let Some(edits) = change.get("edits").and_then(Value::as_array) {
                let uri = change
                    .pointer("/textDocument/uri")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "workspace edit is missing a document uri".to_string())?;
                if !edits.is_empty() {
                    plan.push(PlannedEdit {
                        path: uri_path(cwd, uri)?,
                        edits: edits.clone(),
                    });
                }
            } else if change.get("kind").is_some() {
                return Err("workspace edit file operations are not supported".to_string());
            }
        }
        return Ok(plan);
    }
    Ok(Vec::new())
}

pub fn apply_workspace_edit(
    cwd: &Path,
    plan: &[PlannedEdit],
    write_check: Option<&(dyn Fn(&Path) -> Result<(), String> + Send + Sync)>,
) -> Result<(), String> {
    let mut rendered: Vec<(PathBuf, String)> = Vec::new();
    for file in plan {
        if let Some(check) = write_check {
            check(&file.path)?;
        }
        let text = std::fs::read_to_string(&file.path)
            .map_err(|err| format!("cannot read {}: {err}", file.path.display()))?;
        rendered.push((file.path.clone(), apply_text_edits(&text, &file.edits)?));
    }
    for (path, text) in rendered {
        std::fs::write(&path, text)
            .map_err(|err| format!("cannot write {}: {err}", relative_display(cwd, &path)))?;
    }
    Ok(())
}

pub fn apply_text_edits(text: &str, edits: &[Value]) -> Result<String, String> {
    let mut ranges = Vec::with_capacity(edits.len());
    for edit in edits {
        let range = edit
            .get("range")
            .ok_or_else(|| "workspace edit is missing a range".to_string())?;
        let start = range
            .pointer("/start/line")
            .and_then(Value::as_u64)
            .zip(range.pointer("/start/character").and_then(Value::as_u64))
            .ok_or_else(|| "workspace edit has an invalid start position".to_string())?;
        let end = range
            .pointer("/end/line")
            .and_then(Value::as_u64)
            .zip(range.pointer("/end/character").and_then(Value::as_u64))
            .ok_or_else(|| "workspace edit has an invalid end position".to_string())?;
        let start_offset = position_to_offset(text, start.0 as u32, start.1 as u32)?;
        let end_offset = position_to_offset(text, end.0 as u32, end.1 as u32)?;
        if end_offset < start_offset {
            return Err("workspace edit range is inverted".to_string());
        }
        let replacement = edit
            .get("newText")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        ranges.push((start_offset, end_offset, replacement));
    }
    ranges.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    let mut result = text.to_string();
    let mut previous_start = usize::MAX;
    for (start, end, replacement) in ranges {
        if end > previous_start {
            return Err("workspace edit has overlapping edits".to_string());
        }
        if end > result.len() || start > end {
            return Err("workspace edit range is outside the file".to_string());
        }
        result.replace_range(start..end, &replacement);
        previous_start = start;
    }
    Ok(result)
}

fn position_to_offset(text: &str, line: u32, character: u32) -> Result<usize, String> {
    let mut offset = 0usize;
    let mut current = 0u32;
    while current < line {
        let rest = &text[offset..];
        let Some(newline) = rest.find('\n') else {
            return Err(format!("line {} is past the end of the file", line + 1));
        };
        offset += newline + 1;
        current += 1;
    }
    let rest = &text[offset..];
    let line_text = rest.split('\n').next().unwrap_or("");
    let mut units = 0u32;
    let mut bytes = 0usize;
    for ch in line_text.chars() {
        if units >= character {
            break;
        }
        units += ch.len_utf16() as u32;
        bytes += ch.len_utf8();
    }
    if units < character {
        return Err(format!(
            "character {} is past the end of line {}",
            character,
            line + 1
        ));
    }
    Ok(offset + bytes)
}

fn summarize(language: Language, server: &str, diagnostics: &[Value]) -> Value {
    let errors = diagnostics
        .iter()
        .filter(|item| item.get("level").and_then(Value::as_str) == Some("error"))
        .count();
    let warnings = diagnostics
        .iter()
        .filter(|item| item.get("level").and_then(Value::as_str) == Some("warning"))
        .count();
    json!({
        "language": language.id(),
        "server": server,
        "count": diagnostics.len(),
        "errors": errors,
        "warnings": warnings,
        "diagnostics": diagnostics,
    })
}

pub async fn diagnostics_for_files(cwd: &Path, files: &[PathBuf]) -> Result<Value, String> {
    let config = tipple_config::load().unwrap_or_default();
    let mut grouped: Vec<(ServerSpec, Vec<PathBuf>)> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    for file in files {
        let Some(spec) = server_spec_for_path(file, &config.lsp) else {
            notes.push(missing_server_for_path(file));
            continue;
        };
        if let Some((_, paths)) = grouped.iter_mut().find(|(item, _)| *item == spec) {
            paths.push(file.clone());
        } else {
            grouped.push((spec, vec![file.clone()]));
        }
    }
    if grouped.is_empty() {
        if notes.is_empty() {
            return Err("no supported language files to check".to_string());
        }
        return Err(notes.join("; "));
    }
    let mut diagnostics: Vec<Value> = Vec::new();
    let mut servers: Vec<String> = Vec::new();
    for (spec, paths) in grouped {
        let language = spec.language;
        let server = spec.name().to_string();
        let mut client = LspClient::start_with(cwd, spec).await?;
        servers.push(server.clone());
        for path in paths {
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(err) => {
                    notes.push(format!("cannot read {}: {err}", path.display()));
                    continue;
                }
            };
            let uri = match client.open_document(&path, &text).await {
                Ok(uri) => uri,
                Err(message) => {
                    notes.push(format!("{}: {message}", path.display()));
                    continue;
                }
            };
            match client.diagnostics(&uri).await {
                Ok(raw) => {
                    for item in format_diagnostics(&raw) {
                        let mut item = item;
                        if let Some(object) = item.as_object_mut() {
                            object.insert("file".to_string(), json!(path.display().to_string()));
                            object.insert("language".to_string(), json!(language.id()));
                            object.insert("server".to_string(), json!(server));
                        }
                        diagnostics.push(item);
                    }
                }
                Err(message) => notes.push(format!("{}: {message}", path.display())),
            }
            let _ = client.close_document(&uri).await;
        }
        client.stop().await;
    }
    if servers.is_empty() {
        return Err(notes.join("; "));
    }
    let errors = diagnostics
        .iter()
        .filter(|item| item.get("level").and_then(Value::as_str) == Some("error"))
        .count();
    let warnings = diagnostics
        .iter()
        .filter(|item| item.get("level").and_then(Value::as_str) == Some("warning"))
        .count();
    Ok(json!({
        "files": files.len(),
        "servers": servers,
        "count": diagnostics.len(),
        "errors": errors,
        "warnings": warnings,
        "diagnostics": diagnostics,
        "notes": notes,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    const MOCK_SERVER: &str = r#"import json
import sys
import time

docs = {}

def read_msg():
    headers = {}
    line = sys.stdin.buffer.readline()
    if not line:
        return None
    while line not in (b"\r\n", b"\n", b""):
        key, _, value = line.decode().partition(":")
        headers[key.strip().lower()] = value.strip()
        line = sys.stdin.buffer.readline()
    length = int(headers.get("content-length", "0"))
    body = sys.stdin.buffer.read(length)
    return json.loads(body.decode())

def send(msg):
    body = json.dumps(msg).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body))
    sys.stdout.buffer.write(body)
    sys.stdout.buffer.flush()

def publish(uri):
    text = docs.get(uri, "")
    diagnostics = []
    if "bad" in text:
        diagnostics.append({
            "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 3}},
            "severity": 1,
            "code": "demo-bad",
            "source": "mock-lsp",
            "message": "found bad token"
        })
    send({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "diagnostics": diagnostics}})

while True:
    msg = read_msg()
    if msg is None:
        break
    method = msg.get("method")
    if method == "initialize":
        caps = msg["params"]["capabilities"]["textDocument"]
        missing = [key for key in ("references", "rename", "codeAction") if key not in caps]
        if missing:
            send({"jsonrpc": "2.0", "id": msg["id"], "error": {"code": -32602, "message": "missing capabilities: " + ",".join(missing)}})
            continue
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {"capabilities": {"hoverProvider": True, "definitionProvider": True, "documentSymbolProvider": True, "referencesProvider": True, "renameProvider": True, "codeActionProvider": True}}})
        send({"jsonrpc": "2.0", "id": 900, "method": "workspace/configuration", "params": {"items": [{"section": "demo"}]}})
    elif method == "initialized":
        pass
    elif method == "textDocument/didOpen":
        doc = msg["params"]["textDocument"]
        docs[doc["uri"]] = doc["text"]
        publish(doc["uri"])
    elif method == "textDocument/didChange":
        uri = msg["params"]["textDocument"]["uri"]
        docs[uri] = msg["params"]["contentChanges"][-1]["text"]
        publish(uri)
    elif method == "textDocument/didClose":
        uri = msg["params"]["textDocument"]["uri"]
        docs.pop(uri, None)
        send({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "diagnostics": []}})
    elif method == "textDocument/hover":
        uri = msg["params"]["textDocument"]["uri"]
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {"contents": {"kind": "plaintext", "value": "hover:" + docs.get(uri, "")}}})
    elif method == "textDocument/definition":
        send({"jsonrpc": "2.0", "id": msg["id"], "result": [{"uri": msg["params"]["textDocument"]["uri"], "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}}]})
    elif method == "textDocument/documentSymbol":
        send({"jsonrpc": "2.0", "id": msg["id"], "result": [{"name": "demo", "kind": 12, "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}, "selectionRange": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}}]})
    elif method == "textDocument/references":
        uri = msg["params"]["textDocument"]["uri"]
        send({"jsonrpc": "2.0", "id": msg["id"], "result": [
            {"uri": uri, "range": {"start": {"line": 0, "character": 6}, "end": {"line": 0, "character": 8}}},
            {"uri": uri, "range": {"start": {"line": 1, "character": 4}, "end": {"line": 1, "character": 6}}}
        ]})
    elif method == "textDocument/rename":
        uri = msg["params"]["textDocument"]["uri"]
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {"changes": {uri: [
            {"range": {"start": {"line": 0, "character": 6}, "end": {"line": 0, "character": 8}}, "newText": msg["params"]["newName"]}
        ]}}})
    elif method == "textDocument/codeAction":
        uri = msg["params"]["textDocument"]["uri"]
        send({"jsonrpc": "2.0", "id": msg["id"], "result": [
            {"title": "Fix bad token", "kind": "quickfix", "edit": {"changes": {uri: [
                {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 3}}, "newText": "const"}
            ]}}},
            {"title": "Organize imports", "kind": "source.organizeImports", "data": {"demo": True}}
        ]})
    elif method == "codeAction/resolve":
        action = dict(msg["params"])
        action["edit"] = {"changes": {list(docs.keys())[0]: [
            {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}, "newText": "// sorted\n"}
        ]}}
        send({"jsonrpc": "2.0", "id": msg["id"], "result": action})
    elif method == "demo/chatty":
        for index in range(80):
            send({"jsonrpc": "2.0", "method": "window/logMessage", "params": {"type": 3, "message": "tick %d" % index}})
            time.sleep(0.01)
    elif method == "demo/slow":
        pass
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": msg["id"], "result": None})
    elif method == "exit":
        break
"#;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tipple-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn configured_server_map_matches_extensions() {
        let config = tipple_config::LspConfig {
            servers: vec![tipple_config::LspServerConfig {
                command: "python3".to_string(),
                args: vec!["-u".to_string(), "stub.py".to_string()],
                extensions: vec!["rb".to_string(), ".RB".to_string()],
                env: BTreeMap::from([("DEMO".to_string(), "1".to_string())]),
            }],
            timeout_secs: None,
            diagnostics_timeout_secs: None,
        };
        let spec = server_spec_for_path(Path::new("script.rb"), &config).unwrap();
        assert_eq!(spec.language, Language::Custom);
        assert_eq!(spec.command, "python3");
        assert_eq!(spec.args, vec!["-u", "stub.py"]);
        assert_eq!(spec.env, vec![("DEMO".to_string(), "1".to_string())]);
        let upper = server_spec_for_path(Path::new("SCRIPT.RB"), &config).unwrap();
        assert_eq!(upper.command, "python3");
        assert!(server_spec_for_path(Path::new("notes.xyz"), &config).is_none());
        let empty = tipple_config::LspConfig::default();
        assert!(server_spec_for_path(Path::new("notes.xyz"), &empty).is_none());
        assert!(missing_server_for_path(Path::new("notes.xyz")).contains("[[lsp.server]]"));
        assert!(missing_server_for_path(Path::new("main.rs")).contains("rust-analyzer"));
    }

    #[tokio::test]
    async fn chatty_notifications_do_not_reset_the_request_deadline() {
        if find_executable("python3").is_none() {
            return;
        }
        let dir = temp_dir("lsp-chatty");
        let script = dir.join("mock_lsp.py");
        std::fs::write(&script, MOCK_SERVER).unwrap();
        let doc = dir.join("demo.ts");
        std::fs::write(&doc, "const ok = 1;\n").unwrap();
        let spec = ServerSpec {
            language: Language::TypeScript,
            command: "python3".to_string(),
            args: vec!["-u".to_string(), script.display().to_string()],
            env: Vec::new(),
        };
        let mut client = LspClient::start_with(&dir, spec).await.unwrap();
        client.set_timeout(Duration::from_millis(200));
        let _uri = client.open_document(&doc, "const ok = 1;\n").await.unwrap();
        let started = std::time::Instant::now();
        let timed_out = client.request("demo/chatty", Value::Null).await;
        let elapsed = started.elapsed();
        assert!(timed_out.is_err());
        assert!(timed_out.unwrap_err().contains("timed out"));
        assert!(
            elapsed < Duration::from_secs(3),
            "chatty notifications stretched the deadline to {elapsed:?}"
        );
        client.stop().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn slow_requests_time_out_and_cancel_while_the_session_survives() {
        if find_executable("python3").is_none() {
            return;
        }
        let dir = temp_dir("lsp-timeout");
        let script = dir.join("mock_lsp.py");
        std::fs::write(&script, MOCK_SERVER).unwrap();
        let doc = dir.join("demo.ts");
        std::fs::write(&doc, "const ok = 1;\n").unwrap();
        let spec = ServerSpec {
            language: Language::TypeScript,
            command: "python3".to_string(),
            args: vec!["-u".to_string(), script.display().to_string()],
            env: Vec::new(),
        };
        let mut client = LspClient::start_with(&dir, spec).await.unwrap();
        client.set_timeout(Duration::from_millis(250));
        let uri = client.open_document(&doc, "const ok = 1;\n").await.unwrap();
        let timed_out = client.request("demo/slow", Value::Null).await;
        assert!(timed_out.is_err());
        assert!(timed_out.unwrap_err().contains("timed out"));
        let hover = client.hover(&uri, 0, 0).await.unwrap();
        assert!(hover.to_string().contains("hover:"));
        client.stop().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_languages_by_extension() {
        assert_eq!(
            Language::from_path(Path::new("app.ts")),
            Some(Language::TypeScript)
        );
        assert_eq!(
            Language::from_path(Path::new("app.tsx")),
            Some(Language::TypeScript)
        );
        assert_eq!(
            Language::from_path(Path::new("app.js")),
            Some(Language::TypeScript)
        );
        assert_eq!(
            Language::from_path(Path::new("main.py")),
            Some(Language::Python)
        );
        assert_eq!(
            Language::from_path(Path::new("main.go")),
            Some(Language::Go)
        );
        assert_eq!(
            Language::from_path(Path::new("main.rs")),
            Some(Language::Rust)
        );
        assert_eq!(Language::from_path(Path::new("notes.txt")), None);
        assert_eq!(
            Language::TypeScript.language_id(Path::new("view.tsx")),
            "typescriptreact"
        );
        assert_eq!(
            Language::TypeScript.language_id(Path::new("view.js")),
            "javascript"
        );
        assert_eq!(Language::Python.language_id(Path::new("main.py")), "python");
        assert_eq!(Language::Go.candidates(), vec!["gopls"]);
        assert_eq!(
            Language::Python.candidates(),
            vec!["pyright-langserver", "pyright", "pylsp"]
        );
    }

    #[test]
    fn formats_diagnostics_with_one_based_lines() {
        let raw = vec![json!({
            "range": {"start": {"line": 4, "character": 2}, "end": {"line": 4, "character": 9}},
            "severity": 2,
            "code": 2322,
            "source": "ts",
            "message": "type mismatch"
        })];
        let formatted = format_diagnostics(&raw);
        assert_eq!(formatted[0]["level"], "warning");
        assert_eq!(formatted[0]["line"], 5);
        assert_eq!(formatted[0]["character"], 2);
        assert_eq!(formatted[0]["code"], "2322");
    }

    #[test]
    fn finds_executable_by_absolute_path() {
        let dir = temp_dir("lsp-exec");
        let script = dir.join("mock-server");
        std::fs::write(&script, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert!(find_executable(&script.to_string_lossy()).is_some());
        assert!(find_executable(&dir.join("missing-server").to_string_lossy()).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn checked_content_length_rejects_absurd_sizes() {
        assert_eq!(checked_content_length(" 128 ").unwrap(), 128);
        assert!(checked_content_length("not-a-number").is_err());
        assert!(checked_content_length("18446744073709551615").is_err());
        assert!(checked_content_length(&(MAX_MESSAGE_BYTES + 1).to_string()).is_err());
    }

    #[tokio::test]
    async fn header_lines_are_bounded() {
        let input = b"Content-Length: 12\r\n\r\n".to_vec();
        let mut reader = BufReader::new(&input[..]);
        assert_eq!(
            read_header_line(&mut reader).await.unwrap().as_deref(),
            Some("Content-Length: 12\r\n")
        );
        assert_eq!(
            read_header_line(&mut reader).await.unwrap().as_deref(),
            Some("\r\n")
        );
        assert!(read_header_line(&mut reader).await.unwrap().is_none());

        let oversized = vec![b'a'; MAX_HEADER_LINE_BYTES + 1];
        let mut reader = BufReader::new(&oversized[..]);
        let error = read_header_line(&mut reader).await.unwrap_err();
        assert!(error.contains("header line too large"));
    }

    #[tokio::test]
    async fn mock_language_server_roundtrip() {
        if find_executable("python3").is_none() {
            return;
        }
        let dir = temp_dir("lsp-mock");
        let script = dir.join("mock_lsp.py");
        std::fs::write(&script, MOCK_SERVER).unwrap();
        let doc = dir.join("demo.ts");
        std::fs::write(&doc, "const ok = 1;\n").unwrap();
        let spec = ServerSpec {
            language: Language::TypeScript,
            command: "python3".to_string(),
            args: vec!["-u".to_string(), script.display().to_string()],
            env: Vec::new(),
        };
        let mut client = LspClient::start_with(&dir, spec).await.unwrap();
        assert_eq!(client.server_name(), "python3");
        let uri = client.open_document(&doc, "const ok = 1;\n").await.unwrap();
        let clean = client.diagnostics(&uri).await.unwrap();
        assert!(clean.is_empty());
        client
            .change_document(&uri, "const bad = 1;\n")
            .await
            .unwrap();
        let broken = client.diagnostics(&uri).await.unwrap();
        assert_eq!(broken.len(), 1);
        let formatted = format_diagnostics(&broken);
        assert_eq!(formatted[0]["level"], "error");
        assert_eq!(formatted[0]["code"], "demo-bad");
        assert_eq!(formatted[0]["message"], "found bad token");
        assert_eq!(formatted[0]["line"], 1);
        let hover = client.hover(&uri, 0, 0).await.unwrap();
        assert!(hover.to_string().contains("hover:const bad"));
        let definition = client.definition(&uri, 0, 0).await.unwrap();
        assert_eq!(definition.as_array().map(Vec::len), Some(1));
        let symbols = client.symbols(&uri).await.unwrap();
        assert_eq!(symbols[0]["name"], "demo");
        client.close_document(&uri).await.unwrap();
        client.stop().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn references_and_rename_round_trip() {
        if find_executable("python3").is_none() {
            return;
        }
        let dir = temp_dir("lsp-refactor");
        let script = dir.join("mock_lsp.py");
        std::fs::write(&script, MOCK_SERVER).unwrap();
        let doc = dir.join("demo.ts");
        std::fs::write(&doc, "const ok = 1;\nconst ok2 = 2;\n").unwrap();
        let spec = ServerSpec {
            language: Language::TypeScript,
            command: "python3".to_string(),
            args: vec!["-u".to_string(), script.display().to_string()],
            env: Vec::new(),
        };
        let mut client = LspClient::start_with(&dir, spec).await.unwrap();
        let uri = client
            .open_document(&doc, "const ok = 1;\nconst ok2 = 2;\n")
            .await
            .unwrap();
        let refs = client.references(&uri, 0, 6, true).await.unwrap();
        let locations = normalize_locations(&dir, &refs);
        assert_eq!(locations.len(), 2);
        assert_eq!(locations[0]["file"], "demo.ts");
        assert_eq!(locations[0]["line"], 1);
        assert_eq!(locations[1]["line"], 2);
        let actions = client.code_actions(&uri, 0, 0).await.unwrap();
        let listed = actions.as_array().map(Vec::len);
        assert_eq!(listed, Some(2));
        assert_eq!(actions[0]["title"], "Fix bad token");
        let resolved = client
            .resolve_code_action(actions[1].clone())
            .await
            .unwrap();
        assert!(resolved.get("edit").is_some());
        let edit = client.rename(&uri, 0, 6, "renamed").await.unwrap();
        let plan = plan_workspace_edit(&dir, &edit).unwrap();
        assert_eq!(plan.len(), 1);
        apply_workspace_edit(&dir, &plan, None).unwrap();
        let updated = std::fs::read_to_string(&doc).unwrap();
        assert_eq!(updated, "const renamed = 1;\nconst ok2 = 2;\n");
        client.stop().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn code_action_selection_matches_exact_and_partial_titles() {
        let actions = vec![
            json!({"title": "Fix bad token", "kind": "quickfix"}),
            json!({"title": "Organize imports", "kind": "source.organizeImports"}),
        ];
        assert!(select_code_action(&actions, None, None).unwrap().is_none());
        let exact = select_code_action(&actions, Some("Organize imports"), None)
            .unwrap()
            .unwrap();
        assert_eq!(exact["title"], "Organize imports");
        let partial = select_code_action(&actions, Some("fix bad"), None)
            .unwrap()
            .unwrap();
        assert_eq!(partial["title"], "Fix bad token");
        let indexed = select_code_action(&actions, None, Some(1))
            .unwrap()
            .unwrap();
        assert_eq!(indexed["title"], "Organize imports");
        assert!(select_code_action(&actions, Some("nothing"), None)
            .unwrap_err()
            .contains("available"));
        assert!(select_code_action(&actions, None, Some(9)).is_err());
        let ambiguous = vec![
            json!({"title": "Fix imports"}),
            json!({"title": "Fix imports in file"}),
        ];
        assert!(select_code_action(&ambiguous, Some("fix imports"), None)
            .unwrap_err()
            .contains("several"));
    }

    #[test]
    fn workspace_edits_reject_paths_outside_the_workspace() {
        let dir = temp_dir("lsp-edit-scope");
        let outside = dir.join("other.ts");
        std::fs::write(&outside, "const a = 1;\n").unwrap();
        let inner = temp_dir("lsp-edit-scope-inner");
        std::fs::write(inner.join("a.ts"), "const a = 1;\n").unwrap();
        let edit = json!({"changes": {format!("file://{}", outside.display()): [
            {"range": {"start": {"line": 0, "character": 6}, "end": {"line": 0, "character": 7}}, "newText": "b"}
        ]}});
        let error = plan_workspace_edit(&inner, &edit).unwrap_err();
        assert!(error.contains("outside the workspace"));
        let ops = json!({"documentChanges": [{"kind": "create", "uri": "file:///tmp/x.ts"}]});
        assert!(plan_workspace_edit(&inner, &ops).is_err());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&inner);
    }

    #[test]
    fn text_edits_apply_in_reverse_order_and_report_overlaps() {
        let text = "let value = 1;\nlet other = value;\n";
        let edits = vec![
            json!({"range": {"start": {"line": 0, "character": 4}, "end": {"line": 0, "character": 9}}, "newText": "total"}),
            json!({"range": {"start": {"line": 1, "character": 12}, "end": {"line": 1, "character": 17}}, "newText": "total"}),
        ];
        let updated = apply_text_edits(text, &edits).unwrap();
        assert_eq!(updated, "let total = 1;\nlet other = total;\n");
        let overlapping = vec![
            json!({"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 5}}, "newText": "x"}),
            json!({"range": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 7}}, "newText": "y"}),
        ];
        assert!(apply_text_edits(text, &overlapping)
            .unwrap_err()
            .contains("overlapping"));
        let past_end = vec![
            json!({"range": {"start": {"line": 40, "character": 0}, "end": {"line": 40, "character": 1}}, "newText": "x"}),
        ];
        assert!(apply_text_edits(text, &past_end).is_err());
    }

    #[tokio::test]
    async fn diagnostics_rejects_unsupported_files() {
        let dir = temp_dir("lsp-unsupported");
        let file = dir.join("notes.txt");
        std::fs::write(&file, "hello").unwrap();
        let result = diagnostics_for_files(&dir, &[file]).await;
        let message = result.unwrap_err();
        assert!(message.contains("no language server configured for .txt files"));
        assert!(message.contains("[[lsp.server]]"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn stdin_writes_are_bounded_when_the_server_stops_reading() {
        if find_executable("python3").is_none() {
            return;
        }
        let dir = temp_dir("lsp-stalled-stdin");
        let spec = ServerSpec {
            language: Language::TypeScript,
            command: "python3".to_string(),
            args: vec!["-c".to_string(), "import time; time.sleep(30)".to_string()],
            env: Vec::new(),
        };
        let mut command = tokio::process::Command::new(&spec.command);
        command
            .args(&spec.args)
            .current_dir(&dir)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        let mut child = command.spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let mut client = LspClient {
            child,
            stdin,
            reader: BufReader::new(stdout),
            next_id: 1,
            versions: HashMap::new(),
            spec,
            timeout: Duration::from_millis(200),
        };
        let started = std::time::Instant::now();
        let payload = json!({
            "jsonrpc": "2.0",
            "method": "demo/stalled",
            "params": {"blob": "y".repeat(1_000_000)}
        });
        let result = client.send(&payload).await;
        let elapsed = started.elapsed();
        assert!(result.is_err(), "a stalled stdin write must not succeed");
        assert!(
            result.unwrap_err().contains("did not accept"),
            "expected a clear timeout error"
        );
        assert!(
            elapsed < Duration::from_secs(3),
            "stdin write blocked for {elapsed:?}"
        );
        let _ = client.child.kill().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
