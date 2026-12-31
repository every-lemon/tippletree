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
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use crate::util::first_lines;

pub const DEFAULT_PROTOCOL_VERSION: &str = "2025-06-18";
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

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

type PendingMap = Arc<StdMutex<BTreeMap<u64, oneshot::Sender<Result<Value, McpError>>>>>;

pub struct McpClient {
    name: String,
    stdin: Arc<Mutex<ChildStdin>>,
    pending: PendingMap,
    next_id: AtomicU64,
    alive: Arc<AtomicBool>,
    notifications: broadcast::Sender<Value>,
    child: Mutex<Option<Child>>,
    protocol_version: StdMutex<String>,
    timeout: Duration,
}

impl McpClient {
    pub async fn connect(
        name: &str,
        config: &McpServerConfig,
        timeout: Duration,
    ) -> Result<Arc<Self>, McpError> {
        if config.command.trim().is_empty() {
            return Err(McpError::Spawn("command is empty".to_string()));
        }
        let mut command = Command::new(&config.command);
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
            let mut lines = BufReader::new(stdout).lines();
            loop {
                match lines.next_line().await {
                    Ok(Some(line)) => {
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
                                    let _ = sender
                                        .send(Ok(value.get("result").cloned().unwrap_or(Value::Null)));
                                }
                            }
                        } else if value.get("method").is_some() {
                            let _ = reader_notifications.send(value);
                        }
                    }
                    _ => break,
                }
            }
            reader_alive.store(false, Ordering::SeqCst);
            let drained: Vec<_> = {
                let mut pending_map = reader_pending.lock().unwrap();
                std::mem::take(&mut *pending_map)
                    .into_values()
                    .collect()
            };
            for sender in drained {
                let _ = sender.send(Err(McpError::Closed));
            }
        });

        let client = Arc::new(Self {
            name: name.to_string(),
            stdin: Arc::new(Mutex::new(stdin)),
            pending,
            next_id: AtomicU64::new(1),
            alive,
            notifications,
            child: Mutex::new(Some(child)),
            protocol_version: StdMutex::new(DEFAULT_PROTOCOL_VERSION.to_string()),
            timeout,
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
        let mut line = serde_json::to_string(message)
            .map_err(|err| McpError::Protocol(err.to_string()))?;
        line.push('\n');
        let mut stdin = self.stdin.lock().await;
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
        self.request_with_timeout(method, params, self.timeout).await
    }

    pub async fn request_with_timeout(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, McpError> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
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
        self.send_message(&message).await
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

    pub async fn shutdown(&self) {
        {
            let mut stdin = self.stdin.lock().await;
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

#[derive(Debug, Clone, Default)]
pub struct McpReport {
    pub started: Vec<String>,
    pub errors: Vec<(String, String)>,
    pub tools: Vec<String>,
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
        match McpClient::connect(name, server, timeout).await {
            Ok(client) => match client.list_tools().await {
                Ok(tools) => {
                    for definition in tools {
                        let prefixed = format!("mcp__{name}__{}", definition.name);
                        report.tools.push(prefixed);
                        registry.register_dynamic(Arc::new(McpTool::new(
                            name.clone(),
                            definition,
                            client.clone(),
                            timeout,
                        )));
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
