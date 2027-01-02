use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};

const DEFAULT_TIMEOUT_MS: u64 = 10_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterSpec {
    pub language: String,
    pub command: String,
    pub args: Vec<String>,
}

impl AdapterSpec {
    pub fn label(&self) -> String {
        if self.args.is_empty() {
            self.command.clone()
        } else {
            format!("{} {}", self.command, self.args.join(" "))
        }
    }
}

pub fn language_for_program(path: &Path) -> Option<&'static str> {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())?
        .to_ascii_lowercase();
    match extension.as_str() {
        "rs" | "c" | "cc" | "cpp" | "cxx" | "h" | "hpp" => Some("lldb"),
        "py" | "pyi" => Some("python"),
        "js" | "mjs" | "cjs" | "ts" | "tsx" | "jsx" => Some("node"),
        _ => None,
    }
}

pub fn find_executable(command: &str) -> Option<PathBuf> {
    if command.contains('/') {
        let path = PathBuf::from(command);
        return path.is_file().then_some(path);
    }
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|directory| directory.join(command))
        .find(|candidate| candidate.is_file())
}

pub fn detect_adapter(
    program: &Path,
    override_command: Option<&str>,
) -> Result<AdapterSpec, String> {
    if let Some(command) = override_command
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let argv = tipple_config::split_arguments(command);
        let Some((program, args)) = argv.split_first() else {
            return Err("debug adapter command is empty".to_string());
        };
        return Ok(AdapterSpec {
            language: language_for_program(program_path_hint(program))
                .unwrap_or("generic")
                .to_string(),
            command: program.clone(),
            args: args.to_vec(),
        });
    }
    let language = language_for_program(program)
        .ok_or_else(|| format!("no debug adapter for {}", program.display()))?;
    match language {
        "lldb" => {
            for candidate in ["lldb-dap", "lldb-vscode"] {
                if find_executable(candidate).is_some() {
                    return Ok(AdapterSpec {
                        language: "lldb".to_string(),
                        command: candidate.to_string(),
                        args: Vec::new(),
                    });
                }
            }
            Err("no LLDB debug adapter found; install lldb-dap (or lldb-vscode) or set [tools.debug] adapter".to_string())
        }
        "python" => {
            if find_executable("python3").is_none() {
                return Err("python3 is required for debugpy".to_string());
            }
            Ok(AdapterSpec {
                language: "python".to_string(),
                command: "python3".to_string(),
                args: vec!["-m".to_string(), "debugpy.adapter".to_string()],
            })
        }
        "node" => {
            for candidate in ["js-debug", "dapDebugServer"] {
                if find_executable(candidate).is_some() {
                    return Ok(AdapterSpec {
                        language: "node".to_string(),
                        command: candidate.to_string(),
                        args: Vec::new(),
                    });
                }
            }
            Err(
                "no Node debug adapter found; install js-debug or set [tools.debug] adapter"
                    .to_string(),
            )
        }
        _ => Err(format!("no debug adapter for {}", program.display())),
    }
}

fn program_path_hint(command: &str) -> &Path {
    Path::new(command)
}

pub struct DapClient {
    child: Child,
    stdin: ChildStdin,
    reader: BufReader<ChildStdout>,
    seq: i64,
    events: VecDeque<Value>,
}

impl DapClient {
    pub async fn start(cwd: &Path, spec: &AdapterSpec) -> Result<Self, String> {
        let mut child = tokio::process::Command::new(&spec.command)
            .args(&spec.args)
            .current_dir(cwd)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|err| format!("cannot start debug adapter {}: {err}", spec.command))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "debug adapter stdin unavailable".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "debug adapter stdout unavailable".to_string())?;
        Ok(Self {
            child,
            stdin,
            reader: BufReader::new(stdout),
            seq: 1,
            events: VecDeque::new(),
        })
    }

    async fn send(&mut self, message: &Value) -> Result<(), String> {
        let body = serde_json::to_vec(message).map_err(|err| err.to_string())?;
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

    async fn read_message(&mut self, deadline: tokio::time::Instant) -> Result<Value, String> {
        let mut length: Option<usize> = None;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err("debug adapter timed out".to_string());
            }
            let line = match tokio::time::timeout(
                remaining,
                crate::lsp_support::read_header_line(&mut self.reader),
            )
            .await
            {
                Ok(Ok(Some(line))) => line,
                Ok(Ok(None)) => return Err("debug adapter closed stdout".to_string()),
                Ok(Err(err)) => return Err(format!("debug adapter read failed: {err}")),
                Err(_) => return Err("debug adapter timed out".to_string()),
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                break;
            }
            if let Some(value) = trimmed.strip_prefix("Content-Length:") {
                length = Some(crate::lsp_support::checked_content_length(value)?);
            }
        }
        let length = length.ok_or_else(|| "missing Content-Length".to_string())?;
        let mut buffer = vec![0u8; length];
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err("debug adapter timed out".to_string());
        }
        match tokio::time::timeout(remaining, self.reader.read_exact(&mut buffer)).await {
            Ok(Ok(_)) => {}
            Ok(Err(err)) => return Err(format!("debug adapter read failed: {err}")),
            Err(_) => return Err("debug adapter timed out".to_string()),
        }
        serde_json::from_slice(&buffer)
            .map_err(|err| format!("invalid debug adapter message: {err}"))
    }

    async fn respond_reverse(&mut self, message: &Value) -> Result<(), String> {
        let seq = message.get("seq").cloned().unwrap_or(Value::Null);
        let command = message
            .get("command")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        self.send(&json!({
            "seq": self.seq,
            "type": "response",
            "request_seq": seq,
            "success": false,
            "command": command,
            "message": "unsupported adapter request"
        }))
        .await?;
        self.seq += 1;
        Ok(())
    }

    pub async fn request(
        &mut self,
        command: &str,
        arguments: Value,
        timeout_ms: u64,
    ) -> Result<Value, String> {
        let seq = self.seq;
        self.seq += 1;
        self.send(&json!({
            "seq": seq,
            "type": "request",
            "command": command,
            "arguments": arguments
        }))
        .await?;
        let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms.max(1));
        loop {
            let message = self.read_message(deadline).await?;
            match message.get("type").and_then(Value::as_str) {
                Some("response") => {
                    if message.get("request_seq").and_then(Value::as_i64) == Some(seq) {
                        if message.get("success").and_then(Value::as_bool) == Some(false) {
                            let reason = message
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("request failed");
                            return Err(format!("{command} failed: {reason}"));
                        }
                        return Ok(message.get("body").cloned().unwrap_or_else(|| json!({})));
                    }
                }
                Some("event") => self.events.push_back(message),
                Some("request") => self.respond_reverse(&message).await?,
                _ => {}
            }
        }
    }

    fn take_event(&mut self, names: &[&str]) -> Option<(String, Value)> {
        if let Some(index) = self.events.iter().position(|message| {
            message
                .get("event")
                .and_then(Value::as_str)
                .map(|name| names.contains(&name))
                .unwrap_or(false)
        }) {
            if let Some(message) = self.events.remove(index) {
                let name = message
                    .get("event")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let body = message.get("body").cloned().unwrap_or_else(|| json!({}));
                return Some((name, body));
            }
        }
        None
    }

    pub async fn wait_event(
        &mut self,
        names: &[&str],
        timeout_ms: u64,
    ) -> Result<(String, Value), String> {
        if let Some(found) = self.take_event(names) {
            return Ok(found);
        }
        let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms.max(1));
        loop {
            let message = self.read_message(deadline).await?;
            match message.get("type").and_then(Value::as_str) {
                Some("event") => {
                    let name = message
                        .get("event")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let body = message.get("body").cloned().unwrap_or_else(|| json!({}));
                    if names.contains(&name.as_str()) {
                        return Ok((name, body));
                    }
                    self.events.push_back(message);
                }
                Some("request") => self.respond_reverse(&message).await?,
                _ => {}
            }
        }
    }

    pub fn drain_output(&mut self) -> Vec<String> {
        let mut output = Vec::new();
        let mut index = 0;
        while index < self.events.len() {
            let is_output =
                self.events[index].get("event").and_then(Value::as_str) == Some("output");
            if is_output {
                if let Some(message) = self.events.remove(index) {
                    if let Some(text) = message.pointer("/body/output").and_then(Value::as_str) {
                        let trimmed = text.trim_end_matches(['\n', '\r']);
                        if !trimmed.is_empty() {
                            output.push(trimmed.to_string());
                        }
                    }
                }
            } else {
                index += 1;
            }
        }
        output
    }

    pub async fn shutdown(mut self) {
        let _ = self
            .request(
                "disconnect",
                json!({"terminateDebuggee": true, "restart": false}),
                1500,
            )
            .await;
        let _ = self.child.kill().await;
    }

    pub fn kill(&mut self) {
        let _ = self.child.start_kill();
    }
}

pub struct DebugSession {
    pub id: String,
    pub adapter: AdapterSpec,
    pub program: PathBuf,
    pub client: DapClient,
    pub breakpoints: HashMap<String, Vec<i64>>,
    pub watches: Vec<String>,
    pub thread_id: Option<i64>,
    pub frame_id: Option<i64>,
    pub last_stop: Option<Value>,
    pub stopped: bool,
    pub output: Vec<String>,
}

impl DebugSession {
    fn summary(&self) -> Value {
        json!({
            "session": self.id,
            "adapter": self.adapter.label(),
            "program": self.program.to_string_lossy(),
            "language": self.adapter.language,
            "stopped": self.stopped,
            "stop_reason": self.last_stop.as_ref().and_then(|stop| stop.get("reason")).and_then(Value::as_str),
            "thread_id": self.thread_id,
            "frame_id": self.frame_id,
            "breakpoints": self.breakpoints,
            "watches": self.watches,
            "output": self.output.iter().rev().take(5).cloned().collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>(),
        })
    }
}

pub struct DebugManager {
    sessions: HashMap<String, DebugSession>,
    active: Option<String>,
    counter: u64,
}

impl Default for DebugManager {
    fn default() -> Self {
        Self::new()
    }
}

impl DebugManager {
    pub fn new() -> Self {
        Self {
            sessions: HashMap::new(),
            active: None,
            counter: 0,
        }
    }

    fn session_mut(&mut self, id: Option<&str>) -> Result<&mut DebugSession, String> {
        let target = id
            .map(str::to_string)
            .or_else(|| self.active.clone())
            .ok_or_else(|| "no active debug session".to_string())?;
        self.sessions
            .get_mut(&target)
            .ok_or_else(|| format!("unknown debug session: {target}"))
    }

    pub async fn launch(
        &mut self,
        workspace: &Path,
        program: &Path,
        args: Vec<String>,
        stop_on_entry: bool,
        adapter_override: Option<&str>,
        timeout_ms: u64,
    ) -> Result<Value, String> {
        let mut spec = detect_adapter(program, adapter_override)?;
        if let Some(language) = language_for_program(program) {
            spec.language = language.to_string();
        }
        let mut client = DapClient::start(workspace, &spec).await?;
        let timeout = if timeout_ms == 0 {
            DEFAULT_TIMEOUT_MS
        } else {
            timeout_ms
        };
        if let Err(message) = client
            .request(
                "initialize",
                json!({
                    "clientID": "tippletree",
                    "adapterID": spec.language,
                    "linesStartAt1": true,
                    "columnsStartAt1": true,
                    "pathFormat": "path",
                    "supportsConditionalBreakpoints": true,
                    "supportsConfigurationDoneRequest": true,
                    "supportsEvaluateForHovers": true
                }),
                timeout,
            )
            .await
        {
            client.shutdown().await;
            return Err(message);
        }
        if let Err(message) = client
            .request(
                "launch",
                json!({
                    "program": program.to_string_lossy(),
                    "args": args,
                    "cwd": workspace.to_string_lossy(),
                    "stopOnEntry": stop_on_entry,
                    "console": "internalConsole"
                }),
                timeout,
            )
            .await
        {
            client.shutdown().await;
            return Err(message);
        }
        if let Err(message) = client.wait_event(&["initialized"], timeout).await {
            client.shutdown().await;
            return Err(message);
        }
        if let Err(message) = client
            .request("configurationDone", json!({}), timeout)
            .await
        {
            client.shutdown().await;
            return Err(message);
        }
        self.counter += 1;
        let id = format!("debug-{}", self.counter);
        let output = client.drain_output();
        let session = DebugSession {
            id: id.clone(),
            adapter: spec,
            program: program.to_path_buf(),
            client,
            breakpoints: HashMap::new(),
            watches: Vec::new(),
            thread_id: None,
            frame_id: None,
            last_stop: None,
            stopped: false,
            output,
        };
        let summary = session.summary();
        self.sessions.insert(id.clone(), session);
        self.active = Some(id);
        Ok(summary)
    }

    pub async fn set_breakpoints(
        &mut self,
        session: Option<&str>,
        path: &Path,
        lines: Vec<i64>,
        condition: Option<&str>,
        timeout_ms: u64,
    ) -> Result<Value, String> {
        let timeout = if timeout_ms == 0 {
            DEFAULT_TIMEOUT_MS
        } else {
            timeout_ms
        };
        let session = self.session_mut(session)?;
        let key = path.to_string_lossy().to_string();
        let breakpoints: Vec<Value> = lines
            .iter()
            .map(|line| match condition {
                Some(condition) if !condition.trim().is_empty() => {
                    json!({"line": line, "condition": condition})
                }
                _ => json!({"line": line}),
            })
            .collect();
        let body = session
            .client
            .request(
                "setBreakpoints",
                json!({
                    "source": {"path": key, "name": path.file_name().and_then(|value| value.to_str()).unwrap_or("")},
                    "breakpoints": breakpoints,
                    "lines": lines,
                    "sourceModified": false
                }),
                timeout,
            )
            .await?;
        session.breakpoints.insert(key.clone(), lines.clone());
        Ok(json!({
            "session": session.id,
            "path": key,
            "lines": lines,
            "breakpoints": body.get("breakpoints").cloned().unwrap_or(Value::Null),
        }))
    }

    pub fn clear_breakpoints(
        &mut self,
        session: Option<&str>,
        path: Option<&Path>,
    ) -> Result<Value, String> {
        let session = self.session_mut(session)?;
        match path {
            Some(path) => {
                let key = path.to_string_lossy().to_string();
                session.breakpoints.remove(&key);
            }
            None => session.breakpoints.clear(),
        }
        Ok(json!({
            "session": session.id,
            "breakpoints": session.breakpoints,
        }))
    }

    pub fn list_breakpoints(&mut self, session: Option<&str>) -> Result<Value, String> {
        let session = self.session_mut(session)?;
        Ok(json!({
            "session": session.id,
            "breakpoints": session.breakpoints,
        }))
    }

    async fn apply_stop_event(
        &mut self,
        id: &str,
        event: &str,
        body: Value,
        timeout: u64,
    ) -> Result<Value, String> {
        let mut summary = {
            let session = self
                .sessions
                .get_mut(id)
                .ok_or_else(|| "debug session disappeared".to_string())?;
            session.output.extend(session.client.drain_output());
            if event == "terminated" || event == "exited" {
                session.stopped = false;
                session.last_stop = None;
                let mut summary = session.summary();
                if let Some(object) = summary.as_object_mut() {
                    object.insert("event".to_string(), json!(event));
                    object.insert(
                        "exit_code".to_string(),
                        body.get("exitCode").cloned().unwrap_or(Value::Null),
                    );
                }
                return Ok(summary);
            }
            session.stopped = true;
            session.last_stop = Some(body.clone());
            if let Some(thread_id) = body.get("threadId").and_then(Value::as_i64) {
                session.thread_id = Some(thread_id);
            }
            session.frame_id = None;
            session.summary()
        };
        let stack = {
            let session = self
                .sessions
                .get_mut(id)
                .ok_or_else(|| "debug session disappeared".to_string())?;
            fetch_stack(session, timeout).await.ok()
        };
        let mut frame_id = None;
        if let Some(frames) = &stack {
            if let Some(frame) = frames.as_array().and_then(|items| items.first()) {
                frame_id = frame.get("id").and_then(Value::as_i64);
                if let Some(object) = summary.as_object_mut() {
                    object.insert("top_frame".to_string(), frame.clone());
                }
            }
        }
        if let Some(session) = self.sessions.get_mut(id) {
            session.frame_id = frame_id;
        }
        if let Some(frame) = frame_id {
            let locals = match self.sessions.get_mut(id) {
                Some(session) => fetch_locals(session, Some(frame), timeout).await.ok(),
                None => None,
            };
            if let Some(locals) = locals {
                if let Some(object) = summary.as_object_mut() {
                    object.insert("panel".to_string(), json!(format_variables_panel(&locals)));
                    object.insert("locals".to_string(), Value::Array(locals));
                }
            }
        }
        Ok(summary)
    }

    pub async fn step(
        &mut self,
        session: Option<&str>,
        action: &str,
        timeout_ms: u64,
    ) -> Result<Value, String> {
        let timeout = if timeout_ms == 0 {
            DEFAULT_TIMEOUT_MS
        } else {
            timeout_ms
        };
        let id = self.resolve_id(session)?;
        let command = match action {
            "continue" => "continue",
            "next" | "over" | "stepOver" => "next",
            "stepIn" | "into" => "stepIn",
            "stepOut" | "out" => "stepOut",
            "pause" => "pause",
            other => return Err(format!("unknown debug step action `{other}`")),
        };
        let thread_id = {
            let session = self
                .sessions
                .get_mut(&id)
                .ok_or_else(|| "debug session disappeared".to_string())?;
            ensure_thread(session, timeout).await?
        };
        {
            let session = self
                .sessions
                .get_mut(&id)
                .ok_or_else(|| "debug session disappeared".to_string())?;
            if command == "pause" {
                session
                    .client
                    .request("pause", json!({"threadId": thread_id}), timeout)
                    .await?;
            } else {
                session.stopped = false;
                session
                    .client
                    .request(command, json!({"threadId": thread_id}), timeout)
                    .await?;
            }
        }
        let (event, body) = {
            let session = self
                .sessions
                .get_mut(&id)
                .ok_or_else(|| "debug session disappeared".to_string())?;
            session
                .client
                .wait_event(&["stopped", "terminated", "exited"], timeout)
                .await?
        };
        let result = self.apply_stop_event(&id, &event, body, timeout).await;
        if event == "terminated" || event == "exited" {
            self.drop_session(&id);
        }
        result
    }

    fn resolve_id(&self, session: Option<&str>) -> Result<String, String> {
        session
            .map(str::to_string)
            .or_else(|| self.active.clone())
            .ok_or_else(|| "no active debug session".to_string())
    }

    pub async fn stack(&mut self, session: Option<&str>, timeout_ms: u64) -> Result<Value, String> {
        let timeout = if timeout_ms == 0 {
            DEFAULT_TIMEOUT_MS
        } else {
            timeout_ms
        };
        let session = self.session_mut(session)?;
        let frames = fetch_stack(session, timeout).await?;
        if let Some(frame_id) = frames
            .as_array()
            .and_then(|items| items.first())
            .and_then(|frame| frame.get("id"))
            .and_then(Value::as_i64)
        {
            session.frame_id = Some(frame_id);
        }
        Ok(json!({
            "session": session.id,
            "frames": frames,
        }))
    }

    pub async fn locals(
        &mut self,
        session: Option<&str>,
        frame_id: Option<i64>,
        timeout_ms: u64,
    ) -> Result<Value, String> {
        let timeout = if timeout_ms == 0 {
            DEFAULT_TIMEOUT_MS
        } else {
            timeout_ms
        };
        let session = self.session_mut(session)?;
        let frame = match frame_id.or(session.frame_id) {
            Some(frame) => frame,
            None => {
                let frames = fetch_stack(session, timeout).await?;
                let id = frames
                    .as_array()
                    .and_then(|items| items.first())
                    .and_then(|frame| frame.get("id"))
                    .and_then(Value::as_i64)
                    .ok_or_else(|| "no stack frames available".to_string())?;
                session.frame_id = Some(id);
                id
            }
        };
        let variables = fetch_locals(session, Some(frame), timeout).await?;
        Ok(json!({
            "session": session.id,
            "frame_id": frame,
            "variables": variables,
            "panel": format_variables_panel(&variables),
        }))
    }

    pub async fn evaluate(
        &mut self,
        session: Option<&str>,
        expression: &str,
        frame_id: Option<i64>,
        timeout_ms: u64,
    ) -> Result<Value, String> {
        let timeout = if timeout_ms == 0 {
            DEFAULT_TIMEOUT_MS
        } else {
            timeout_ms
        };
        let session = self.session_mut(session)?;
        let frame = frame_id.or(session.frame_id);
        let body = session
            .client
            .request(
                "evaluate",
                json!({
                    "expression": expression,
                    "frameId": frame,
                    "context": "repl"
                }),
                timeout,
            )
            .await?;
        Ok(json!({
            "session": session.id,
            "expression": expression,
            "result": body.get("result").cloned().unwrap_or(Value::Null),
            "type": body.get("type").cloned().unwrap_or(Value::Null),
            "variables_reference": body.get("variablesReference").cloned().unwrap_or(json!(0)),
        }))
    }

    pub async fn add_watch(
        &mut self,
        session: Option<&str>,
        expression: &str,
    ) -> Result<Value, String> {
        let session = self.session_mut(session)?;
        if !session.watches.iter().any(|watch| watch == expression) {
            session.watches.push(expression.to_string());
        }
        Ok(json!({
            "session": session.id,
            "watches": session.watches,
        }))
    }

    pub fn remove_watch(
        &mut self,
        session: Option<&str>,
        expression: &str,
    ) -> Result<Value, String> {
        let session = self.session_mut(session)?;
        session.watches.retain(|watch| watch != expression);
        Ok(json!({
            "session": session.id,
            "watches": session.watches,
        }))
    }

    pub async fn watches(
        &mut self,
        session: Option<&str>,
        timeout_ms: u64,
    ) -> Result<Value, String> {
        let timeout = if timeout_ms == 0 {
            DEFAULT_TIMEOUT_MS
        } else {
            timeout_ms
        };
        let session = self.session_mut(session)?;
        let expressions = session.watches.clone();
        let frame = session.frame_id;
        let mut results = Vec::new();
        for expression in expressions {
            match session
                .client
                .request(
                    "evaluate",
                    json!({"expression": expression, "frameId": frame, "context": "watch"}),
                    timeout,
                )
                .await
            {
                Ok(body) => results.push(json!({
                    "expression": expression,
                    "value": body.get("result").cloned().unwrap_or(Value::Null),
                    "type": body.get("type").cloned().unwrap_or(Value::Null),
                })),
                Err(message) => results.push(json!({
                    "expression": expression,
                    "error": message,
                })),
            }
        }
        Ok(json!({
            "session": session.id,
            "watches": results,
        }))
    }

    pub async fn stop(&mut self, session: Option<&str>) -> Result<Value, String> {
        let id = self.resolve_id(session)?;
        let Some(session) = self.sessions.remove(&id) else {
            return Err(format!("unknown debug session: {id}"));
        };
        let program = session.program.clone();
        session.client.shutdown().await;
        if self.active.as_deref() == Some(id.as_str()) {
            self.active = self.sessions.keys().next().cloned();
        }
        Ok(json!({
            "session": id,
            "program": program.to_string_lossy(),
            "stopped": true,
        }))
    }

    fn drop_session(&mut self, id: &str) {
        if let Some(mut session) = self.sessions.remove(id) {
            session.client.kill();
        }
        if self.active.as_deref() == Some(id) {
            self.active = self.sessions.keys().next().cloned();
        }
    }

    pub fn list(&self) -> Value {
        json!({
            "active": self.active,
            "sessions": self.sessions.values().map(DebugSession::summary).collect::<Vec<_>>(),
        })
    }
}

async fn ensure_thread(session: &mut DebugSession, timeout: u64) -> Result<i64, String> {
    if let Some(thread_id) = session.thread_id {
        return Ok(thread_id);
    }
    let body = session
        .client
        .request("threads", json!({}), timeout)
        .await?;
    let thread_id = body
        .get("threads")
        .and_then(Value::as_array)
        .and_then(|threads| threads.first())
        .and_then(|thread| thread.get("id"))
        .and_then(Value::as_i64)
        .unwrap_or(1);
    session.thread_id = Some(thread_id);
    Ok(thread_id)
}

async fn fetch_stack(session: &mut DebugSession, timeout: u64) -> Result<Value, String> {
    let thread_id = ensure_thread(session, timeout).await?;
    let body = session
        .client
        .request(
            "stackTrace",
            json!({"threadId": thread_id, "startFrame": 0, "levels": 20}),
            timeout,
        )
        .await?;
    let frames: Vec<Value> = body
        .get("stackFrames")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|frame| {
                    json!({
                        "id": frame.get("id").cloned().unwrap_or(Value::Null),
                        "name": frame.get("name").cloned().unwrap_or(Value::Null),
                        "source": frame.pointer("/source/path").cloned().unwrap_or(Value::Null),
                        "line": frame.get("line").cloned().unwrap_or(Value::Null),
                        "column": frame.get("column").cloned().unwrap_or(Value::Null),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Value::Array(frames))
}

async fn fetch_locals(
    session: &mut DebugSession,
    frame_id: Option<i64>,
    timeout: u64,
) -> Result<Vec<Value>, String> {
    let frame = match frame_id {
        Some(frame) => frame,
        None => return Ok(Vec::new()),
    };
    let scopes = session
        .client
        .request("scopes", json!({"frameId": frame}), timeout)
        .await?;
    let scope = scopes
        .get("scopes")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .cloned();
    let Some(scope) = scope else {
        return Ok(Vec::new());
    };
    let reference = scope
        .get("variablesReference")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    if reference <= 0 {
        return Ok(Vec::new());
    }
    let body = session
        .client
        .request(
            "variables",
            json!({"variablesReference": reference}),
            timeout,
        )
        .await?;
    let variables: Vec<Value> = body
        .get("variables")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|variable| {
                    json!({
                        "name": variable.get("name").cloned().unwrap_or(Value::Null),
                        "value": variable.get("value").cloned().unwrap_or(Value::Null),
                        "type": variable.get("type").cloned().unwrap_or(Value::Null),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(variables)
}

pub fn format_variables_panel(variables: &[Value]) -> String {
    if variables.is_empty() {
        return "no variables".to_string();
    }
    variables
        .iter()
        .take(12)
        .map(|variable| {
            let name = variable.get("name").and_then(Value::as_str).unwrap_or("?");
            let value = variable.get("value").and_then(Value::as_str).unwrap_or("?");
            format!("{name} = {value}")
        })
        .collect::<Vec<_>>()
        .join("  |  ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOCK_ADAPTER: &str = r#"import json
import sys

seq = 1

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

def event(name, body):
    global seq
    send({"seq": seq, "type": "event", "event": name, "body": body})
    seq += 1

def response(req, body=None):
    global seq
    msg = {"seq": seq, "type": "response", "request_seq": req["seq"], "success": True, "command": req["command"]}
    if body is not None:
        msg["body"] = body
    send(msg)
    seq += 1

while True:
    msg = read_msg()
    if msg is None:
        break
    cmd = msg.get("command")
    if cmd == "initialize":
        response(msg, {"supportsConfigurationDoneRequest": True})
    elif cmd == "launch":
        response(msg, {})
        event("initialized", {})
    elif cmd == "setBreakpoints":
        bps = msg.get("arguments", {}).get("breakpoints", [])
        response(msg, {"breakpoints": [{"verified": True, "line": bp.get("line")} for bp in bps]})
    elif cmd == "configurationDone":
        response(msg, {})
        event("stopped", {"reason": "entry", "threadId": 7})
    elif cmd == "threads":
        response(msg, {"threads": [{"id": 7, "name": "main"}]})
    elif cmd == "stackTrace":
        response(msg, {"stackFrames": [{"id": 100, "name": "main", "source": {"path": "/tmp/mock.py"}, "line": 12, "column": 1}]})
    elif cmd == "scopes":
        response(msg, {"scopes": [{"name": "Locals", "variablesReference": 1, "expensive": False}]})
    elif cmd == "variables":
        response(msg, {"variables": [{"name": "x", "value": "42", "type": "int", "variablesReference": 0}]})
    elif cmd == "evaluate":
        expression = msg.get("arguments", {}).get("expression", "")
        result = "84" if expression == "x * 2" else "42"
        response(msg, {"result": result, "type": "int", "variablesReference": 0})
    elif cmd in ("continue", "next", "stepIn", "stepOut"):
        response(msg, {})
        event("stopped", {"reason": "breakpoint", "threadId": 7})
    elif cmd == "pause":
        response(msg, {})
        event("stopped", {"reason": "pause", "threadId": 7})
    elif cmd == "disconnect":
        response(msg, {})
        event("terminated", {})
        break
    else:
        response(msg, {})
"#;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tipple-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn detects_debug_adapter_by_language() {
        assert!(detect_adapter(Path::new("notes.txt"), None).is_err());
        let override_spec =
            detect_adapter(Path::new("app.py"), Some("python3 -u mock_dap.py")).unwrap();
        assert_eq!(override_spec.command, "python3");
        assert_eq!(override_spec.args, vec!["-u", "mock_dap.py"]);
        assert_eq!(language_for_program(Path::new("main.rs")), Some("lldb"));
        assert_eq!(language_for_program(Path::new("index.ts")), Some("node"));
        assert_eq!(language_for_program(Path::new("script.py")), Some("python"));
    }

    #[tokio::test]
    async fn rejects_an_absurd_content_length() {
        let dir = temp_dir("dap-limit");
        let script = dir.join("bad_dap.sh");
        std::fs::write(
            &script,
            "#!/bin/sh\nprintf 'Content-Length: 18446744073709551615\\r\\n\\r\\n'\n",
        )
        .unwrap();
        let spec = AdapterSpec {
            language: "python".to_string(),
            command: "sh".to_string(),
            args: vec![script.display().to_string()],
        };
        let mut client = DapClient::start(&dir, &spec).await.unwrap();
        let err = client
            .read_message(tokio::time::Instant::now() + Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(err.contains("exceeds"), "{err}");
    }

    #[tokio::test]
    async fn mock_debug_adapter_full_session() {
        if find_executable("python3").is_none() {
            return;
        }
        let dir = temp_dir("dap-mock");
        let script = dir.join("mock_dap.py");
        std::fs::write(&script, MOCK_ADAPTER).unwrap();
        let program = dir.join("demo.py");
        std::fs::write(&program, "print(1)\n").unwrap();
        let adapter = format!("python3 -u {}", script.display());
        let mut manager = DebugManager::new();
        let summary = manager
            .launch(
                &dir,
                &program,
                vec!["--flag".to_string()],
                false,
                Some(&adapter),
                5000,
            )
            .await
            .unwrap();
        let session = summary["session"].as_str().unwrap().to_string();
        assert_eq!(summary["language"], "python");
        let breakpoints = manager
            .set_breakpoints(Some(&session), &program, vec![3], Some("x > 1"), 5000)
            .await
            .unwrap();
        assert_eq!(breakpoints["breakpoints"][0]["verified"], true);
        let listed = manager.list_breakpoints(Some(&session)).unwrap();
        assert_eq!(
            listed["breakpoints"][program.to_string_lossy().as_ref()][0],
            3
        );
        let step = manager
            .step(Some(&session), "continue", 5000)
            .await
            .unwrap();
        assert_eq!(step["stopped"], true);
        assert_eq!(step["top_frame"]["name"], "main");
        assert_eq!(step["top_frame"]["line"], 12);
        assert!(step["panel"].as_str().unwrap().contains("x = 42"));
        let locals = manager.locals(Some(&session), None, 5000).await.unwrap();
        assert_eq!(locals["variables"][0]["name"], "x");
        assert_eq!(locals["variables"][0]["value"], "42");
        let evaluated = manager
            .evaluate(Some(&session), "x * 2", None, 5000)
            .await
            .unwrap();
        assert_eq!(evaluated["result"], "84");
        manager.add_watch(Some(&session), "x * 2").await.unwrap();
        let watches = manager.watches(Some(&session), 5000).await.unwrap();
        assert_eq!(watches["watches"][0]["value"], "84");
        let stack = manager.stack(Some(&session), 5000).await.unwrap();
        assert_eq!(stack["frames"][0]["id"], 100);
        let cleared = manager.clear_breakpoints(Some(&session), None).unwrap();
        assert_eq!(cleared["breakpoints"], json!({}));
        let stopped = manager.stop(Some(&session)).await.unwrap();
        assert_eq!(stopped["stopped"], true);
        assert_eq!(manager.list()["sessions"].as_array().unwrap().len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adapter_spec_label_joins_command_and_args() {
        let bare = AdapterSpec {
            language: "python".to_string(),
            command: "debugpy".to_string(),
            args: Vec::new(),
        };
        assert_eq!(bare.label(), "debugpy");
        let with_args = AdapterSpec {
            language: "python".to_string(),
            command: "python3".to_string(),
            args: vec!["-m".to_string(), "debugpy.adapter".to_string()],
        };
        assert_eq!(with_args.label(), "python3 -m debugpy.adapter");
    }

    #[test]
    fn language_lookup_handles_case_and_unknown_extensions() {
        assert_eq!(language_for_program(Path::new("MAIN.CPP")), Some("lldb"));
        assert_eq!(language_for_program(Path::new("script.PY")), Some("python"));
        assert_eq!(language_for_program(Path::new("render.jsx")), Some("node"));
        assert_eq!(language_for_program(Path::new("Makefile")), None);
        assert_eq!(language_for_program(Path::new("notes.md")), None);
    }

    #[test]
    fn find_executable_checks_explicit_paths_and_rejects_missing_binaries() {
        let dir = temp_dir("dap-exec");
        let script = dir.join("my-adapter");
        std::fs::write(&script, "#!/bin/sh\n").unwrap();
        assert_eq!(
            find_executable(&script.display().to_string()),
            Some(script.clone())
        );
        assert!(find_executable(&dir.join("absent").display().to_string()).is_none());
        assert!(find_executable("tipple-definitely-not-a-real-binary-xyz").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detect_adapter_override_and_blank_override_fallthrough() {
        let err = detect_adapter(Path::new("notes.txt"), None).unwrap_err();
        assert!(err.contains("no debug adapter"), "{err}");
        let blank = detect_adapter(Path::new("notes.txt"), Some("   ")).unwrap_err();
        assert!(blank.contains("no debug adapter"), "{blank}");
        let custom = detect_adapter(Path::new("app.py"), Some("custom-dap --port 5")).unwrap();
        assert_eq!(custom.language, "generic");
        assert_eq!(custom.command, "custom-dap");
        assert_eq!(custom.args, vec!["--port", "5"]);
        let scripted =
            detect_adapter(Path::new("app.py"), Some("/opt/dap/my_dap.py --stdio")).unwrap();
        assert_eq!(scripted.language, "python");
        assert_eq!(scripted.command, "/opt/dap/my_dap.py");
        assert_eq!(scripted.args, vec!["--stdio"]);
    }

    #[test]
    fn variables_panel_formats_and_truncates() {
        assert_eq!(format_variables_panel(&[]), "no variables");
        let rows = vec![
            json!({"name": "x", "value": "42"}),
            json!({"value": "1"}),
            json!({"name": "y"}),
        ];
        assert_eq!(format_variables_panel(&rows), "x = 42  |  ? = 1  |  y = ?");
        let many: Vec<Value> = (0..15)
            .map(|index| json!({"name": format!("v{index}"), "value": index.to_string()}))
            .collect();
        let panel = format_variables_panel(&many);
        assert!(panel.contains("v11 = 11"));
        assert!(!panel.contains("v12"));
        assert_eq!(panel.matches("  |  ").count(), 11);
    }

    #[tokio::test]
    async fn manager_reports_missing_and_unknown_sessions() {
        let mut manager = DebugManager::new();
        assert_eq!(manager.list()["active"], Value::Null);
        assert_eq!(manager.list()["sessions"].as_array().unwrap().len(), 0);
        assert_eq!(
            manager.list_breakpoints(None).unwrap_err(),
            "no active debug session"
        );
        assert_eq!(
            manager.remove_watch(None, "x").unwrap_err(),
            "no active debug session"
        );
        assert_eq!(
            manager.clear_breakpoints(None, None).unwrap_err(),
            "no active debug session"
        );
        assert_eq!(
            manager.list_breakpoints(Some("ghost")).unwrap_err(),
            "unknown debug session: ghost"
        );
        assert_eq!(
            manager.stop(None).await.unwrap_err(),
            "no active debug session"
        );
        assert_eq!(
            manager.stop(Some("ghost")).await.unwrap_err(),
            "unknown debug session: ghost"
        );
        assert_eq!(
            manager.locals(Some("ghost"), None, 0).await.unwrap_err(),
            "unknown debug session: ghost"
        );
        assert_eq!(
            manager
                .evaluate(Some("ghost"), "x", None, 0)
                .await
                .unwrap_err(),
            "unknown debug session: ghost"
        );
        assert_eq!(
            manager.watches(Some("ghost"), 0).await.unwrap_err(),
            "unknown debug session: ghost"
        );
        assert_eq!(
            manager.stack(Some("ghost"), 0).await.unwrap_err(),
            "unknown debug session: ghost"
        );
        assert_eq!(
            manager.step(Some("ghost"), "wiggle", 0).await.unwrap_err(),
            "unknown debug step action `wiggle`"
        );
        assert_eq!(
            manager
                .step(Some("ghost"), "continue", 0)
                .await
                .unwrap_err(),
            "debug session disappeared"
        );
        assert_eq!(
            manager.step(None, "continue", 0).await.unwrap_err(),
            "no active debug session"
        );
        manager.drop_session("ghost");
        assert_eq!(manager.list()["sessions"].as_array().unwrap().len(), 0);
    }
}
