use std::collections::BTreeMap;
use std::fmt;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use serde_json::{json, Value};
use tipple_config::{Config, McpServerConfig};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{broadcast, oneshot, Mutex};

use crate::registry::{McpConnection, Tool, ToolRegistry};
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput, ToolSource};
use crate::util::{first_lines, read_line_bounded, BoundedLine};

pub const DEFAULT_PROTOCOL_VERSION: &str = "2025-06-18";
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
pub const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpError {
    Spawn(String),
    Io(String),
    Protocol(String),
    Rpc { code: i64, message: String },
    Timeout,
    Closed,
}

impl fmt::Display for McpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Spawn(message) => write!(f, "failed to spawn MCP server: {message}"),
            Self::Io(message) => write!(f, "MCP transport error: {message}"),
            Self::Protocol(message) => write!(f, "MCP protocol error: {message}"),
            Self::Rpc { code, message } => write!(f, "MCP error {code}: {message}"),
            Self::Timeout => write!(f, "MCP request timed out"),
            Self::Closed => write!(f, "MCP server connection closed"),
        }
    }
}

impl std::error::Error for McpError {}

#[derive(Debug, Clone, PartialEq)]
pub struct McpToolDefinition {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct McpCallResult {
    pub content: String,
    pub is_error: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpResource {
    pub uri: String,
    pub name: String,
    pub description: String,
    pub mime_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpResourceContent {
    pub uri: String,
    pub mime_type: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpPromptArgument {
    pub name: String,
    pub description: String,
    pub required: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpPrompt {
    pub name: String,
    pub description: String,
    pub arguments: Vec<McpPromptArgument>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpPromptResult {
    pub description: Option<String>,
    pub messages: String,
}

struct HttpTransport {
    url: String,
    headers: BTreeMap<String, String>,
    bearer_token: Option<String>,
    client: reqwest::Client,
}

type PendingMap = Arc<StdMutex<BTreeMap<u64, oneshot::Sender<Result<Value, McpError>>>>>;

pub struct McpClient {
    name: String,
    stdin: Option<Arc<Mutex<ChildStdin>>>,
    pending: PendingMap,
    next_id: AtomicU64,
    alive: Arc<AtomicBool>,
    notifications: broadcast::Sender<Value>,
    child: Mutex<Option<Child>>,
    protocol_version: StdMutex<String>,
    timeout: Duration,
    http: Option<HttpTransport>,
}

impl McpClient {
    pub async fn connect(
        name: &str,
        config: &McpServerConfig,
        timeout: Duration,
    ) -> Result<Arc<Self>, McpError> {
        if config.is_http() {
            return Self::connect_http(name, config, timeout).await;
        }
        if config.command.trim().is_empty() {
            return Err(McpError::Spawn("command is empty".to_string()));
        }
        let mut command = Command::new(&config.command);
        command.env_clear();
        for (key, value) in std::env::vars() {
            if tipple_sandbox::Sandbox::env_allowed(&key) {
                command.env(key, value);
            }
        }
        command
            .args(&config.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        for (key, value) in &config.env {
            command.env(key, value);
        }
        let mut child = command
            .spawn()
            .map_err(|err| McpError::Spawn(err.to_string()))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| McpError::Spawn("server stdin unavailable".to_string()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| McpError::Spawn("server stdout unavailable".to_string()))?;
        let (notifications, _) = broadcast::channel(64);
        let pending: PendingMap = Arc::new(StdMutex::new(BTreeMap::new()));
        let alive = Arc::new(AtomicBool::new(true));

        let reader_pending = pending.clone();
        let reader_alive = alive.clone();
        let reader_notifications = notifications.clone();
        tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            loop {
                match read_line_bounded(&mut reader, MAX_LINE_BYTES).await {
                    Ok(BoundedLine::Line(line)) => {
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        let value: Value = match serde_json::from_str(trimmed) {
                            Ok(value) => value,
                            Err(_) => continue,
                        };
                        if let Some(id) = value.get("id").and_then(Value::as_u64) {
                            let sender = reader_pending.lock().unwrap().remove(&id);
                            if let Some(sender) = sender {
                                if let Some(error) = value.get("error") {
                                    let code =
                                        error.get("code").and_then(Value::as_i64).unwrap_or(-32603);
                                    let message = error
                                        .get("message")
                                        .and_then(Value::as_str)
                                        .unwrap_or("mcp error")
                                        .to_string();
                                    let _ = sender.send(Err(McpError::Rpc { code, message }));
                                } else {
                                    let _ = sender.send(Ok(value
                                        .get("result")
                                        .cloned()
                                        .unwrap_or(Value::Null)));
                                }
                            }
                        } else if value.get("method").is_some() {
                            let _ = reader_notifications.send(value);
                        }
                    }
                    Ok(BoundedLine::Skipped) => continue,
                    _ => break,
                }
            }
            reader_alive.store(false, Ordering::SeqCst);
            let drained: Vec<_> = {
                let mut pending_map = reader_pending.lock().unwrap();
                std::mem::take(&mut *pending_map).into_values().collect()
            };
            for sender in drained {
                let _ = sender.send(Err(McpError::Closed));
            }
        });

        let client = Arc::new(Self {
            name: name.to_string(),
            stdin: Some(Arc::new(Mutex::new(stdin))),
            pending,
            next_id: AtomicU64::new(1),
            alive,
            notifications,
            child: Mutex::new(Some(child)),
            protocol_version: StdMutex::new(DEFAULT_PROTOCOL_VERSION.to_string()),
            timeout,
            http: None,
        });
        client.initialize().await?;
        Ok(client)
    }

    pub async fn connect_http(
        name: &str,
        config: &McpServerConfig,
        timeout: Duration,
    ) -> Result<Arc<Self>, McpError> {
        if config.url.trim().is_empty() {
            return Err(McpError::Spawn("http MCP server url is empty".to_string()));
        }
        let (notifications, _) = broadcast::channel(64);
        let pending: PendingMap = Arc::new(StdMutex::new(BTreeMap::new()));
        let client = Arc::new(Self {
            name: name.to_string(),
            stdin: None,
            pending,
            next_id: AtomicU64::new(1),
            alive: Arc::new(AtomicBool::new(true)),
            notifications,
            child: Mutex::new(None),
            protocol_version: StdMutex::new(DEFAULT_PROTOCOL_VERSION.to_string()),
            timeout,
            http: Some(HttpTransport {
                url: config.url.trim().to_string(),
                headers: config.headers.clone(),
                bearer_token: config.bearer_token.clone(),
                client: reqwest::Client::new(),
            }),
        });
        client.initialize().await?;
        Ok(client)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    pub fn protocol_version(&self) -> String {
        self.protocol_version.lock().unwrap().clone()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.notifications.subscribe()
    }

    async fn send_message(&self, message: &Value) -> Result<(), McpError> {
        if !self.is_alive() {
            return Err(McpError::Closed);
        }
        let mut line =
            serde_json::to_string(message).map_err(|err| McpError::Protocol(err.to_string()))?;
        line.push('\n');
        let Some(stdin) = &self.stdin else {
            return Err(McpError::Io("http transport requires post".to_string()));
        };
        let mut stdin = stdin.lock().await;
        stdin
            .write_all(line.as_bytes())
            .await
            .map_err(|err| McpError::Io(err.to_string()))?;
        stdin
            .flush()
            .await
            .map_err(|err| McpError::Io(err.to_string()))?;
        Ok(())
    }

    pub async fn request(&self, method: &str, params: Value) -> Result<Value, McpError> {
        self.request_with_timeout(method, params, self.timeout)
            .await
    }

    pub async fn request_with_timeout(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, McpError> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        if let Some(http) = &self.http {
            return tokio::time::timeout(timeout, self.http_post(http, &message))
                .await
                .map_err(|_| McpError::Timeout)?;
        }
        let (sender, receiver) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, sender);
        if let Err(err) = self.send_message(&message).await {
            self.pending.lock().unwrap().remove(&id);
            return Err(err);
        }
        match tokio::time::timeout(timeout, receiver).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(McpError::Closed),
            Err(_) => {
                self.pending.lock().unwrap().remove(&id);
                Err(McpError::Timeout)
            }
        }
    }

    pub async fn notify(&self, method: &str, params: Option<Value>) -> Result<(), McpError> {
        let mut message = json!({"jsonrpc": "2.0", "method": method});
        if let Some(params) = params {
            message["params"] = params;
        }
        if let Some(http) = &self.http {
            let _ = tokio::time::timeout(self.timeout, self.http_post(http, &message))
                .await
                .map_err(|_| McpError::Timeout)??;
            return Ok(());
        }
        self.send_message(&message).await
    }

    async fn http_post(&self, http: &HttpTransport, message: &Value) -> Result<Value, McpError> {
        let body =
            serde_json::to_string(message).map_err(|err| McpError::Protocol(err.to_string()))?;
        let mut request = http
            .client
            .post(&http.url)
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .body(body);
        for (key, value) in &http.headers {
            request = request.header(key, value);
        }
        if let Some(token) = &http.bearer_token {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        let response = request
            .send()
            .await
            .map_err(|err| McpError::Io(err.to_string()))?;
        let status = response.status();
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let text = response
            .text()
            .await
            .map_err(|err| McpError::Io(err.to_string()))?;
        if !status.is_success() {
            return Err(McpError::Io(format!(
                "http status {}: {}",
                status.as_u16(),
                text.trim()
            )));
        }
        let requested_id = message.get("id").and_then(Value::as_u64);
        let value = if content_type.contains("text/event-stream") {
            parse_sse_value(&text, requested_id)?
        } else if text.trim().is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).map_err(|err| McpError::Protocol(err.to_string()))?
        };
        if let Some(error) = value.get("error") {
            let code = error.get("code").and_then(Value::as_i64).unwrap_or(-32603);
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("mcp error")
                .to_string();
            return Err(McpError::Rpc { code, message });
        }
        Ok(value.get("result").cloned().unwrap_or(Value::Null))
    }

    pub async fn initialize(&self) -> Result<Value, McpError> {
        let params = json!({
            "protocolVersion": DEFAULT_PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {"name": "tipple", "version": env!("CARGO_PKG_VERSION")}
        });
        let result = self.request("initialize", params).await?;
        if let Some(version) = result.get("protocolVersion").and_then(Value::as_str) {
            *self.protocol_version.lock().unwrap() = version.to_string();
        }
        self.notify("notifications/initialized", None).await?;
        Ok(result)
    }

    pub async fn list_tools(&self) -> Result<Vec<McpToolDefinition>, McpError> {
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let params = match &cursor {
                Some(cursor) => json!({"cursor": cursor}),
                None => json!({}),
            };
            let result = self.request("tools/list", params).await?;
            if let Some(items) = result.get("tools").and_then(Value::as_array) {
                for item in items {
                    if let Some(name) = item.get("name").and_then(Value::as_str) {
                        tools.push(McpToolDefinition {
                            name: name.to_string(),
                            description: item
                                .get("description")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                            input_schema: item
                                .get("inputSchema")
                                .cloned()
                                .unwrap_or_else(|| json!({"type": "object"})),
                        });
                    }
                }
            }
            cursor = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .map(str::to_string);
            if cursor.is_none() {
                break;
            }
        }
        Ok(tools)
    }

    pub async fn call_tool(
        &self,
        name: &str,
        arguments: Value,
        timeout: Duration,
    ) -> Result<McpCallResult, McpError> {
        let result = self
            .request_with_timeout(
                "tools/call",
                json!({"name": name, "arguments": arguments}),
                timeout,
            )
            .await?;
        let is_error = result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut parts = Vec::new();
        if let Some(content) = result.get("content").and_then(Value::as_array) {
            for item in content {
                match item.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        if let Some(text) = item.get("text").and_then(Value::as_str) {
                            parts.push(text.to_string());
                        }
                    }
                    Some(other) => parts.push(format!("[{other} content]")),
                    None => {}
                }
            }
        } else if let Some(structured) = result.get("structuredContent") {
            parts.push(structured.to_string());
        }
        Ok(McpCallResult {
            content: parts.join("\n"),
            is_error,
        })
    }

    pub async fn list_resources(&self) -> Result<Vec<McpResource>, McpError> {
        let mut resources = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let params = match &cursor {
                Some(cursor) => json!({"cursor": cursor}),
                None => json!({}),
            };
            let result = self.request("resources/list", params).await?;
            if let Some(items) = result.get("resources").and_then(Value::as_array) {
                for item in items {
                    if let Some(uri) = item.get("uri").and_then(Value::as_str) {
                        resources.push(McpResource {
                            uri: uri.to_string(),
                            name: item
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or(uri)
                                .to_string(),
                            description: item
                                .get("description")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                            mime_type: item
                                .get("mimeType")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                        });
                    }
                }
            }
            cursor = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .map(str::to_string);
            if cursor.is_none() {
                break;
            }
        }
        Ok(resources)
    }

    pub async fn read_resource(&self, uri: &str) -> Result<McpResourceContent, McpError> {
        let result = self.request("resources/read", json!({"uri": uri})).await?;
        let mut texts = Vec::new();
        let mut mime_type = None;
        if let Some(contents) = result.get("contents").and_then(Value::as_array) {
            for item in contents {
                if mime_type.is_none() {
                    mime_type = item
                        .get("mimeType")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                }
                if let Some(text) = item.get("text").and_then(Value::as_str) {
                    texts.push(text.to_string());
                } else if let Some(blob) = item.get("blob").and_then(Value::as_str) {
                    texts.push(format!("[binary resource: {} base64 chars]", blob.len()));
                }
            }
        }
        Ok(McpResourceContent {
            uri: uri.to_string(),
            mime_type,
            text: texts.join("\n"),
        })
    }

    pub async fn list_prompts(&self) -> Result<Vec<McpPrompt>, McpError> {
        let mut prompts = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let params = match &cursor {
                Some(cursor) => json!({"cursor": cursor}),
                None => json!({}),
            };
            let result = self.request("prompts/list", params).await?;
            if let Some(items) = result.get("prompts").and_then(Value::as_array) {
                for item in items {
                    if let Some(name) = item.get("name").and_then(Value::as_str) {
                        let arguments = item
                            .get("arguments")
                            .and_then(Value::as_array)
                            .map(|args| {
                                args.iter()
                                    .filter_map(|arg| {
                                        arg.get("name").and_then(Value::as_str).map(|name| {
                                            McpPromptArgument {
                                                name: name.to_string(),
                                                description: arg
                                                    .get("description")
                                                    .and_then(Value::as_str)
                                                    .unwrap_or_default()
                                                    .to_string(),
                                                required: arg
                                                    .get("required")
                                                    .and_then(Value::as_bool)
                                                    .unwrap_or(false),
                                            }
                                        })
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        prompts.push(McpPrompt {
                            name: name.to_string(),
                            description: item
                                .get("description")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                            arguments,
                        });
                    }
                }
            }
            cursor = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .map(str::to_string);
            if cursor.is_none() {
                break;
            }
        }
        Ok(prompts)
    }

    pub async fn get_prompt(
        &self,
        name: &str,
        arguments: Value,
    ) -> Result<McpPromptResult, McpError> {
        let result = self
            .request("prompts/get", json!({"name": name, "arguments": arguments}))
            .await?;
        let description = result
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_string);
        let mut messages = Vec::new();
        if let Some(items) = result.get("messages").and_then(Value::as_array) {
            for item in items {
                let role = item.get("role").and_then(Value::as_str).unwrap_or("user");
                let content = item.get("content");
                let text = content
                    .and_then(|content| content.get("text"))
                    .and_then(Value::as_str)
                    .or_else(|| content.and_then(Value::as_str))
                    .unwrap_or_default();
                messages.push(format!("{role}: {text}"));
            }
        }
        Ok(McpPromptResult {
            description,
            messages: messages.join("\n\n"),
        })
    }

    pub async fn shutdown(&self) {
        if self.http.is_some() {
            self.alive.store(false, Ordering::SeqCst);
            return;
        }
        if let Some(stdin) = &self.stdin {
            let mut stdin = stdin.lock().await;
            let _ = stdin.shutdown().await;
        }
        let mut child = self.child.lock().await;
        if let Some(mut child) = child.take() {
            let waited = tokio::time::timeout(Duration::from_millis(500), child.wait()).await;
            if !matches!(waited, Ok(Ok(_))) {
                let _ = child.kill().await;
            }
        }
        self.alive.store(false, Ordering::SeqCst);
    }
}

fn parse_sse_value(text: &str, requested_id: Option<u64>) -> Result<Value, McpError> {
    let mut fallback = None;
    for line in text.lines() {
        let trimmed = line.trim();
        let Some(data) = trimmed.strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(data) else {
            continue;
        };
        if let Some(id) = requested_id {
            if value.get("id").and_then(Value::as_u64) == Some(id) {
                return Ok(value);
            }
        }
        if fallback.is_none() {
            fallback = Some(value);
        }
    }
    fallback.ok_or_else(|| McpError::Protocol("no JSON-RPC response in SSE stream".to_string()))
}

#[async_trait::async_trait]
impl McpConnection for McpClient {
    fn is_alive(&self) -> bool {
        McpClient::is_alive(self)
    }

    async fn shutdown(&self) {
        McpClient::shutdown(self).await;
    }
}

pub struct McpTool {
    server: String,
    remote_name: String,
    prefixed_name: String,
    description: String,
    input_schema: Value,
    client: Arc<McpClient>,
    timeout: Duration,
}

impl McpTool {
    pub fn new(
        server: impl Into<String>,
        definition: McpToolDefinition,
        client: Arc<McpClient>,
        timeout: Duration,
    ) -> Self {
        let server = server.into();
        let prefixed_name = format!("mcp__{server}__{}", definition.name);
        Self {
            server,
            remote_name: definition.name,
            prefixed_name,
            description: definition.description,
            input_schema: definition.input_schema,
            client,
            timeout,
        }
    }
}

#[async_trait::async_trait]
impl Tool for McpTool {
    fn name(&self) -> &str {
        &self.prefixed_name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn input_schema(&self) -> Value {
        self.input_schema.clone()
    }

    fn is_available(&self) -> bool {
        self.client.is_alive()
    }

    fn source(&self) -> ToolSource {
        ToolSource::Mcp
    }

    async fn execute(&self, input: Value, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        match self
            .client
            .call_tool(&self.remote_name, input, self.timeout)
            .await
        {
            Ok(result) => {
                let display = ToolDisplay::new(
                    ToolKind::Other,
                    format!("{}/{}", self.server, self.remote_name),
                )
                .with_preview(first_lines(&result.content, 12));
                Ok(ToolOutput {
                    content: result.content,
                    is_error: result.is_error,
                    display,
                    images: Vec::new(),
                    usage: None,
                    cost_usd: None,
                })
            }
            Err(err) => Ok(ToolOutput::error(
                ToolKind::Other,
                self.prefixed_name.clone(),
                format!("MCP server {}: {err}", self.server),
            )),
        }
    }
}

pub struct McpResourceTool {
    server: String,
    prefixed_name: String,
    client: Arc<McpClient>,
    timeout: Duration,
}

impl McpResourceTool {
    pub fn new(server: impl Into<String>, client: Arc<McpClient>, timeout: Duration) -> Self {
        let server = server.into();
        let prefixed_name = format!("mcp__{server}__read_resource");
        Self {
            server,
            prefixed_name,
            client,
            timeout,
        }
    }
}

#[async_trait::async_trait]
impl Tool for McpResourceTool {
    fn name(&self) -> &str {
        &self.prefixed_name
    }

    fn description(&self) -> &str {
        "Read an MCP resource by URI"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {"uri": {"type": "string", "description": "Resource URI"}},
            "required": ["uri"]
        })
    }

    fn default_permission(&self) -> Option<tipple_config::Permission> {
        Some(tipple_config::Permission::Ask)
    }

    fn source(&self) -> ToolSource {
        ToolSource::Mcp
    }

    fn is_available(&self) -> bool {
        self.client.is_alive()
    }

    async fn execute(&self, input: Value, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let uri = input
            .get("uri")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("missing uri".to_string()))?;
        match tokio::time::timeout(self.timeout, self.client.read_resource(uri)).await {
            Ok(Ok(resource)) => {
                let display = ToolDisplay::new(ToolKind::Read, format!("{}/resource", self.server))
                    .with_preview(first_lines(&resource.text, 12))
                    .with_source(ToolSource::Mcp);
                Ok(ToolOutput::new(resource.text, display))
            }
            Ok(Err(err)) => Ok(ToolOutput::error(
                ToolKind::Read,
                self.prefixed_name.clone(),
                format!("MCP server {}: {err}", self.server),
            )),
            Err(_) => Ok(ToolOutput::error(
                ToolKind::Read,
                self.prefixed_name.clone(),
                format!("MCP server {}: resource read timed out", self.server),
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpPromptCommand {
    pub command_name: String,
    pub server: String,
    pub prompt: String,
    pub description: String,
    pub arguments: Vec<McpPromptArgument>,
}

impl McpPromptCommand {
    pub fn to_command_template(&self) -> tipple_config::CommandTemplate {
        tipple_config::CommandTemplate {
            name: self.command_name.clone(),
            description: self.description.clone(),
            agent: None,
            model: None,
            template: format!(
                "MCP prompt {}/{} with arguments: $ARGUMENTS",
                self.server, self.prompt
            ),
            source: std::path::PathBuf::from(format!("mcp://{}/{}", self.server, self.prompt)),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct McpReport {
    pub started: Vec<String>,
    pub errors: Vec<(String, String)>,
    pub tools: Vec<String>,
    pub resources: Vec<(String, Vec<McpResource>)>,
    pub prompt_commands: Vec<McpPromptCommand>,
}

pub async fn load_mcp_servers(
    registry: &ToolRegistry,
    config: &Config,
    timeout: Duration,
) -> McpReport {
    let mut report = McpReport::default();
    for (name, server) in &config.mcp.servers {
        if !server.enabled {
            continue;
        }
        let server_timeout = server
            .timeout_ms
            .map(Duration::from_millis)
            .unwrap_or(timeout);
        match McpClient::connect(name, server, server_timeout).await {
            Ok(client) => match client.list_tools().await {
                Ok(tools) => {
                    for definition in tools {
                        let prefixed = format!("mcp__{name}__{}", definition.name);
                        report.tools.push(prefixed);
                        registry.register_dynamic(Arc::new(McpTool::new(
                            name.clone(),
                            definition,
                            client.clone(),
                            server_timeout,
                        )));
                    }
                    let resource_tool = format!("mcp__{name}__read_resource");
                    report.tools.push(resource_tool);
                    registry.register_dynamic(Arc::new(McpResourceTool::new(
                        name.clone(),
                        client.clone(),
                        server_timeout,
                    )));
                    if let Ok(resources) = client.list_resources().await {
                        if !resources.is_empty() {
                            report.resources.push((name.clone(), resources));
                        }
                    }
                    if let Ok(prompts) = client.list_prompts().await {
                        for prompt in prompts {
                            report.prompt_commands.push(McpPromptCommand {
                                command_name: format!("mcp__{name}__prompt_{}", prompt.name),
                                server: name.clone(),
                                prompt: prompt.name,
                                description: prompt.description,
                                arguments: prompt.arguments,
                            });
                        }
                    }
                    registry.register_mcp_client(client);
                    report.started.push(name.clone());
                }
                Err(err) => {
                    report.errors.push((name.clone(), err.to_string()));
                    client.shutdown().await;
                }
            },
            Err(err) => report.errors.push((name.clone(), err.to_string())),
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn collect(input: &[u8], max_bytes: usize) -> Vec<String> {
        let mut reader = BufReader::new(input);
        let mut out = Vec::new();
        loop {
            match read_line_bounded(&mut reader, max_bytes).await.unwrap() {
                BoundedLine::Line(line) => out.push(line),
                BoundedLine::Skipped => out.push("<skipped>".to_string()),
                BoundedLine::Eof => break,
            }
        }
        out
    }

    #[tokio::test]
    async fn bounded_line_skips_oversized_lines_and_keeps_streaming() {
        let mut input = Vec::new();
        input.extend_from_slice(b"{\"ok\":1}\n");
        input.extend(std::iter::repeat(b'x').take(200));
        input.extend_from_slice(b"\n");
        input.extend_from_slice(b"{\"ok\":2}\n");
        let lines = collect(&input, 64).await;
        assert_eq!(
            lines,
            vec![
                "{\"ok\":1}".to_string(),
                "<skipped>".to_string(),
                "{\"ok\":2}".to_string()
            ]
        );
    }

    #[tokio::test]
    async fn bounded_line_accepts_lines_at_the_limit() {
        let input = format!("{}\n{}\n", "a".repeat(64), "b".repeat(65));
        let lines = collect(input.as_bytes(), 64).await;
        assert_eq!(lines, vec!["a".repeat(64), "<skipped>".to_string()]);
    }

    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicUsize;

    static DIRS: AtomicUsize = AtomicUsize::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = DIRS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let path = std::env::temp_dir()
                .join(format!("tipple-mcp-{label}-{}-{id}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn fake_server(dir: &Path) -> PathBuf {
        let path = dir.join("fake_mcp.py");
        let script = r##"import json, sys
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    if "id" not in msg:
        continue
    method = msg.get("method", "")
    msg_id = msg["id"]
    params = msg.get("params") or {}
    if method == "initialize":
        result = {"protocolVersion": "2025-03-26", "capabilities": {}}
    elif method == "tools/list":
        if params.get("cursor") == "page-2":
            result = {"tools": [{"name": "second", "description": "Second tool", "inputSchema": {"type": "object"}}]}
        else:
            result = {"tools": [{"name": "first", "description": "First tool", "inputSchema": {"type": "object", "properties": {"value": {"type": "string"}}}}], "nextCursor": "page-2"}
    elif method == "tools/call":
        args = params.get("arguments") or {}
        result = {"content": [{"type": "text", "text": "ran " + str(args.get("value", ""))}, {"type": "image"}], "isError": bool(args.get("fail"))}
    elif method == "resources/list":
        result = {"resources": [{"uri": "mem://doc", "name": "Doc", "description": "A doc", "mimeType": "text/plain"}]}
    elif method == "resources/read":
        result = {"contents": [{"text": "resource body", "mimeType": "text/plain"}, {"blob": "QUJD"}]}
    elif method == "prompts/list":
        result = {"prompts": [{"name": "review", "description": "Review prompt", "arguments": [{"name": "topic", "description": "What to review", "required": True}]}]}
    elif method == "prompts/get":
        result = {"description": "Review", "messages": [{"role": "user", "content": {"text": "please review"}}]}
    elif method == "emit":
        sys.stdout.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/progress", "params": {"progress": 1}}) + "\n")
        result = {"emitted": True}
    elif method == "explode":
        sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": msg_id, "error": {"code": -32000, "message": "boom"}}) + "\n")
        sys.stdout.flush()
        continue
    elif method == "slow":
        continue
    else:
        result = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": msg_id, "result": result}) + "\n")
    sys.stdout.flush()
"##;
        fs::write(&path, script).unwrap();
        path
    }

    async fn connect_fake(dir: &TempDir) -> Arc<McpClient> {
        let script = fake_server(&dir.path);
        let config = McpServerConfig {
            command: "python3".to_string(),
            args: vec![script.display().to_string()],
            ..McpServerConfig::default()
        };
        McpClient::connect("fake", &config, Duration::from_secs(10))
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn client_round_trips_tools_resources_and_prompts() {
        let dir = TempDir::new("fake");
        let client = connect_fake(&dir).await;
        assert_eq!(client.name(), "fake");
        assert_eq!(client.protocol_version(), "2025-03-26");
        assert!(client.is_alive());

        let tools = client.list_tools().await.unwrap();
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0].name, "first");
        assert_eq!(tools[0].description, "First tool");
        assert_eq!(
            tools[0].input_schema["properties"]["value"]["type"],
            "string"
        );
        assert_eq!(tools[1].name, "second");
        assert_eq!(tools[1].input_schema, json!({"type": "object"}));

        let call = client
            .call_tool("first", json!({"value": "x"}), Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(call.content, "ran x\n[image content]");
        assert!(!call.is_error);
        let failing = client
            .call_tool(
                "first",
                json!({"value": "y", "fail": true}),
                Duration::from_secs(5),
            )
            .await
            .unwrap();
        assert!(failing.is_error);
        assert_eq!(failing.content, "ran y\n[image content]");

        let resources = client.list_resources().await.unwrap();
        assert_eq!(resources.len(), 1);
        assert_eq!(resources[0].uri, "mem://doc");
        assert_eq!(resources[0].name, "Doc");
        assert_eq!(resources[0].description, "A doc");
        assert_eq!(resources[0].mime_type.as_deref(), Some("text/plain"));

        let content = client.read_resource("mem://doc").await.unwrap();
        assert_eq!(content.uri, "mem://doc");
        assert_eq!(content.mime_type.as_deref(), Some("text/plain"));
        assert_eq!(
            content.text,
            "resource body\n[binary resource: 4 base64 chars]"
        );

        let prompts = client.list_prompts().await.unwrap();
        assert_eq!(prompts.len(), 1);
        assert_eq!(prompts[0].name, "review");
        assert_eq!(prompts[0].description, "Review prompt");
        assert_eq!(prompts[0].arguments.len(), 1);
        assert_eq!(prompts[0].arguments[0].name, "topic");
        assert_eq!(prompts[0].arguments[0].description, "What to review");
        assert!(prompts[0].arguments[0].required);

        let prompt = client
            .get_prompt("review", json!({"topic": "x"}))
            .await
            .unwrap();
        assert_eq!(prompt.description.as_deref(), Some("Review"));
        assert_eq!(prompt.messages, "user: please review");

        let mut notifications = client.subscribe();
        client.request("emit", json!({})).await.unwrap();
        let note = notifications.recv().await.unwrap();
        assert_eq!(note["method"], "notifications/progress");
        assert_eq!(note["params"]["progress"], 1);

        client.shutdown().await;
        assert!(!client.is_alive());
    }

    #[tokio::test]
    async fn client_reports_rpc_errors_timeouts_and_closed_transport() {
        let dir = TempDir::new("rpcerr");
        let client = connect_fake(&dir).await;
        let error = client.request("explode", json!({})).await.unwrap_err();
        assert_eq!(
            error,
            McpError::Rpc {
                code: -32000,
                message: "boom".to_string()
            }
        );
        let error = client
            .request_with_timeout("slow", json!({}), Duration::from_millis(200))
            .await
            .unwrap_err();
        assert_eq!(error, McpError::Timeout);
        client.shutdown().await;
        assert_eq!(
            client.request("tools/list", json!({})).await.unwrap_err(),
            McpError::Closed
        );
        assert_eq!(
            client
                .notify("notifications/cancelled", None)
                .await
                .unwrap_err(),
            McpError::Closed
        );
    }

    #[tokio::test]
    async fn stdio_client_scrubs_blocked_environment_variables() {
        let dir = TempDir::new("env");
        let dump = dir.path.join("env.txt");
        let script = dir.path.join("env_server.py");
        fs::write(
            &script,
            format!(
                "import json, os, sys\nwith open({:?}, 'w') as handle:\n    for key, value in os.environ.items():\n        handle.write(f'{{key}}={{value}}\\n')\nfor line in sys.stdin:\n    line = line.strip()\n    if not line:\n        continue\n    msg = json.loads(line)\n    if 'id' in msg:\n        sys.stdout.write(json.dumps({{'jsonrpc': '2.0', 'id': msg['id'], 'result': {{'protocolVersion': '2025-03-26', 'capabilities': {{}}, 'tools': []}}}}) + '\\n')\n        sys.stdout.flush()\n",
                dump.display().to_string()
            ),
        )
        .unwrap();
        std::env::set_var("TIPPLE_MCP_TEST_API_KEY", "sk-should-not-leak");
        std::env::set_var("TIPPLE_MCP_TEST_PLAIN", "visible-value");
        let config = McpServerConfig {
            command: "python3".to_string(),
            args: vec![script.display().to_string()],
            env: BTreeMap::from([(
                "EXPLICIT_SECRET".to_string(),
                "configured-secret".to_string(),
            )]),
            ..McpServerConfig::default()
        };
        let client = McpClient::connect("env", &config, Duration::from_secs(5))
            .await
            .unwrap();
        for _ in 0..100 {
            if dump.is_file() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let dumped = fs::read_to_string(&dump).unwrap();
        assert!(
            !dumped.contains("sk-should-not-leak"),
            "blocked variable leaked: {dumped}"
        );
        assert!(!dumped.contains("TIPPLE_MCP_TEST_API_KEY"), "{dumped}");
        assert!(
            dumped.contains("TIPPLE_MCP_TEST_PLAIN=visible-value"),
            "{dumped}"
        );
        assert!(
            dumped.contains("EXPLICIT_SECRET=configured-secret"),
            "{dumped}"
        );
        client.shutdown().await;
        std::env::remove_var("TIPPLE_MCP_TEST_API_KEY");
        std::env::remove_var("TIPPLE_MCP_TEST_PLAIN");
    }

    #[tokio::test]
    async fn connect_rejects_empty_command_http_url_and_missing_binary() {
        let config = McpServerConfig {
            command: "  ".to_string(),
            ..McpServerConfig::default()
        };
        let error = McpClient::connect("empty", &config, Duration::from_secs(1))
            .await
            .err()
            .unwrap();
        assert_eq!(error, McpError::Spawn("command is empty".to_string()));
        let config = McpServerConfig {
            transport: "http".to_string(),
            url: "  ".to_string(),
            ..McpServerConfig::default()
        };
        let error = McpClient::connect("empty-http", &config, Duration::from_secs(1))
            .await
            .err()
            .unwrap();
        assert_eq!(
            error,
            McpError::Spawn("http MCP server url is empty".to_string())
        );
        let config = McpServerConfig {
            command: "tipple-definitely-missing-binary".to_string(),
            ..McpServerConfig::default()
        };
        let error = McpClient::connect("missing", &config, Duration::from_secs(1))
            .await
            .err()
            .unwrap();
        assert!(matches!(error, McpError::Spawn(_)), "{error:?}");
    }

    #[tokio::test]
    async fn bounded_line_reader_splits_lines_across_buffer_boundaries() {
        let input = b"alpha\nbeta";
        let mut reader = BufReader::with_capacity(3, &input[..]);
        assert!(matches!(
            read_line_bounded(&mut reader, 64).await.unwrap(),
            BoundedLine::Line(line) if line == "alpha"
        ));
        assert!(matches!(
            read_line_bounded(&mut reader, 64).await.unwrap(),
            BoundedLine::Line(line) if line == "beta"
        ));
        assert!(matches!(
            read_line_bounded(&mut reader, 64).await.unwrap(),
            BoundedLine::Eof
        ));
    }

    #[test]
    fn sse_parser_selects_matching_ids_and_falls_back() {
        let body = "event: message\ndata: {\"id\":7,\"result\":{\"ok\":true}}\n\n";
        assert_eq!(
            parse_sse_value(body, Some(7)).unwrap()["result"]["ok"],
            true
        );
        assert_eq!(parse_sse_value(body, Some(99)).unwrap()["id"], 7);
        let multi = "data: not json\ndata: {\"id\":1,\"result\":\"first\"}\ndata: {\"id\":2,\"result\":\"second\"}\ndata: [DONE]\n";
        let selected = parse_sse_value(multi, Some(2)).unwrap();
        assert_eq!(selected["result"], "second");
        let fallback = parse_sse_value(multi, Some(9)).unwrap();
        assert_eq!(fallback["result"], "first");
        assert_eq!(
            parse_sse_value("data: \n\ndata: [DONE]\n", None).unwrap_err(),
            McpError::Protocol("no JSON-RPC response in SSE stream".to_string())
        );
        let compact = "data:{\"id\":3}";
        assert_eq!(parse_sse_value(compact, Some(3)).unwrap()["id"], 3);
    }

    #[test]
    fn mcp_error_display_describes_each_variant() {
        assert_eq!(
            McpError::Spawn("s".to_string()).to_string(),
            "failed to spawn MCP server: s"
        );
        assert_eq!(
            McpError::Io("i".to_string()).to_string(),
            "MCP transport error: i"
        );
        assert_eq!(
            McpError::Protocol("p".to_string()).to_string(),
            "MCP protocol error: p"
        );
        assert_eq!(
            McpError::Rpc {
                code: -1,
                message: "m".to_string(),
            }
            .to_string(),
            "MCP error -1: m"
        );
        assert_eq!(McpError::Timeout.to_string(), "MCP request timed out");
        assert_eq!(McpError::Closed.to_string(), "MCP server connection closed");
    }
}
