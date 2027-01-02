use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::approvals::{ApprovalRelay, APPROVAL_PAGE};
use crate::tokens::WorkspaceTokenStore;
use crate::{serve_with, ServeOptions};

const WEB_UI: &str = include_str!("web_ui.html");
const FAVICON: &str = include_str!("../../../assets/brand/tipple-icon.svg");
const MAX_HEADER_LINE: usize = 16 * 1024;
const MAX_HEADERS: usize = 128;
const MAX_BODY: usize = 32 * 1024 * 1024;
const LOGIN_MAX_FAILURES: usize = 5;
const LOGIN_FAILURE_WINDOW: Duration = Duration::from_secs(60);
const LOGIN_LOCKOUT: Duration = Duration::from_secs(30);

#[derive(Default)]
struct LoginThrottle {
    failures: VecDeque<Instant>,
    blocked_until: Option<Instant>,
}

impl LoginThrottle {
    fn retry_after(&mut self, now: Instant) -> Option<Duration> {
        let until = self.blocked_until?;
        if now >= until {
            self.blocked_until = None;
            self.failures.clear();
            return None;
        }
        Some(until.saturating_duration_since(now))
    }

    fn record_failure(&mut self, now: Instant) {
        while let Some(front) = self.failures.front() {
            if now.saturating_duration_since(*front) > LOGIN_FAILURE_WINDOW {
                self.failures.pop_front();
            } else {
                break;
            }
        }
        self.failures.push_back(now);
        if self.failures.len() >= LOGIN_MAX_FAILURES {
            self.blocked_until = Some(now + LOGIN_LOCKOUT);
            self.failures.clear();
        }
    }

    fn record_success(&mut self) {
        self.failures.clear();
        self.blocked_until = None;
    }
}

pub struct WebHandle {
    pub addr: SocketAddr,
    pub token: String,
    pub task: JoinHandle<io::Result<()>>,
    bridge: Arc<Bridge>,
    shutdown: Option<oneshot::Sender<()>>,
}

impl WebHandle {
    pub fn url(&self) -> String {
        format!("http://{}/ui?token={}", self.addr, self.token)
    }

    pub async fn shutdown(&mut self) -> io::Result<()> {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        match (&mut self.task).await {
            Ok(result) => result,
            Err(err) if err.is_cancelled() => Ok(()),
            Err(err) => Err(io::Error::other(err.to_string())),
        }
    }
}

pub fn generate_token() -> String {
    let mut bytes = [0u8; 24];
    if let Ok(mut file) = std::fs::File::open("/dev/urandom") {
        use std::io::Read;
        if file.read_exact(&mut bytes).is_ok() {
            return bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        }
    }
    let mut state = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0)
        ^ (std::process::id() as u64).rotate_left(17)
        ^ (&bytes as *const _ as u64);
    let mut token = String::with_capacity(48);
    for _ in 0..6 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        token.push_str(&format!("{state:016x}"));
    }
    token
}

pub async fn bind_web(
    host: &str,
    port: u16,
    token: String,
    options: ServeOptions,
) -> io::Result<WebHandle> {
    let listener = TcpListener::bind((host, port)).await?;
    let addr = listener.local_addr()?;
    let mut options = options;
    options.live = crate::LiveOptions {
        transport: "web".to_string(),
        url: Some(format!("http://{addr}")),
        token: Some(token.clone()),
    };
    let status = json!({
        "name": "Tipple",
        "version": env!("CARGO_PKG_VERSION"),
        "provider": options.config.general.default_provider,
        "model": options.config.general.default_model,
    });
    let bridge = Arc::new(Bridge::start(
        token.clone(),
        status,
        options,
        format!("http://{addr}"),
    )?);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let bridge_for_task = bridge.clone();
    let task =
        tokio::spawn(async move { serve_web_with(listener, bridge_for_task, shutdown_rx).await });
    Ok(WebHandle {
        addr,
        token,
        task,
        bridge,
        shutdown: Some(shutdown_tx),
    })
}

pub async fn serve_web_with(
    listener: TcpListener,
    bridge: Arc<Bridge>,
    mut shutdown: oneshot::Receiver<()>,
) -> io::Result<()> {
    let mut ctrl_c = Box::pin(async {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    });
    loop {
        tokio::select! {
            _ = &mut shutdown => {
                bridge.shutdown_tasks().await;
                break;
            }
            _ = &mut ctrl_c => {
                bridge.shutdown_tasks().await;
                break;
            }
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                let bridge = bridge.clone();
                tokio::spawn(async move {
                    let _ = handle_connection(stream, bridge).await;
                });
            }
        }
    }
    Ok(())
}

const EVENT_HISTORY: usize = 512;
const MAX_CONCURRENT_TASKS: usize = 1;
const MAX_QUEUED_TASKS: usize = 32;
const MAX_RETAINED_TASKS: usize = 128;
const MAX_TASK_PROMPT_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum TaskStatus {
    Queued,
    Running,
    Completed,
    Failed,
    Canceled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskRecord {
    id: String,
    prompt: String,
    cwd: Option<String>,
    status: TaskStatus,
    session_id: Option<String>,
    result: Option<Value>,
    error: Option<String>,
    created_at: u64,
    #[serde(default)]
    started_at: Option<u64>,
    #[serde(default)]
    finished_at: Option<u64>,
    #[serde(skip)]
    metrics_recorded: bool,
}

#[derive(Debug, Default)]
struct TaskMetrics {
    completed_total: u64,
    failed_total: u64,
    canceled_total: u64,
    latency_ms_total: u64,
    latency_count: u64,
    input_tokens_total: u64,
    output_tokens_total: u64,
}

enum CancelOutcome {
    Canceled(TaskRecord),
    Conflict,
    NotFound,
}

#[derive(Debug, Default)]
struct TaskStore {
    next_id: u64,
    tasks: BTreeMap<String, TaskRecord>,
    pending_path: Option<std::path::PathBuf>,
    metrics: TaskMetrics,
}

impl TaskStore {
    fn with_pending_path(pending_path: Option<std::path::PathBuf>) -> Self {
        let mut store = Self {
            pending_path,
            ..Default::default()
        };
        store.recover_pending();
        store
    }

    fn recover_pending(&mut self) {
        let Some(path) = self.pending_path.clone() else {
            return;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return;
        };
        let records: Vec<TaskRecord> = match serde_json::from_str(&text) {
            Ok(records) => records,
            Err(_) => {
                let _ = std::fs::remove_file(&path);
                return;
            }
        };
        let mut interrupted = 0;
        for mut task in records {
            if matches!(task.status, TaskStatus::Queued | TaskStatus::Running) {
                task.status = TaskStatus::Failed;
                task.error = Some("server restarted before the task finished".to_string());
                interrupted += 1;
            }
            if let Some(number) = task
                .id
                .strip_prefix("task-")
                .and_then(|value| value.parse::<u64>().ok())
            {
                self.next_id = self.next_id.max(number);
            }
            self.tasks.insert(task.id.clone(), task);
        }
        if interrupted > 0 {
            eprintln!(
                "tipple: marked {interrupted} interrupted headless task(s) failed after restart"
            );
        }
        self.persist_pending();
    }

    fn persist_pending(&self) {
        let Some(path) = &self.pending_path else {
            return;
        };
        let pending: Vec<&TaskRecord> = self
            .tasks
            .values()
            .filter(|task| matches!(task.status, TaskStatus::Queued | TaskStatus::Running))
            .collect();
        if pending.is_empty() {
            let _ = std::fs::remove_file(path);
            return;
        }
        let Some(parent) = path.parent() else {
            return;
        };
        let _ = std::fs::create_dir_all(parent);
        let Ok(text) = serde_json::to_string(&pending) else {
            return;
        };
        let temp = path.with_extension("tmp");
        if std::fs::write(&temp, text).is_ok() {
            let _ = std::fs::rename(&temp, path);
        }
    }

    fn queued_count(&self) -> usize {
        self.tasks
            .values()
            .filter(|task| task.status == TaskStatus::Queued)
            .count()
    }

    fn enqueue(&mut self, prompt: String, cwd: Option<String>) -> Option<TaskRecord> {
        if self.queued_count() >= MAX_QUEUED_TASKS {
            return None;
        }
        self.next_id += 1;
        let id = format!("task-{}", self.next_id);
        let record = TaskRecord {
            id: id.clone(),
            prompt,
            cwd,
            status: TaskStatus::Queued,
            session_id: None,
            result: None,
            error: None,
            created_at: now_millis(),
            started_at: None,
            finished_at: None,
            metrics_recorded: false,
        };
        self.tasks.insert(id, record.clone());
        self.prune_terminal();
        self.persist_pending();
        Some(record)
    }

    fn prune_terminal(&mut self) {
        while self.tasks.len() > MAX_RETAINED_TASKS {
            let oldest = self
                .tasks
                .values()
                .filter(|task| !matches!(task.status, TaskStatus::Queued | TaskStatus::Running))
                .min_by_key(|task| {
                    (
                        task.created_at,
                        task.id
                            .strip_prefix("task-")
                            .and_then(|value| value.parse::<u64>().ok())
                            .unwrap_or(u64::MAX),
                    )
                })
                .map(|task| task.id.clone());
            let Some(id) = oldest else {
                break;
            };
            self.tasks.remove(&id);
        }
    }

    fn record_metrics(&mut self, id: &str) {
        let Some(task) = self.tasks.get_mut(id) else {
            return;
        };
        if task.metrics_recorded
            || !matches!(
                task.status,
                TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Canceled
            )
        {
            return;
        }
        task.metrics_recorded = true;
        let status = task.status;
        let latency = match (task.started_at, task.finished_at) {
            (Some(start), Some(end)) if end >= start => Some(end - start),
            _ => None,
        };
        let (input_tokens, output_tokens) = task
            .result
            .as_ref()
            .and_then(|result| result.get("usage"))
            .map(|usage| {
                let input = usage
                    .get("input_tokens")
                    .or_else(|| usage.get("inputTokens"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let output = usage
                    .get("output_tokens")
                    .or_else(|| usage.get("outputTokens"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                (input, output)
            })
            .unwrap_or((0, 0));
        match status {
            TaskStatus::Completed => self.metrics.completed_total += 1,
            TaskStatus::Failed => self.metrics.failed_total += 1,
            TaskStatus::Canceled => self.metrics.canceled_total += 1,
            _ => {}
        }
        if let Some(latency) = latency {
            self.metrics.latency_ms_total += latency;
            self.metrics.latency_count += 1;
        }
        self.metrics.input_tokens_total += input_tokens;
        self.metrics.output_tokens_total += output_tokens;
    }

    fn render_prometheus(&self) -> String {
        let counts = self.counts();
        let mut out = String::new();
        out.push_str("# HELP tipple_tasks Current headless tasks by status.\n");
        out.push_str("# TYPE tipple_tasks gauge\n");
        for status in ["queued", "running", "completed", "failed", "canceled"] {
            out.push_str(&format!(
                "tipple_tasks{{status=\"{status}\"}} {}\n",
                counts.get(status).and_then(Value::as_u64).unwrap_or(0)
            ));
        }
        out.push_str(
            "# HELP tipple_tasks_finished_total Total headless tasks by terminal status.\n",
        );
        out.push_str("# TYPE tipple_tasks_finished_total counter\n");
        out.push_str(&format!(
            "tipple_tasks_finished_total{{status=\"completed\"}} {}\n",
            self.metrics.completed_total
        ));
        out.push_str(&format!(
            "tipple_tasks_finished_total{{status=\"failed\"}} {}\n",
            self.metrics.failed_total
        ));
        out.push_str(&format!(
            "tipple_tasks_finished_total{{status=\"canceled\"}} {}\n",
            self.metrics.canceled_total
        ));
        out.push_str("# HELP tipple_task_latency_seconds Headless task latency from start to terminal state.\n");
        out.push_str("# TYPE tipple_task_latency_seconds summary\n");
        out.push_str(&format!(
            "tipple_task_latency_seconds_sum {:.6}\n",
            self.metrics.latency_ms_total as f64 / 1000.0
        ));
        out.push_str(&format!(
            "tipple_task_latency_seconds_count {}\n",
            self.metrics.latency_count
        ));
        out.push_str("# HELP tipple_task_tokens_total Total tokens reported by headless tasks.\n");
        out.push_str("# TYPE tipple_task_tokens_total counter\n");
        out.push_str(&format!(
            "tipple_task_tokens_total{{direction=\"input\"}} {}\n",
            self.metrics.input_tokens_total
        ));
        out.push_str(&format!(
            "tipple_task_tokens_total{{direction=\"output\"}} {}\n",
            self.metrics.output_tokens_total
        ));
        out
    }

    fn cancel(&mut self, id: &str) -> CancelOutcome {
        let outcome = match self.tasks.get_mut(id) {
            None => return CancelOutcome::NotFound,
            Some(task) => match task.status {
                TaskStatus::Queued => {
                    task.status = TaskStatus::Canceled;
                    task.error = Some("canceled before start".to_string());
                    task.finished_at = Some(now_millis());
                    CancelOutcome::Canceled(task.clone())
                }
                TaskStatus::Canceled => CancelOutcome::Canceled(task.clone()),
                _ => CancelOutcome::Conflict,
            },
        };
        if matches!(outcome, CancelOutcome::Canceled(_)) {
            self.record_metrics(id);
            self.persist_pending();
        }
        outcome
    }

    fn cancel_queued(&mut self, reason: &str) -> usize {
        let mut canceled = Vec::new();
        for task in self.tasks.values_mut() {
            if task.status == TaskStatus::Queued {
                task.status = TaskStatus::Canceled;
                task.error = Some(reason.to_string());
                task.finished_at = Some(now_millis());
                canceled.push(task.id.clone());
            }
        }
        for id in &canceled {
            self.record_metrics(id);
        }
        if !canceled.is_empty() {
            self.persist_pending();
        }
        canceled.len()
    }

    fn cancel_running(&mut self, reason: &str) -> usize {
        let mut canceled = Vec::new();
        for task in self.tasks.values_mut() {
            if task.status == TaskStatus::Running {
                task.status = TaskStatus::Canceled;
                task.error = Some(reason.to_string());
                task.finished_at = Some(now_millis());
                canceled.push(task.id.clone());
            }
        }
        for id in &canceled {
            self.record_metrics(id);
        }
        if !canceled.is_empty() {
            self.persist_pending();
        }
        canceled.len()
    }

    fn running_session(&self) -> Option<String> {
        self.tasks
            .values()
            .find(|task| task.status == TaskStatus::Running)
            .and_then(|task| task.session_id.clone())
    }

    fn has_running(&self) -> bool {
        self.tasks
            .values()
            .any(|task| task.status == TaskStatus::Running)
    }

    fn counts(&self) -> Value {
        let mut counts = BTreeMap::<&str, u64>::new();
        for status in [
            TaskStatus::Queued,
            TaskStatus::Running,
            TaskStatus::Completed,
            TaskStatus::Failed,
            TaskStatus::Canceled,
        ] {
            counts.insert(
                match status {
                    TaskStatus::Queued => "queued",
                    TaskStatus::Running => "running",
                    TaskStatus::Completed => "completed",
                    TaskStatus::Failed => "failed",
                    TaskStatus::Canceled => "canceled",
                },
                0,
            );
        }
        for task in self.tasks.values() {
            let key = match task.status {
                TaskStatus::Queued => "queued",
                TaskStatus::Running => "running",
                TaskStatus::Completed => "completed",
                TaskStatus::Failed => "failed",
                TaskStatus::Canceled => "canceled",
            };
            if let Some(count) = counts.get_mut(key) {
                *count += 1;
            }
        }
        json!(counts)
    }
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

async fn bridge_call(
    in_tx: &mpsc::UnboundedSender<String>,
    pending: &Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>,
    request_id: String,
    method: &str,
    params: Value,
) -> io::Result<Value> {
    let id = Value::String(request_id);
    let message = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    });
    let (tx, rx) = oneshot::channel();
    pending.lock().unwrap().insert(id_key(&id), tx);
    in_tx
        .send(message.to_string())
        .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "app-server closed"))?;
    rx.await
        .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "app-server closed"))
}

#[derive(Debug, Clone)]
struct EventRecord {
    id: u64,
    value: Value,
}

struct Bridge {
    token: String,
    status: Value,
    in_tx: mpsc::UnboundedSender<String>,
    events: broadcast::Sender<Value>,
    numbered_events: broadcast::Sender<EventRecord>,
    event_history: Arc<Mutex<VecDeque<EventRecord>>>,
    tasks: Arc<Mutex<TaskStore>>,
    task_tx: mpsc::UnboundedSender<String>,
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>,
    relay: Arc<ApprovalRelay>,
    login: Arc<Mutex<LoginThrottle>>,
    tokens: WorkspaceTokenStore,
    next_id: AtomicU64,
    shutting_down: AtomicBool,
}

impl Bridge {
    fn start(
        token: String,
        status: Value,
        options: ServeOptions,
        addr_url: String,
    ) -> io::Result<Self> {
        let task_store_path = options.task_store.clone();
        let token_store_path = options.token_store.clone().unwrap_or_else(|| {
            tipple_config::paths()
                .state_dir
                .join("workspace-tokens.json")
        });
        let approval_config = options.config.approval_push.clone();
        let public_url = if approval_config.public_url.trim().is_empty() {
            addr_url
        } else {
            approval_config.public_url.trim().to_string()
        };
        let (in_tx, mut in_rx) = mpsc::unbounded_channel::<String>();
        let (server_io, bridge_io) = tokio::io::duplex(1024 * 1024);
        let (server_read, server_write) = tokio::io::split(server_io);
        tokio::spawn(async move {
            let _ = serve_with(server_read, server_write, options).await;
        });
        let (bridge_read, mut bridge_write) = tokio::io::split(bridge_io);
        tokio::spawn(async move {
            while let Some(line) = in_rx.recv().await {
                if bridge_write.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
                if bridge_write.write_all(b"\n").await.is_err() {
                    break;
                }
                if bridge_write.flush().await.is_err() {
                    break;
                }
            }
        });
        let (events, _) = broadcast::channel::<Value>(1024);
        let (numbered_events, _) = broadcast::channel::<EventRecord>(1024);
        let event_history = Arc::new(Mutex::new(VecDeque::<EventRecord>::new()));
        {
            let raw_events = events.clone();
            let numbered = numbered_events.clone();
            let history = event_history.clone();
            let mut rx = raw_events.subscribe();
            tokio::spawn(async move {
                let mut next_event_id = 0u64;
                loop {
                    match rx.recv().await {
                        Ok(value) => {
                            next_event_id += 1;
                            let record = EventRecord {
                                id: next_event_id,
                                value,
                            };
                            {
                                let mut entries = history.lock().unwrap();
                                entries.push_back(record.clone());
                                while entries.len() > EVENT_HISTORY {
                                    entries.pop_front();
                                }
                            }
                            let _ = numbered.send(record);
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            });
        }
        let events_for_reader = events.clone();
        let pending = Arc::new(Mutex::new(HashMap::<String, oneshot::Sender<Value>>::new()));
        let pending_for_reader = pending.clone();
        let relay = Arc::new(ApprovalRelay::new(
            approval_config,
            public_url,
            token.clone(),
            in_tx.clone(),
            events.clone(),
        ));
        let relay_for_reader = relay.clone();
        let tasks = Arc::new(Mutex::new(TaskStore::with_pending_path(task_store_path)));
        let (task_tx, task_rx) = mpsc::unbounded_channel::<String>();
        let task_rx = Arc::new(tokio::sync::Mutex::new(task_rx));
        for _ in 0..MAX_CONCURRENT_TASKS {
            let tasks = tasks.clone();
            let in_tx = in_tx.clone();
            let pending = pending.clone();
            let task_rx = task_rx.clone();
            tokio::spawn(async move {
                loop {
                    let task_id = task_rx.lock().await.recv().await;
                    let Some(task_id) = task_id else {
                        break;
                    };
                    run_headless_task(task_id, tasks.clone(), in_tx.clone(), pending.clone()).await;
                }
            });
        }
        tokio::spawn(async move {
            let mut reader = BufReader::new(bridge_read);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
                    continue;
                };
                if value.get("method").is_none() {
                    if let Some(id) = value.get("id") {
                        let key = id_key(id);
                        if let Some(tx) = pending_for_reader.lock().unwrap().remove(&key) {
                            let _ = tx.send(value);
                            continue;
                        }
                    }
                }
                match value.get("method").and_then(Value::as_str) {
                    Some("permission/request") => relay_for_reader.forward(&value),
                    Some("permission/batchRequest") => relay_for_reader.forward_batch(&value),
                    _ => {}
                }
                let _ = events_for_reader.send(value);
            }
        });
        Ok(Self {
            token,
            status,
            in_tx,
            events,
            numbered_events,
            event_history,
            tasks,
            task_tx,
            pending,
            relay,
            login: Arc::new(Mutex::new(LoginThrottle::default())),
            tokens: WorkspaceTokenStore::new(token_store_path),
            next_id: AtomicU64::new(1),
            shutting_down: AtomicBool::new(false),
        })
    }

    fn send_line(&self, value: &Value) -> io::Result<()> {
        self.in_tx
            .send(value.to_string())
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "app-server closed"))?;
        self.relay.resolve_from_response(value);
        Ok(())
    }

    async fn request(&self, method: &str, params: Value) -> io::Result<Value> {
        let id = Value::String(format!(
            "web-{}",
            self.next_id.fetch_add(1, Ordering::SeqCst)
        ));
        let message = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id_key(&id), tx);
        self.send_line(&message)?;
        rx.await
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "app-server closed"))
    }

    async fn rpc(&self, message: Value) -> io::Result<Option<Value>> {
        let has_method = message.get("method").and_then(Value::as_str).is_some();
        if !has_method {
            self.send_line(&message)?;
            return Ok(None);
        }
        let id = match message.get("id") {
            Some(id) => id.clone(),
            None => {
                self.send_line(&message)?;
                return Ok(None);
            }
        };
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id_key(&id), tx);
        self.send_line(&message)?;
        let response = rx
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "app-server closed"))?;
        Ok(Some(response))
    }
}

fn id_key(id: &Value) -> String {
    serde_json::to_string(id).unwrap_or_else(|_| "null".to_string())
}

fn session_id_from_response(value: &Value) -> Option<String> {
    value
        .get("result")
        .and_then(|result| result.get("sessionId"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn resolve_workspace_cwd(cwd: Option<&str>) -> Result<String, String> {
    resolve_scoped_cwd(cwd, None)
}

fn resolve_scoped_cwd(cwd: Option<&str>, root: Option<&str>) -> Result<String, String> {
    let root = match root {
        Some(root) => std::path::PathBuf::from(root)
            .canonicalize()
            .map_err(|_| "workspace root is unavailable".to_string())?,
        None => std::env::current_dir()
            .and_then(|path| path.canonicalize())
            .map_err(|_| "workspace root is unavailable".to_string())?,
    };
    let requested = match cwd {
        Some(value) if !value.trim().is_empty() => std::path::PathBuf::from(value),
        _ => root.clone(),
    };
    let resolved = requested
        .canonicalize()
        .map_err(|_| "cwd does not exist".to_string())?;
    if !resolved.is_dir() {
        return Err("cwd is not a directory".to_string());
    }
    if !resolved.starts_with(&root) {
        return Err("cwd must be inside the workspace root".to_string());
    }
    Ok(resolved.to_string_lossy().into_owned())
}

async fn run_headless_task(
    task_id: String,
    tasks: Arc<Mutex<TaskStore>>,
    in_tx: mpsc::UnboundedSender<String>,
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>,
) {
    let (prompt, cwd) = {
        let mut store = tasks.lock().unwrap();
        let Some(task) = store.tasks.get_mut(&task_id) else {
            return;
        };
        if task.status != TaskStatus::Queued {
            return;
        }
        task.status = TaskStatus::Running;
        task.started_at = Some(now_millis());
        (task.prompt.clone(), task.cwd.clone())
    };
    let cwd = cwd.unwrap_or_else(|| {
        std::env::current_dir()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|_| ".".to_string())
    });
    if !std::path::Path::new(&cwd).is_dir() {
        let mut store = tasks.lock().unwrap();
        if let Some(task) = store.tasks.get_mut(&task_id) {
            task.status = TaskStatus::Failed;
            task.error = Some(format!("task cwd is no longer available: {cwd}"));
            task.finished_at = Some(now_millis());
        }
        store.record_metrics(&task_id);
        store.persist_pending();
        return;
    }
    let session_response = bridge_call(
        &in_tx,
        &pending,
        format!("headless-{task_id}-new"),
        "session/new",
        json!({"cwd": cwd}),
    )
    .await;
    let session_id = match session_response {
        Ok(value) => match session_id_from_response(&value) {
            Some(session_id) => session_id,
            None => {
                let message = rpc_error_message(&value);
                let mut store = tasks.lock().unwrap();
                if let Some(task) = store.tasks.get_mut(&task_id) {
                    task.status = TaskStatus::Failed;
                    task.error = Some(message);
                    task.finished_at = Some(now_millis());
                }
                store.record_metrics(&task_id);
                store.persist_pending();
                return;
            }
        },
        Err(err) => {
            let mut store = tasks.lock().unwrap();
            if let Some(task) = store.tasks.get_mut(&task_id) {
                task.status = TaskStatus::Failed;
                task.error = Some(err.to_string());
                task.finished_at = Some(now_millis());
            }
            store.record_metrics(&task_id);
            store.persist_pending();
            return;
        }
    };
    {
        let mut store = tasks.lock().unwrap();
        if let Some(task) = store.tasks.get_mut(&task_id) {
            if task.status != TaskStatus::Running {
                return;
            }
            task.session_id = Some(session_id.clone());
        }
    }
    let prompt_response = bridge_call(
        &in_tx,
        &pending,
        format!("headless-{task_id}-prompt"),
        "session/prompt",
        json!({"sessionId": session_id, "input": prompt}),
    )
    .await;
    let mut store = tasks.lock().unwrap();
    if let Some(task) = store.tasks.get_mut(&task_id) {
        match prompt_response {
            Ok(value) if value.get("error").is_none() => {
                let stop_reason = value
                    .get("result")
                    .and_then(|result| result.get("stopReason"))
                    .and_then(Value::as_str);
                if stop_reason == Some("cancelled") || task.status == TaskStatus::Canceled {
                    task.status = TaskStatus::Canceled;
                    task.error = Some("canceled while running".to_string());
                    task.result = value.get("result").cloned();
                    task.finished_at = Some(now_millis());
                } else {
                    task.status = TaskStatus::Completed;
                    task.result = value.get("result").cloned();
                    task.finished_at = Some(now_millis());
                }
            }
            Ok(value) if task.status == TaskStatus::Canceled => {
                task.error = Some("canceled while running".to_string());
                task.finished_at.get_or_insert_with(now_millis);
            }
            Ok(value) => {
                task.status = TaskStatus::Failed;
                task.error = Some(rpc_error_message(&value));
                task.finished_at = Some(now_millis());
            }
            Err(_) if task.status == TaskStatus::Canceled => {
                task.error = Some("canceled while running".to_string());
                task.finished_at.get_or_insert_with(now_millis);
            }
            Err(err) => {
                task.status = TaskStatus::Failed;
                task.error = Some(err.to_string());
                task.finished_at = Some(now_millis());
            }
        }
    }
    store.record_metrics(&task_id);
    store.persist_pending();
}

fn rpc_error_message(value: &Value) -> String {
    value
        .get("error")
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("app-server request failed")
        .to_string()
}

struct HttpRequest {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

impl HttpRequest {
    fn body_json(&self) -> Option<Value> {
        serde_json::from_slice(&self.body).ok()
    }
}

async fn read_request(
    reader: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
) -> io::Result<HttpRequest> {
    let request_line = match crate::framing::read_line_limited(reader, MAX_HEADER_LINE).await? {
        Some(line) => line,
        None => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid request",
            ))
        }
    };
    let mut parts = request_line
        .trim_end_matches(['\r', '\n'])
        .split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("/").to_string();
    if method.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "missing method"));
    }
    let mut headers = HashMap::new();
    let mut terminated = false;
    for _ in 0..MAX_HEADERS {
        let line = match crate::framing::read_line_limited(reader, MAX_HEADER_LINE).await? {
            Some(line) => line,
            None => break,
        };
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            terminated = true;
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    if !terminated {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "too many headers",
        ));
    }
    if let Some(encoding) = headers.get("transfer-encoding") {
        if !encoding.trim().eq_ignore_ascii_case("identity") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unsupported transfer-encoding",
            ));
        }
    }
    let length = match headers.get("content-length") {
        Some(value) => value
            .trim()
            .parse::<usize>()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid content-length"))?,
        None => 0,
    };
    if length > MAX_BODY {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "body too large"));
    }
    let mut body = vec![0u8; length];
    if length > 0 {
        reader.read_exact(&mut body).await?;
    }
    let (path, query) = match target.split_once('?') {
        Some((path, query)) => (path.to_string(), parse_query(query)),
        None => (target, HashMap::new()),
    };
    Ok(HttpRequest {
        method,
        path,
        query,
        headers,
        body,
    })
}

fn parse_query(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(percent_decode(key), percent_decode(value));
    }
    map
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
                if let Some(byte) = hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                    out.push(byte);
                    index += 3;
                } else {
                    out.push(bytes[index]);
                    index += 1;
                }
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn token_equal(candidate: &str, expected: &str) -> bool {
    let left = candidate.as_bytes();
    let right = expected.as_bytes();
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

fn request_token(req: &HttpRequest) -> Option<String> {
    if let Some(value) = req.query.get("token") {
        if !value.is_empty() {
            return Some(value.clone());
        }
    }
    if let Some(value) = req.headers.get("x-tipple-token") {
        if !value.is_empty() {
            return Some(value.clone());
        }
    }
    if let Some(value) = req.headers.get("authorization") {
        if let Some(rest) = value
            .strip_prefix("Bearer ")
            .or_else(|| value.strip_prefix("bearer "))
        {
            if !rest.is_empty() {
                return Some(rest.trim().to_string());
            }
        }
    }
    if let Some(cookie) = req.headers.get("cookie") {
        for pair in cookie.split(';') {
            if let Some((name, value)) = pair.trim().split_once('=') {
                if name == "tipple_token" && !value.is_empty() {
                    return Some(value.to_string());
                }
            }
        }
    }
    None
}

fn host_allowed(host: &str, local: std::net::SocketAddr) -> bool {
    let port = local.port();
    if local.ip().is_loopback() {
        let candidates = [
            format!("127.0.0.1:{port}"),
            format!("localhost:{port}"),
            format!("[::1]:{port}"),
        ];
        return candidates.iter().any(|candidate| candidate == host);
    }
    host == local.to_string()
}

fn origin_allowed(origin: &str, local: std::net::SocketAddr) -> bool {
    let port = local.port();
    if local.ip().is_loopback() {
        let candidates = [
            format!("http://127.0.0.1:{port}"),
            format!("http://localhost:{port}"),
            format!("http://[::1]:{port}"),
        ];
        return candidates.iter().any(|candidate| candidate == origin);
    }
    origin == format!("http://{local}")
}

fn authorized(req: &HttpRequest, token: &str) -> bool {
    request_token(req)
        .map(|candidate| token_equal(&candidate, token))
        .unwrap_or(false)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RequestAccess {
    Full,
    Workspace(String),
}

fn request_access(req: &HttpRequest, bridge: &Bridge) -> Option<RequestAccess> {
    let candidate = request_token(req)?;
    if token_equal(&candidate, &bridge.token) {
        return Some(RequestAccess::Full);
    }
    match bridge.tokens.lookup(&candidate) {
        Ok(Some(entry)) => Some(RequestAccess::Workspace(entry.workspace)),
        _ => None,
    }
}

impl Bridge {
    fn enqueue_task(&self, prompt: String, cwd: Option<String>) -> Option<TaskRecord> {
        let task = self.tasks.lock().unwrap().enqueue(prompt, cwd)?;
        let _ = self.task_tx.send(task.id.clone());
        Some(task)
    }

    async fn cancel_task(&self, id: &str) -> CancelOutcome {
        enum State {
            NotFound,
            Queued,
            Running(Option<String>),
            Canceled,
            Finished,
        }
        let state = {
            let store = self.tasks.lock().unwrap();
            match store.tasks.get(id) {
                None => State::NotFound,
                Some(task) => match task.status {
                    TaskStatus::Queued => State::Queued,
                    TaskStatus::Running => State::Running(task.session_id.clone()),
                    TaskStatus::Canceled => State::Canceled,
                    TaskStatus::Completed | TaskStatus::Failed => State::Finished,
                },
            }
        };
        match state {
            State::NotFound => CancelOutcome::NotFound,
            State::Queued => self.tasks.lock().unwrap().cancel(id),
            State::Finished => CancelOutcome::Conflict,
            State::Canceled => {
                let store = self.tasks.lock().unwrap();
                match store.tasks.get(id) {
                    Some(task) => CancelOutcome::Canceled(task.clone()),
                    None => CancelOutcome::NotFound,
                }
            }
            State::Running(session_id) => {
                if let Some(session_id) = session_id {
                    let _ = tokio::time::timeout(
                        std::time::Duration::from_secs(2),
                        self.request("session/cancel", json!({"sessionId": session_id})),
                    )
                    .await;
                }
                let mut store = self.tasks.lock().unwrap();
                let outcome = {
                    let Some(task) = store.tasks.get_mut(id) else {
                        return CancelOutcome::NotFound;
                    };
                    match task.status {
                        TaskStatus::Running => {
                            task.status = TaskStatus::Canceled;
                            task.error = Some("canceled while running".to_string());
                            task.finished_at = Some(now_millis());
                            CancelOutcome::Canceled(task.clone())
                        }
                        TaskStatus::Canceled => CancelOutcome::Canceled(task.clone()),
                        _ => CancelOutcome::Conflict,
                    }
                };
                if matches!(outcome, CancelOutcome::Canceled(_)) {
                    store.record_metrics(id);
                    store.persist_pending();
                }
                outcome
            }
        }
    }

    fn begin_shutdown(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
    }

    fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::SeqCst)
    }

    async fn shutdown_tasks(&self) {
        self.begin_shutdown();
        let session_id = {
            let mut store = self.tasks.lock().unwrap();
            store.cancel_queued("server shutting down");
            store.running_session()
        };
        if let Some(session_id) = session_id {
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                self.request("session/cancel", json!({"sessionId": session_id})),
            )
            .await;
        }
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            let running = self.tasks.lock().unwrap().has_running();
            if !running || tokio::time::Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        self.tasks
            .lock()
            .unwrap()
            .cancel_running("server shutting down");
    }

    fn task(&self, id: &str) -> Option<TaskRecord> {
        self.tasks.lock().unwrap().tasks.get(id).cloned()
    }

    fn list_tasks(&self) -> Value {
        let store = self.tasks.lock().unwrap();
        json!({"tasks": store.tasks.values().cloned().collect::<Vec<_>>()})
    }

    fn task_counts(&self) -> Value {
        self.tasks.lock().unwrap().counts()
    }

    fn render_metrics(&self) -> String {
        self.tasks.lock().unwrap().render_prometheus()
    }
}

async fn handle_connection(stream: TcpStream, bridge: Arc<Bridge>) -> io::Result<()> {
    let local = stream.local_addr().ok();
    let (read_half, mut writer) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let req = match read_request(&mut reader).await {
        Ok(req) => req,
        Err(_) => return Ok(()),
    };
    if let Some(local) = local {
        let host = req.headers.get("host").map(String::as_str).unwrap_or("");
        if !host_allowed(host, local) {
            return write_json(&mut writer, 403, json!({"error": "host not allowed"})).await;
        }
        if let Some(origin) = req.headers.get("origin") {
            if !origin_allowed(origin, local) {
                return write_json(&mut writer, 403, json!({"error": "origin not allowed"})).await;
            }
        }
    }
    let path = req.path.as_str();
    if path == "/api/events" && req.method == "GET" {
        if request_access(&req, &bridge).is_none() {
            return write_json(&mut writer, 401, json!({"error": "unauthorized"})).await;
        }
        let last_event_id = req
            .headers
            .get("last-event-id")
            .or_else(|| req.query.get("last_event_id"))
            .and_then(|value| value.trim().parse::<u64>().ok());
        return stream_sse(&mut writer, &bridge, last_event_id).await;
    }
    if path == "/ui" || path == "/ui/" || path == "/index.html" {
        if req.method != "GET" {
            return write_json(&mut writer, 405, json!({"error": "method not allowed"})).await;
        }
        return write_response(
            &mut writer,
            200,
            "text/html; charset=utf-8",
            &[("Cache-Control", "no-store")],
            WEB_UI.as_bytes(),
        )
        .await;
    }
    if path == "/" && req.method == "GET" {
        return write_response(
            &mut writer,
            302,
            "text/plain; charset=utf-8",
            &[("Location", "/ui")],
            b"",
        )
        .await;
    }
    if (path == "/approve" || path == "/approve/") && req.method == "GET" {
        return write_response(
            &mut writer,
            200,
            "text/html; charset=utf-8",
            &[("Cache-Control", "no-store")],
            APPROVAL_PAGE.as_bytes(),
        )
        .await;
    }
    if path == "/favicon.ico" && req.method == "GET" {
        return write_response(
            &mut writer,
            200,
            "image/svg+xml",
            &[("Cache-Control", "public, max-age=86400")],
            FAVICON.as_bytes(),
        )
        .await;
    }
    if path == "/api/health" && req.method == "GET" {
        if request_access(&req, &bridge).is_none() {
            return write_json(&mut writer, 401, json!({"error": "unauthorized"})).await;
        }
        return write_json(&mut writer, 200, bridge.status.clone()).await;
    }
    if path == "/api/workspace-tokens" && req.method == "GET" {
        if !matches!(request_access(&req, &bridge), Some(RequestAccess::Full)) {
            return write_json(&mut writer, 403, json!({"error": "forbidden"})).await;
        }
        match bridge.tokens.list() {
            Ok(tokens) => {
                let entries: Vec<Value> = tokens.iter().map(|token| token.summary()).collect();
                return write_json(&mut writer, 200, json!({"tokens": entries})).await;
            }
            Err(err) => return write_json(&mut writer, 500, json!({"error": err})).await,
        }
    }
    if path == "/api/workspace-tokens" && req.method == "POST" {
        if !matches!(request_access(&req, &bridge), Some(RequestAccess::Full)) {
            return write_json(&mut writer, 403, json!({"error": "forbidden"})).await;
        }
        let Some(body) = req.body_json() else {
            return write_json(&mut writer, 400, json!({"error": "invalid json"})).await;
        };
        let Some(workspace) = body
            .get("workspace")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            return write_json(&mut writer, 400, json!({"error": "missing workspace"})).await;
        };
        let workspace = match std::path::Path::new(workspace).canonicalize() {
            Ok(path) if path.is_dir() => path.to_string_lossy().into_owned(),
            _ => {
                return write_json(
                    &mut writer,
                    400,
                    json!({"error": "workspace must be an existing directory"}),
                )
                .await
            }
        };
        let name = body.get("name").and_then(Value::as_str);
        return match bridge.tokens.issue(&workspace, name) {
            Ok(issued) => {
                write_json(
                    &mut writer,
                    201,
                    json!({
                        "id": issued.id,
                        "token": issued.token,
                        "workspace": issued.workspace,
                        "name": issued.name,
                        "createdAt": issued.created_at,
                    }),
                )
                .await
            }
            Err(err) => write_json(&mut writer, 500, json!({"error": err})).await,
        };
    }
    if (path == "/api/workspace-tokens/revoke" && req.method == "POST")
        || (path.starts_with("/api/workspace-tokens/") && req.method == "DELETE")
    {
        if !matches!(request_access(&req, &bridge), Some(RequestAccess::Full)) {
            return write_json(&mut writer, 403, json!({"error": "forbidden"})).await;
        }
        let id = if path == "/api/workspace-tokens/revoke" {
            req.body_json()
                .and_then(|body| body.get("id").and_then(Value::as_str).map(str::to_string))
                .unwrap_or_default()
        } else {
            path.trim_start_matches("/api/workspace-tokens/")
                .to_string()
        };
        if id.trim().is_empty() {
            return write_json(&mut writer, 400, json!({"error": "missing token id"})).await;
        }
        return match bridge.tokens.revoke(id.trim()) {
            Ok(token) => write_json(&mut writer, 200, json!({"token": token.summary()})).await,
            Err(_) => write_json(&mut writer, 404, json!({"error": "token not found"})).await,
        };
    }
    if path == "/api/login" && req.method == "POST" {
        let now = Instant::now();
        let retry = bridge.login.lock().unwrap().retry_after(now);
        if let Some(retry) = retry {
            let seconds = retry.as_secs().max(1).to_string();
            return write_response(
                &mut writer,
                429,
                "application/json",
                &[("Retry-After", &seconds)],
                br#"{"error":"too many login attempts"}"#,
            )
            .await;
        }
        let candidate = req
            .body_json()
            .and_then(|body| {
                body.get("token")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .or_else(|| req.query.get("token").cloned())
            .unwrap_or_default();
        if token_equal(candidate.trim(), &bridge.token) {
            bridge.login.lock().unwrap().record_success();
            return write_response(
                &mut writer,
                200,
                "application/json",
                &[(
                    "Set-Cookie",
                    &format!(
                        "tipple_token={}; HttpOnly; SameSite=Strict; Path=/",
                        bridge.token
                    ),
                )],
                br#"{"ok":true}"#,
            )
            .await;
        }
        bridge.login.lock().unwrap().record_failure(now);
        return write_json(&mut writer, 401, json!({"error": "invalid token"})).await;
    }
    if path == "/api/rpc" && req.method == "POST" {
        let Some(access) = request_access(&req, &bridge) else {
            return write_json(&mut writer, 401, json!({"error": "unauthorized"})).await;
        };
        let scope = match &access {
            RequestAccess::Full => None,
            RequestAccess::Workspace(root) => Some(root.clone()),
        };
        let Some(mut message) = req.body_json() else {
            return write_json(&mut writer, 400, json!({"error": "invalid json"})).await;
        };
        if !message.is_object() {
            return write_json(
                &mut writer,
                400,
                json!({"error": "request must be a JSON object"}),
            )
            .await;
        }
        let rpc_method = message
            .get("method")
            .and_then(Value::as_str)
            .map(str::to_string);
        let mut cwd_supplied = false;
        if let Some(params) = message.get_mut("params").and_then(Value::as_object_mut) {
            if let Some(requested) = params
                .get("cwd")
                .and_then(Value::as_str)
                .map(str::to_string)
            {
                match resolve_scoped_cwd(Some(&requested), scope.as_deref()) {
                    Ok(cwd) => {
                        params.insert("cwd".to_string(), json!(cwd));
                    }
                    Err(error) => {
                        let status = if scope.is_some() { 403 } else { 400 };
                        return write_json(&mut writer, status, json!({"error": error})).await;
                    }
                }
                cwd_supplied = true;
            }
        }
        if (rpc_method.as_deref() == Some("session/new") || scope.is_some()) && !cwd_supplied {
            match resolve_scoped_cwd(None, scope.as_deref()) {
                Ok(cwd) => {
                    if let Some(params) = message.get_mut("params").and_then(Value::as_object_mut) {
                        params.insert("cwd".to_string(), json!(cwd));
                    } else {
                        message["params"] = json!({"cwd": cwd});
                    }
                }
                Err(error) => {
                    return write_json(&mut writer, 400, json!({"error": error})).await;
                }
            }
        }
        match bridge.rpc(message).await {
            Ok(Some(response)) => return write_json(&mut writer, 200, response).await,
            Ok(None) => return write_json(&mut writer, 202, json!({"ok": true})).await,
            Err(err) => {
                return write_json(
                    &mut writer,
                    502,
                    json!({"error": format!("app-server error: {err}")}),
                )
                .await
            }
        }
    }
    if path == "/api/permission" && req.method == "POST" {
        if request_access(&req, &bridge).is_none() {
            return write_json(&mut writer, 401, json!({"error": "unauthorized"})).await;
        }
        let Some(body) = req.body_json() else {
            return write_json(&mut writer, 400, json!({"error": "invalid json"})).await;
        };
        let Some(id) = body
            .get("id")
            .or_else(|| body.get("requestId"))
            .cloned()
            .filter(|value| !value.is_null())
        else {
            return write_json(&mut writer, 400, json!({"error": "missing id"})).await;
        };
        let result = body
            .get("result")
            .or_else(|| body.get("decision"))
            .cloned()
            .unwrap_or_else(|| json!("deny"));
        let response = json!({"jsonrpc": "2.0", "id": id, "result": result});
        if let Err(err) = bridge.send_line(&response) {
            return write_json(&mut writer, 502, json!({"error": err.to_string()})).await;
        }
        return write_json(&mut writer, 200, json!({"ok": true})).await;
    }
    if path == "/api/approval" && req.method == "GET" {
        if request_access(&req, &bridge).is_none() {
            return write_json(&mut writer, 401, json!({"error": "unauthorized"})).await;
        }
        let Some(approval_id) = req
            .query
            .get("id")
            .cloned()
            .filter(|value| !value.is_empty())
        else {
            return write_json(&mut writer, 400, json!({"error": "missing approval id"})).await;
        };
        return match bridge.relay.get(&approval_id) {
            Some(approval) => write_json(&mut writer, 200, json!({"approval": approval})).await,
            None => write_json(&mut writer, 404, json!({"error": "approval not found"})).await,
        };
    }
    if path == "/api/approvals" && req.method == "GET" {
        if request_access(&req, &bridge).is_none() {
            return write_json(&mut writer, 401, json!({"error": "unauthorized"})).await;
        }
        return write_json(
            &mut writer,
            200,
            json!({"approvals": bridge.relay.list_pending()}),
        )
        .await;
    }
    if path == "/api/approval" && req.method == "POST" {
        if request_access(&req, &bridge).is_none() {
            return write_json(&mut writer, 401, json!({"error": "unauthorized"})).await;
        }
        let Some(body) = req.body_json() else {
            return write_json(&mut writer, 400, json!({"error": "invalid json"})).await;
        };
        let approval_id = body
            .get("id")
            .or_else(|| body.get("approvalId"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if approval_id.is_empty() {
            return write_json(&mut writer, 400, json!({"error": "missing approval id"})).await;
        }
        let decision = body
            .get("decision")
            .or_else(|| body.get("result"))
            .and_then(Value::as_str)
            .unwrap_or("deny");
        let decision = match crate::approvals::normalize_decision(decision) {
            Ok(value) => value,
            Err(message) => {
                return write_json(&mut writer, 400, json!({"error": message})).await;
            }
        };
        let source = body
            .get("source")
            .and_then(Value::as_str)
            .unwrap_or("phone");
        return match bridge.relay.decide(&approval_id, &decision, source) {
            Ok(approval) => {
                write_json(&mut writer, 200, json!({"ok": true, "approval": approval})).await
            }
            Err(message) => {
                let status = if message.contains("not found") {
                    404
                } else {
                    409
                };
                write_json(&mut writer, status, json!({"error": message})).await
            }
        };
    }
    if path == "/api/second_opinion" && req.method == "POST" {
        if request_access(&req, &bridge).is_none() {
            return write_json(&mut writer, 401, json!({"error": "unauthorized"})).await;
        }
        let Some(body) = req.body_json() else {
            return write_json(&mut writer, 400, json!({"error": "invalid json"})).await;
        };
        let Some(id) = body
            .get("id")
            .or_else(|| body.get("requestId"))
            .cloned()
            .filter(|value| !value.is_null())
        else {
            return write_json(&mut writer, 400, json!({"error": "missing id"})).await;
        };
        let decision = body
            .get("decision")
            .and_then(Value::as_str)
            .unwrap_or("resolved");
        if decision != "resolved" && decision != "override" {
            return write_json(
                &mut writer,
                400,
                json!({"error": "decision must be \"resolved\" or \"override\""}),
            )
            .await;
        }
        let mut result = json!({"decision": decision});
        if decision == "override" {
            let reason = body
                .get("reason")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if reason.is_empty() {
                return write_json(
                    &mut writer,
                    400,
                    json!({"error": "override requires a reason"}),
                )
                .await;
            }
            result["reason"] = json!(reason);
        }
        let message = json!({"jsonrpc": "2.0", "id": id, "result": result});
        if let Err(err) = bridge.send_line(&message) {
            return write_json(&mut writer, 502, json!({"error": err.to_string()})).await;
        }
        return write_json(&mut writer, 200, json!({"ok": true})).await;
    }
    if path == "/api/review" && req.method == "POST" {
        if request_access(&req, &bridge).is_none() {
            return write_json(&mut writer, 401, json!({"error": "unauthorized"})).await;
        }
        let Some(body) = req.body_json() else {
            return write_json(&mut writer, 400, json!({"error": "invalid json"})).await;
        };
        let id = body
            .get("id")
            .or_else(|| body.get("requestId"))
            .cloned()
            .unwrap_or(Value::Null);
        let response = body.get("response").cloned().unwrap_or_else(|| {
            json!({
                "accepted": false,
                "choices": []
            })
        });
        let message = json!({"jsonrpc": "2.0", "id": id, "result": response});
        if let Err(err) = bridge.send_line(&message) {
            return write_json(&mut writer, 502, json!({"error": err.to_string()})).await;
        }
        return write_json(&mut writer, 200, json!({"ok": true})).await;
    }
    if req.method == "GET" && path == "/api/status" {
        if request_access(&req, &bridge).is_none() {
            return write_json(&mut writer, 401, json!({"error": "unauthorized"})).await;
        }
        let jobs = bridge
            .request("jobs/list", json!({}))
            .await
            .unwrap_or_else(|_| json!({"jobs": []}));
        let mut status = bridge.status.clone();
        if let Some(object) = status.as_object_mut() {
            object.insert(
                "jobs".to_string(),
                jobs.get("jobs").cloned().unwrap_or_else(|| json!([])),
            );
            object.insert("tasks".to_string(), bridge.task_counts());
        }
        return write_json(&mut writer, 200, status).await;
    }
    if req.method == "GET" && path == "/metrics" {
        if !authorized(&req, &bridge.token) {
            return write_json(&mut writer, 401, json!({"error": "unauthorized"})).await;
        }
        let body = bridge.render_metrics();
        return write_response(
            &mut writer,
            200,
            "text/plain; version=0.0.4; charset=utf-8",
            &[("Cache-Control", "no-store")],
            body.as_bytes(),
        )
        .await;
    }
    if req.method == "POST" && path == "/api/prompt" {
        if request_access(&req, &bridge).is_none() {
            return write_json(&mut writer, 401, json!({"error": "unauthorized"})).await;
        }
        let Some(body) = req.body_json() else {
            return write_json(&mut writer, 400, json!({"error": "invalid json"})).await;
        };
        let mut params = json!({
            "sessionId": body.get("sessionId").cloned().unwrap_or(Value::Null),
            "input": body.get("input").or_else(|| body.get("prompt")).cloned().unwrap_or_else(|| json!("")),
        });
        if let Some(images) = body.get("images") {
            params["images"] = images.clone();
        }
        return match bridge.request("session/prompt", params).await {
            Ok(response) => write_json(&mut writer, 200, response).await,
            Err(err) => write_json(&mut writer, 502, json!({"error": err.to_string()})).await,
        };
    }
    if path == "/tasks" {
        if request_access(&req, &bridge).is_none() {
            return write_json(&mut writer, 401, json!({"error": "unauthorized"})).await;
        }
        if req.method == "GET" {
            return write_json(&mut writer, 200, bridge.list_tasks()).await;
        }
        if req.method == "POST" {
            if bridge.is_shutting_down() {
                return write_json(
                    &mut writer,
                    503,
                    json!({"error": "server is shutting down"}),
                )
                .await;
            }
            let Some(body) = req.body_json() else {
                return write_json(&mut writer, 400, json!({"error": "invalid json"})).await;
            };
            let prompt = body
                .get("prompt")
                .or_else(|| body.get("input"))
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default()
                .to_string();
            if prompt.is_empty() {
                return write_json(&mut writer, 400, json!({"error": "prompt is required"})).await;
            }
            if prompt.len() > MAX_TASK_PROMPT_BYTES {
                return write_json(
                    &mut writer,
                    413,
                    json!({"error": format!("prompt exceeds {MAX_TASK_PROMPT_BYTES} bytes")}),
                )
                .await;
            }
            let cwd = match resolve_workspace_cwd(body.get("cwd").and_then(Value::as_str)) {
                Ok(cwd) => cwd,
                Err(error) => {
                    return write_json(&mut writer, 400, json!({"error": error})).await;
                }
            };
            return match bridge.enqueue_task(prompt, Some(cwd)) {
                Some(task) => write_json(&mut writer, 202, json!(task)).await,
                None => {
                    write_json(
                        &mut writer,
                        429,
                        json!({
                            "error": format!("task queue is full ({MAX_QUEUED_TASKS} queued max)"),
                            "code": "task_queue_full",
                            "maxQueued": MAX_QUEUED_TASKS,
                        }),
                    )
                    .await
                }
            };
        }
        return write_json(&mut writer, 405, json!({"error": "method not allowed"})).await;
    }
    if let Some(rest) = path.strip_prefix("/tasks/") {
        if request_access(&req, &bridge).is_none() {
            return write_json(&mut writer, 401, json!({"error": "unauthorized"})).await;
        }
        if req.method == "DELETE" && !rest.ends_with("/events") {
            return match bridge.cancel_task(rest).await {
                CancelOutcome::Canceled(task) => write_json(&mut writer, 200, json!(task)).await,
                CancelOutcome::NotFound => {
                    write_json(&mut writer, 404, json!({"error": "task not found"})).await
                }
                CancelOutcome::Conflict => {
                    write_json(
                        &mut writer,
                        409,
                        json!({"error": "only queued tasks can be canceled"}),
                    )
                    .await
                }
            };
        }
        if req.method != "GET" {
            return write_json(&mut writer, 405, json!({"error": "method not allowed"})).await;
        }
        if let Some(task_id) = rest.strip_suffix("/events") {
            if bridge.task(task_id).is_none() {
                return write_json(&mut writer, 404, json!({"error": "task not found"})).await;
            }
            let last_event_id = req
                .headers
                .get("last-event-id")
                .or_else(|| req.query.get("last_event_id"))
                .and_then(|value| value.trim().parse::<u64>().ok());
            return stream_task_sse(&mut writer, &bridge, task_id, last_event_id).await;
        }
        return match bridge.task(rest) {
            Some(task) => write_json(&mut writer, 200, json!(task)).await,
            None => write_json(&mut writer, 404, json!({"error": "task not found"})).await,
        };
    }
    write_json(&mut writer, 404, json!({"error": "not found"})).await
}

async fn write_json(
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    status: u16,
    value: Value,
) -> io::Result<()> {
    let body = value.to_string();
    write_response(writer, status, "application/json", &[], body.as_bytes()).await
}

async fn write_response(
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    status: u16,
    content_type: &str,
    extra: &[(&str, &str)],
    body: &[u8],
) -> io::Result<()> {
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        302 => "Found",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "OK",
    };
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n",
        body.len()
    );
    for (name, value) in extra {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    writer.write_all(head.as_bytes()).await?;
    writer.write_all(body).await?;
    writer.flush().await
}

async fn write_sse_record(
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    record: &EventRecord,
) -> io::Result<()> {
    let data = serde_json::to_string(&record.value).unwrap_or_else(|_| "{}".to_string());
    let chunk = format!("id: {}\nevent: message\ndata: {data}\n\n", record.id);
    writer.write_all(chunk.as_bytes()).await?;
    writer.flush().await
}

async fn stream_sse(
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    bridge: &Bridge,
    last_event_id: Option<u64>,
) -> io::Result<()> {
    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nCache-Control: no-cache, no-transform\r\nConnection: keep-alive\r\nX-Accel-Buffering: no\r\nX-Content-Type-Options: nosniff\r\n\r\n";
    writer.write_all(head.as_bytes()).await?;
    writer
        .write_all(b"event: ready\ndata: {\"ok\":true}\n\n")
        .await?;
    writer.flush().await?;
    let mut rx = bridge.numbered_events.subscribe();
    let mut last_sent = last_event_id.unwrap_or(0);
    if let Some(last_event_id) = last_event_id {
        let replay: Vec<EventRecord> = bridge
            .event_history
            .lock()
            .unwrap()
            .iter()
            .filter(|record| record.id > last_event_id)
            .cloned()
            .collect();
        for record in replay {
            if write_sse_record(writer, &record).await.is_err() {
                return Ok(());
            }
            last_sent = record.id;
        }
    }
    let mut ping = tokio::time::interval(std::time::Duration::from_secs(15));
    ping.tick().await;
    loop {
        tokio::select! {
            event = rx.recv() => {
                match event {
                    Ok(record) => {
                        if record.id <= last_sent {
                            continue;
                        }
                        if write_sse_record(writer, &record).await.is_err() {
                            break;
                        }
                        last_sent = record.id;
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            _ = ping.tick() => {
                if writer.write_all(b": ping\n\n").await.is_err() {
                    break;
                }
                if writer.flush().await.is_err() {
                    break;
                }
            }
        }
    }
    Ok(())
}

fn event_session_id(record: &EventRecord) -> Option<&str> {
    record
        .value
        .get("params")
        .and_then(|params| params.get("sessionId"))
        .and_then(Value::as_str)
}

fn task_is_terminal(task: &TaskRecord) -> bool {
    matches!(
        task.status,
        TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Canceled
    )
}

fn is_terminal_event(record: &EventRecord) -> bool {
    matches!(
        record.value.get("method").and_then(Value::as_str),
        Some("turn/complete") | Some("turn/error") | Some("task/complete")
    )
}

async fn write_task_terminal_event(
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    task: &TaskRecord,
) -> io::Result<()> {
    let data = json!({
        "jsonrpc": "2.0",
        "method": "task/complete",
        "params": {
            "taskId": task.id,
            "sessionId": task.session_id,
            "status": task.status,
            "error": task.error,
        }
    });
    let chunk = format!("event: message\ndata: {data}\n\n");
    writer.write_all(chunk.as_bytes()).await?;
    writer.flush().await
}

async fn stream_task_sse(
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    bridge: &Bridge,
    task_id: &str,
    last_event_id: Option<u64>,
) -> io::Result<()> {
    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nCache-Control: no-cache, no-transform\r\nConnection: keep-alive\r\nX-Accel-Buffering: no\r\nX-Content-Type-Options: nosniff\r\n\r\n";
    writer.write_all(head.as_bytes()).await?;
    writer
        .write_all(b"event: ready\ndata: {\"ok\":true}\n\n")
        .await?;
    writer.flush().await?;
    let mut rx = bridge.numbered_events.subscribe();
    let last_event_id = last_event_id.unwrap_or(0);
    let mut last_sent = last_event_id;
    let mut saw_terminal = false;
    let session_id = bridge.task(task_id).and_then(|task| task.session_id);
    if let Some(session_id) = session_id {
        let replay: Vec<EventRecord> = bridge
            .event_history
            .lock()
            .unwrap()
            .iter()
            .filter(|record| {
                record.id > last_event_id && event_session_id(record) == Some(session_id.as_str())
            })
            .cloned()
            .collect();
        for record in replay {
            if write_sse_record(writer, &record).await.is_err() {
                return Ok(());
            }
            last_sent = record.id;
            if is_terminal_event(&record) {
                saw_terminal = true;
            }
        }
    }
    match bridge.task(task_id) {
        Some(task) if task_is_terminal(&task) => {
            if !saw_terminal && write_task_terminal_event(writer, &task).await.is_err() {
                return Ok(());
            }
            return Ok(());
        }
        None => return Ok(()),
        _ => {}
    }
    let mut ping = tokio::time::interval(std::time::Duration::from_secs(15));
    ping.tick().await;
    let mut status_check = tokio::time::interval(std::time::Duration::from_millis(100));
    status_check.tick().await;
    loop {
        tokio::select! {
            event = rx.recv() => {
                match event {
                    Ok(record) => {
                        if record.id <= last_sent {
                            continue;
                        }
                        let Some(task) = bridge.task(task_id) else {
                            break;
                        };
                        let Some(session_id) = task.session_id.clone() else {
                            continue;
                        };
                        if event_session_id(&record) != Some(session_id.as_str()) {
                            continue;
                        }
                        if write_sse_record(writer, &record).await.is_err() {
                            break;
                        }
                        last_sent = record.id;
                        if is_terminal_event(&record) {
                            saw_terminal = true;
                        }
                        if task_is_terminal(&task) && saw_terminal {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            _ = ping.tick() => {
                if writer.write_all(b": ping\n\n").await.is_err() {
                    break;
                }
                if writer.flush().await.is_err() {
                    break;
                }
            }
            _ = status_check.tick() => {
                let Some(task) = bridge.task(task_id) else {
                    break;
                };
                if !task_is_terminal(&task) {
                    continue;
                }
                while let Ok(record) = rx.try_recv() {
                    if record.id <= last_sent {
                        continue;
                    }
                    if event_session_id(&record) != task.session_id.as_deref() {
                        continue;
                    }
                    if write_sse_record(writer, &record).await.is_err() {
                        return Ok(());
                    }
                    last_sent = record.id;
                    if is_terminal_event(&record) {
                        saw_terminal = true;
                    }
                }
                if !saw_terminal && write_task_terminal_event(writer, &task).await.is_err() {
                    return Ok(());
                }
                break;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{stream, StreamExt};
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::sync::Mutex as StdMutex;
    use tipple_config::Config;
    use tipple_provider::{
        ChatRequest, ChatStream, ModelInfo, ProviderError, StopReason, StreamEvent, TokenUsage,
    };
    use tipple_session::SessionStore;

    struct MockProvider {
        events: StdMutex<VecDeque<Result<StreamEvent, ProviderError>>>,
    }

    impl MockProvider {
        fn new(reply: &str) -> Self {
            Self {
                events: StdMutex::new(
                    vec![
                        Ok(StreamEvent::TextDelta {
                            text: reply.to_string(),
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
                    .into(),
                ),
            }
        }
    }

    #[async_trait::async_trait]
    impl tipple_provider::Provider for MockProvider {
        fn name(&self) -> &str {
            "mock"
        }
        async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
            Ok(Vec::new())
        }
        async fn stream_chat(&self, _request: ChatRequest) -> Result<ChatStream, ProviderError> {
            let events: Vec<_> = self.events.lock().unwrap().drain(..).collect();
            Ok(stream::iter(events).boxed())
        }
    }

    struct BlockingProvider;

    #[async_trait::async_trait]
    impl tipple_provider::Provider for BlockingProvider {
        fn name(&self) -> &str {
            "blocking"
        }
        async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
            Ok(Vec::new())
        }
        async fn stream_chat(&self, _request: ChatRequest) -> Result<ChatStream, ProviderError> {
            Ok(stream::pending::<Result<StreamEvent, ProviderError>>().boxed())
        }
    }

    struct GateProvider {
        gate: Arc<tokio::sync::Notify>,
    }

    #[async_trait::async_trait]
    impl tipple_provider::Provider for GateProvider {
        fn name(&self) -> &str {
            "gate"
        }
        async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
            Ok(Vec::new())
        }
        async fn stream_chat(&self, _request: ChatRequest) -> Result<ChatStream, ProviderError> {
            self.gate.notified().await;
            Ok(stream::iter(vec![
                Ok(StreamEvent::TextDelta {
                    text: "gated".to_string(),
                }),
                Ok(StreamEvent::Done {
                    stop_reason: StopReason::EndTurn,
                }),
            ])
            .boxed())
        }
    }

    struct ScriptedProvider {
        responses: StdMutex<VecDeque<Vec<Result<StreamEvent, ProviderError>>>>,
    }

    impl ScriptedProvider {
        fn new(responses: Vec<Vec<Result<StreamEvent, ProviderError>>>) -> Self {
            Self {
                responses: StdMutex::new(responses.into()),
            }
        }
    }

    #[async_trait::async_trait]
    impl tipple_provider::Provider for ScriptedProvider {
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
            Ok(stream::iter(response).boxed())
        }
    }

    fn test_options_with(factory: crate::ProviderFactory) -> (ServeOptions, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "tipple-web-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let store = SessionStore::new(&dir);
        let options = ServeOptions {
            config: Config::default(),
            session_store: store,
            provider_factory: factory,
            default_agent: Some("general".to_string()),
            jobs: tipple_jobs::JobRegistry::from_env(),
            live: Default::default(),
            on_config_reload: None,
            task_store: None,
            token_store: None,
        };
        (options, dir)
    }

    fn test_options() -> (ServeOptions, PathBuf) {
        let factory: crate::ProviderFactory = Arc::new(|_provider, _model| {
            Ok(Arc::new(MockProvider::new("web hello")) as Arc<dyn tipple_provider::Provider>)
        });
        test_options_with(factory)
    }

    async fn start_test_server_with(factory: crate::ProviderFactory) -> (WebHandle, PathBuf) {
        let (options, dir) = test_options_with(factory);
        let handle = bind_web("127.0.0.1", 0, "test-token".to_string(), options)
            .await
            .unwrap();
        (handle, dir)
    }

    async fn start_test_server() -> (WebHandle, PathBuf) {
        let (options, dir) = test_options();
        let handle = bind_web("127.0.0.1", 0, "test-token".to_string(), options)
            .await
            .unwrap();
        (handle, dir)
    }

    async fn start_test_server_config(
        factory: crate::ProviderFactory,
        config: Config,
    ) -> (WebHandle, PathBuf) {
        let (mut options, dir) = test_options_with(factory);
        options.config = config;
        let handle = bind_web("127.0.0.1", 0, "test-token".to_string(), options)
            .await
            .unwrap();
        (handle, dir)
    }

    async fn http_request(
        addr: SocketAddr,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Option<&str>,
    ) -> (u16, String, HashMap<String, String>) {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let body = body.unwrap_or("");
        let mut request =
            format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
        if let Some(token) = token {
            request.push_str(&format!("Authorization: Bearer {token}\r\n"));
        }
        if !body.is_empty() {
            request.push_str("Content-Type: application/json\r\n");
        }
        request.push_str(&format!("Content-Length: {}\r\n\r\n{body}", body.len()));
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.unwrap();
        let text = String::from_utf8_lossy(&response).to_string();
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
        let mut lines = head.lines();
        let status = lines
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        let mut headers = HashMap::new();
        for line in lines {
            if let Some((name, value)) = line.split_once(':') {
                headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
            }
        }
        (status, body.to_string(), headers)
    }

    async fn raw_request(addr: SocketAddr, text: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream.write_all(text.as_bytes()).await.unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.unwrap();
        let text = String::from_utf8_lossy(&response).to_string();
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
        let status = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        (status, body.to_string())
    }

    #[test]
    fn non_loopback_requests_only_accept_their_own_host_and_origin() {
        let local: std::net::SocketAddr = "192.168.1.5:8787".parse().unwrap();
        assert!(host_allowed("192.168.1.5:8787", local));
        assert!(origin_allowed("http://192.168.1.5:8787", local));
        assert!(!host_allowed("evil.example:8787", local));
        assert!(!host_allowed("127.0.0.1:8787", local));
        assert!(!origin_allowed("https://evil.example", local));
        assert!(!origin_allowed("http://127.0.0.1:8787", local));
        let loopback: std::net::SocketAddr = "127.0.0.1:8787".parse().unwrap();
        assert!(host_allowed("localhost:8787", loopback));
        assert!(origin_allowed("http://[::1]:8787", loopback));
        assert!(!host_allowed("192.168.1.5:8787", loopback));
    }

    #[tokio::test]
    async fn cross_origin_pages_cannot_drive_task_routes() {
        let (handle, dir) = start_test_server().await;
        let port = handle.addr.port();
        let payload = r#"{"prompt":"hi"}"#;
        let cross_post = format!(
            "POST /tasks HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://evil.example\r\nAuthorization: Bearer test-token\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        );
        let (status, body) = raw_request(handle.addr, &cross_post).await;
        assert_eq!(status, 403, "{body}");
        assert!(body.contains("origin not allowed"), "{body}");
        let cross_read = format!(
            "GET /tasks/task-1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\nAuthorization: Bearer test-token\r\nConnection: close\r\n\r\n"
        );
        let (status, body) = raw_request(handle.addr, &cross_read).await;
        assert_eq!(status, 403, "{body}");
        assert!(body.contains("origin not allowed"), "{body}");
        let list = format!(
            "GET /tasks HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer test-token\r\nConnection: close\r\n\r\n"
        );
        let (status, body) = raw_request(handle.addr, &list).await;
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("\"tasks\":[]"), "{body}");
        assert!(!body
            .to_ascii_lowercase()
            .contains("access-control-allow-origin"));
        handle.task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn rejects_non_loopback_host_and_origin_headers() {
        let (handle, dir) = start_test_server().await;
        let port = handle.addr.port();
        let foreign_host = format!(
            "GET /api/health HTTP/1.1\r\nHost: evil.example:{port}\r\nAuthorization: Bearer test-token\r\nConnection: close\r\n\r\n"
        );
        let (status, body) = raw_request(handle.addr, &foreign_host).await;
        assert_eq!(status, 403, "{body}");
        assert!(body.contains("host not allowed"), "{body}");
        let foreign_origin = format!(
            "POST /api/login HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://evil.example\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let (status, body) = raw_request(handle.addr, &foreign_origin).await;
        assert_eq!(status, 403, "{body}");
        assert!(body.contains("origin not allowed"), "{body}");
        let same_origin = format!(
            "GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nAuthorization: Bearer test-token\r\nConnection: close\r\n\r\n"
        );
        let (status, body) = raw_request(handle.addr, &same_origin).await;
        assert_eq!(status, 200, "{body}");
        handle.task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn permission_and_approval_routes_reject_malformed_requests() {
        let (handle, dir) = start_test_server().await;
        let (status, body, _) = http_request(
            handle.addr,
            "POST",
            "/api/permission",
            Some("test-token"),
            Some(r#"{"result":"allow_once"}"#),
        )
        .await;
        assert_eq!(status, 400, "{body}");
        assert!(body.contains("missing id"), "{body}");

        handle.bridge.relay.forward(&json!({
            "jsonrpc": "2.0",
            "id": "perm-1",
            "method": "permission/request",
            "params": {"requestId": "perm-1", "tool": "shell", "input": {"command": "ls"}}
        }));
        let (status, body, _) = http_request(
            handle.addr,
            "GET",
            "/api/approvals",
            Some("test-token"),
            None,
        )
        .await;
        assert_eq!(status, 200, "{body}");
        let listed: Value = serde_json::from_str(&body).unwrap();
        let approval_id = listed["approvals"][0]["approvalId"]
            .as_str()
            .unwrap()
            .to_string();

        let invalid = json!({"id": approval_id, "decision": "maybe"}).to_string();
        let (status, body, _) = http_request(
            handle.addr,
            "POST",
            "/api/approval",
            Some("test-token"),
            Some(&invalid),
        )
        .await;
        assert_eq!(status, 400, "{body}");
        assert_eq!(
            handle.bridge.relay.get(&approval_id).unwrap()["status"],
            "pending"
        );

        let valid = json!({"id": approval_id, "decision": "allow_once"}).to_string();
        let (status, body, _) = http_request(
            handle.addr,
            "POST",
            "/api/approval",
            Some("test-token"),
            Some(&valid),
        )
        .await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(
            handle.bridge.relay.get(&approval_id).unwrap()["status"],
            "approved"
        );

        let again = json!({"id": approval_id, "decision": "deny"}).to_string();
        let (status, body, _) = http_request(
            handle.addr,
            "POST",
            "/api/approval",
            Some("test-token"),
            Some(&again),
        )
        .await;
        assert_eq!(status, 409, "{body}");

        handle.task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn rpc_and_second_opinion_routes_reject_malformed_requests() {
        let (handle, dir) = start_test_server().await;
        for payload in ["[1,2]", "null"] {
            let (status, body, _) = http_request(
                handle.addr,
                "POST",
                "/api/rpc",
                Some("test-token"),
                Some(payload),
            )
            .await;
            assert_eq!(status, 400, "{body}");
            assert!(body.contains("JSON object"), "{body}");
        }
        let (status, body, _) = http_request(
            handle.addr,
            "POST",
            "/api/second_opinion",
            Some("test-token"),
            Some(r#"{"decision":"resolved"}"#),
        )
        .await;
        assert_eq!(status, 400, "{body}");
        assert!(body.contains("missing id"), "{body}");
        let (status, body, _) = http_request(
            handle.addr,
            "POST",
            "/api/second_opinion",
            Some("test-token"),
            Some(r#"{"id":"second-opinion-1","decision":"maybe"}"#),
        )
        .await;
        assert_eq!(status, 400, "{body}");
        let (status, body, _) = http_request(
            handle.addr,
            "POST",
            "/api/second_opinion",
            Some("test-token"),
            Some(r#"{"id":"second-opinion-1","decision":"override","reason":"  "}"#),
        )
        .await;
        assert_eq!(status, 400, "{body}");
        let (status, body, _) = http_request(
            handle.addr,
            "POST",
            "/api/second_opinion",
            Some("test-token"),
            Some(r#"{"id":"second-opinion-1","decision":"override","reason":"use approach B"}"#),
        )
        .await;
        assert_eq!(status, 200, "{body}");
        handle.task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn approval_routes_require_auth_and_serve_page() {
        let (handle, dir) = start_test_server().await;
        let (status, body, _) = http_request(handle.addr, "GET", "/approve", None, None).await;
        assert_eq!(status, 200);
        assert!(body.contains("Approve once"));
        let (status, _, _) = http_request(handle.addr, "GET", "/api/approvals", None, None).await;
        assert_eq!(status, 401);
        let (status, body, _) = http_request(
            handle.addr,
            "GET",
            "/api/approvals",
            Some("test-token"),
            None,
        )
        .await;
        assert_eq!(status, 200);
        assert!(body.contains("\"approvals\":[]"));
        let (status, _, _) = http_request(
            handle.addr,
            "GET",
            "/api/approval?id=apr-1",
            Some("test-token"),
            None,
        )
        .await;
        assert_eq!(status, 404);
        let (status, _, _) = http_request(
            handle.addr,
            "POST",
            "/api/approval",
            Some("test-token"),
            Some("{\"id\":\"apr-1\",\"decision\":\"deny\"}"),
        )
        .await;
        assert_eq!(status, 404);
        handle.task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn chunked_request_body_is_rejected() {
        let (handle, dir) = start_test_server().await;
        let mut stream = TcpStream::connect(handle.addr).await.unwrap();
        let request = b"POST /api/rpc HTTP/1.1\r\nHost: test\r\nTransfer-Encoding: chunked\r\n\r\n5\r\n{}\r\n0\r\n\r\n";
        stream.write_all(request).await.unwrap();
        let mut response = Vec::new();
        let read = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            stream.read_to_end(&mut response),
        )
        .await;
        assert!(read.is_ok(), "server kept the connection open");
        assert!(
            response.is_empty() || String::from_utf8_lossy(&response).contains("400"),
            "chunked bodies should be rejected, got: {}",
            String::from_utf8_lossy(&response)
        );
        handle.task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn invalid_content_length_is_rejected() {
        let (handle, dir) = start_test_server().await;
        let mut stream = TcpStream::connect(handle.addr).await.unwrap();
        let request = b"POST /api/rpc HTTP/1.1\r\nHost: test\r\nContent-Length: 12abc\r\n\r\n{}";
        stream.write_all(request).await.unwrap();
        let mut response = Vec::new();
        let read = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            stream.read_to_end(&mut response),
        )
        .await;
        assert!(read.is_ok(), "server kept the connection open");
        assert!(
            response.is_empty() || String::from_utf8_lossy(&response).contains("400"),
            "invalid content-length should be rejected, got: {}",
            String::from_utf8_lossy(&response)
        );
        handle.task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn too_many_headers_closes_the_connection() {
        let (handle, dir) = start_test_server().await;
        let mut stream = TcpStream::connect(handle.addr).await.unwrap();
        let mut request = b"GET /ui HTTP/1.1\r\nHost: test\r\n".to_vec();
        for index in 0..=MAX_HEADERS {
            request.extend_from_slice(format!("X-Header-{index}: value\r\n").as_bytes());
        }
        request.extend_from_slice(b"\r\n");
        stream.write_all(&request).await.unwrap();
        let mut response = Vec::new();
        let read = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            stream.read_to_end(&mut response),
        )
        .await;
        assert!(read.is_ok(), "server kept the connection open");
        assert!(
            response.is_empty() || String::from_utf8_lossy(&response).contains("400"),
            "too many headers should be rejected, got: {}",
            String::from_utf8_lossy(&response)
        );
        handle.task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn unterminated_oversized_header_line_closes_the_connection() {
        let (handle, dir) = start_test_server().await;
        let mut stream = TcpStream::connect(handle.addr).await.unwrap();
        let mut request = b"GET /ui HTTP/1.1\r\nHost: test\r\nX-Pad: ".to_vec();
        request.extend_from_slice(&vec![b'a'; MAX_HEADER_LINE * 2]);
        stream.write_all(&request).await.unwrap();
        let mut response = Vec::new();
        let read = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            stream.read_to_end(&mut response),
        )
        .await;
        assert!(
            read.is_ok(),
            "server kept buffering an unterminated header line"
        );
        assert!(response.is_empty());
        let mut request_line = TcpStream::connect(handle.addr).await.unwrap();
        request_line
            .write_all(&vec![b'a'; MAX_HEADER_LINE * 2 + 8])
            .await
            .unwrap();
        let mut response = Vec::new();
        let read = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            request_line.read_to_end(&mut response),
        )
        .await;
        assert!(
            read.is_ok(),
            "server kept buffering an unterminated request line"
        );
        assert!(response.is_empty());
        handle.task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn repeated_failed_logins_are_throttled() {
        let (handle, dir) = start_test_server().await;
        for attempt in 0..LOGIN_MAX_FAILURES {
            let wrong = http_request(
                handle.addr,
                "POST",
                "/api/login",
                None,
                Some(r#"{"token":"wrong"}"#),
            )
            .await;
            assert_eq!(wrong.0, 401, "attempt {attempt}");
        }
        let throttled = http_request(
            handle.addr,
            "POST",
            "/api/login",
            None,
            Some(r#"{"token":"wrong"}"#),
        )
        .await;
        assert_eq!(throttled.0, 429);
        let retry_after: u64 = throttled
            .2
            .get("retry-after")
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        assert!(retry_after >= 1);
        let correct = http_request(
            handle.addr,
            "POST",
            "/api/login",
            None,
            Some(r#"{"token":"test-token"}"#),
        )
        .await;
        assert_eq!(correct.0, 429);
        handle.task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn login_throttle_unblocks_after_the_lockout_and_clears_on_success() {
        let mut throttle = LoginThrottle::default();
        let start = Instant::now();
        for attempt in 0..LOGIN_MAX_FAILURES {
            throttle.record_failure(start + Duration::from_millis(attempt as u64));
        }
        let retry = throttle.retry_after(start + Duration::from_secs(1));
        assert!(retry.is_some());
        let after = start + LOGIN_LOCKOUT + Duration::from_secs(1);
        assert!(throttle.retry_after(after).is_none());
        throttle.record_failure(after);
        throttle.record_success();
        assert!(throttle.retry_after(after).is_none());
        assert!(throttle.failures.is_empty());
    }

    #[tokio::test]
    async fn workspace_tokens_issue_use_and_revoke() {
        let (handle, dir) = start_test_server().await;
        let workspace = dir.join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        let body = json!({"workspace": workspace, "name": "laptop"}).to_string();
        let (status, issued, _) = http_request(
            handle.addr,
            "POST",
            "/api/workspace-tokens",
            Some("test-token"),
            Some(&body),
        )
        .await;
        assert_eq!(status, 201, "{issued}");
        let issued: Value = serde_json::from_str(&issued).unwrap();
        let token = issued["token"].as_str().unwrap().to_string();
        let id = issued["id"].as_str().unwrap().to_string();
        assert!(token.starts_with("ttw-"));

        let (status, _, _) =
            http_request(handle.addr, "GET", "/api/health", Some(&token), None).await;
        assert_eq!(status, 200);

        let (status, listed, _) = http_request(
            handle.addr,
            "GET",
            "/api/workspace-tokens",
            Some("test-token"),
            None,
        )
        .await;
        assert_eq!(status, 200);
        let listed: Value = serde_json::from_str(&listed).unwrap();
        assert_eq!(listed["tokens"][0]["id"], id.as_str());
        assert!(listed.to_string().find(&token).is_none());

        let (status, _, _) = http_request(
            handle.addr,
            "GET",
            "/api/workspace-tokens",
            Some(&token),
            None,
        )
        .await;
        assert_eq!(status, 403);

        let outside = dir.parent().unwrap().to_string_lossy().into_owned();
        let rpc_body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "session/new",
            "params": {"cwd": outside},
        })
        .to_string();
        let (status, _, _) = http_request(
            handle.addr,
            "POST",
            "/api/rpc",
            Some(&token),
            Some(&rpc_body),
        )
        .await;
        assert_eq!(status, 403);

        let (status, _, _) = http_request(
            handle.addr,
            "DELETE",
            &format!("/api/workspace-tokens/{id}"),
            Some("test-token"),
            None,
        )
        .await;
        assert_eq!(status, 200);
        let (status, _, _) =
            http_request(handle.addr, "GET", "/api/health", Some(&token), None).await;
        assert_eq!(status, 401);
        handle.task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn ui_asset_and_auth_rejection_work() {
        let (handle, dir) = start_test_server().await;
        let asset = http_request(handle.addr, "GET", "/ui", None, None).await;
        assert_eq!(asset.0, 200);
        assert!(asset.2.get("content-type").unwrap().contains("text/html"));
        assert!(asset.1.contains("Tipple"));
        assert!(!asset.1.contains("cdn."));
        let rpc = http_request(
            handle.addr,
            "POST",
            "/api/rpc",
            None,
            Some(r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#),
        )
        .await;
        assert_eq!(rpc.0, 401);
        let events = http_request(handle.addr, "GET", "/api/events", None, None).await;
        assert_eq!(events.0, 401);
        let login = http_request(
            handle.addr,
            "POST",
            "/api/login",
            None,
            Some(r#"{"token":"test-token"}"#),
        )
        .await;
        assert_eq!(login.0, 200);
        let html = String::from_utf8_lossy(&std::fs::read(dir.join("missing")).unwrap_or_default())
            .to_string();
        assert!(html.is_empty());
        handle.task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn rpc_initializes_and_creates_session() {
        let (handle, dir) = start_test_server().await;
        let init = http_request(
            handle.addr,
            "POST",
            "/api/rpc",
            Some("test-token"),
            Some(r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#),
        )
        .await;
        assert_eq!(init.0, 200);
        assert!(init.1.contains("tipple-server"));
        let create = http_request(
            handle.addr,
            "POST",
            "/api/rpc",
            Some("test-token"),
            Some(r#"{"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"."}}"#),
        )
        .await;
        assert_eq!(create.0, 200);
        assert!(create.1.contains("sessionId"));
        let parent = std::env::current_dir()
            .unwrap()
            .canonicalize()
            .unwrap()
            .parent()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let outside = json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "session/new",
            "params": {"cwd": parent}
        })
        .to_string();
        let rejected = http_request(
            handle.addr,
            "POST",
            "/api/rpc",
            Some("test-token"),
            Some(&outside),
        )
        .await;
        assert_eq!(rejected.0, 400);
        assert!(rejected.1.contains("workspace root"));
        let outside_scan = json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "commit/scan",
            "params": {"cwd": parent}
        })
        .to_string();
        let rejected_scan = http_request(
            handle.addr,
            "POST",
            "/api/rpc",
            Some("test-token"),
            Some(&outside_scan),
        )
        .await;
        assert_eq!(rejected_scan.0, 400);
        assert!(rejected_scan.1.contains("workspace root"));
        let list = http_request(
            handle.addr,
            "GET",
            "/api/status?token=test-token",
            None,
            None,
        )
        .await;
        assert_eq!(list.0, 200);
        assert!(list.1.contains("Tipple"));
        handle.task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    async fn read_sse_until(
        reader: &mut BufReader<TcpStream>,
        predicate: impl Fn(&Value) -> bool,
    ) -> Vec<Value> {
        let mut values = Vec::new();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let mut line = String::new();
            let read = tokio::time::timeout_at(deadline, reader.read_line(&mut line))
                .await
                .expect("timed out waiting for SSE")
                .unwrap();
            if read == 0 {
                break;
            }
            if let Some(data) = line.trim_end().strip_prefix("data: ") {
                if let Ok(value) = serde_json::from_str::<Value>(data) {
                    let matched = predicate(&value);
                    values.push(value);
                    if matched {
                        break;
                    }
                }
            }
        }
        values
    }

    #[tokio::test]
    async fn sse_streams_turn_events_and_prompt_uses_session_layer() {
        let (handle, dir) = start_test_server().await;
        let mut stream = TcpStream::connect(handle.addr).await.unwrap();
        stream
            .write_all(
                format!(
                    "GET /api/events?token=test-token HTTP/1.1\r\nHost: {}\r\nConnection: keep-alive\r\n\r\n",
                    handle.addr
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut reader = BufReader::new(stream);
        let mut status = String::new();
        reader.read_line(&mut status).await.unwrap();
        assert!(status.contains("200"));
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            if line.trim().is_empty() {
                break;
            }
        }
        let ready = read_sse_until(&mut reader, |value| value.get("ok").is_some()).await;
        assert_eq!(ready.len(), 1);

        let init = http_request(
            handle.addr,
            "POST",
            "/api/rpc",
            Some("test-token"),
            Some(r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#),
        )
        .await;
        assert_eq!(init.0, 200);
        let create = http_request(
            handle.addr,
            "POST",
            "/api/rpc",
            Some("test-token"),
            Some(r#"{"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"."}}"#),
        )
        .await;
        let create_json: Value = serde_json::from_str(&create.1).unwrap();
        let session_id = create_json["result"]["sessionId"]
            .as_str()
            .unwrap()
            .to_string();

        let prompt_body = json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "session/prompt",
            "params": {"sessionId": session_id, "input": "hello web"}
        })
        .to_string();
        let prompt_task = tokio::spawn({
            let addr = handle.addr;
            async move {
                http_request(
                    addr,
                    "POST",
                    "/api/rpc",
                    Some("test-token"),
                    Some(&prompt_body),
                )
                .await
            }
        });
        let events = read_sse_until(&mut reader, |value| {
            value.get("method").and_then(Value::as_str) == Some("turn/complete")
        })
        .await;
        assert!(events
            .iter()
            .any(|event| event.get("method").and_then(Value::as_str) == Some("message/delta")));
        assert!(events.iter().any(|event| {
            event.get("method").and_then(Value::as_str) == Some("message/delta")
                && event["params"]["text"]
                    .as_str()
                    .unwrap_or("")
                    .contains("web hello")
        }));
        let prompt = prompt_task.await.unwrap();
        assert_eq!(prompt.0, 200);
        assert!(prompt.1.contains("end_turn"));
        handle.task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn sse_replays_missed_events_when_client_reconnects_with_last_event_id() {
        let (handle, dir) = start_test_server().await;
        let init = http_request(
            handle.addr,
            "POST",
            "/api/rpc",
            Some("test-token"),
            Some(r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#),
        )
        .await;
        assert_eq!(init.0, 200);
        let create = http_request(
            handle.addr,
            "POST",
            "/api/rpc",
            Some("test-token"),
            Some(r#"{"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"."}}"#),
        )
        .await;
        let create_json: Value = serde_json::from_str(&create.1).unwrap();
        let session_id = create_json["result"]["sessionId"]
            .as_str()
            .unwrap()
            .to_string();
        let prompt = http_request(
            handle.addr,
            "POST",
            "/api/rpc",
            Some("test-token"),
            Some(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "session/prompt",
                    "params": {"sessionId": session_id, "input": "hello web"}
                })
                .to_string(),
            ),
        )
        .await;
        assert_eq!(prompt.0, 200);

        let mut stream = TcpStream::connect(handle.addr).await.unwrap();
        stream
            .write_all(
                format!(
                    "GET /api/events?token=test-token HTTP/1.1\r\nHost: {}\r\nLast-Event-ID: 0\r\nConnection: keep-alive\r\n\r\n",
                    handle.addr
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut reader = BufReader::new(stream);
        let mut status = String::new();
        reader.read_line(&mut status).await.unwrap();
        assert!(status.contains("200"));
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            if line.trim().is_empty() {
                break;
            }
        }
        let events = read_sse_until(&mut reader, |value| {
            value.get("method").and_then(Value::as_str) == Some("turn/complete")
        })
        .await;
        assert!(
            events.iter().any(|event| {
                event.get("method").and_then(Value::as_str) == Some("message/delta")
                    && event["params"]["text"]
                        .as_str()
                        .unwrap_or("")
                        .contains("web hello")
            }),
            "replayed events should include the assistant delta: {events:?}"
        );
        handle.task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn batched_permission_requests_are_forwarded_to_approvals() {
        let provider: Arc<dyn tipple_provider::Provider> = Arc::new(ScriptedProvider::new(vec![
            vec![
                Ok(StreamEvent::ToolCallDone {
                    id: "call_1".to_string(),
                    name: "write".to_string(),
                    arguments: json!({"path": "a.txt", "content": "alpha"}),
                }),
                Ok(StreamEvent::ToolCallDone {
                    id: "call_2".to_string(),
                    name: "write".to_string(),
                    arguments: json!({"path": "b.txt", "content": "beta"}),
                }),
                Ok(StreamEvent::Done {
                    stop_reason: StopReason::ToolUse,
                }),
            ],
            vec![
                Ok(StreamEvent::TextDelta {
                    text: "saved".to_string(),
                }),
                Ok(StreamEvent::Done {
                    stop_reason: StopReason::EndTurn,
                }),
            ],
        ]));
        let factory: crate::ProviderFactory = Arc::new(move |_, _| Ok(provider.clone()));
        let mut config = Config::default();
        config.tools.default = tipple_config::Permission::Ask;
        let (handle, dir) = start_test_server_config(factory, config).await;
        let init = http_request(
            handle.addr,
            "POST",
            "/api/rpc",
            Some("test-token"),
            Some(r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#),
        )
        .await;
        assert_eq!(init.0, 200);
        let workspace = std::env::current_dir()
            .unwrap()
            .join("target")
            .join(format!(
                "tipple-web-batch-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        std::fs::create_dir_all(&workspace).unwrap();
        let create = http_request(
            handle.addr,
            "POST",
            "/api/rpc",
            Some("test-token"),
            Some(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "session/new",
                    "params": {
                        "cwd": workspace.display().to_string(),
                        "model": "mock-model",
                        "provider": "mock"
                    }
                })
                .to_string(),
            ),
        )
        .await;
        assert_eq!(create.0, 200);
        let session_id = serde_json::from_str::<Value>(&create.1).unwrap()["result"]["sessionId"]
            .as_str()
            .unwrap()
            .to_string();
        let prompt_task = tokio::spawn({
            let addr = handle.addr;
            let body = json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "session/prompt",
                "params": {"sessionId": session_id, "input": "write two files"}
            })
            .to_string();
            async move { http_request(addr, "POST", "/api/rpc", Some("test-token"), Some(&body)).await }
        });
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        let approvals = loop {
            let (status, body, _) = http_request(
                handle.addr,
                "GET",
                "/api/approvals",
                Some("test-token"),
                None,
            )
            .await;
            assert_eq!(status, 200);
            let parsed: Value = serde_json::from_str(&body).unwrap();
            let approvals = parsed["approvals"].as_array().cloned().unwrap_or_default();
            if approvals.len() >= 2 {
                break approvals;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "batched permission requests were not forwarded: {parsed}"
            );
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        };
        let paths: Vec<&str> = approvals
            .iter()
            .filter_map(|approval| approval["input"]["path"].as_str())
            .collect();
        assert!(paths.contains(&"a.txt"), "{approvals:?}");
        assert!(paths.contains(&"b.txt"), "{approvals:?}");
        for approval in &approvals {
            let approval_id = approval["approvalId"].as_str().unwrap();
            let (status, body, _) = http_request(
                handle.addr,
                "POST",
                "/api/approval",
                Some("test-token"),
                Some(&json!({"id": approval_id, "decision": "allow_once"}).to_string()),
            )
            .await;
            assert_eq!(status, 200, "{body}");
        }
        let prompt = prompt_task.await.unwrap();
        assert_eq!(prompt.0, 200, "{}", prompt.1);
        assert!(prompt.1.contains("end_turn"), "{}", prompt.1);
        assert_eq!(
            std::fs::read_to_string(workspace.join("a.txt")).unwrap(),
            "alpha"
        );
        assert_eq!(
            std::fs::read_to_string(workspace.join("b.txt")).unwrap(),
            "beta"
        );
        handle.task.abort();
        let _ = std::fs::remove_dir_all(&workspace);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn request_with(
        query: HashMap<String, String>,
        headers: HashMap<String, String>,
    ) -> HttpRequest {
        HttpRequest {
            method: "GET".to_string(),
            path: "/api/events".to_string(),
            query,
            headers,
            body: Vec::new(),
        }
    }

    #[test]
    fn generated_tokens_are_hex_and_unique() {
        let first = generate_token();
        let second = generate_token();
        assert!(matches!(first.len(), 40 | 48));
        assert!(first.chars().all(|ch| ch.is_ascii_hexdigit()));
        assert_ne!(first, second);
    }

    #[test]
    fn percent_decoding_and_query_parsing() {
        assert_eq!(percent_decode("hello+world"), "hello world");
        assert_eq!(percent_decode("a%20b"), "a b");
        assert_eq!(percent_decode("bad%ZZ"), "bad%ZZ");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%E2%9C%93"), "\u{2713}");
        let query = parse_query("token=a%20b+c&empty=&flag&bad=%ZZ&x=1&x=2");
        assert_eq!(query.get("token").map(String::as_str), Some("a b c"));
        assert_eq!(query.get("empty").map(String::as_str), Some(""));
        assert_eq!(query.get("flag").map(String::as_str), Some(""));
        assert_eq!(query.get("bad").map(String::as_str), Some("%ZZ"));
        assert!(parse_query("").is_empty());
        assert!(parse_query("&&").is_empty());
    }

    #[test]
    fn token_comparison_requires_exact_match() {
        assert!(token_equal("secret-token", "secret-token"));
        assert!(!token_equal("secret-token", "secret-tokem"));
        assert!(!token_equal("secret", "secret-token"));
        assert!(token_equal("", ""));
    }

    #[test]
    fn request_token_prefers_query_then_headers_then_bearer_then_cookie() {
        let mut headers = HashMap::new();
        headers.insert("x-tipple-token".to_string(), "from-header".to_string());
        headers.insert(
            "authorization".to_string(),
            "Bearer from-bearer".to_string(),
        );
        headers.insert(
            "cookie".to_string(),
            "a=1; tipple_token=from-cookie; b=2".to_string(),
        );
        let mut query = HashMap::new();
        query.insert("token".to_string(), "from-query".to_string());
        assert_eq!(
            request_token(&request_with(query.clone(), headers.clone())).as_deref(),
            Some("from-query")
        );
        let mut empty_query = HashMap::new();
        empty_query.insert("token".to_string(), String::new());
        assert_eq!(
            request_token(&request_with(empty_query, headers.clone())).as_deref(),
            Some("from-header")
        );
        let mut bearer = HashMap::new();
        bearer.insert("authorization".to_string(), "bearer lower".to_string());
        bearer.insert("cookie".to_string(), "tipple_token=from-cookie".to_string());
        assert_eq!(
            request_token(&request_with(HashMap::new(), bearer)).as_deref(),
            Some("lower")
        );
        let mut cookie_only = HashMap::new();
        cookie_only.insert(
            "cookie".to_string(),
            "other=1; tipple_token=from-cookie".to_string(),
        );
        assert_eq!(
            request_token(&request_with(HashMap::new(), cookie_only)).as_deref(),
            Some("from-cookie")
        );
        let mut basic = HashMap::new();
        basic.insert("authorization".to_string(), "Basic abc".to_string());
        assert!(request_token(&request_with(HashMap::new(), basic)).is_none());
        assert!(request_token(&request_with(HashMap::new(), HashMap::new())).is_none());
    }

    #[test]
    fn authorized_accepts_matching_credentials_only() {
        let mut headers = HashMap::new();
        headers.insert("authorization".to_string(), "Bearer good".to_string());
        let req = request_with(HashMap::new(), headers);
        assert!(authorized(&req, "good"));
        assert!(!authorized(&req, "other"));
        let anonymous = request_with(HashMap::new(), HashMap::new());
        assert!(!authorized(&anonymous, "good"));
    }

    #[tokio::test]
    async fn headless_tasks_run_prompt_and_report_status() {
        let (handle, dir) = start_test_server().await;
        let (status, _, _) = http_request(
            handle.addr,
            "POST",
            "/tasks",
            None,
            Some(r#"{"prompt":"missing auth"}"#),
        )
        .await;
        assert_eq!(status, 401);
        let (status, _, _) = http_request(
            handle.addr,
            "POST",
            "/tasks",
            Some("test-token"),
            Some(r#"{"prompt":"   "}"#),
        )
        .await;
        assert_eq!(status, 400);
        let parent = std::env::current_dir()
            .unwrap()
            .canonicalize()
            .unwrap()
            .parent()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let outside = json!({"prompt": "escape", "cwd": parent}).to_string();
        let (status, body, _) = http_request(
            handle.addr,
            "POST",
            "/tasks",
            Some("test-token"),
            Some(&outside),
        )
        .await;
        assert_eq!(status, 400);
        assert!(body.contains("workspace root"));
        let missing = json!({"prompt": "missing", "cwd": "does-not-exist-xyz"}).to_string();
        let (status, _, _) = http_request(
            handle.addr,
            "POST",
            "/tasks",
            Some("test-token"),
            Some(&missing),
        )
        .await;
        assert_eq!(status, 400);
        let (status, body, _) = http_request(
            handle.addr,
            "POST",
            "/tasks",
            Some("test-token"),
            Some(r#"{"prompt":"hello headless","cwd":"."}"#),
        )
        .await;
        assert_eq!(status, 202);
        let created: Value = serde_json::from_str(&body).unwrap();
        let task_id = created["id"].as_str().unwrap().to_string();
        assert_eq!(created["status"], "queued");
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut task = Value::Null;
        loop {
            let (status, body, _) = http_request(
                handle.addr,
                "GET",
                &format!("/tasks/{task_id}"),
                Some("test-token"),
                None,
            )
            .await;
            assert_eq!(status, 200);
            task = serde_json::from_str(&body).unwrap();
            if task["status"] == "completed" || task["status"] == "failed" {
                break;
            }
            if tokio::time::Instant::now() > deadline {
                panic!("task did not finish: {task}");
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert_eq!(task["status"], "completed", "{task}");
        assert!(task["sessionId"].is_string(), "{task}");
        assert_eq!(task["result"]["stopReason"], "end_turn", "{task}");
        let (status, _, _) = http_request(
            handle.addr,
            "DELETE",
            &format!("/tasks/{task_id}"),
            Some("test-token"),
            None,
        )
        .await;
        assert_eq!(status, 409);

        let (status, body, _) =
            http_request(handle.addr, "GET", "/tasks", Some("test-token"), None).await;
        assert_eq!(status, 200);
        let listed: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(listed["tasks"][0]["id"], task_id);

        let (status, body, _) =
            http_request(handle.addr, "GET", "/api/status", Some("test-token"), None).await;
        assert_eq!(status, 200);
        let status_json: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(status_json["tasks"]["completed"], 1);
        assert_eq!(status_json["tasks"]["queued"], 0);

        let mut stream = TcpStream::connect(handle.addr).await.unwrap();
        stream
            .write_all(
                format!(
                    "GET /tasks/{task_id}/events HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer test-token\r\nLast-Event-ID: 0\r\n\r\n",
                    handle.addr
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut reader = BufReader::new(stream);
        let mut status_line = String::new();
        reader.read_line(&mut status_line).await.unwrap();
        assert!(status_line.contains("200"), "{status_line}");
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            if line.trim().is_empty() {
                break;
            }
        }
        let ready = read_sse_until(&mut reader, |value| value.get("ok").is_some()).await;
        assert_eq!(ready.len(), 1);
        let events = read_sse_until(&mut reader, |value| {
            value.get("method").and_then(Value::as_str) == Some("turn/complete")
        })
        .await;
        assert!(events.iter().any(|event| {
            event.get("method").and_then(Value::as_str) == Some("message/delta")
                && event["params"]["text"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("web hello")
        }));
        assert!(events
            .iter()
            .all(|event| { event["params"]["sessionId"].as_str() == task["sessionId"].as_str() }));
        handle.task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn headless_task_queue_caps_depth_and_cancels_queued_tasks() {
        let factory: crate::ProviderFactory = Arc::new(|_provider, _model| {
            Ok(Arc::new(BlockingProvider) as Arc<dyn tipple_provider::Provider>)
        });
        let (handle, dir) = start_test_server_with(factory).await;
        let oversized = format!(
            r#"{{"prompt":"{}"}}"#,
            "x".repeat(MAX_TASK_PROMPT_BYTES + 1)
        );
        let (status, _, _) = http_request(
            handle.addr,
            "POST",
            "/tasks",
            Some("test-token"),
            Some(&oversized),
        )
        .await;
        assert_eq!(status, 413);

        let (status, body, _) = http_request(
            handle.addr,
            "POST",
            "/tasks",
            Some("test-token"),
            Some(r#"{"prompt":"running"}"#),
        )
        .await;
        assert_eq!(status, 202);
        let running: Value = serde_json::from_str(&body).unwrap();
        let running_id = running["id"].as_str().unwrap().to_string();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let (_, body, _) = http_request(
                handle.addr,
                "GET",
                &format!("/tasks/{running_id}"),
                Some("test-token"),
                None,
            )
            .await;
            let task: Value = serde_json::from_str(&body).unwrap();
            if task["status"] == "running" {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "task never started: {task}"
            );
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }

        let mut queued_ids = Vec::new();
        for index in 0..MAX_QUEUED_TASKS {
            let payload = json!({"prompt": format!("queued {index}")}).to_string();
            let (status, body, _) = http_request(
                handle.addr,
                "POST",
                "/tasks",
                Some("test-token"),
                Some(&payload),
            )
            .await;
            assert_eq!(status, 202);
            let task: Value = serde_json::from_str(&body).unwrap();
            queued_ids.push(task["id"].as_str().unwrap().to_string());
        }
        let (status, _, _) = http_request(
            handle.addr,
            "POST",
            "/tasks",
            Some("test-token"),
            Some(r#"{"prompt":"over capacity"}"#),
        )
        .await;
        assert_eq!(status, 429);

        let first_queued = &queued_ids[0];
        let (status, body, _) = http_request(
            handle.addr,
            "DELETE",
            &format!("/tasks/{first_queued}"),
            Some("test-token"),
            None,
        )
        .await;
        assert_eq!(status, 200);
        let canceled: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(canceled["status"], "canceled");
        assert!(canceled["error"].is_string());

        let (status, _, _) = http_request(
            handle.addr,
            "DELETE",
            "/tasks/task-999",
            Some("test-token"),
            None,
        )
        .await;
        assert_eq!(status, 404);

        let (status, _, _) = http_request(
            handle.addr,
            "POST",
            "/tasks",
            Some("test-token"),
            Some(r#"{"prompt":"after cancel"}"#),
        )
        .await;
        assert_eq!(status, 202);
        let (_, body, _) =
            http_request(handle.addr, "GET", "/api/status", Some("test-token"), None).await;
        let status_json: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(status_json["tasks"]["canceled"], 1);
        assert_eq!(status_json["tasks"]["queued"], MAX_QUEUED_TASKS);
        handle.task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    async fn wait_for_task_status(addr: SocketAddr, id: &str, expected: &str) -> Value {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let (status, body, _) = http_request(
                addr,
                "GET",
                &format!("/tasks/{id}"),
                Some("test-token"),
                None,
            )
            .await;
            assert_eq!(status, 200);
            let task: Value = serde_json::from_str(&body).unwrap();
            if task["status"] == expected {
                return task;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "task never reached {expected}: {task}"
            );
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    }

    #[tokio::test]
    async fn headless_running_task_cancel_interrupts_its_turn() {
        let factory: crate::ProviderFactory = Arc::new(|_provider, _model| {
            Ok(Arc::new(BlockingProvider) as Arc<dyn tipple_provider::Provider>)
        });
        let (handle, dir) = start_test_server_with(factory).await;
        let (status, body, _) = http_request(
            handle.addr,
            "POST",
            "/tasks",
            Some("test-token"),
            Some(r#"{"prompt":"first"}"#),
        )
        .await;
        assert_eq!(status, 202);
        let first: Value = serde_json::from_str(&body).unwrap();
        let first_id = first["id"].as_str().unwrap().to_string();
        wait_for_task_status(handle.addr, &first_id, "running").await;

        let (status, body, _) = http_request(
            handle.addr,
            "POST",
            "/tasks",
            Some("test-token"),
            Some(r#"{"prompt":"second"}"#),
        )
        .await;
        assert_eq!(status, 202);
        let second: Value = serde_json::from_str(&body).unwrap();
        let second_id = second["id"].as_str().unwrap().to_string();

        let (status, body, _) = http_request(
            handle.addr,
            "DELETE",
            &format!("/tasks/{first_id}"),
            Some("test-token"),
            None,
        )
        .await;
        assert_eq!(status, 200);
        let canceled: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(canceled["status"], "canceled");
        assert!(canceled["error"].is_string());

        let task = wait_for_task_status(handle.addr, &first_id, "canceled").await;
        assert!(task["error"]
            .as_str()
            .unwrap_or_default()
            .contains("canceled"));
        wait_for_task_status(handle.addr, &second_id, "running").await;
        handle.task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn headless_graceful_shutdown_cancels_running_and_queued_tasks() {
        let factory: crate::ProviderFactory = Arc::new(|_provider, _model| {
            Ok(Arc::new(BlockingProvider) as Arc<dyn tipple_provider::Provider>)
        });
        let (mut handle, dir) = start_test_server_with(factory).await;
        let (status, body, _) = http_request(
            handle.addr,
            "POST",
            "/tasks",
            Some("test-token"),
            Some(r#"{"prompt":"running"}"#),
        )
        .await;
        assert_eq!(status, 202);
        let running: Value = serde_json::from_str(&body).unwrap();
        let running_id = running["id"].as_str().unwrap().to_string();
        wait_for_task_status(handle.addr, &running_id, "running").await;

        let (status, body, _) = http_request(
            handle.addr,
            "POST",
            "/tasks",
            Some("test-token"),
            Some(r#"{"prompt":"queued"}"#),
        )
        .await;
        assert_eq!(status, 202);
        let queued: Value = serde_json::from_str(&body).unwrap();
        let queued_id = queued["id"].as_str().unwrap().to_string();

        tokio::time::timeout(std::time::Duration::from_secs(5), handle.shutdown())
            .await
            .expect("shutdown timed out")
            .unwrap();
        let running_task = handle.bridge.task(&running_id).unwrap();
        assert_eq!(running_task.status, TaskStatus::Canceled);
        let queued_task = handle.bridge.task(&queued_id).unwrap();
        assert_eq!(queued_task.status, TaskStatus::Canceled);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn tasks_are_rejected_while_server_is_shutting_down() {
        let (handle, dir) = start_test_server().await;
        handle.bridge.begin_shutdown();
        let (status, body, _) = http_request(
            handle.addr,
            "POST",
            "/tasks",
            Some("test-token"),
            Some(r#"{"prompt":"queued during shutdown"}"#),
        )
        .await;
        assert_eq!(status, 503, "{body}");
        assert!(body.contains("shutting down"), "{body}");
        let (status, body, _) =
            http_request(handle.addr, "GET", "/tasks", Some("test-token"), None).await;
        assert_eq!(status, 200, "{body}");
        let listed: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(listed["tasks"].as_array().unwrap().len(), 0);
        handle.task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn headless_task_fails_when_its_cwd_disappears_before_start() {
        let factory: crate::ProviderFactory = Arc::new(|_provider, _model| {
            Ok(Arc::new(BlockingProvider) as Arc<dyn tipple_provider::Provider>)
        });
        let (handle, dir) = start_test_server_with(factory).await;
        let workspace = std::env::current_dir().unwrap();
        let temp_cwd = workspace.join(format!(
            ".tipple-task-cwd-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&temp_cwd).unwrap();
        let cwd_name = temp_cwd.file_name().unwrap().to_string_lossy().to_string();

        let (status, body, _) = http_request(
            handle.addr,
            "POST",
            "/tasks",
            Some("test-token"),
            Some(r#"{"prompt":"running"}"#),
        )
        .await;
        assert_eq!(status, 202);
        let running: Value = serde_json::from_str(&body).unwrap();
        let running_id = running["id"].as_str().unwrap().to_string();
        wait_for_task_status(handle.addr, &running_id, "running").await;

        let queued_payload = json!({"prompt": "vanishing cwd", "cwd": cwd_name}).to_string();
        let (status, body, _) = http_request(
            handle.addr,
            "POST",
            "/tasks",
            Some("test-token"),
            Some(&queued_payload),
        )
        .await;
        assert_eq!(status, 202);
        let queued: Value = serde_json::from_str(&body).unwrap();
        let queued_id = queued["id"].as_str().unwrap().to_string();
        std::fs::remove_dir_all(&temp_cwd).unwrap();

        let (status, body, _) = http_request(
            handle.addr,
            "DELETE",
            &format!("/tasks/{running_id}"),
            Some("test-token"),
            None,
        )
        .await;
        assert_eq!(status, 200);
        let failed = wait_for_task_status(handle.addr, &queued_id, "failed").await;
        assert!(
            failed["error"]
                .as_str()
                .unwrap_or_default()
                .contains("no longer available"),
            "{failed}"
        );
        let _ = body;
        handle.task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn task_store_marks_interrupted_pending_tasks_failed_on_restart() {
        let dir = std::env::temp_dir().join(format!(
            "tipple-task-store-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pending.json");
        {
            let mut store = TaskStore::with_pending_path(Some(path.clone()));
            let first = store.enqueue("queued one".to_string(), None).unwrap();
            let second = store.enqueue("queued two".to_string(), None).unwrap();
            assert_eq!(first.id, "task-1");
            assert_eq!(second.id, "task-2");
            assert!(path.is_file());
        }
        let mut store = TaskStore::with_pending_path(Some(path.clone()));
        assert_eq!(store.tasks.len(), 2);
        for task in store.tasks.values() {
            assert_eq!(task.status, TaskStatus::Failed);
            assert!(task
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("restarted"));
        }
        assert!(!path.exists());
        let next = store.enqueue("new task".to_string(), None).unwrap();
        assert_eq!(next.id, "task-3");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn task_store_recovery_keeps_canceled_records_canceled() {
        let dir = std::env::temp_dir().join(format!(
            "tipple-task-recovery-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pending.json");
        let records = vec![
            TaskRecord {
                id: "task-5".to_string(),
                prompt: "canceled".to_string(),
                cwd: None,
                status: TaskStatus::Canceled,
                session_id: None,
                result: None,
                error: Some("canceled while running".to_string()),
                created_at: 1,
                started_at: None,
                finished_at: None,
                metrics_recorded: false,
            },
            TaskRecord {
                id: "task-7".to_string(),
                prompt: "interrupted".to_string(),
                cwd: None,
                status: TaskStatus::Running,
                session_id: None,
                result: None,
                error: None,
                created_at: 2,
                started_at: None,
                finished_at: None,
                metrics_recorded: false,
            },
        ];
        std::fs::write(&path, serde_json::to_string(&records).unwrap()).unwrap();
        let store = TaskStore::with_pending_path(Some(path.clone()));
        assert_eq!(store.tasks["task-5"].status, TaskStatus::Canceled);
        assert_eq!(store.tasks["task-7"].status, TaskStatus::Failed);
        assert_eq!(
            store.tasks["task-7"].error.as_deref(),
            Some("server restarted before the task finished")
        );
        assert_eq!(
            store
                .tasks
                .values()
                .filter(|task| task.status == TaskStatus::Queued)
                .count(),
            0
        );
        assert_eq!(store.next_id, 7);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn completed_task_sse_replays_full_history_and_closes() {
        let (handle, dir) = start_test_server().await;
        let (status, body, _) = http_request(
            handle.addr,
            "POST",
            "/tasks",
            Some("test-token"),
            Some(r#"{"prompt":"hello replay"}"#),
        )
        .await;
        assert_eq!(status, 202);
        let created: Value = serde_json::from_str(&body).unwrap();
        let task_id = created["id"].as_str().unwrap().to_string();
        wait_for_task_status(handle.addr, &task_id, "completed").await;

        let mut stream = TcpStream::connect(handle.addr).await.unwrap();
        stream
            .write_all(
                format!(
                    "GET /tasks/{task_id}/events HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer test-token\r\n\r\n",
                    handle.addr
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut reader = BufReader::new(stream);
        let mut status_line = String::new();
        reader.read_line(&mut status_line).await.unwrap();
        assert!(status_line.contains("200"), "{status_line}");
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            if line.trim().is_empty() {
                break;
            }
        }
        let ready = read_sse_until(&mut reader, |value| value.get("ok").is_some()).await;
        assert_eq!(ready.len(), 1);
        let events = read_sse_until(&mut reader, |value| {
            value.get("method").and_then(Value::as_str) == Some("turn/complete")
        })
        .await;
        assert!(events.iter().any(|event| {
            event.get("method").and_then(Value::as_str) == Some("message/delta")
                && event["params"]["text"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("web hello")
        }));
        loop {
            let mut trailing = String::new();
            let read = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                reader.read_line(&mut trailing),
            )
            .await
            .expect("task SSE did not close after terminal event")
            .unwrap();
            if read == 0 {
                break;
            }
            assert!(
                trailing.trim().is_empty(),
                "unexpected trailing SSE data: {trailing}"
            );
        }
        handle.task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn cancel_running_task_streams_terminal_event_and_closes_sse() {
        let factory: crate::ProviderFactory = Arc::new(|_provider, _model| {
            Ok(Arc::new(BlockingProvider) as Arc<dyn tipple_provider::Provider>)
        });
        let (handle, dir) = start_test_server_with(factory).await;
        let (status, body, _) = http_request(
            handle.addr,
            "POST",
            "/tasks",
            Some("test-token"),
            Some(r#"{"prompt":"cancel me"}"#),
        )
        .await;
        assert_eq!(status, 202);
        let created: Value = serde_json::from_str(&body).unwrap();
        let task_id = created["id"].as_str().unwrap().to_string();
        wait_for_task_status(handle.addr, &task_id, "running").await;

        let mut stream = TcpStream::connect(handle.addr).await.unwrap();
        stream
            .write_all(
                format!(
                    "GET /tasks/{task_id}/events HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer test-token\r\n\r\n",
                    handle.addr
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut reader = BufReader::new(stream);
        let mut status_line = String::new();
        reader.read_line(&mut status_line).await.unwrap();
        assert!(status_line.contains("200"), "{status_line}");
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            if line.trim().is_empty() {
                break;
            }
        }
        let ready = read_sse_until(&mut reader, |value| value.get("ok").is_some()).await;
        assert_eq!(ready.len(), 1);

        let (status, body, _) = http_request(
            handle.addr,
            "DELETE",
            &format!("/tasks/{task_id}"),
            Some("test-token"),
            None,
        )
        .await;
        assert_eq!(status, 200);
        let canceled: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(canceled["status"], "canceled");

        let events = read_sse_until(&mut reader, |value| {
            matches!(
                value.get("method").and_then(Value::as_str),
                Some("turn/complete") | Some("task/complete")
            )
        })
        .await;
        let terminal = events.last().unwrap();
        let terminal_canceled = terminal["params"]["stopReason"].as_str() == Some("cancelled")
            || terminal["params"]["status"].as_str() == Some("canceled");
        assert!(
            terminal_canceled,
            "not a canceled terminal event: {terminal}"
        );

        loop {
            let mut trailing = String::new();
            let read = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                reader.read_line(&mut trailing),
            )
            .await
            .expect("canceled task SSE did not close")
            .unwrap();
            if read == 0 {
                break;
            }
            assert!(
                trailing.trim().is_empty(),
                "unexpected trailing SSE data: {trailing}"
            );
        }
        handle.task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn task_queue_full_returns_named_error_and_completion_frees_slot() {
        let gate = Arc::new(tokio::sync::Notify::new());
        let factory: crate::ProviderFactory = {
            let gate = gate.clone();
            Arc::new(move |_provider, _model| {
                Ok(Arc::new(GateProvider { gate: gate.clone() })
                    as Arc<dyn tipple_provider::Provider>)
            })
        };
        let (handle, dir) = start_test_server_with(factory).await;
        let (status, body, _) = http_request(
            handle.addr,
            "POST",
            "/tasks",
            Some("test-token"),
            Some(r#"{"prompt":"first"}"#),
        )
        .await;
        assert_eq!(status, 202);
        let first: Value = serde_json::from_str(&body).unwrap();
        let first_id = first["id"].as_str().unwrap().to_string();
        wait_for_task_status(handle.addr, &first_id, "running").await;

        for index in 0..MAX_QUEUED_TASKS {
            let payload = json!({"prompt": format!("queued {index}")}).to_string();
            let (status, _, _) = http_request(
                handle.addr,
                "POST",
                "/tasks",
                Some("test-token"),
                Some(&payload),
            )
            .await;
            assert_eq!(status, 202);
        }
        let (status, body, _) = http_request(
            handle.addr,
            "POST",
            "/tasks",
            Some("test-token"),
            Some(r#"{"prompt":"over capacity"}"#),
        )
        .await;
        assert_eq!(status, 429);
        let error: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(error["code"], "task_queue_full");
        assert_eq!(error["maxQueued"], MAX_QUEUED_TASKS);
        assert!(error["error"]
            .as_str()
            .unwrap_or_default()
            .contains("queue is full"));

        gate.notify_one();
        wait_for_task_status(handle.addr, &first_id, "completed").await;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let (_, body, _) =
                http_request(handle.addr, "GET", "/api/status", Some("test-token"), None).await;
            let status_json: Value = serde_json::from_str(&body).unwrap();
            if status_json["tasks"]["queued"].as_u64() == Some((MAX_QUEUED_TASKS - 1) as u64) {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "completed task did not free a queue slot: {status_json}"
            );
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        let (status, _, _) = http_request(
            handle.addr,
            "POST",
            "/tasks",
            Some("test-token"),
            Some(r#"{"prompt":"after completion"}"#),
        )
        .await;
        assert_eq!(status, 202);
        handle.task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn task_store_prunes_old_terminal_history() {
        let mut store = TaskStore::default();
        for index in 0..(MAX_RETAINED_TASKS + 10) {
            let task = store
                .enqueue(format!("task {index}"), None)
                .expect("task should enqueue");
            let entry = store.tasks.get_mut(&task.id).unwrap();
            entry.status = TaskStatus::Completed;
        }
        assert_eq!(store.tasks.len(), MAX_RETAINED_TASKS);
        assert!(!store.tasks.contains_key("task-1"));
        assert!(store
            .tasks
            .contains_key(&format!("task-{}", MAX_RETAINED_TASKS + 10)));
    }

    #[tokio::test]
    async fn metrics_endpoint_exposes_prometheus_task_metrics() {
        let (handle, dir) = start_test_server().await;
        let (status, _, _) = http_request(handle.addr, "GET", "/metrics", None, None).await;
        assert_eq!(status, 401);
        let (status, body, _) = http_request(
            handle.addr,
            "POST",
            "/tasks",
            Some("test-token"),
            Some(r#"{"prompt":"metrics hello"}"#),
        )
        .await;
        assert_eq!(status, 202);
        let created: Value = serde_json::from_str(&body).unwrap();
        let task_id = created["id"].as_str().unwrap().to_string();
        wait_for_task_status(handle.addr, &task_id, "completed").await;

        let (status, body, headers) =
            http_request(handle.addr, "GET", "/metrics", Some("test-token"), None).await;
        assert_eq!(status, 200);
        assert!(headers
            .get("content-type")
            .is_some_and(|value| value.starts_with("text/plain")));
        assert!(
            body.contains("tipple_tasks{status=\"completed\"} 1"),
            "{body}"
        );
        assert!(body.contains("tipple_tasks_finished_total{status=\"completed\"} 1"));
        assert!(
            body.contains("tipple_task_latency_seconds_count 1"),
            "{body}"
        );
        assert!(
            body.contains("tipple_task_tokens_total{direction=\"input\"} 10"),
            "{body}"
        );
        assert!(
            body.contains("tipple_task_tokens_total{direction=\"output\"} 5"),
            "{body}"
        );
        handle.task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn web_ui_includes_queued_approvals_panel() {
        assert!(WEB_UI.contains("approvalsTab"));
        assert!(WEB_UI.contains("approvalsToggle"));
        assert!(WEB_UI.contains("Queued approvals"));
        assert!(WEB_UI.contains("Approve once"));
        assert!(WEB_UI.contains("api/approvals"));
        assert!(WEB_UI.contains("api/approval"));
    }

    #[test]
    fn body_json_reads_valid_payloads() {
        let mut req = request_with(HashMap::new(), HashMap::new());
        req.body = b"{\"a\":1}".to_vec();
        assert_eq!(
            req.body_json().and_then(|value| value["a"].as_u64()),
            Some(1)
        );
        req.body = b"not json".to_vec();
        assert!(req.body_json().is_none());
    }
}
