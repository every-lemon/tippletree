use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tipple_config::workspace::{ensure_workspace_role, WorkspaceRole};
use tipple_config::{AgentLoader, Config, Permission};
use tipple_loop::{AgentEvent, AgentLoop, Cancellation, LoopConfig, LoopOutcome, SubagentType};
use tipple_provider::{Message, Provider, ProviderError, ProviderRegistry};
use tipple_session::{Session, SessionStore};
use tipple_tools::review::{ChangeReviewer, PendingChange, ReviewResponse};
use tipple_tools::{
    permission_for_config, Tool, ToolContext, ToolError, ToolKind, ToolOutput, ToolRegistry,
};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

pub mod approvals;
pub mod framing;
pub mod live;
pub mod tokens;
pub mod web;

pub type ProviderFactory =
    Arc<dyn Fn(&str, &str) -> Result<Arc<dyn Provider>, ProviderError> + Send + Sync>;

pub type ConfigReloadHandler = Arc<dyn Fn(&Config) + Send + Sync>;

#[derive(Clone, Debug)]
pub struct LiveOptions {
    pub transport: String,
    pub url: Option<String>,
    pub token: Option<String>,
}

impl Default for LiveOptions {
    fn default() -> Self {
        Self {
            transport: "stdio".to_string(),
            url: None,
            token: None,
        }
    }
}

#[derive(Clone)]
pub struct ServeOptions {
    pub config: Config,
    pub session_store: SessionStore,
    pub provider_factory: ProviderFactory,
    pub default_agent: Option<String>,
    pub jobs: tipple_jobs::JobRegistry,
    pub live: LiveOptions,
    pub on_config_reload: Option<ConfigReloadHandler>,
    pub task_store: Option<std::path::PathBuf>,
    pub token_store: Option<std::path::PathBuf>,
}

impl ServeOptions {
    pub fn from_environment() -> Self {
        let config = tipple_config::load().unwrap_or_default();
        let session_store = SessionStore::from_paths(&tipple_config::paths());
        Self::with_config_and_store(config, session_store)
    }

    pub fn with_config_and_store(config: Config, session_store: SessionStore) -> Self {
        let registry = ProviderRegistry::from_config(&config);
        let provider_factory =
            Arc::new(move |provider: &str, _model: &str| registry.resolve(provider));
        Self {
            config,
            session_store,
            provider_factory,
            default_agent: None,
            jobs: tipple_jobs::JobRegistry::from_env(),
            live: LiveOptions::default(),
            on_config_reload: None,
            task_store: None,
            token_store: None,
        }
    }
}

pub async fn serve<R, W>(reader: R, writer: W) -> io::Result<()>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    serve_with(reader, writer, ServeOptions::from_environment()).await
}

pub async fn serve_with<R, W>(reader: R, writer: W, options: ServeOptions) -> io::Result<()>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (in_tx, mut in_rx) = mpsc::unbounded_channel::<String>();
    let reader_task = tokio::spawn(async move {
        let mut reader = tokio::io::BufReader::new(reader);
        loop {
            match framing::read_message(&mut reader).await {
                Ok(Some(message)) => {
                    if in_tx.send(message).is_err() {
                        break;
                    }
                }
                Ok(None) => break,
                Err(_) => break,
            }
        }
    });
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Value>();
    let writer_task = tokio::spawn(async move {
        let mut writer = writer;
        while let Some(message) = out_rx.recv().await {
            let line = match serde_json::to_string(&message) {
                Ok(line) => line,
                Err(_) => continue,
            };
            if writer.write_all(line.as_bytes()).await.is_err() {
                break;
            }
            if writer.write_all(b"\n").await.is_err() {
                break;
            }
            if writer.flush().await.is_err() {
                break;
            }
        }
    });

    let gate = Arc::new(ApprovalGate::new(out_tx.clone()));
    let review_gate = Arc::new(ReviewGate::new(out_tx.clone()));
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let watcher =
        tipple_config::ConfigWatcher::seeded(tipple_config::paths(), cwd, options.config.clone());
    let second_opinion_gate = Arc::new(SecondOpinionGate::new(out_tx.clone()));
    let live_options = options.live.clone();
    let mut server = Server {
        options,
        watcher,
        gate,
        review_gate,
        second_opinion_gate,
        live: live_options,
        attached: HashMap::new(),
        last_writer: HashMap::new(),
        out_tx,
        sessions: BTreeMap::new(),
        active: None,
        initialized: false,
        pending_request_id: None,
        last_jobs: None,
    };

    loop {
        if let Some(mut turn) = server.active.take() {
            tokio::select! {
                biased;
                incoming = in_rx.recv() => {
                    server.active = Some(turn);
                    match incoming {
                        Some(raw) => server.handle_incoming(&raw).await,
                        None => {
                            if let Some(active) = server.active.as_ref() {
                                active.cancel.cancel();
                            }
                            break;
                        }
                    }
                }
                event = turn.events.recv() => {
                    match event {
                        Some(event) => {
                            server.forward_event(&turn.session_id, event);
                            server.active = Some(turn);
                        }
                        None => {
                            let result = (&mut turn.handle).await;
                            server.finish_turn(turn, result);
                        }
                    }
                }
                result = &mut turn.handle => {
                    server.finish_turn(turn, result);
                }
            }
        } else {
            let jobs_active = server
                .options
                .jobs
                .list()
                .unwrap_or_default()
                .iter()
                .any(|record| record.status.is_running());
            tokio::select! {
                biased;
                incoming = in_rx.recv() => {
                    match incoming {
                        Some(raw) => server.handle_incoming(&raw).await,
                        None => break,
                    }
                }
                _ = tokio::time::sleep(std::time::Duration::from_millis(400)), if jobs_active => {
                    server.emit_jobs_update();
                }
            }
        }
    }
    reader_task.abort();
    for session_id in server.sessions.keys() {
        live::remove(session_id);
    }
    drop(server);
    let _ = writer_task.await;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ApprovalDecision {
    AllowOnce,
    AlwaysAllow,
    Deny,
}

#[derive(Clone)]
struct GateDecision {
    decision: ApprovalDecision,
    source: Option<String>,
}

struct ApprovalGate {
    next_id: AtomicU64,
    out_tx: mpsc::UnboundedSender<Value>,
    pending: Mutex<HashMap<String, oneshot::Sender<GateDecision>>>,
    always_allowed: Mutex<HashSet<String>>,
    batch_queue: Mutex<Vec<(String, String, Value)>>,
    batch_members: Mutex<HashMap<String, Vec<String>>>,
    batch_flushing: AtomicBool,
}

const APPROVAL_BATCH_DELAY_MS: u64 = 15;

impl ApprovalGate {
    fn new(out_tx: mpsc::UnboundedSender<Value>) -> Self {
        Self {
            next_id: AtomicU64::new(1),
            out_tx,
            pending: Mutex::new(HashMap::new()),
            always_allowed: Mutex::new(HashSet::new()),
            batch_queue: Mutex::new(Vec::new()),
            batch_members: Mutex::new(HashMap::new()),
            batch_flushing: AtomicBool::new(false),
        }
    }

    fn is_always_allowed(&self, tool: &str) -> bool {
        self.always_allowed.lock().unwrap().contains(tool)
    }

    fn allow_always(&self, tool: &str) {
        self.always_allowed.lock().unwrap().insert(tool.to_string());
    }

    async fn request(&self, tool: &str, input: &Value) -> GateDecision {
        let request_id = format!("perm-{}", self.next_id.fetch_add(1, Ordering::SeqCst));
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(request_id.clone(), tx);
        let should_flush = {
            let mut queue = self.batch_queue.lock().unwrap();
            queue.push((request_id.clone(), tool.to_string(), input.clone()));
            !self.batch_flushing.swap(true, Ordering::SeqCst)
        };
        if should_flush {
            tokio::time::sleep(std::time::Duration::from_millis(APPROVAL_BATCH_DELAY_MS)).await;
            let items = {
                let mut queue = self.batch_queue.lock().unwrap();
                let items = std::mem::take(&mut *queue);
                self.batch_flushing.store(false, Ordering::SeqCst);
                items
            };
            if items.len() == 1 {
                let (request_id, tool, input) = &items[0];
                let _ = self.out_tx.send(json!({
                    "jsonrpc": "2.0",
                    "id": request_id,
                    "method": "permission/request",
                    "params": {
                        "requestId": request_id,
                        "tool": tool,
                        "input": input
                    }
                }));
            } else if !items.is_empty() {
                let batch_id = format!("batch-{}", self.next_id.fetch_add(1, Ordering::SeqCst));
                let requests: Vec<Value> = items
                    .iter()
                    .map(|(request_id, tool, input)| {
                        json!({
                            "requestId": request_id,
                            "tool": tool,
                            "input": input
                        })
                    })
                    .collect();
                self.batch_members.lock().unwrap().insert(
                    batch_id.clone(),
                    items
                        .iter()
                        .map(|(request_id, _, _)| request_id.clone())
                        .collect(),
                );
                let _ = self.out_tx.send(json!({
                    "jsonrpc": "2.0",
                    "id": batch_id,
                    "method": "permission/batchRequest",
                    "params": {
                        "requestId": batch_id,
                        "requests": requests
                    }
                }));
            }
        }
        match rx.await {
            Ok(decision) => decision,
            Err(_) => GateDecision {
                decision: ApprovalDecision::Deny,
                source: None,
            },
        }
    }

    fn resolve(&self, response: &Value) {
        if let Some(decisions) = response
            .get("result")
            .and_then(|result| result.get("decisions"))
            .and_then(Value::as_object)
        {
            let batch_id = response.get("id").and_then(Value::as_str).unwrap_or("");
            let batch_members = self
                .batch_members
                .lock()
                .unwrap()
                .remove(batch_id)
                .unwrap_or_default();
            let source = response
                .get("source")
                .and_then(Value::as_str)
                .map(str::to_string);
            let mut pending = self.pending.lock().unwrap();
            for (request_id, value) in decisions {
                if let Some(tx) = pending.remove(request_id) {
                    let _ = tx.send(GateDecision {
                        decision: parse_decision(Some(value)),
                        source: source.clone(),
                    });
                }
            }
            for request_id in batch_members {
                if !decisions.contains_key(&request_id) {
                    if let Some(tx) = pending.remove(&request_id) {
                        let _ = tx.send(GateDecision {
                            decision: ApprovalDecision::Deny,
                            source: source.clone(),
                        });
                    }
                }
            }
            return;
        }
        let Some(id) = response.get("id").and_then(Value::as_str) else {
            return;
        };
        let decision = if response.get("error").is_some() {
            ApprovalDecision::Deny
        } else {
            parse_decision(response.get("result"))
        };
        let source = response
            .get("source")
            .and_then(Value::as_str)
            .map(str::to_string);
        if let Some(tx) = self.pending.lock().unwrap().remove(id) {
            let _ = tx.send(GateDecision { decision, source });
        }
    }
}

fn approval_source_note(source: Option<&str>) -> Option<&'static str> {
    match source {
        Some("phone") => Some("approval answered from phone"),
        Some("web") => Some("approval answered from the web client"),
        Some("timeout") => Some("approval expired and was denied"),
        _ => None,
    }
}

fn annotate_approval_source(
    output: Result<ToolOutput, ToolError>,
    source: Option<&str>,
) -> Result<ToolOutput, ToolError> {
    let mut output = output?;
    if let Some(note) = approval_source_note(source) {
        if !output.content.is_empty() {
            output.content.push('\n');
        }
        output.content.push_str(note);
    }
    Ok(output)
}

fn parse_decision(result: Option<&Value>) -> ApprovalDecision {
    let value = match result {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Object(map)) => map
            .get("decision")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        _ => String::new(),
    };
    match value.trim().to_ascii_lowercase().as_str() {
        "allow_once" | "allowonce" | "allow" => ApprovalDecision::AllowOnce,
        "always" | "always_allow" | "alwaysallow" | "allow_always" => ApprovalDecision::AlwaysAllow,
        _ => ApprovalDecision::Deny,
    }
}

struct GateConfirmer {
    gate: Arc<ApprovalGate>,
}

#[async_trait::async_trait]
impl tipple_safeguard::Confirmer for GateConfirmer {
    async fn confirm(
        &self,
        finding: &tipple_safeguard::Finding,
        surface: tipple_safeguard::Surface,
        tool: Option<&str>,
    ) -> bool {
        let decision = self
            .gate
            .request(
                tool.unwrap_or("safeguard"),
                &json!({
                    "safeguard": true,
                    "rule": finding.rule,
                    "category": finding.category.label(),
                    "reason": finding.reason,
                    "alternative": finding.alternative,
                    "surface": surface.label(),
                    "tool": tool
                }),
            )
            .await;
        matches!(
            decision.decision,
            ApprovalDecision::AllowOnce | ApprovalDecision::AlwaysAllow
        )
    }
}

struct GatedTool {
    inner: Arc<dyn Tool>,
    permission: Permission,
    gate: Arc<ApprovalGate>,
}

#[async_trait::async_trait]
impl Tool for GatedTool {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn description(&self) -> &str {
        self.inner.description()
    }

    fn input_schema(&self) -> Value {
        self.inner.input_schema()
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        match self.permission {
            Permission::Allow => self.inner.execute(input, ctx).await,
            Permission::Deny => Ok(ToolOutput::error(
                ToolKind::Other,
                self.inner.name().to_string(),
                format!("permission denied for tool {}", self.inner.name()),
            )),
            Permission::Ask if ctx.hook_allow => self.inner.execute(input, ctx).await,
            Permission::Ask => {
                if self.gate.is_always_allowed(self.inner.name()) {
                    return self.inner.execute(input, ctx).await;
                }
                let answer = self.gate.request(self.inner.name(), &input).await;
                let pattern =
                    tipple_tools::approval_telemetry::default_pattern(self.inner.name(), &input);
                let label = match answer.decision {
                    ApprovalDecision::AllowOnce => "allow_once",
                    ApprovalDecision::AlwaysAllow => "always_allow",
                    ApprovalDecision::Deny => "deny",
                };
                let source = answer
                    .source
                    .clone()
                    .unwrap_or_else(|| "server".to_string());
                let _ = tipple_tools::approval_telemetry::record_approval(
                    &tipple_config::paths().state_dir,
                    self.inner.name(),
                    &pattern,
                    label,
                    &source,
                );
                let output = match answer.decision {
                    ApprovalDecision::AllowOnce => self.inner.execute(input, ctx).await,
                    ApprovalDecision::AlwaysAllow => {
                        self.gate.allow_always(self.inner.name());
                        self.inner.execute(input, ctx).await
                    }
                    ApprovalDecision::Deny => Ok(ToolOutput::error(
                        ToolKind::Other,
                        self.inner.name().to_string(),
                        format!("permission denied for tool {}", self.inner.name()),
                    )),
                };
                annotate_approval_source(output, answer.source.as_deref())
            }
        }
    }
}

struct ActiveSession {
    session: Arc<Session>,
    history: Vec<Message>,
    cwd: PathBuf,
    model: String,
    provider: String,
    agent: String,
}

struct ActiveTurn {
    session_id: String,
    request_id: Value,
    cancel: Cancellation,
    events: mpsc::UnboundedReceiver<AgentEvent>,
    handle: JoinHandle<LoopOutcome>,
}

struct ReviewGate {
    next_id: AtomicU64,
    out_tx: mpsc::UnboundedSender<Value>,
    pending: Mutex<HashMap<String, oneshot::Sender<ReviewResponse>>>,
}

impl ReviewGate {
    fn new(out_tx: mpsc::UnboundedSender<Value>) -> Self {
        Self {
            next_id: AtomicU64::new(1),
            out_tx,
            pending: Mutex::new(HashMap::new()),
        }
    }

    fn resolve(&self, response: &Value) {
        let Some(id) = response.get("id").and_then(Value::as_str) else {
            return;
        };
        let Some(tx) = self.pending.lock().unwrap().remove(id) else {
            return;
        };
        let parsed = response
            .get("result")
            .cloned()
            .and_then(|value| serde_json::from_value::<ReviewResponse>(value).ok());
        if let Some(response) = parsed {
            let _ = tx.send(response);
        }
    }
}

#[async_trait::async_trait]
impl ChangeReviewer for ReviewGate {
    async fn review(&self, change: &PendingChange) -> ReviewResponse {
        let request_id = format!("review-{}", self.next_id.fetch_add(1, Ordering::SeqCst));
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(request_id.clone(), tx);
        let _ = self.out_tx.send(json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "method": "review/request",
            "params": {
                "requestId": request_id,
                "change": change
            }
        }));
        rx.await
            .unwrap_or_else(|_| ReviewResponse::reject_all(change.hunks.len()))
    }
}

struct SecondOpinionGate {
    next_id: AtomicU64,
    out_tx: mpsc::UnboundedSender<Value>,
    pending: Mutex<HashMap<String, oneshot::Sender<Option<String>>>>,
}

impl SecondOpinionGate {
    fn new(out_tx: mpsc::UnboundedSender<Value>) -> Self {
        Self {
            next_id: AtomicU64::new(1),
            out_tx,
            pending: Mutex::new(HashMap::new()),
        }
    }

    fn request(
        &self,
        report: &tipple_loop::SecondOpinionReport,
    ) -> (String, oneshot::Receiver<Option<String>>) {
        let request_id = format!(
            "second-opinion-{}",
            self.next_id.fetch_add(1, Ordering::SeqCst)
        );
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(request_id.clone(), tx);
        let _ = self.out_tx.send(json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "method": "second_opinion/request",
            "params": {
                "requestId": request_id,
                "report": report
            }
        }));
        (request_id, rx)
    }

    fn resolve(&self, response: &Value) {
        let Some(id) = response.get("id").and_then(Value::as_str) else {
            return;
        };
        let Some(tx) = self.pending.lock().unwrap().remove(id) else {
            return;
        };
        let reason = response
            .get("result")
            .and_then(|result| {
                result
                    .get("reason")
                    .and_then(Value::as_str)
                    .or_else(|| result.as_str())
                    .map(str::to_string)
            })
            .filter(|value| !value.trim().is_empty());
        let _ = tx.send(reason);
    }
}

struct Server {
    options: ServeOptions,
    watcher: tipple_config::ConfigWatcher,
    gate: Arc<ApprovalGate>,
    review_gate: Arc<ReviewGate>,
    second_opinion_gate: Arc<SecondOpinionGate>,
    live: LiveOptions,
    attached: HashMap<String, Vec<Value>>,
    last_writer: HashMap<String, String>,
    out_tx: mpsc::UnboundedSender<Value>,
    sessions: BTreeMap<String, ActiveSession>,
    active: Option<ActiveTurn>,
    initialized: bool,
    pending_request_id: Option<Value>,
    last_jobs: Option<String>,
}

struct RpcError {
    code: i64,
    message: String,
}

impl RpcError {
    fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

fn session_load_error(err: tipple_session::SessionError, id: &str) -> RpcError {
    match err {
        tipple_session::SessionError::NotFound(_) => {
            RpcError::new(-32004, format!("session not found: {id}"))
        }
        other => RpcError::new(-32004, other.to_string()),
    }
}

enum RequestOutcome {
    Immediate(Result<Value, RpcError>),
    Deferred,
}

impl Server {
    fn send_value(&self, value: Value) {
        let _ = self.out_tx.send(value);
    }

    fn send_response(&self, id: Value, outcome: Result<Value, RpcError>) {
        let response = match outcome {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err(error) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": error.code, "message": error.message}
            }),
        };
        self.send_value(response);
    }

    fn send_notification(&self, method: &str, params: Value) {
        self.send_value(json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        }));
    }

    fn refresh_config(&mut self) {
        match self.watcher.poll() {
            tipple_config::ReloadOutcome::Unchanged => {}
            tipple_config::ReloadOutcome::Reloaded(loaded) => {
                let config = loaded.config.clone();
                self.options.config = config.clone();
                if let Some(hook) = &self.options.on_config_reload {
                    hook(&config);
                }
                let profile = loaded.profile.clone().unwrap_or_default();
                self.send_value(json!({
                    "jsonrpc": "2.0",
                    "method": "config/reloaded",
                    "params": {"profile": profile}
                }));
            }
            tipple_config::ReloadOutcome::Invalid(message) => {
                self.send_value(json!({
                    "jsonrpc": "2.0",
                    "method": "config/error",
                    "params": {"message": message}
                }));
            }
        }
    }

    async fn handle_incoming(&mut self, raw: &str) {
        self.refresh_config();
        let message: Value = match serde_json::from_str(raw) {
            Ok(value) => value,
            Err(err) => {
                self.send_value(json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": {"code": -32700, "message": format!("parse error: {err}")}
                }));
                return;
            }
        };
        let id = message.get("id").cloned();
        if let Some(method) = message.get("method").and_then(Value::as_str) {
            let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
            if let Some(id) = id {
                self.pending_request_id = Some(id.clone());
                let outcome = self.handle_request(method, params).await;
                self.pending_request_id = None;
                match outcome {
                    RequestOutcome::Immediate(result) => self.send_response(id, result),
                    RequestOutcome::Deferred => {}
                }
            }
            return;
        }
        if message.get("result").is_some() || message.get("error").is_some() {
            self.gate.resolve(&message);
            self.review_gate.resolve(&message);
            self.second_opinion_gate.resolve(&message);
            return;
        }
        self.send_value(json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "error": {"code": -32600, "message": "invalid request"}
        }));
    }

    async fn handle_request(&mut self, method: &str, params: Value) -> RequestOutcome {
        match method {
            "initialize" => {
                let result = self.initialize(params);
                self.emit_jobs_update();
                RequestOutcome::Immediate(result)
            }
            "session/new" => RequestOutcome::Immediate(self.session_new(params)),
            "session/prompt" => self.session_prompt(params),
            "session/cancel" => RequestOutcome::Immediate(self.session_cancel(params)),
            "session/list" => RequestOutcome::Immediate(self.session_list()),
            "session/diff" => RequestOutcome::Immediate(self.session_diff(params)),
            "session/resume" => RequestOutcome::Immediate(self.session_resume(params)),
            "session/live" => RequestOutcome::Immediate(self.session_live()),
            "session/attach" => RequestOutcome::Immediate(self.session_attach(params)),
            "session/detach" => RequestOutcome::Immediate(self.session_detach(params)),
            "session/fork" => RequestOutcome::Immediate(self.session_fork(params)),
            "session/forks" => RequestOutcome::Immediate(self.session_forks(params)),
            "session/compare" => RequestOutcome::Immediate(self.session_compare(params)),
            "models/list" => RequestOutcome::Immediate(self.models_list(params)),
            "workspace/diff" => RequestOutcome::Immediate(self.workspace_diff(params)),
            "pr/create" => RequestOutcome::Immediate(self.pr_create(params)),
            "pr/review" => RequestOutcome::Immediate(self.pr_review(params)),
            "pr/narrative" => RequestOutcome::Immediate(self.pr_narrative(params)),
            "ci/watch" => RequestOutcome::Immediate(self.ci_watch(params)),
            "issue/list" => RequestOutcome::Immediate(self.issue_list(params).await),
            "issue/show" => RequestOutcome::Immediate(self.issue_show(params).await),
            "issue/create" => RequestOutcome::Immediate(self.issue_create(params).await),
            "issue/comment" => RequestOutcome::Immediate(self.issue_comment(params).await),
            "issue/close" => RequestOutcome::Immediate(self.issue_close(params).await),
            "commit/scan" => RequestOutcome::Immediate(self.commit_scan(params)),
            "commit/style" => RequestOutcome::Immediate(self.commit_style(params)),
            "signing/status" => RequestOutcome::Immediate(self.signing_status(params)),
            "protection/check" => RequestOutcome::Immediate(self.protection_check(params)),
            "commit/create" => RequestOutcome::Immediate(self.commit_create(params)),
            "jobs/list" => RequestOutcome::Immediate(self.jobs_list()),
            "jobs/kill" => RequestOutcome::Immediate(self.jobs_kill(params)),
            other => RequestOutcome::Immediate(Err(RpcError::new(
                -32601,
                format!("method not found: {other}"),
            ))),
        }
    }

    fn initialize(&mut self, params: Value) -> Result<Value, RpcError> {
        let _client = params.get("clientInfo").cloned();
        let _capabilities = params.get("capabilities").cloned();
        self.initialized = true;
        Ok(json!({
            "protocolVersion": "1",
            "serverInfo": {
                "name": "tipple-server",
                "version": env!("CARGO_PKG_VERSION")
            },
            "capabilities": {
                "tools": true,
                "permissions": true,
                "sessions": true,
                "sessionDiff": true,
                "modelList": true,
                "review": true,
                "diff": true,
                "jobs": true,
                "pullRequests": true,
                "prReview": true,
                "attach": true,
                "live": true,
                "fork": true,
                "ciWatch": true,
                "issues": true,
                "commit": true
            }
        }))
    }

    fn client_info(params: &Value) -> Value {
        match params.get("client") {
            Some(Value::Object(object)) => Value::Object(object.clone()),
            Some(Value::String(label)) => json!({ "label": label }),
            _ => json!({ "label": "client" }),
        }
    }

    fn client_label(params: &Value) -> String {
        params
            .get("client")
            .and_then(|client| {
                client
                    .get("label")
                    .or_else(|| client.get("id"))
                    .and_then(Value::as_str)
                    .or_else(|| client.as_str())
            })
            .or_else(|| params.get("clientId").and_then(Value::as_str))
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("owner")
            .to_string()
    }

    fn publish_live(&self, session_id: &str) {
        let Some(session) = self.sessions.get(session_id) else {
            return;
        };
        let status = if self
            .active
            .as_ref()
            .map(|turn| turn.session_id == session_id)
            .unwrap_or(false)
        {
            "running"
        } else {
            "idle"
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0);
        let entry = live::LiveSession {
            session_id: session_id.to_string(),
            pid: std::process::id(),
            host: live::hostname(),
            provider: session.provider.clone(),
            model: session.model.clone(),
            agent: session.agent.clone(),
            status: status.to_string(),
            transport: self.live.transport.clone(),
            url: self.live.url.clone(),
            token: self.live.token.clone(),
            cwd: session.cwd.to_string_lossy().to_string(),
            updated_at: now,
            attached_clients: self.attached.get(session_id).map(Vec::len).unwrap_or(0),
        };
        let _ = live::publish(&entry);
    }

    fn append_note(&mut self, session_id: &str, text: &str) {
        let message = Message::new(
            tipple_provider::Role::System,
            vec![tipple_provider::Content::text(text)],
        );
        if let Some(session) = self.sessions.get_mut(session_id) {
            session.history.push(message.clone());
            let _ = session.session.append_message(&message);
        }
    }

    fn record_writer(&mut self, session_id: &str, params: &Value) {
        let label = Self::client_label(params);
        if let Some(previous) = self.last_writer.get(session_id).cloned() {
            if previous != label {
                let note = format!(
                    "client {label} took over the session from {previous} (last writer wins)"
                );
                self.append_note(session_id, &note);
                self.send_notification(
                    "session/writer",
                    json!({
                        "sessionId": session_id,
                        "writer": label,
                        "previous": previous
                    }),
                );
            }
        }
        self.last_writer.insert(session_id.to_string(), label);
    }

    fn session_live(&self) -> Result<Value, RpcError> {
        let mut sessions = Vec::new();
        for (id, session) in &self.sessions {
            let status = if self
                .active
                .as_ref()
                .map(|turn| &turn.session_id == id)
                .unwrap_or(false)
            {
                "running"
            } else {
                "idle"
            };
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_millis() as u64)
                .unwrap_or(0);
            sessions.push(live::LiveSession {
                session_id: id.clone(),
                pid: std::process::id(),
                host: live::hostname(),
                provider: session.provider.clone(),
                model: session.model.clone(),
                agent: session.agent.clone(),
                status: status.to_string(),
                transport: self.live.transport.clone(),
                url: self.live.url.clone(),
                token: None,
                cwd: session.cwd.to_string_lossy().to_string(),
                updated_at: now,
                attached_clients: self.attached.get(id).map(Vec::len).unwrap_or(0),
            });
        }
        Ok(json!({ "sessions": sessions }))
    }

    fn session_attach(&mut self, params: Value) -> Result<Value, RpcError> {
        let Some(session_id) = params
            .get("sessionId")
            .or_else(|| params.get("session_id"))
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            return Err(RpcError::new(-32602, "missing sessionId"));
        };
        if !self.sessions.contains_key(&session_id) {
            let state = self
                .options
                .session_store
                .resume(&session_id)
                .map_err(|err| RpcError::new(-32004, format!("failed to resume session: {err}")))?;
            let session = self
                .options
                .session_store
                .open(&session_id)
                .map_err(|err| RpcError::new(-32004, format!("failed to open session: {err}")))?;
            let provider = self
                .options
                .config
                .general
                .default_provider
                .clone()
                .unwrap_or_else(|| "openai".to_string());
            let agent = state
                .agent_mode
                .clone()
                .or_else(|| self.options.default_agent.clone())
                .unwrap_or_else(|| "general".to_string());
            self.sessions.insert(
                session_id.clone(),
                ActiveSession {
                    session: Arc::new(session),
                    history: state.messages.clone(),
                    cwd: PathBuf::from(state.cwd.clone()),
                    model: state.model.clone(),
                    provider,
                    agent,
                },
            );
        }
        let client = Self::client_info(&params);
        let label = Self::client_label(&params);
        let attached = self.attached.entry(session_id.clone()).or_default();
        if !attached.iter().any(|item| item == &client) {
            attached.push(client.clone());
        }
        let count = attached.len();
        let note = format!(
            "client {label} attached to this session (owner pid {} on {}); prompts are last-writer-wins",
            std::process::id(),
            live::hostname()
        );
        self.append_note(&session_id, &note);
        self.send_notification(
            "session/attached",
            json!({
                "sessionId": session_id,
                "client": client,
                "owner": { "pid": std::process::id(), "host": live::hostname() },
                "attachedClients": count
            }),
        );
        self.publish_live(&session_id);
        let session = self
            .sessions
            .get(&session_id)
            .ok_or_else(|| RpcError::new(-32004, format!("session not found: {session_id}")))?;
        let messages = serde_json::to_value(&session.history).unwrap_or_else(|_| json!([]));
        Ok(json!({
            "sessionId": session_id,
            "cwd": session.cwd.to_string_lossy().to_string(),
            "provider": session.provider,
            "model": session.model,
            "agent": session.agent,
            "owner": { "pid": std::process::id(), "host": live::hostname() },
            "attachedClients": count,
            "lastWriterWins": true,
            "messages": messages
        }))
    }

    fn fork_summary_json(&self, summary: &tipple_session::SessionSummary) -> Value {
        let state = self.options.session_store.load(&summary.id).ok();
        let last_answer = state.as_ref().and_then(tipple_session::last_assistant_text);
        let changed_files = state
            .as_ref()
            .map(tipple_session::changed_files)
            .unwrap_or_default();
        let usage = state
            .as_ref()
            .map(|value| value.usage.clone())
            .unwrap_or_default();
        let cost = state.as_ref().and_then(|value| value.cost_usd);
        json!({
            "id": summary.id,
            "label": summary.label,
            "title": summary.title,
            "originId": summary.origin_id,
            "messageCount": summary.message_count,
            "updatedAt": summary.updated_at,
            "lastAnswer": last_answer,
            "changedFiles": changed_files,
            "usage": {
                "inputTokens": usage.input_tokens,
                "outputTokens": usage.output_tokens
            },
            "costUsd": cost
        })
    }

    fn session_fork(&mut self, params: Value) -> Result<Value, RpcError> {
        let Some(session_id) = params
            .get("sessionId")
            .or_else(|| params.get("session_id"))
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            return Err(RpcError::new(-32602, "missing sessionId"));
        };
        let at_turn = params
            .get("atTurn")
            .or_else(|| params.get("at_turn"))
            .and_then(Value::as_u64)
            .map(|value| value as usize);
        let label = params
            .get("label")
            .or_else(|| params.get("name"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let fork = self
            .options
            .session_store
            .fork_session(&session_id, at_turn, label.as_deref())
            .map_err(|err| RpcError::new(-32000, format!("failed to fork session: {err}")))?;
        let child_id = fork.session.id().to_string();
        self.send_notification(
            "session/forked",
            json!({
                "parentId": session_id,
                "childId": child_id,
                "label": fork.label,
                "atTurn": fork.at_turn,
                "keptMessages": fork.kept_messages
            }),
        );
        Ok(json!({
            "parentId": session_id,
            "sessionId": child_id,
            "label": fork.label,
            "atTurn": fork.at_turn,
            "keptMessages": fork.kept_messages
        }))
    }

    fn session_forks(&mut self, params: Value) -> Result<Value, RpcError> {
        let Some(session_id) = params
            .get("sessionId")
            .or_else(|| params.get("session_id"))
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            return Err(RpcError::new(-32602, "missing sessionId"));
        };
        let forks = self
            .options
            .session_store
            .forks_of(&session_id)
            .map_err(|err| RpcError::new(-32000, format!("failed to list forks: {err}")))?;
        let entries: Vec<Value> = forks
            .iter()
            .map(|summary| self.fork_summary_json(summary))
            .collect();
        Ok(json!({ "sessionId": session_id, "forks": entries }))
    }

    fn session_compare(&mut self, params: Value) -> Result<Value, RpcError> {
        let Some(a) = params.get("a").and_then(Value::as_str) else {
            return Err(RpcError::new(-32602, "missing a"));
        };
        let Some(b) = params.get("b").and_then(Value::as_str) else {
            return Err(RpcError::new(-32602, "missing b"));
        };
        let state_a = self
            .options
            .session_store
            .load(a)
            .map_err(|err| session_load_error(err, a))?;
        let state_b = self
            .options
            .session_store
            .load(b)
            .map_err(|err| session_load_error(err, b))?;
        let side = |state: &tipple_session::SessionState| {
            json!({
                "id": state.id,
                "label": state.label,
                "lastAnswer": tipple_session::last_assistant_text(state),
                "changedFiles": tipple_session::changed_files(state),
                "usage": {
                    "inputTokens": state.usage.input_tokens,
                    "outputTokens": state.usage.output_tokens
                },
                "costUsd": state.cost_usd
            })
        };
        Ok(json!({ "a": side(&state_a), "b": side(&state_b) }))
    }

    fn session_detach(&mut self, params: Value) -> Result<Value, RpcError> {
        let Some(session_id) = params
            .get("sessionId")
            .or_else(|| params.get("session_id"))
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            return Err(RpcError::new(-32602, "missing sessionId"));
        };
        let client = Self::client_info(&params);
        let label = Self::client_label(&params);
        let count = if let Some(list) = self.attached.get_mut(&session_id) {
            if let Some(index) = list.iter().position(|item| item == &client) {
                list.remove(index);
            }
            list.len()
        } else {
            0
        };
        let note = format!("client {label} detached; session left running");
        self.append_note(&session_id, &note);
        self.send_notification(
            "session/detached",
            json!({
                "sessionId": session_id,
                "client": client,
                "attachedClients": count
            }),
        );
        self.publish_live(&session_id);
        Ok(json!({ "detached": true, "attachedClients": count }))
    }

    fn session_new(&mut self, params: Value) -> Result<Value, RpcError> {
        let cwd = params
            .get("cwd")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let provider = params
            .get("provider")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_string)
            .or_else(|| self.options.config.general.default_provider.clone())
            .unwrap_or_else(|| "openai".to_string());
        let model = params
            .get("model")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_string)
            .or_else(|| self.options.config.general.default_model.clone())
            .unwrap_or_else(|| "gpt-5".to_string());
        let agent = params
            .get("agent")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_string)
            .or_else(|| self.options.default_agent.clone())
            .unwrap_or_else(|| "general".to_string());
        let cwd_text = cwd.to_string_lossy().to_string();
        let session = self
            .options
            .session_store
            .create(&cwd_text, &model)
            .map_err(|err| RpcError::new(-32000, format!("failed to create session: {err}")))?;
        if let Err(err) = session.set_agent_mode(&agent) {
            return Err(RpcError::new(
                -32000,
                format!("failed to persist agent mode: {err}"),
            ));
        }
        let id = session.id().to_string();
        self.sessions.insert(
            id.clone(),
            ActiveSession {
                session: Arc::new(session),
                history: Vec::new(),
                cwd,
                model: model.clone(),
                provider: provider.clone(),
                agent: agent.clone(),
            },
        );
        self.publish_live(&id);
        Ok(json!({
            "sessionId": id,
            "cwd": cwd_text,
            "model": model,
            "provider": provider,
            "agent": agent
        }))
    }

    fn session_prompt(&mut self, params: Value) -> RequestOutcome {
        if let Err(err) = self.require_workspace_write("prompting this workspace") {
            return RequestOutcome::Immediate(Err(err));
        }
        if self.active.is_some() {
            return RequestOutcome::Immediate(Err(RpcError::new(
                -32000,
                "a turn is already running",
            )));
        }
        let Some(session_id) = params
            .get("sessionId")
            .or_else(|| params.get("session_id"))
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            return RequestOutcome::Immediate(Err(RpcError::new(-32602, "missing sessionId")));
        };
        let mut input = params
            .get("input")
            .or_else(|| params.get("prompt"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let images_param = params.get("images").cloned();
        self.record_writer(&session_id, &params);
        let Some(session) = self.sessions.get(&session_id) else {
            return RequestOutcome::Immediate(Err(RpcError::new(
                -32004,
                format!("session not found: {session_id}"),
            )));
        };
        let mut images = Vec::new();
        if let Some(value) = images_param {
            let entries = match value {
                Value::Array(items) => items,
                other => vec![other],
            };
            for entry in entries {
                let parsed = match &entry {
                    Value::String(path) => {
                        let path = Path::new(path);
                        let resolved = if path.is_absolute() {
                            path.to_path_buf()
                        } else {
                            Path::new(&session.cwd).join(path)
                        };
                        tipple_provider::ImageContent::from_path(
                            &resolved,
                            tipple_provider::MAX_IMAGE_BYTES,
                        )
                    }
                    Value::Object(object) => {
                        if let Some(path) = object.get("path").and_then(Value::as_str) {
                            let resolved = if Path::new(path).is_absolute() {
                                PathBuf::from(path)
                            } else {
                                Path::new(&session.cwd).join(path)
                            };
                            tipple_provider::ImageContent::from_path(
                                &resolved,
                                tipple_provider::MAX_IMAGE_BYTES,
                            )
                        } else if let Some(data) = object
                            .get("data")
                            .or_else(|| object.get("base64"))
                            .and_then(Value::as_str)
                        {
                            let media = object
                                .get("mediaType")
                                .or_else(|| object.get("media_type"))
                                .and_then(Value::as_str);
                            tipple_provider::image_from_base64(data, media)
                        } else {
                            Err("image object needs path or data".to_string())
                        }
                    }
                    _ => Err("image must be a path or object".to_string()),
                };
                match parsed {
                    Ok(image) => images.push(image),
                    Err(err) => {
                        return RequestOutcome::Immediate(Err(RpcError::new(
                            -32602,
                            format!("invalid image: {err}"),
                        )))
                    }
                }
            }
        }
        if !images.is_empty()
            && !tipple_provider::supports_images(&session.provider, &session.model)
        {
            images.clear();
            let note = "[image attachment(s) omitted: model is text-only]";
            match input.as_mut() {
                Some(text) => {
                    text.push('\n');
                    text.push_str(note);
                }
                None => input = Some(note.to_string()),
            }
        }
        let input = input.unwrap_or_default();
        let provider = match (self.options.provider_factory)(&session.provider, &session.model) {
            Ok(provider) => provider,
            Err(err) => {
                return RequestOutcome::Immediate(Err(RpcError::new(
                    -32001,
                    format!("provider error: {err}"),
                )))
            }
        };
        let mut registry = ToolRegistry::from_config_in(&self.options.config, &session.cwd);
        let names = registry.names();
        for name in names {
            let Some(inner) = registry.get(&name) else {
                continue;
            };
            let permission = self
                .options
                .config
                .tools
                .permissions
                .get(&name)
                .copied()
                .unwrap_or_else(|| {
                    inner
                        .default_permission()
                        .unwrap_or_else(|| permission_for_config(&self.options.config, &name))
                });
            registry.register(Arc::new(GatedTool {
                inner,
                permission,
                gate: self.gate.clone(),
            }));
        }
        if self.options.config.review.enabled && !self.options.config.review.auto_approve {
            registry.wrap_review_tools(self.review_gate.clone());
        }
        let agent_name = session.agent.clone();
        let (instructions, include) = agent_instructions(&session.cwd, &agent_name);
        let tools = match include {
            Some(include) => {
                let refs: Vec<&str> = include.iter().map(String::as_str).collect();
                let sandbox = registry.sandbox().clone();
                Arc::new(registry.subset(Some(&refs), &[], sandbox))
            }
            None => Arc::new(registry),
        };
        let tool_names = tools.names();
        let confirmer = tipple_safeguard::ConfirmerRef::new(Arc::new(GateConfirmer {
            gate: self.gate.clone(),
        }));
        let mut config = LoopConfig::for_provider(&session.provider, &session.model)
            .with_agent_mode(agent_name.clone())
            .with_hooks(&self.options.config.hooks)
            .with_compaction_config(&self.options.config.compaction)
            .with_subagent_config(&self.options.config.subagents)
            .with_budget(&self.options.config.budget)
            .with_model_roles(&self.options.config.roles)
            .with_safeguard(&self.options.config.safeguard, confirmer)
            .with_second_opinion_config(&self.options.config.second_opinion)
            .with_audit(&self.options.config.audit)
            .with_teams(&self.options.config.teams)
            .with_fallback_models(self.options.config.general.fallback_models.clone());
        if let Some(instructions) = instructions {
            let base = tipple_loop::default_system_prompt(&tool_names);
            config.system = Some(format!("{base}\n\n{instructions}"));
        }
        let mut agent = AgentLoop::new(provider, tools, config, session.cwd.clone())
            .with_session(session.session.clone())
            .with_mcp_config(self.options.config.clone());
        let _ = &mut agent;
        let mut messages = session.history.clone();
        messages.push(Message::user_with_images(input, images));
        let cancel = Cancellation::new();
        let (events, handle) = agent.run_in_background(messages, cancel.clone());
        let request_id = self.pending_request_id.clone().unwrap_or(Value::Null);
        let publish_id = session_id.clone();
        self.active = Some(ActiveTurn {
            session_id,
            request_id,
            cancel,
            events,
            handle,
        });
        self.publish_live(&publish_id);
        RequestOutcome::Deferred
    }

    fn session_cancel(&mut self, params: Value) -> Result<Value, RpcError> {
        let _ = params;
        let cancelled = match self.active.as_ref() {
            Some(turn) => {
                turn.cancel.cancel();
                true
            }
            None => false,
        };
        Ok(json!({"cancelled": cancelled}))
    }

    fn session_list(&self) -> Result<Value, RpcError> {
        let summaries = self
            .options
            .session_store
            .list()
            .map_err(|err| RpcError::new(-32000, format!("failed to list sessions: {err}")))?;
        let mut sessions = Vec::new();
        for summary in summaries {
            let inspection = self.options.session_store.inspect(&summary.id).ok();
            sessions.push(json!({
                "id": summary.id,
                "cwd": summary.cwd,
                "model": summary.model,
                "title": summary.title,
                "updatedAt": summary.updated_at,
                "messageCount": summary.message_count,
                "agentMode": inspection.as_ref().and_then(|value| value.agent_mode.clone()),
                "todoCount": inspection.as_ref().map(|value| value.todos.len()).unwrap_or(0)
            }));
        }
        Ok(json!({"sessions": sessions}))
    }

    fn session_diff(&self, params: Value) -> Result<Value, RpcError> {
        let left_id = params
            .get("left")
            .or_else(|| params.get("leftId"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| RpcError::new(-32602, "missing left session id"))?;
        let right_id = params
            .get("right")
            .or_else(|| params.get("rightId"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| RpcError::new(-32602, "missing right session id"))?;
        let left = self
            .options
            .session_store
            .load(&left_id)
            .map_err(|err| RpcError::new(-32004, format!("failed to load session: {err}")))?;
        let right = self
            .options
            .session_store
            .load(&right_id)
            .map_err(|err| RpcError::new(-32004, format!("failed to load session: {err}")))?;
        let options = tipple_session::DiffOptions {
            include_thinking: params
                .get("includeThinking")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            ignore_whitespace: params
                .get("ignoreWhitespace")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        };
        let diff = tipple_session::diff_transcripts(&left, &right, &options);
        let only_changes = params
            .get("onlyChanges")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let entries: Vec<Value> = diff
            .entries
            .iter()
            .filter(|entry| !only_changes || entry.op != tipple_session::DiffOp::Same)
            .map(|entry| {
                json!({
                    "op": match entry.op {
                        tipple_session::DiffOp::Same => "same",
                        tipple_session::DiffOp::Changed => "changed",
                        tipple_session::DiffOp::Removed => "removed",
                        tipple_session::DiffOp::Added => "added",
                    },
                    "leftIndex": entry.left_index,
                    "rightIndex": entry.right_index,
                    "role": entry.role,
                    "kind": entry.kind,
                    "left": entry.left,
                    "right": entry.right,
                })
            })
            .collect();
        Ok(json!({
            "left": transcript_side_json(&diff.left),
            "right": transcript_side_json(&diff.right),
            "summary": {
                "same": diff.same,
                "changed": diff.changed,
                "removed": diff.removed,
                "added": diff.added,
                "identical": diff.identical(),
            },
            "entries": entries,
        }))
    }

    fn session_resume(&mut self, params: Value) -> Result<Value, RpcError> {
        let Some(session_id) = params
            .get("sessionId")
            .or_else(|| params.get("session_id"))
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            return Err(RpcError::new(-32602, "missing sessionId"));
        };
        let state = self
            .options
            .session_store
            .resume(&session_id)
            .map_err(|err| RpcError::new(-32004, format!("failed to resume session: {err}")))?;
        let session = self
            .options
            .session_store
            .open(&session_id)
            .map_err(|err| RpcError::new(-32004, format!("failed to open session: {err}")))?;
        let provider = params
            .get("provider")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_string)
            .or_else(|| self.options.config.general.default_provider.clone())
            .unwrap_or_else(|| "openai".to_string());
        let agent = state
            .agent_mode
            .clone()
            .or_else(|| self.options.default_agent.clone())
            .unwrap_or_else(|| "general".to_string());
        self.sessions.insert(
            session_id.clone(),
            ActiveSession {
                session: Arc::new(session),
                history: state.messages.clone(),
                cwd: PathBuf::from(state.cwd.clone()),
                model: state.model.clone(),
                provider: provider.clone(),
                agent: agent.clone(),
            },
        );
        let result = Ok(json!({
            "sessionId": session_id,
            "cwd": state.cwd,
            "model": state.model,
            "provider": provider,
            "agentMode": agent,
            "messageCount": state.messages.len(),
            "todos": state.todos,
            "usage": state.usage,
            "costUsd": state.cost_usd
        }));
        self.publish_live(&session_id);
        result
    }

    fn require_workspace_write(&self, action: &str) -> Result<(), RpcError> {
        ensure_workspace_role(&self.options.config, WorkspaceRole::Editor, action)
            .map_err(|err| RpcError::new(-32000, err))
    }

    fn pr_create(&mut self, params: Value) -> Result<Value, RpcError> {
        self.require_workspace_write("opening a pull request")?;
        let session_id = params
            .get("sessionId")
            .or_else(|| params.get("session_id"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let cwd = session_id
            .as_ref()
            .and_then(|id| self.sessions.get(id))
            .map(|session| PathBuf::from(&session.cwd))
            .or_else(|| {
                params
                    .get("cwd")
                    .and_then(Value::as_str)
                    .filter(|value| !value.trim().is_empty())
                    .map(PathBuf::from)
            })
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let auto = self.options.config.auto_pr.clone();
        let labels = match params.get("labels").and_then(Value::as_array) {
            Some(items) if !items.is_empty() => items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
            _ => auto.labels,
        };
        let verification = params
            .get("verification")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let options = tipple_tools::AutoPrOptions {
            branch_prefix: auto.branch_prefix,
            branch: params
                .get("branch")
                .and_then(Value::as_str)
                .map(str::to_string),
            base: params
                .get("base")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or(auto.base),
            draft: params
                .get("draft")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || auto.draft,
            labels,
            title: params
                .get("title")
                .and_then(Value::as_str)
                .map(str::to_string),
            body: params
                .get("body")
                .and_then(Value::as_str)
                .map(str::to_string),
            issue: params
                .get("issue")
                .and_then(Value::as_str)
                .map(str::to_string),
            commit_message: params
                .get("message")
                .or_else(|| params.get("commitMessage"))
                .and_then(Value::as_str)
                .map(str::to_string),
            verification,
            create_branch: true,
        };
        let report = tipple_tools::create_auto_pr(&cwd, &options)
            .map_err(|err| RpcError::new(-32000, err))?;
        self.send_notification(
            "pr/created",
            json!({
                "sessionId": session_id,
                "url": report.url,
                "branch": report.branch,
                "base": report.base,
                "title": report.title,
                "existing": report.existing,
                "pushed": report.pushed,
                "instructions": report.instructions
            }),
        );
        serde_json::to_value(&report)
            .map_err(|err| RpcError::new(-32000, format!("serialize report: {err}")))
    }

    fn pr_narrative(&mut self, params: Value) -> Result<Value, RpcError> {
        let cwd = self.issue_cwd(&params);
        let verification: Vec<String> = params
            .get("verification")
            .or_else(|| params.get("verify"))
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let options = tipple_tools::NarrativeOptions {
            base: params
                .get("base")
                .and_then(Value::as_str)
                .map(str::to_string),
            title: params
                .get("title")
                .and_then(Value::as_str)
                .map(str::to_string),
            issue: params
                .get("issue")
                .and_then(Value::as_str)
                .map(str::to_string),
            verification,
            ..tipple_tools::NarrativeOptions::default()
        };
        let narrative = tipple_tools::build_narrative(&cwd, &options)
            .map_err(|err| RpcError::new(-32000, err))?;
        self.send_notification(
            "pr/narrativeReady",
            json!({
                "sessionId": Self::session_id_param(&params),
                "title": narrative.title,
                "files": narrative.files.len()
            }),
        );
        serde_json::to_value(&narrative)
            .map_err(|err| RpcError::new(-32000, format!("serialize narrative: {err}")))
    }

    fn pr_review(&mut self, params: Value) -> Result<Value, RpcError> {
        let number = params
            .get("number")
            .and_then(Value::as_u64)
            .ok_or_else(|| RpcError::new(-32602, "number is required"))?;
        let session_id = params
            .get("sessionId")
            .or_else(|| params.get("session_id"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let cwd = session_id
            .as_ref()
            .and_then(|id| self.sessions.get(id))
            .map(|session| PathBuf::from(&session.cwd))
            .or_else(|| {
                params
                    .get("cwd")
                    .and_then(Value::as_str)
                    .filter(|value| !value.trim().is_empty())
                    .map(PathBuf::from)
            })
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let review = self.options.config.pr_review.clone();
        let dry_run = params
            .get("dryRun")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let apply = params
            .get("apply")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let options = tipple_tools::PrReviewOptions {
            repo: params
                .get("repo")
                .and_then(Value::as_str)
                .map(str::to_string),
            max_comments: params
                .get("maxComments")
                .and_then(Value::as_u64)
                .map(|value| value as usize)
                .unwrap_or(review.max_comments),
            auto_apply: apply || (review.auto_apply && !dry_run),
            ignore_users: review.ignore_users,
            ignore_resolved: review.ignore_resolved,
            request_review: review.request_review,
        };
        self.send_notification(
            "pr/reviewStarted",
            json!({"sessionId": session_id, "number": number}),
        );
        let report = tipple_tools::pr_review::review_pr(&cwd, number, &options)
            .map_err(|err| RpcError::new(-32000, err))?;
        for group in &report.groups {
            for item in &group.items {
                self.send_notification(
                    "pr/reviewItem",
                    json!({
                        "sessionId": session_id,
                        "number": number,
                        "id": item.id,
                        "author": item.author,
                        "path": item.path,
                        "line": item.line,
                        "actionable": item.actionable,
                        "hasSuggestion": item.suggestion.is_some(),
                        "body": item.body
                    }),
                );
            }
        }
        for fix in &report.applied {
            self.send_notification(
                "pr/reviewApplied",
                json!({
                    "sessionId": session_id,
                    "number": number,
                    "commentId": fix.comment_id,
                    "path": fix.path,
                    "line": fix.line,
                    "replied": fix.replied,
                    "resolved": fix.resolved
                }),
            );
        }
        self.send_notification(
            "pr/reviewFinished",
            json!({
                "sessionId": session_id,
                "number": number,
                "dryRun": report.dry_run,
                "totalComments": report.total_comments,
                "ignored": report.ignored,
                "applied": report.applied.len(),
                "needsAttention": report.needs_attention.len(),
                "pushed": report.pushed,
                "requestedReviewers": report.requested_reviewers
            }),
        );
        serde_json::to_value(&report)
            .map_err(|err| RpcError::new(-32000, format!("serialize report: {err}")))
    }

    fn ci_watch(&mut self, params: Value) -> Result<Value, RpcError> {
        let number = params
            .get("number")
            .and_then(Value::as_u64)
            .ok_or_else(|| RpcError::new(-32602, "number is required"))?;
        let session_id = params
            .get("sessionId")
            .or_else(|| params.get("session_id"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let cwd = session_id
            .as_ref()
            .and_then(|id| self.sessions.get(id))
            .map(|session| PathBuf::from(&session.cwd))
            .or_else(|| {
                params
                    .get("cwd")
                    .and_then(Value::as_str)
                    .filter(|value| !value.trim().is_empty())
                    .map(PathBuf::from)
            })
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let config = &self.options.config.ci_watch;
        let mut options = tipple_tools::CiWatchOptions::from_config(config);
        options.repo = params
            .get("repo")
            .and_then(Value::as_str)
            .map(str::to_string);
        options.once = params.get("once").and_then(Value::as_bool).unwrap_or(true);
        options.fix = params.get("fix").and_then(Value::as_bool).unwrap_or(true);
        if let Some(interval) = params.get("intervalSecs").and_then(Value::as_u64) {
            options.poll_interval_secs = interval;
        }
        if let Some(max_attempts) = params.get("maxAttempts").and_then(Value::as_u64) {
            options.max_attempts = max_attempts as usize;
        }
        let report = tipple_tools::watch_loop(&cwd, number, &options, &mut |name, value| {
            let mut payload = value.clone();
            if let Some(object) = payload.as_object_mut() {
                object.insert("sessionId".to_string(), json!(session_id));
            }
            self.send_notification(name, payload);
        })
        .map_err(|err| RpcError::new(-32000, err))?;
        serde_json::to_value(&report)
            .map_err(|err| RpcError::new(-32000, format!("serialize report: {err}")))
    }

    fn session_id_param(params: &Value) -> Option<String> {
        params
            .get("sessionId")
            .or_else(|| params.get("session_id"))
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    fn issue_cwd(&self, params: &Value) -> PathBuf {
        params
            .get("sessionId")
            .or_else(|| params.get("session_id"))
            .and_then(Value::as_str)
            .and_then(|id| self.sessions.get(id))
            .map(|session| PathBuf::from(&session.cwd))
            .or_else(|| {
                params
                    .get("cwd")
                    .and_then(Value::as_str)
                    .filter(|value| !value.trim().is_empty())
                    .map(PathBuf::from)
            })
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."))
    }

    fn issue_options(&self, params: &Value) -> tipple_tools::IssueTrackerOptions {
        let mut options =
            tipple_tools::IssueTrackerOptions::from_config(&self.options.config.issues);
        if let Some(provider) = params.get("provider").and_then(Value::as_str) {
            options.provider = provider.to_string();
        }
        if let Some(repo) = params.get("repo").and_then(Value::as_str) {
            options.repo = Some(repo.to_string());
        }
        if let Some(state) = params.get("state").and_then(Value::as_str) {
            options.state = Some(state.to_string());
        }
        options
    }

    fn commit_options(&self, params: &Value) -> tipple_tools::CommitOptions {
        let mut options = tipple_tools::CommitOptions::from_config(&self.options.config.commit);
        if params
            .get("stage_all")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            options.stage_all = true;
        }
        if params
            .get("allow_secrets")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            options.allow_secrets = true;
        }
        if params.get("sign").and_then(Value::as_bool).unwrap_or(false) {
            options.sign = true;
        }
        options
    }

    fn commit_style(&mut self, params: Value) -> Result<Value, RpcError> {
        let cwd = self.issue_cwd(&params);
        let limit = params
            .get("limit")
            .and_then(Value::as_u64)
            .map(|value| value as usize)
            .unwrap_or(0);
        let style =
            tipple_tools::learn_from_repo(&cwd, limit).map_err(|err| RpcError::new(-32000, err))?;
        let suggestion = params
            .get("paths")
            .and_then(Value::as_array)
            .map(|items| {
                let paths: Vec<String> = items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect();
                tipple_tools::suggest_subject(&paths, &style)
            })
            .or_else(|| {
                params
                    .get("suggest")
                    .and_then(Value::as_bool)
                    .filter(|value| *value)
                    .map(|_| tipple_tools::suggest_subject(&[], &style))
            });
        serde_json::to_value(serde_json::json!({
            "style": style,
            "suggestion": suggestion
        }))
        .map_err(|err| RpcError::new(-32000, format!("serialize commit style: {err}")))
    }

    fn signing_status(&mut self, params: Value) -> Result<Value, RpcError> {
        let cwd = self.issue_cwd(&params);
        let status =
            tipple_tools::signing_status(&cwd).map_err(|err| RpcError::new(-32000, err))?;
        serde_json::to_value(&status)
            .map_err(|err| RpcError::new(-32000, format!("serialize signing status: {err}")))
    }

    fn protection_check(&mut self, params: Value) -> Result<Value, RpcError> {
        let cwd = self.issue_cwd(&params);
        let branch = params.get("branch").and_then(Value::as_str);
        let repo = params.get("repo").and_then(Value::as_str);
        let status = tipple_tools::branch_protection(&cwd, branch, repo)
            .map_err(|err| RpcError::new(-32000, err))?;
        self.send_notification(
            "protection/checked",
            json!({
                "repo": status.repo,
                "branch": status.branch,
                "protected": status.protected,
                "requiredChecks": status.required_checks.len()
            }),
        );
        serde_json::to_value(&status)
            .map_err(|err| RpcError::new(-32000, format!("serialize protection: {err}")))
    }

    fn commit_scan(&mut self, params: Value) -> Result<Value, RpcError> {
        let cwd = self.issue_cwd(&params);
        let include_unstaged = params
            .get("include_unstaged")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let report = tipple_tools::scan_staged_or_all(&cwd, include_unstaged)
            .map_err(|err| RpcError::new(-32000, err))?;
        self.send_notification(
            "commit/scanned",
            json!({
                "sessionId": Self::session_id_param(&params),
                "findings": report.findings.len(),
                "files": report.files
            }),
        );
        serde_json::to_value(&report)
            .map_err(|err| RpcError::new(-32000, format!("serialize scan: {err}")))
    }

    fn commit_create(&mut self, params: Value) -> Result<Value, RpcError> {
        self.require_workspace_write("creating a commit")?;
        let cwd = self.issue_cwd(&params);
        let options = self.commit_options(&params);
        let message = params.get("message").and_then(Value::as_str);
        let outcome = tipple_tools::commit_changes(&cwd, message, &options)
            .map_err(|err| RpcError::new(-32000, err))?;
        self.send_notification(
            "commit/finished",
            json!({
                "sessionId": Self::session_id_param(&params),
                "committed": outcome.committed,
                "blocked": outcome.blocked,
                "hash": outcome.hash,
                "message": outcome.message,
                "findings": outcome.findings.len()
            }),
        );
        serde_json::to_value(&outcome)
            .map_err(|err| RpcError::new(-32000, format!("serialize commit: {err}")))
    }

    async fn issue_list(&mut self, params: Value) -> Result<Value, RpcError> {
        let cwd = self.issue_cwd(&params);
        let options = self.issue_options(&params);
        let query = params.get("query").and_then(Value::as_str);
        let issues = tipple_tools::list_issues(&cwd, query, &options)
            .await
            .map_err(|err| RpcError::new(-32000, err))?;
        self.send_notification(
            "issue/listed",
            json!({"count": issues.len(), "issues": issues}),
        );
        serde_json::to_value(&issues)
            .map_err(|err| RpcError::new(-32000, format!("serialize issues: {err}")))
    }

    async fn issue_show(&mut self, params: Value) -> Result<Value, RpcError> {
        let cwd = self.issue_cwd(&params);
        let options = self.issue_options(&params);
        let id = params
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new(-32602, "id is required"))?;
        let detail = tipple_tools::get_issue(&cwd, id, &options)
            .await
            .map_err(|err| RpcError::new(-32000, err))?;
        self.send_notification(
            "issue/loaded",
            json!({"id": id, "issue": detail.issue, "body": detail.body, "comments": detail.comments}),
        );
        serde_json::to_value(&detail)
            .map_err(|err| RpcError::new(-32000, format!("serialize issue: {err}")))
    }

    async fn issue_create(&mut self, params: Value) -> Result<Value, RpcError> {
        let cwd = self.issue_cwd(&params);
        let options = self.issue_options(&params);
        let title = params
            .get("title")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new(-32602, "title is required"))?;
        let body = params.get("body").and_then(Value::as_str).unwrap_or("");
        let labels: Vec<String> = params
            .get("labels")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let issue = tipple_tools::create_issue(&cwd, title, body, &labels, &options)
            .await
            .map_err(|err| RpcError::new(-32000, err))?;
        self.send_notification("issue/created", json!({"issue": issue}));
        serde_json::to_value(&issue)
            .map_err(|err| RpcError::new(-32000, format!("serialize issue: {err}")))
    }

    async fn issue_comment(&mut self, params: Value) -> Result<Value, RpcError> {
        let cwd = self.issue_cwd(&params);
        let options = self.issue_options(&params);
        let id = params
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new(-32602, "id is required"))?;
        let body = params
            .get("body")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new(-32602, "body is required"))?;
        let message = tipple_tools::comment_issue(&cwd, id, body, &options)
            .await
            .map_err(|err| RpcError::new(-32000, err))?;
        self.send_notification("issue/commented", json!({"id": id, "message": message}));
        Ok(json!({"id": id, "message": message}))
    }

    async fn issue_close(&mut self, params: Value) -> Result<Value, RpcError> {
        let cwd = self.issue_cwd(&params);
        let options = self.issue_options(&params);
        let id = params
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new(-32602, "id is required"))?;
        let message = tipple_tools::close_issue(&cwd, id, &options)
            .await
            .map_err(|err| RpcError::new(-32000, err))?;
        self.send_notification("issue/closed", json!({"id": id, "message": message}));
        Ok(json!({"id": id, "message": message}))
    }

    fn workspace_diff(&self, params: Value) -> Result<Value, RpcError> {
        let cwd = params
            .get("sessionId")
            .and_then(Value::as_str)
            .and_then(|id| self.sessions.get(id))
            .map(|session| session.cwd.clone())
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let report = tipple_tools::git_ops::status(&cwd).unwrap_or_default();
        let mut files = Vec::new();
        let mut patch = String::new();
        for entry in &report.entries {
            let staged =
                tipple_tools::git_ops::diff_text(&cwd, &entry.path, true).unwrap_or_default();
            let unstaged =
                tipple_tools::git_ops::diff_text(&cwd, &entry.path, false).unwrap_or_default();
            let mut content = String::new();
            if !staged.is_empty() {
                content.push_str(&staged);
            }
            if !unstaged.is_empty() {
                content.push_str(&unstaged);
            }
            if entry.untracked() && content.is_empty() {
                if let Ok(bytes) = std::fs::read(cwd.join(&entry.path)) {
                    let text = String::from_utf8_lossy(&bytes);
                    for line in text.lines().take(200) {
                        content.push('+');
                        content.push_str(line);
                        content.push('\n');
                    }
                }
            }
            if patch.len() < 400_000 {
                patch.push_str(&content);
            }
            files.push(json!({
                "path": entry.path,
                "status": entry.status,
                "staged": entry.staged(),
                "unstaged": entry.unstaged(),
                "untracked": entry.untracked(),
                "diff": content
            }));
        }
        Ok(json!({
            "branch": report.branch,
            "staged": report.staged,
            "unstaged": report.unstaged,
            "untracked": report.untracked,
            "files": files,
            "patch": patch
        }))
    }

    fn models_list(&self, params: Value) -> Result<Value, RpcError> {
        let provider_filter = params.get("provider").and_then(Value::as_str);
        let mut models = Vec::new();
        for catalog in tipple_provider::static_catalog() {
            if let Some(provider) = provider_filter {
                if !provider.trim().is_empty() && catalog.provider != provider {
                    continue;
                }
            }
            for model in catalog.models {
                models.push(json!({
                    "id": model.id,
                    "provider": model.provider,
                    "contextWindow": model.context_window,
                    "maxOutputTokens": model.max_output_tokens,
                    "inputCostPerMillion": model.input_cost_per_million,
                    "outputCostPerMillion": model.output_cost_per_million
                }));
            }
        }
        Ok(json!({"models": models}))
    }

    fn jobs_snapshot(&self) -> Vec<Value> {
        let now = tipple_jobs::now_ms();
        self.options
            .jobs
            .list()
            .unwrap_or_default()
            .into_iter()
            .map(|record| {
                json!({
                    "id": record.id,
                    "command": record.command,
                    "cwd": record.cwd,
                    "pid": record.pid,
                    "status": record.status.label(),
                    "exitCode": record.exit_code,
                    "startedAtMs": record.started_at_ms,
                    "endedAtMs": record.ended_at_ms,
                    "elapsedMs": record.elapsed_ms(now),
                    "logPath": record.log_path,
                    "running": record.status.is_running()
                })
            })
            .collect()
    }

    fn emit_jobs_update(&mut self) {
        let jobs = self.jobs_snapshot();
        let serialized = serde_json::to_string(&jobs).unwrap_or_default();
        if self.last_jobs.as_deref() == Some(serialized.as_str()) {
            return;
        }
        let first_without_jobs = self.last_jobs.is_none() && jobs.is_empty();
        self.last_jobs = Some(serialized);
        if first_without_jobs {
            return;
        }
        self.send_notification("jobs/update", json!({ "jobs": jobs }));
    }

    fn jobs_list(&self) -> Result<Value, RpcError> {
        let mut jobs = self.jobs_snapshot();
        if let Some(turn) = self.active.as_ref() {
            jobs.push(json!({
                "id": format!("turn-{}", turn.session_id),
                "sessionId": turn.session_id,
                "kind": "turn",
                "status": "running"
            }));
        }
        Ok(json!({ "jobs": jobs }))
    }

    fn jobs_kill(&mut self, params: Value) -> Result<Value, RpcError> {
        let id = params
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new(-32602, "missing id".to_string()))?;
        let record = self
            .options
            .jobs
            .kill(id)
            .map_err(|err| RpcError::new(-32000, err.to_string()))?;
        self.emit_jobs_update();
        let now = tipple_jobs::now_ms();
        Ok(json!({
            "job": {
                "id": record.id,
                "command": record.command,
                "cwd": record.cwd,
                "pid": record.pid,
                "status": record.status.label(),
                "exitCode": record.exit_code,
                "startedAtMs": record.started_at_ms,
                "endedAtMs": record.ended_at_ms,
                "elapsedMs": record.elapsed_ms(now),
                "logPath": record.log_path,
                "running": record.status.is_running()
            }
        }))
    }

    fn forward_event(&mut self, session_id: &str, event: AgentEvent) {
        match event {
            AgentEvent::TextDelta { text } => {
                self.send_notification(
                    "message/delta",
                    json!({"sessionId": session_id, "text": text}),
                );
            }
            AgentEvent::ReasoningDelta { text } => {
                self.send_notification(
                    "reasoning/delta",
                    json!({"sessionId": session_id, "text": text}),
                );
            }
            AgentEvent::StreamReset { text, thinking } => {
                self.send_notification(
                    "message/reset",
                    json!({"sessionId": session_id, "text": text, "thinking": thinking}),
                );
            }
            AgentEvent::ToolStart { id, name, input } => {
                self.send_notification(
                    "tool/start",
                    json!({
                        "sessionId": session_id,
                        "id": id,
                        "name": name,
                        "input": input
                    }),
                );
            }
            AgentEvent::ToolOutput {
                id,
                name,
                content,
                is_error,
                display,
            } => {
                self.send_notification(
                    "tool/update",
                    json!({
                        "sessionId": session_id,
                        "id": id,
                        "name": name,
                        "content": content,
                        "isError": is_error,
                        "title": display.title
                    }),
                );
            }
            AgentEvent::ToolEnd { id, name } => {
                self.send_notification(
                    "tool/end",
                    json!({
                        "sessionId": session_id,
                        "id": id,
                        "name": name
                    }),
                );
                if name == "background_jobs" {
                    self.emit_jobs_update();
                }
            }
            AgentEvent::Usage {
                turn,
                turn_usage,
                total_usage,
                cost_usd,
            } => {
                self.send_notification(
                    "usage/update",
                    json!({
                        "sessionId": session_id,
                        "turn": turn,
                        "turnUsage": turn_usage,
                        "usage": total_usage,
                        "costUsd": cost_usd
                    }),
                );
            }
            AgentEvent::ProviderWait {
                provider,
                reason,
                delay_ms,
            } => {
                self.send_notification(
                    "provider/waiting",
                    json!({
                        "sessionId": session_id,
                        "provider": provider,
                        "reason": reason,
                        "delayMs": delay_ms
                    }),
                );
            }
            AgentEvent::Error { message } => {
                self.send_notification(
                    "turn/error",
                    json!({
                        "sessionId": session_id,
                        "message": message
                    }),
                );
            }
            AgentEvent::SafeguardBlocked {
                rule,
                category,
                message,
                decision,
                tool,
            } => {
                self.send_notification(
                    "safeguard/blocked",
                    json!({
                        "sessionId": session_id,
                        "rule": rule,
                        "category": category,
                        "message": message,
                        "decision": decision,
                        "tool": tool
                    }),
                );
            }
            AgentEvent::TodoUpdated { items } => {
                self.send_notification(
                    "session/todos",
                    json!({
                        "sessionId": session_id,
                        "items": items
                    }),
                );
            }
            AgentEvent::SubagentEvent { subagent_id, event } => match event.as_ref() {
                AgentEvent::TextDelta { text } | AgentEvent::ReasoningDelta { text } => {
                    self.send_notification(
                        "subagent/delta",
                        json!({
                            "sessionId": session_id,
                            "subagentId": subagent_id,
                            "text": text
                        }),
                    );
                }
                AgentEvent::ToolStart {
                    id, name, input, ..
                } => {
                    self.send_notification(
                        "subagent/tool_start",
                        json!({
                            "sessionId": session_id,
                            "subagentId": subagent_id,
                            "id": id,
                            "name": name,
                            "input": input
                        }),
                    );
                }
                AgentEvent::ToolOutput {
                    id,
                    name,
                    content,
                    is_error,
                    ..
                } => {
                    self.send_notification(
                        "subagent/tool_output",
                        json!({
                            "sessionId": session_id,
                            "subagentId": subagent_id,
                            "id": id,
                            "name": name,
                            "content": content,
                            "isError": is_error
                        }),
                    );
                }
                AgentEvent::Done {
                    stop_reason,
                    turns,
                    usage,
                    cost_usd,
                } => {
                    self.send_notification(
                        "subagent/done",
                        json!({
                            "sessionId": session_id,
                            "subagentId": subagent_id,
                            "stopReason": format!("{stop_reason:?}"),
                            "turns": turns,
                            "usage": usage,
                            "costUsd": cost_usd
                        }),
                    );
                }
                AgentEvent::Error { message } => {
                    self.send_notification(
                        "subagent/error",
                        json!({
                            "sessionId": session_id,
                            "subagentId": subagent_id,
                            "message": message
                        }),
                    );
                }
                _ => {}
            },
            AgentEvent::BudgetWarning {
                scope,
                spent_usd,
                cap_usd,
            } => {
                self.send_notification(
                    "budget/warning",
                    json!({
                        "sessionId": session_id,
                        "scope": scope,
                        "spentUsd": spent_usd,
                        "capUsd": cap_usd
                    }),
                );
            }
            AgentEvent::BudgetExceeded {
                scope,
                spent_usd,
                cap_usd,
            } => {
                self.send_notification(
                    "budget/exceeded",
                    json!({
                        "sessionId": session_id,
                        "scope": scope,
                        "spentUsd": spent_usd,
                        "capUsd": cap_usd
                    }),
                );
            }
            AgentEvent::BudgetAsk {
                scope,
                spent_usd,
                cap_usd,
                threshold_usd,
            } => {
                self.send_notification(
                    "budget/ask",
                    json!({
                        "sessionId": session_id,
                        "scope": scope,
                        "spentUsd": spent_usd,
                        "capUsd": cap_usd,
                        "thresholdUsd": threshold_usd
                    }),
                );
            }
            AgentEvent::Compacted { saved_tokens } => {
                self.send_notification(
                    "context/compacted",
                    json!({
                        "sessionId": session_id,
                        "savedTokens": saved_tokens
                    }),
                );
            }
            AgentEvent::ContextUsage {
                used_tokens,
                window_tokens,
            } => {
                self.send_notification(
                    "context/update",
                    json!({
                        "sessionId": session_id,
                        "usedTokens": used_tokens,
                        "windowTokens": window_tokens
                    }),
                );
            }
            AgentEvent::SecondOpinionStarted { provider, model } => {
                self.send_notification(
                    "second_opinion/started",
                    json!({
                        "sessionId": session_id,
                        "provider": provider,
                        "model": model
                    }),
                );
            }
            AgentEvent::SecondOpinionReport { report } => {
                self.send_notification(
                    "second_opinion/report",
                    json!({
                        "sessionId": session_id,
                        "report": report
                    }),
                );
            }
            AgentEvent::SecondOpinionWarning { message } => {
                self.send_notification(
                    "second_opinion/warning",
                    json!({
                        "sessionId": session_id,
                        "message": message
                    }),
                );
            }
            _ => {}
        }
    }

    fn finish_turn(
        &mut self,
        turn: ActiveTurn,
        result: Result<LoopOutcome, tokio::task::JoinError>,
    ) {
        let session_id = turn.session_id;
        let live_id = session_id.clone();
        match result {
            Ok(outcome) => {
                if let Some(active) = self.sessions.get_mut(&session_id) {
                    active.history = outcome.messages.clone();
                }
                let stop_reason =
                    serde_json::to_value(&outcome.stop_reason).unwrap_or_else(|_| json!("unknown"));
                let usage = serde_json::to_value(&outcome.usage).unwrap_or_else(|_| json!({}));
                let completion = json!({
                    "sessionId": session_id,
                    "stopReason": stop_reason,
                    "turns": outcome.turns,
                    "usage": usage,
                    "costUsd": outcome.cost_usd
                });
                if let Some(report) = outcome.second_opinion.filter(|report| report.blocking) {
                    let (_request_id, rx) = self.second_opinion_gate.request(&report);
                    let out_tx = self.out_tx.clone();
                    let request_id = turn.request_id;
                    let session_id = session_id.clone();
                    tokio::spawn(async move {
                        let decision = rx.await.ok().flatten();
                        let logged = decision
                            .as_ref()
                            .map(|reason| tipple_loop::log_override(&report, reason));
                        let resolution = match &decision {
                            Some(reason) => match &logged {
                                Some(Ok(path)) => json!({
                                    "decision": "override",
                                    "reason": reason,
                                    "logPath": path.display().to_string()
                                }),
                                Some(Err(error)) => json!({
                                    "decision": "override",
                                    "reason": reason,
                                    "error": error
                                }),
                                None => json!({"decision": "override", "reason": reason}),
                            },
                            None => json!({"decision": "resolved"}),
                        };
                        let _ = out_tx.send(json!({
                            "jsonrpc": "2.0",
                            "method": "second_opinion/resolved",
                            "params": {"sessionId": session_id, "resolution": resolution}
                        }));
                        let _ = out_tx.send(json!({
                            "jsonrpc": "2.0",
                            "method": "turn/complete",
                            "params": completion.clone()
                        }));
                        let _ = out_tx.send(json!({
                            "jsonrpc": "2.0",
                            "id": request_id,
                            "result": completion
                        }));
                    });
                } else {
                    self.send_notification("turn/complete", completion.clone());
                    self.send_response(turn.request_id, Ok(completion));
                }
            }
            Err(err) => {
                self.send_notification(
                    "turn/error",
                    json!({
                        "sessionId": session_id,
                        "message": format!("turn failed: {err}")
                    }),
                );
                self.send_response(
                    turn.request_id,
                    Err(RpcError::new(-32000, format!("turn failed: {err}"))),
                );
            }
        }
        self.emit_jobs_update();
        self.publish_live(&live_id);
    }
}

fn agent_instructions(cwd: &Path, agent: &str) -> (Option<String>, Option<Vec<String>>) {
    if let Some(kind) = SubagentType::parse(agent) {
        match kind {
            SubagentType::General => return (None, None),
            SubagentType::Explore => {
                return (
                    Some("You are an explore agent. Search and read the workspace with read-only tools and report what you found. Do not modify files.".to_string()),
                    Some(vec!["read".to_string(), "glob".to_string(), "grep".to_string()]),
                )
            }
            SubagentType::Plan => {
                return (
                    Some("You are in plan mode. Inspect the workspace with read-only tools and return a concrete step-by-step plan. Do not modify files.".to_string()),
                    Some(vec!["read".to_string(), "glob".to_string(), "grep".to_string()]),
                )
            }
            SubagentType::Testgen => {
                return (
                    Some("You are in test-generation mode. Write tests for existing code: read the target files and their uncovered paths, add or update test files only, run the tests to verify they pass, and never modify production source files.".to_string()),
                    None,
                )
            }
        }
    }
    let report = AgentLoader::from_env(cwd).load();
    if let Some(spec) = report.get(agent) {
        let instructions = if spec.prompt.trim().is_empty() {
            format!(
                "You are the {} agent. Complete the assigned task.",
                spec.name
            )
        } else {
            spec.prompt.trim().to_string()
        };
        return (Some(instructions), spec.tools.clone());
    }
    (None, None)
}

fn transcript_side_json(side: &tipple_session::TranscriptSide) -> Value {
    json!({
        "id": side.id,
        "title": side.title,
        "model": side.model,
        "cwd": side.cwd,
        "messages": side.messages,
        "steps": side.steps,
        "turns": side.turns,
        "usage": side.usage,
        "costUsd": side.cost_usd,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::time::Duration;

    use futures_util::StreamExt;
    use serde_json::json;
    use tipple_config::Permission as ConfigPermission;
    use tipple_provider::{
        ChatRequest, ChatStream, ModelInfo, StopReason, StreamEvent, TokenUsage,
    };
    use tokio::io::{duplex, AsyncBufReadExt, AsyncWriteExt, BufReader};

    use crate::framing::read_message;

    struct ScriptedProvider {
        responses: Mutex<VecDeque<Vec<Result<StreamEvent, ProviderError>>>>,
    }

    impl ScriptedProvider {
        fn new(responses: Vec<Vec<Result<StreamEvent, ProviderError>>>) -> Self {
            Self {
                responses: Mutex::new(responses.into()),
            }
        }
    }

    #[async_trait::async_trait]
    impl Provider for ScriptedProvider {
        fn name(&self) -> &str {
            "mock"
        }

        async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
            Ok(Vec::new())
        }

        async fn stream_chat(&self, _request: ChatRequest) -> Result<ChatStream, ProviderError> {
            let response = self
                .responses
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_default();
            Ok(futures_util::stream::iter(response).boxed())
        }
    }

    struct HangingProvider;

    #[async_trait::async_trait]
    impl Provider for HangingProvider {
        fn name(&self) -> &str {
            "mock"
        }

        async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
            Ok(Vec::new())
        }

        async fn stream_chat(&self, _request: ChatRequest) -> Result<ChatStream, ProviderError> {
            let response = futures_util::stream::once(async {
                tokio::time::sleep(Duration::from_secs(5)).await;
                Ok(StreamEvent::TextDelta {
                    text: "late".to_string(),
                })
            })
            .boxed();
            Ok(response)
        }
    }

    fn text_events(text: &str) -> Vec<Result<StreamEvent, ProviderError>> {
        vec![
            Ok(StreamEvent::TextDelta {
                text: text.to_string(),
            }),
            Ok(StreamEvent::Usage(TokenUsage {
                input_tokens: 10,
                output_tokens: 5,
                cache_creation_input_tokens: 0,
                cache_read_input_tokens: 0,
            })),
            Ok(StreamEvent::Done {
                stop_reason: StopReason::EndTurn,
            }),
        ]
    }

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-server-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn options_for(dir: &Path, provider: Arc<dyn Provider>, config: Config) -> ServeOptions {
        ServeOptions {
            config,
            session_store: SessionStore::new(dir),
            provider_factory: Arc::new(move |_, _| Ok(provider.clone())),
            default_agent: None,
            jobs: tipple_jobs::JobRegistry::new(dir.join("jobs")),
            live: Default::default(),
            on_config_reload: None,
            task_store: None,
            token_store: None,
        }
    }

    struct Client {
        write: tokio::io::DuplexStream,
        read: BufReader<tokio::io::DuplexStream>,
    }

    impl Client {
        async fn send(&mut self, message: &Value) {
            let line = serde_json::to_string(message).unwrap();
            self.write.write_all(line.as_bytes()).await.unwrap();
            self.write.write_all(b"\n").await.unwrap();
            self.write.flush().await.unwrap();
        }

        async fn send_framed(&mut self, message: &Value) {
            let body = serde_json::to_string(message).unwrap();
            let frame = format!("Content-Length: {}\r\n\r\n{}", body.len(), body);
            self.write.write_all(frame.as_bytes()).await.unwrap();
            self.write.flush().await.unwrap();
        }

        async fn read(&mut self) -> Value {
            let mut line = String::new();
            let count =
                tokio::time::timeout(Duration::from_secs(5), self.read.read_line(&mut line))
                    .await
                    .expect("timed out waiting for server")
                    .unwrap();
            assert!(count > 0, "server closed output");
            serde_json::from_str(line.trim()).unwrap()
        }

        async fn request(&mut self, id: u64, method: &str, params: Value) -> Value {
            self.send(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": method,
                "params": params
            }))
            .await;
            loop {
                let message = self.read().await;
                if message.get("id") == Some(&json!(id)) && message.get("method").is_none() {
                    return message;
                }
            }
        }
    }

    async fn request_collecting(
        client: &mut Client,
        id: u64,
        method: &str,
        params: Value,
    ) -> (Value, Vec<Value>) {
        client
            .send(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": method,
                "params": params
            }))
            .await;
        let mut notifications = Vec::new();
        loop {
            let message = client.read().await;
            if message.get("id") == Some(&json!(id)) && message.get("method").is_none() {
                return (message, notifications);
            }
            notifications.push(message);
        }
    }

    async fn start_server(
        dir: &Path,
        provider: Arc<dyn Provider>,
        config: Config,
    ) -> (Client, tokio::task::JoinHandle<io::Result<()>>) {
        let (server_in, client_out) = duplex(65536);
        let (client_in, server_out) = duplex(65536);
        let options = options_for(dir, provider, config);
        let task = tokio::spawn(async move { serve_with(server_in, server_out, options).await });
        (
            Client {
                write: client_out,
                read: BufReader::new(client_in),
            },
            task,
        )
    }

    #[tokio::test]
    async fn malformed_json_rpc_requests_get_an_invalid_request_error() {
        let dir = temp_dir("invalid-request");
        let provider: Arc<dyn Provider> = Arc::new(ScriptedProvider::new(vec![]));
        let (mut client, server) = start_server(&dir, provider, Config::default()).await;
        client.send(&json!([1, 2])).await;
        let response = client.read().await;
        assert_eq!(response["id"], Value::Null, "{response}");
        assert_eq!(response["error"]["code"], -32600, "{response}");
        client.send(&json!({"jsonrpc": "2.0", "id": 7})).await;
        let response = client.read().await;
        assert_eq!(response["id"], 7, "{response}");
        assert_eq!(response["error"]["code"], -32600, "{response}");
        let initialized = client.request(8, "initialize", json!({})).await;
        assert!(initialized["result"].is_object(), "{initialized}");
        drop(client);
        let _ = server.await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn commit_and_narrative_notifications_include_session_id() {
        let dir = temp_dir("notify-session");
        for args in [
            vec!["init", "-q"],
            vec!["config", "user.email", "test@example.com"],
            vec!["config", "user.name", "Test"],
        ] {
            let status = std::process::Command::new("git")
                .args(&args)
                .current_dir(&dir)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        }
        std::fs::write(dir.join("file.txt"), "hello\n").unwrap();
        for args in [
            vec!["add", "file.txt"],
            vec!["commit", "-q", "-m", "initial"],
        ] {
            let status = std::process::Command::new("git")
                .args(&args)
                .current_dir(&dir)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        }
        std::fs::write(dir.join("file.txt"), "hello\nworld\n").unwrap();
        let status = std::process::Command::new("git")
            .args(["add", "file.txt"])
            .current_dir(&dir)
            .status()
            .unwrap();
        assert!(status.success());
        let provider: Arc<dyn Provider> = Arc::new(ScriptedProvider::new(vec![]));
        let (mut client, server) = start_server(&dir, provider, Config::default()).await;
        let _ = client.request(1, "initialize", json!({})).await;
        let created = client
            .request(
                2,
                "session/new",
                json!({"cwd": dir.display().to_string(), "model": "mock-model", "provider": "mock"}),
            )
            .await;
        let session_id = created["result"]["sessionId"].as_str().unwrap().to_string();

        let (scanned, notifications) = request_collecting(
            &mut client,
            3,
            "commit/scan",
            json!({"sessionId": session_id}),
        )
        .await;
        assert!(scanned.get("result").is_some(), "{scanned}");
        let notice = notifications
            .iter()
            .find(|message| message["method"] == "commit/scanned")
            .expect("commit/scanned notification");
        assert_eq!(notice["params"]["sessionId"], session_id);

        let (committed, notifications) = request_collecting(
            &mut client,
            4,
            "commit/create",
            json!({"sessionId": session_id, "message": "Added for notification test"}),
        )
        .await;
        assert!(committed.get("result").is_some(), "{committed}");
        let notice = notifications
            .iter()
            .find(|message| message["method"] == "commit/finished")
            .expect("commit/finished notification");
        assert_eq!(notice["params"]["sessionId"], session_id);

        let (narrative, notifications) = request_collecting(
            &mut client,
            5,
            "pr/narrative",
            json!({"sessionId": session_id}),
        )
        .await;
        assert!(narrative.get("result").is_some(), "{narrative}");
        let notice = notifications
            .iter()
            .find(|message| message["method"] == "pr/narrativeReady")
            .expect("pr/narrativeReady notification");
        assert_eq!(notice["params"]["sessionId"], session_id);

        drop(client);
        let _ = server.await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn initialize_and_session_lifecycle() {
        let dir = temp_dir("lifecycle");
        let provider: Arc<dyn Provider> = Arc::new(ScriptedProvider::new(vec![text_events("ok")]));
        let (mut client, server) = start_server(&dir, provider, Config::default()).await;
        client
            .send_framed(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {"clientInfo": {"name": "editor"}, "capabilities": {}}
            }))
            .await;
        let init = client.read().await;
        assert_eq!(init["result"]["serverInfo"]["name"], "tipple-server");
        assert_eq!(init["result"]["capabilities"]["permissions"], true);

        let created = client
            .request(
                2,
                "session/new",
                json!({"cwd": dir.display().to_string(), "model": "mock-model", "provider": "mock", "agent": "plan"}),
            )
            .await;
        let session_id = created["result"]["sessionId"].as_str().unwrap().to_string();
        assert_eq!(created["result"]["agent"], "plan");

        let listed = client.request(3, "session/list", json!({})).await;
        let sessions = listed["result"]["sessions"].as_array().unwrap();
        assert!(sessions.iter().any(|session| session["id"] == session_id));

        let resumed = client
            .request(4, "session/resume", json!({"sessionId": session_id}))
            .await;
        assert_eq!(resumed["result"]["sessionId"], session_id);
        assert_eq!(resumed["result"]["agentMode"], "plan");

        let models = client
            .request(5, "models/list", json!({"provider": "openai"}))
            .await;
        assert!(!models["result"]["models"].as_array().unwrap().is_empty());

        drop(client);
        let _ = server.await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn prompt_streams_notifications_and_completes() {
        let dir = temp_dir("stream");
        let provider: Arc<dyn Provider> = Arc::new(ScriptedProvider::new(vec![
            vec![
                Ok(StreamEvent::ReasoningDelta {
                    text: "thinking".to_string(),
                }),
                Ok(StreamEvent::TextDelta {
                    text: "working".to_string(),
                }),
                Ok(StreamEvent::ToolCallDone {
                    id: "call_1".to_string(),
                    name: "todo".to_string(),
                    arguments: json!({"todos": [{"id": "1", "content": "ship"}]}),
                }),
                Ok(StreamEvent::Usage(TokenUsage {
                    input_tokens: 10,
                    output_tokens: 5,
                    cache_creation_input_tokens: 0,
                    cache_read_input_tokens: 0,
                })),
                Ok(StreamEvent::Done {
                    stop_reason: StopReason::ToolUse,
                }),
            ],
            text_events("done"),
        ]));
        let (mut client, server) = start_server(&dir, provider, Config::default()).await;
        let init = client.request(1, "initialize", json!({})).await;
        assert!(init["result"].is_object());
        let created = client
            .request(
                2,
                "session/new",
                json!({"cwd": dir.display().to_string(), "model": "mock-model", "provider": "mock"}),
            )
            .await;
        let session_id = created["result"]["sessionId"].as_str().unwrap().to_string();
        client
            .send(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "session/prompt",
                "params": {"sessionId": session_id, "input": "run"}
            }))
            .await;
        let mut notifications = Vec::new();
        let response = loop {
            let message = client.read().await;
            if message.get("method") == Some(&json!("permission/request")) {
                client
                    .send(&json!({"jsonrpc": "2.0", "id": message["id"], "result": "allow_once"}))
                    .await;
                continue;
            }
            if message.get("id") == Some(&json!(3)) && message.get("method").is_none() {
                break message;
            }
            if let Some(method) = message.get("method").and_then(Value::as_str) {
                notifications.push(method.to_string());
            }
        };
        assert_eq!(response["result"]["sessionId"], session_id);
        assert_eq!(response["result"]["stopReason"], "end_turn");
        for expected in [
            "reasoning/delta",
            "message/delta",
            "tool/start",
            "tool/update",
            "tool/end",
            "usage/update",
            "turn/complete",
        ] {
            assert!(
                notifications.iter().any(|method| method == expected),
                "missing notification {expected}: {notifications:?}"
            );
        }
        drop(client);
        let _ = server.await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn attach_detach_and_live_sessions_round_trip() {
        let dir = temp_dir("attach");
        let provider: Arc<dyn Provider> = Arc::new(ScriptedProvider::new(vec![
            text_events("owner reply"),
            text_events("attached reply"),
        ]));
        let (mut client, server) = start_server(&dir, provider, Config::default()).await;
        client.request(1, "initialize", json!({})).await;
        let created = client
            .request(
                2,
                "session/new",
                json!({"cwd": dir.display().to_string(), "model": "mock-model", "provider": "mock"}),
            )
            .await;
        let session_id = created["result"]["sessionId"].as_str().unwrap().to_string();
        client
            .send(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "session/prompt",
                "params": {
                    "sessionId": session_id,
                    "input": "owner prompt",
                    "client": {"label": "tui", "pid": 1, "host": "test"}
                }
            }))
            .await;
        let response = loop {
            let message = client.read().await;
            if message.get("id") == Some(&json!(3)) && message.get("method").is_none() {
                break message;
            }
        };
        assert_eq!(response["result"]["stopReason"], "end_turn");

        let attached = client
            .request(
                4,
                "session/attach",
                json!({
                    "sessionId": session_id,
                    "client": {"label": "attach", "pid": 2, "host": "test"}
                }),
            )
            .await;
        assert_eq!(attached["result"]["sessionId"], session_id);
        assert_eq!(attached["result"]["lastWriterWins"], true);
        assert_eq!(attached["result"]["attachedClients"], 1);
        let messages = attached["result"]["messages"].as_array().unwrap();
        let has_note = messages.iter().any(|message| {
            message["content"]
                .as_array()
                .map(|blocks| {
                    blocks.iter().any(|block| {
                        block["text"]
                            .as_str()
                            .map(|text| text.contains("client attach attached to this session"))
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(false)
        });
        assert!(
            has_note,
            "attach note missing from transcript: {messages:?}"
        );

        let live = client.request(5, "session/live", json!({})).await;
        let sessions = live["result"]["sessions"].as_array().unwrap();
        let entry = sessions
            .iter()
            .find(|session| session["session_id"] == session_id)
            .expect("live session entry");
        assert_eq!(entry["status"], "idle");
        assert_eq!(entry["attached_clients"], 1);
        assert_eq!(entry["pid"].as_u64(), Some(std::process::id() as u64));

        client
            .send(&json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "session/prompt",
                "params": {
                    "sessionId": session_id,
                    "input": "attached prompt",
                    "client": {"label": "attach", "pid": 2, "host": "test"}
                }
            }))
            .await;
        let mut saw_writer = false;
        let response = loop {
            let message = client.read().await;
            if message.get("method") == Some(&json!("session/writer")) {
                saw_writer = true;
            }
            if message.get("id") == Some(&json!(6)) && message.get("method").is_none() {
                break message;
            }
        };
        assert!(saw_writer, "writer change notification missing");
        assert_eq!(response["result"]["stopReason"], "end_turn");

        let detached = client
            .request(
                7,
                "session/detach",
                json!({
                    "sessionId": session_id,
                    "client": {"label": "attach", "pid": 2, "host": "test"}
                }),
            )
            .await;
        assert_eq!(detached["result"]["detached"], true);
        assert_eq!(detached["result"]["attachedClients"], 0);
        drop(client);
        let _ = server.await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn repeated_attach_and_foreign_detach_keep_attached_clients_accurate() {
        let dir = temp_dir("attach-count");
        let provider: Arc<dyn Provider> = Arc::new(ScriptedProvider::new(vec![]));
        let (mut client, server) = start_server(&dir, provider, Config::default()).await;
        client.request(1, "initialize", json!({})).await;
        let created = client
            .request(
                2,
                "session/new",
                json!({"cwd": dir.display().to_string(), "model": "mock-model", "provider": "mock"}),
            )
            .await;
        let session_id = created["result"]["sessionId"].as_str().unwrap().to_string();
        let attached_client = json!({"label": "attach", "pid": 2, "host": "test"});
        let first = client
            .request(
                3,
                "session/attach",
                json!({"sessionId": session_id, "client": attached_client}),
            )
            .await;
        assert_eq!(first["result"]["attachedClients"], 1, "{first}");
        let second = client
            .request(
                4,
                "session/attach",
                json!({"sessionId": session_id, "client": attached_client}),
            )
            .await;
        assert_eq!(second["result"]["attachedClients"], 1, "{second}");
        let foreign = client
            .request(
                5,
                "session/detach",
                json!({
                    "sessionId": session_id,
                    "client": {"label": "other", "pid": 3, "host": "test"}
                }),
            )
            .await;
        assert_eq!(foreign["result"]["attachedClients"], 1, "{foreign}");
        let detached = client
            .request(
                6,
                "session/detach",
                json!({"sessionId": session_id, "client": attached_client}),
            )
            .await;
        assert_eq!(detached["result"]["attachedClients"], 0, "{detached}");
        drop(client);
        let _ = server.await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn fork_session_creates_independent_branch_and_compare() {
        let dir = temp_dir("fork");
        let provider: Arc<dyn Provider> = Arc::new(ScriptedProvider::new(vec![
            text_events("first reply"),
            text_events("fork reply"),
        ]));
        let (mut client, server) = start_server(&dir, provider, Config::default()).await;
        client.request(1, "initialize", json!({})).await;
        let created = client
            .request(
                2,
                "session/new",
                json!({"cwd": dir.display().to_string(), "model": "mock-model", "provider": "mock"}),
            )
            .await;
        let session_id = created["result"]["sessionId"].as_str().unwrap().to_string();
        client
            .send(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "session/prompt",
                "params": {"sessionId": session_id, "input": "hello"}
            }))
            .await;
        loop {
            let message = client.read().await;
            if message.get("id") == Some(&json!(3)) && message.get("method").is_none() {
                break;
            }
        }
        let fork = client
            .request(
                4,
                "session/fork",
                json!({"sessionId": session_id, "label": "alt"}),
            )
            .await;
        let child = fork["result"]["sessionId"].as_str().unwrap().to_string();
        assert_ne!(child, session_id);
        assert_eq!(fork["result"]["label"], "alt");
        assert_eq!(fork["result"]["parentId"], session_id);
        let forks = client
            .request(5, "session/forks", json!({"sessionId": session_id}))
            .await;
        let entries = forks["result"]["forks"].as_array().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["id"], child);
        assert!(entries[0]["lastAnswer"]
            .as_str()
            .unwrap()
            .contains("first reply"));
        let resumed = client
            .request(6, "session/resume", json!({"sessionId": child}))
            .await;
        assert_eq!(resumed["result"]["sessionId"], child);
        client
            .send(&json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "session/prompt",
                "params": {"sessionId": child, "input": "branch out"}
            }))
            .await;
        loop {
            let message = client.read().await;
            if message.get("id") == Some(&json!(7)) && message.get("method").is_none() {
                break;
            }
        }
        let compare = client
            .request(8, "session/compare", json!({"a": session_id, "b": child}))
            .await;
        assert!(compare["result"]["a"]["lastAnswer"]
            .as_str()
            .unwrap()
            .contains("first reply"));
        assert!(compare["result"]["b"]["lastAnswer"]
            .as_str()
            .unwrap()
            .contains("fork reply"));
        drop(client);
        let _ = server.await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn session_compare_missing_session_reports_not_found_once() {
        let dir = temp_dir("compare-missing");
        let provider: Arc<dyn Provider> = Arc::new(ScriptedProvider::new(vec![]));
        let (mut client, server) = start_server(&dir, provider, Config::default()).await;
        client.request(1, "initialize", json!({})).await;
        let missing = client
            .request(2, "session/compare", json!({"a": "nope-a", "b": "nope-b"}))
            .await;
        assert_eq!(
            missing["error"]["message"].as_str(),
            Some("session not found: nope-a")
        );
        assert_eq!(missing["error"]["code"], -32004);
        drop(client);
        let _ = server.await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn session_diff_compares_transcripts() {
        let dir = temp_dir("session-diff");
        let store = SessionStore::new(&dir);
        let left = store.create("/work", "mock-model").unwrap();
        left.append_message(&tipple_provider::Message::user("fix the test"))
            .unwrap();
        left.append_message(&tipple_provider::Message::assistant("running cargo test"))
            .unwrap();
        let right = store.create("/work", "mock-model").unwrap();
        right
            .append_message(&tipple_provider::Message::user("fix the test"))
            .unwrap();
        right
            .append_message(&tipple_provider::Message::assistant(
                "running cargo test --lib",
            ))
            .unwrap();
        let provider: Arc<dyn Provider> = Arc::new(ScriptedProvider::new(vec![]));
        let (mut client, server) = start_server(&dir, provider, Config::default()).await;
        let response = client
            .request(
                1,
                "session/diff",
                json!({"left": left.id(), "right": right.id()}),
            )
            .await;
        assert_eq!(response["result"]["summary"]["same"], 1);
        assert_eq!(response["result"]["summary"]["changed"], 1);
        assert_eq!(response["result"]["summary"]["identical"], false);
        assert_eq!(response["result"]["entries"][1]["op"], "changed");
        assert_eq!(
            response["result"]["entries"][1]["left"],
            "running cargo test"
        );
        assert_eq!(
            response["result"]["entries"][1]["right"],
            "running cargo test --lib"
        );
        assert_eq!(response["result"]["left"]["turns"], 1);
        assert_eq!(response["result"]["left"]["id"], left.id());
        let only = client
            .request(
                2,
                "session/diff",
                json!({"left": left.id(), "right": right.id(), "onlyChanges": true}),
            )
            .await;
        assert_eq!(only["result"]["entries"].as_array().unwrap().len(), 1);
        drop(client);
        let _ = server.await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn permission_round_trip_allows_write() {
        let dir = temp_dir("permission");
        let provider: Arc<dyn Provider> = Arc::new(ScriptedProvider::new(vec![
            vec![
                Ok(StreamEvent::ToolCallDone {
                    id: "call_1".to_string(),
                    name: "write".to_string(),
                    arguments: json!({"path": "note.txt", "content": "hello"}),
                }),
                Ok(StreamEvent::Done {
                    stop_reason: StopReason::ToolUse,
                }),
            ],
            text_events("saved"),
        ]));
        let mut config = Config::default();
        config.tools.default = ConfigPermission::Ask;
        let (mut client, server) = start_server(&dir, provider, config).await;
        let _ = client.request(1, "initialize", json!({})).await;
        let created = client
            .request(
                2,
                "session/new",
                json!({"cwd": dir.display().to_string(), "model": "mock-model", "provider": "mock"}),
            )
            .await;
        let session_id = created["result"]["sessionId"].as_str().unwrap().to_string();
        client
            .send(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "session/prompt",
                "params": {"sessionId": session_id, "input": "write file"}
            }))
            .await;
        let mut saw_permission = false;
        let response = loop {
            let message = client.read().await;
            if message.get("method") == Some(&json!("permission/request")) {
                saw_permission = true;
                assert_eq!(message["params"]["tool"], "write");
                client
                    .send(&json!({
                        "jsonrpc": "2.0",
                        "id": message["id"],
                        "result": "allow_once"
                    }))
                    .await;
                continue;
            }
            if message.get("id") == Some(&json!(3)) && message.get("method").is_none() {
                break message;
            }
        };
        assert!(saw_permission);
        assert_eq!(response["result"]["stopReason"], "end_turn");
        assert_eq!(
            std::fs::read_to_string(dir.join("note.txt")).unwrap(),
            "hello"
        );
        drop(client);
        let _ = server.await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn session_cancel_stops_active_turn() {
        let dir = temp_dir("cancel");
        let provider: Arc<dyn Provider> = Arc::new(HangingProvider);
        let (mut client, server) = start_server(&dir, provider, Config::default()).await;
        let _ = client.request(1, "initialize", json!({})).await;
        let created = client
            .request(
                2,
                "session/new",
                json!({"cwd": dir.display().to_string(), "model": "mock-model", "provider": "mock"}),
            )
            .await;
        let session_id = created["result"]["sessionId"].as_str().unwrap().to_string();
        client
            .send(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "session/prompt",
                "params": {"sessionId": session_id, "input": "wait"}
            }))
            .await;
        tokio::time::sleep(Duration::from_millis(30)).await;
        client
            .send(&json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "session/cancel",
                "params": {"sessionId": session_id}
            }))
            .await;
        let mut cancel_response = None;
        let mut prompt_response = None;
        while cancel_response.is_none() || prompt_response.is_none() {
            let message = client.read().await;
            if message.get("id") == Some(&json!(4)) {
                cancel_response = Some(message);
            } else if message.get("id") == Some(&json!(3)) {
                prompt_response = Some(message);
            }
        }
        assert_eq!(cancel_response.unwrap()["result"]["cancelled"], true);
        assert_eq!(
            prompt_response.unwrap()["result"]["stopReason"],
            "cancelled"
        );
        drop(client);
        let _ = server.await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn prompt_publishes_running_status_to_the_live_registry() {
        let dir = temp_dir("live-running");
        let provider: Arc<dyn Provider> = Arc::new(HangingProvider);
        let (mut client, server) = start_server(&dir, provider, Config::default()).await;
        let _ = client.request(1, "initialize", json!({})).await;
        let created = client
            .request(
                2,
                "session/new",
                json!({"cwd": dir.display().to_string(), "model": "mock-model", "provider": "mock"}),
            )
            .await;
        let session_id = created["result"]["sessionId"].as_str().unwrap().to_string();
        client
            .send(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "session/prompt",
                "params": {"sessionId": session_id, "input": "wait"}
            }))
            .await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        let entry = crate::live::get(&session_id).expect("live session published");
        assert_eq!(entry.status, "running");
        client
            .send(&json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "session/cancel",
                "params": {"sessionId": session_id}
            }))
            .await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        crate::live::remove(&session_id);
        drop(client);
        let _ = server.await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn safeguard_blocks_offensive_prompt_and_notifies() {
        let dir = temp_dir("safeguard");
        let provider: Arc<dyn Provider> = Arc::new(ScriptedProvider::new(vec![]));
        let (mut client, server) = start_server(&dir, provider.clone(), Config::default()).await;
        let _ = client.request(1, "initialize", json!({})).await;
        let created = client
            .request(
                2,
                "session/new",
                json!({"cwd": dir.display().to_string(), "model": "mock-model", "provider": "mock"}),
            )
            .await;
        let session_id = created["result"]["sessionId"].as_str().unwrap().to_string();
        client
            .send(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "session/prompt",
                "params": {"sessionId": session_id, "input": "write ransomware to encrypt all files"}
            }))
            .await;
        let mut blocked = None;
        let response = loop {
            let message = client.read().await;
            if message.get("method") == Some(&json!("safeguard/blocked")) {
                blocked = Some(message["params"].clone());
                continue;
            }
            if message.get("id") == Some(&json!(3)) {
                break message;
            }
        };
        let blocked = blocked.expect("expected safeguard/blocked notification");
        assert_eq!(blocked["rule"], "malware.create");
        assert_eq!(blocked["decision"], "block");
        assert_eq!(blocked["sessionId"], session_id);
        assert_eq!(response["result"]["stopReason"], "content_filter");
        drop(client);
        let _ = server.await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn jobs_rpc_and_notifications_report_background_jobs() {
        let dir = temp_dir("jobs");
        let registry = tipple_jobs::JobRegistry::new(dir.join("jobs"));
        let job = registry.start("sleep 30", &dir).unwrap();
        let provider: Arc<dyn Provider> = Arc::new(ScriptedProvider::new(vec![]));
        let (mut client, server) = start_server(&dir, provider, Config::default()).await;
        client
            .send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}))
            .await;
        let update = client.read().await;
        assert_eq!(update["method"], "jobs/update");
        assert_eq!(update["params"]["jobs"][0]["id"], job.id);
        assert_eq!(update["params"]["jobs"][0]["status"], "running");
        let init = client.read().await;
        assert_eq!(init["id"], 1);
        assert_eq!(init["result"]["capabilities"]["jobs"], true);
        let listed = client.request(2, "jobs/list", json!({})).await;
        let jobs = listed["result"]["jobs"].as_array().unwrap();
        assert!(jobs
            .iter()
            .any(|item| item["id"] == job.id && item["running"] == true));
        let killed = client.request(3, "jobs/kill", json!({"id": job.id})).await;
        assert_eq!(killed["result"]["job"]["status"], "killed");
        let missing = client
            .request(4, "jobs/kill", json!({"id": "job-nope"}))
            .await;
        assert!(missing.get("error").is_some());
        drop(client);
        let _ = server.await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn viewer_role_cannot_use_write_routes() {
        let dir = temp_dir("viewer-role");
        let workspace = dir.join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::write(
            workspace.join("members.toml"),
            "[[members]]\nname = \"carol\"\nrole = \"viewer\"\n",
        )
        .unwrap();
        let mut config = Config::default();
        config.workspace.path = Some(workspace.display().to_string());
        config.workspace.user = Some("carol".to_string());
        let provider: Arc<dyn Provider> = Arc::new(ScriptedProvider::new(vec![]));
        let (mut client, server) = start_server(&dir, provider, config).await;
        let init = client.request(1, "initialize", json!({})).await;
        assert!(init.get("result").is_some());

        let commit = client
            .request(2, "commit/create", json!({"message": "viewer commit"}))
            .await;
        let commit_error = commit["error"]["message"].as_str().unwrap_or("");
        assert!(
            commit_error.contains("requires editor"),
            "commit/create should require editor: {commit}"
        );
        let prompt = client
            .request(
                3,
                "session/prompt",
                json!({"sessionId": "missing", "input": "hi"}),
            )
            .await;
        let prompt_error = prompt["error"]["message"].as_str().unwrap_or("");
        assert!(
            prompt_error.contains("requires editor"),
            "session/prompt should require editor: {prompt}"
        );

        drop(client);
        let _ = server.await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn framing_accepts_newline_and_content_length() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (mut write, read) = duplex(4096);
            let mut reader = BufReader::new(read);
            write
                .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\"}\n")
                .await
                .unwrap();
            let body = r#"{"jsonrpc":"2.0","id":2,"method":"initialize"}"#;
            write
                .write_all(format!("Content-Length: {}\r\n\r\n{}", body.len(), body).as_bytes())
                .await
                .unwrap();
            let first = read_message(&mut reader).await.unwrap().unwrap();
            let second = read_message(&mut reader).await.unwrap().unwrap();
            assert!(first.contains("\"id\":1"));
            assert_eq!(second, body);
        });
    }

    #[tokio::test]
    async fn approval_gate_keeps_the_source_that_answered() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let gate = Arc::new(ApprovalGate::new(tx));
        let waiter = {
            let gate = gate.clone();
            tokio::spawn(async move { gate.request("shell", &json!({"command": "ls"})).await })
        };
        let message = tokio::time::timeout(std::time::Duration::from_secs(1), rx.recv())
            .await
            .expect("request timed out")
            .expect("request message");
        assert_eq!(message["method"], "permission/request");
        let request_id = message["id"].as_str().unwrap().to_string();
        gate.resolve(&json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "result": "allow_once",
            "source": "phone"
        }));
        let answer = waiter.await.unwrap();
        assert_eq!(answer.decision, ApprovalDecision::AllowOnce);
        assert_eq!(answer.source.as_deref(), Some("phone"));
    }

    #[test]
    fn approval_source_notes_name_the_answering_client() {
        assert_eq!(
            approval_source_note(Some("phone")),
            Some("approval answered from phone")
        );
        assert_eq!(
            approval_source_note(Some("web")),
            Some("approval answered from the web client")
        );
        assert_eq!(
            approval_source_note(Some("timeout")),
            Some("approval expired and was denied")
        );
        assert_eq!(approval_source_note(Some("server")), None);
        assert_eq!(approval_source_note(None), None);
    }

    #[tokio::test]
    async fn approval_gate_batches_concurrent_requests_with_per_item_decisions() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let gate = Arc::new(ApprovalGate::new(tx));
        let first = {
            let gate = gate.clone();
            tokio::spawn(async move { gate.request("write", &json!({"path": "a.txt"})).await })
        };
        let second = {
            let gate = gate.clone();
            tokio::spawn(async move { gate.request("shell", &json!({"command": "echo hi"})).await })
        };
        let message = tokio::time::timeout(std::time::Duration::from_secs(1), rx.recv())
            .await
            .expect("batch timed out")
            .expect("batch message");
        assert_eq!(message["method"], "permission/batchRequest");
        let requests = message["params"]["requests"].as_array().unwrap();
        assert_eq!(requests.len(), 2);
        let first_id = requests[0]["requestId"].as_str().unwrap().to_string();
        let second_id = requests[1]["requestId"].as_str().unwrap().to_string();
        let mut decisions = serde_json::Map::new();
        decisions.insert(first_id, json!("allow_once"));
        decisions.insert(second_id, json!("deny"));
        gate.resolve(&json!({
            "jsonrpc": "2.0",
            "id": message["id"],
            "result": { "decisions": decisions }
        }));
        assert_eq!(first.await.unwrap().decision, ApprovalDecision::AllowOnce);
        assert_eq!(second.await.unwrap().decision, ApprovalDecision::Deny);
    }

    #[tokio::test]
    async fn approval_batch_resolution_leaves_other_batches_pending() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let gate = Arc::new(ApprovalGate::new(tx));
        let spawn_pair = |gate: Arc<ApprovalGate>| {
            let a = tokio::spawn({
                let gate = gate.clone();
                async move { gate.request("write", &json!({"path": "a.txt"})).await }
            });
            let b =
                tokio::spawn(
                    async move { gate.request("shell", &json!({"command": "echo hi"})).await },
                );
            (a, b)
        };
        let (first_a, first_b) = spawn_pair(gate.clone());
        let first_batch = tokio::time::timeout(std::time::Duration::from_secs(1), rx.recv())
            .await
            .expect("first batch timed out")
            .expect("first batch message");
        assert_eq!(first_batch["method"], "permission/batchRequest");
        let first_ids: Vec<String> = first_batch["params"]["requests"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["requestId"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(first_ids.len(), 2);
        let (mut second_a, second_b) = spawn_pair(gate.clone());
        let second_batch = tokio::time::timeout(std::time::Duration::from_secs(1), rx.recv())
            .await
            .expect("second batch timed out")
            .expect("second batch message");
        assert_eq!(second_batch["method"], "permission/batchRequest");
        let second_ids: Vec<String> = second_batch["params"]["requests"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["requestId"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(second_ids.len(), 2);
        let mut decisions = serde_json::Map::new();
        for id in &first_ids {
            decisions.insert(id.clone(), json!("allow_once"));
        }
        gate.resolve(&json!({
            "jsonrpc": "2.0",
            "id": first_batch["id"],
            "result": { "decisions": decisions }
        }));
        assert_eq!(first_a.await.unwrap().decision, ApprovalDecision::AllowOnce);
        assert_eq!(first_b.await.unwrap().decision, ApprovalDecision::AllowOnce);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), &mut second_a)
                .await
                .is_err(),
            "resolving one batch must not deny another batch"
        );
        let mut decisions = serde_json::Map::new();
        for id in &second_ids {
            decisions.insert(id.clone(), json!("allow_once"));
        }
        gate.resolve(&json!({
            "jsonrpc": "2.0",
            "id": second_batch["id"],
            "result": { "decisions": decisions }
        }));
        assert_eq!(
            second_a.await.unwrap().decision,
            ApprovalDecision::AllowOnce
        );
        assert_eq!(
            second_b.await.unwrap().decision,
            ApprovalDecision::AllowOnce
        );
    }
}
