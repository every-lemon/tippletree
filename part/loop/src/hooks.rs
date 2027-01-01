use std::process::Stdio;
use std::time::Duration;

use serde_json::{json, Value};
use tipple_config::{HookEntry, HookEvent, HooksConfig};
use tipple_sandbox::{apply_limits, kill_process_group, Sandbox};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

pub const MAX_HOOK_OUTPUT_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookStatus {
    Pass,
    Blocked,
    Warning,
    Error,
}

impl HookStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Blocked => "blocked",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookReport {
    pub event: HookEvent,
    pub matcher: String,
    pub command: String,
    pub status: HookStatus,
    pub message: Option<String>,
    pub context: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct HookOutcome {
    pub denied: Option<String>,
    pub args: Option<Value>,
    pub context: Vec<String>,
    pub warnings: Vec<String>,
    pub reports: Vec<HookReport>,
}

#[derive(Debug, Clone)]
pub struct HookEngine {
    entries: Vec<HookEntry>,
}

#[derive(Debug, Clone, Default)]
struct HookReply {
    blocked: Option<String>,
    args: Option<Value>,
    context: Option<String>,
}

#[derive(Debug, Clone)]
struct HookFailure {
    message: String,
    fail_closed: bool,
}

impl HookEngine {
    pub fn new(entries: Vec<HookEntry>) -> Self {
        Self { entries }
    }

    pub fn from_config(config: &HooksConfig) -> Self {
        Self::new(config.entries.clone())
    }

    pub fn entries(&self) -> &[HookEntry] {
        &self.entries
    }

    pub fn list(&self) -> Vec<HookEntry> {
        self.entries.clone()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn matching(&self, event: HookEvent, target: &str) -> Vec<&HookEntry> {
        self.entries
            .iter()
            .filter(|entry| entry.event == event && matcher_matches(&entry.matcher, target))
            .collect()
    }

    pub async fn run(
        &self,
        event: HookEvent,
        session_id: Option<&str>,
        target: &str,
        payload: Value,
        sandbox: &Sandbox,
    ) -> HookOutcome {
        let mut outcome = HookOutcome::default();
        let mut current_args = payload.get("tool_args").cloned();
        for entry in &self.entries {
            if entry.event != event || !matcher_matches(&entry.matcher, target) {
                continue;
            }
            let mut request = payload.clone();
            if let Some(object) = request.as_object_mut() {
                object.insert("event".to_string(), json!(event.as_str()));
                object.insert(
                    "session_id".to_string(),
                    session_id.map_or(Value::Null, |id| json!(id)),
                );
                object
                    .entry("cwd".to_string())
                    .or_insert_with(|| json!(sandbox.workspace_root().display().to_string()));
                object
                    .entry("recent_context".to_string())
                    .or_insert_with(|| json!([]));
                if let Some(args) = &current_args {
                    object.insert("tool_args".to_string(), args.clone());
                }
            }
            let target_name = request
                .get("tool_name")
                .and_then(Value::as_str)
                .unwrap_or(target)
                .to_string();
            match run_hook(entry, event, session_id, &target_name, &request, sandbox).await {
                Ok(reply) => {
                    if let Some(args) = reply.args {
                        current_args = Some(args.clone());
                        outcome.args = Some(args);
                    }
                    let context = reply
                        .context
                        .filter(|context| !context.trim().is_empty());
                    if let Some(context) = context.clone() {
                        outcome.context.push(context);
                    }
                    if let Some(reason) = reply.blocked {
                        let blocks_call =
                            matches!(event, HookEvent::PreToolUse | HookEvent::PermissionDecision);
                        outcome.reports.push(HookReport {
                            event,
                            matcher: entry.matcher.clone(),
                            command: entry.command.clone(),
                            status: HookStatus::Blocked,
                            message: Some(reason.clone()),
                            context,
                        });
                        if blocks_call {
                            outcome.denied = Some(reason);
                            break;
                        }
                        let message = format!("hook for {} blocked: {reason}", event.as_str());
                        outcome.context.push(format!("Hook blocked {}: {reason}", event.as_str()));
                        outcome.warnings.push(message);
                        continue;
                    }
                    outcome.reports.push(HookReport {
                        event,
                        matcher: entry.matcher.clone(),
                        command: entry.command.clone(),
                        status: HookStatus::Pass,
                        message: None,
                        context,
                    });
                }
                Err(failure) => {
                    let message = format!(
                        "hook for {} ({}) failed: {}",
                        event.as_str(),
                        entry.command,
                        failure.message
                    );
                    let fail_closed = failure.fail_closed
                        && matches!(event, HookEvent::PreToolUse | HookEvent::PermissionDecision);
                    outcome.reports.push(HookReport {
                        event,
                        matcher: entry.matcher.clone(),
                        command: entry.command.clone(),
                        status: if fail_closed {
                            HookStatus::Error
                        } else {
                            HookStatus::Warning
                        },
                        message: Some(failure.message),
                        context: None,
                    });
                    if fail_closed {
                        outcome.denied = Some(message);
                        break;
                    }
                    outcome.warnings.push(message);
                }
            }
        }
        outcome
    }
}

async fn run_hook(
    entry: &HookEntry,
    event: HookEvent,
    session_id: Option<&str>,
    tool_name: &str,
    payload: &Value,
    sandbox: &Sandbox,
) -> Result<HookReply, HookFailure> {
    if entry.command.trim().is_empty() {
        return Err(HookFailure {
            message: "empty command".to_string(),
            fail_closed: true,
        });
    }
    let mut command = tokio::process::Command::new("bash");
    command
        .arg("-c")
        .arg(&entry.command)
        .current_dir(sandbox.workspace_root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .process_group(0);
    command.env_clear();
    for (key, value) in sandbox.scrubbed_env() {
        command.env(key, value);
    }
    command.env("TIPPLETREE_HOOK_EVENT", event.as_str());
    command.env("TIPPLETREE_HOOK_TOOL_NAME", tool_name);
    command.env(
        "TIPPLETREE_HOOK_CWD",
        sandbox.workspace_root().display().to_string(),
    );
    if let Some(session) = session_id {
        command.env("TIPPLETREE_HOOK_SESSION_ID", session);
    }
    command.env("TIPPLE_HOOK_EVENT", event.as_str());
    command.env("TIPPLE_HOOK_TOOL_NAME", tool_name);
    command.env(
        "TIPPLE_HOOK_CWD",
        sandbox.workspace_root().display().to_string(),
    );
    if let Some(session) = session_id {
        command.env("TIPPLE_HOOK_SESSION_ID", session);
    }
    let limits = *sandbox.limits();
    if !limits.is_empty() {
        unsafe {
            command.pre_exec(move || {
                apply_limits(&limits);
                Ok(())
            });
        }
    }
    let mut child = command.spawn().map_err(|err| HookFailure {
        message: format!("spawn failed: {err}"),
        fail_closed: true,
    })?;
    let pid = child.id();
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let payload_bytes = payload.to_string().into_bytes();
    let writer = async move {
        if let Some(mut stdin) = stdin {
            let _ = stdin.write_all(&payload_bytes).await;
            let _ = stdin.shutdown().await;
        }
    };
    let read_stdout = read_capped(stdout, MAX_HOOK_OUTPUT_BYTES);
    let read_stderr = read_capped(stderr, MAX_HOOK_OUTPUT_BYTES);
    let wait = async {
        child.wait().await
    };
    let timeout_ms = entry.timeout.max(1);
    let joined = tokio::time::timeout(Duration::from_millis(timeout_ms), async {
        let (_, out, err, status) = tokio::join!(writer, read_stdout, read_stderr, wait);
        (out, err, status)
    })
    .await;
    let (stdout_bytes, stderr_bytes, status) = match joined {
        Ok(((out, _), (err, _), Ok(status))) => (out, err, status),
        Ok((_, _, Err(err))) => {
            return Err(HookFailure {
                message: format!("wait failed: {err}"),
                fail_closed: true,
            })
        }
        Err(_) => {
            if let Some(pid) = pid {
                kill_process_group(pid);
            }
            return Err(HookFailure {
                message: format!("timed out after {timeout_ms} ms"),
                fail_closed: true,
            });
        }
    };
    let stdout = String::from_utf8_lossy(&stdout_bytes).trim().to_string();
    let stderr = String::from_utf8_lossy(&stderr_bytes).trim().to_string();
    match status.code() {
        Some(0) => parse_success(event, &stdout, &stderr),
        Some(2) => {
            let reason = if stderr.is_empty() {
                if stdout.is_empty() {
                    "blocked by hook".to_string()
                } else {
                    stdout
                }
            } else {
                stderr
            };
            Ok(HookReply {
                blocked: Some(reason),
                args: None,
                context: None,
            })
        }
        Some(code) => {
            let detail = if stderr.is_empty() { stdout } else { stderr };
            Err(HookFailure {
                message: if detail.is_empty() {
                    format!("exited with status {code}")
                } else {
                    format!("exited with status {code}: {detail}")
                },
                fail_closed: false,
            })
        }
        None => Err(HookFailure {
            message: "terminated by signal".to_string(),
            fail_closed: false,
        }),
    }
}

fn parse_success(event: HookEvent, stdout: &str, _stderr: &str) -> Result<HookReply, HookFailure> {
    if stdout.is_empty() {
        return Ok(HookReply {
            blocked: None,
            args: None,
            context: None,
        });
    }
    let Ok(value) = serde_json::from_str::<Value>(stdout) else {
        if matches!(event, HookEvent::SessionStart | HookEvent::UserPromptSubmit) {
            return Ok(HookReply {
                blocked: None,
                args: None,
                context: Some(stdout.to_string()),
            });
        }
        return Ok(HookReply {
            blocked: None,
            args: None,
            context: None,
        });
    };
    let Some(object) = value.as_object() else {
        return Ok(HookReply {
            blocked: None,
            args: None,
            context: None,
        });
    };
    let mut reply = HookReply::default();
    if let Some(decision) = object.get("decision").and_then(Value::as_str) {
        match decision.trim().to_ascii_lowercase().as_str() {
            "allow" | "pass" | "" => {}
            "deny" | "block" => {
                let reason = object
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("denied by hook")
                    .to_string();
                reply.blocked = Some(reason);
            }
            _ => {}
        }
    }
    reply.args = object
        .get("args")
        .or_else(|| object.get("modified_args"))
        .cloned();
    reply.context = object
        .get("context")
        .or_else(|| object.get("additional_context"))
        .and_then(Value::as_str)
        .map(str::to_string);
    Ok(reply)
}

async fn read_capped<R: AsyncRead + Unpin>(
    reader: Option<R>,
    max_bytes: usize,
) -> (Vec<u8>, bool) {
    let Some(mut reader) = reader else {
        return (Vec::new(), false);
    };
    let mut kept = Vec::new();
    let mut truncated = false;
    let mut buffer = [0u8; 4096];
    loop {
        match reader.read(&mut buffer).await {
            Ok(0) => break,
            Ok(read) => {
                if kept.len() < max_bytes {
                    let take = read.min(max_bytes - kept.len());
                    kept.extend_from_slice(&buffer[..take]);
                    if take < read {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
            Err(_) => break,
        }
    }
    (kept, truncated)
}

pub fn matcher_matches(pattern: &str, target: &str) -> bool {
    let pattern = pattern.trim();
    if pattern.is_empty() || pattern == "*" {
        return true;
    }
    let pattern: Vec<char> = pattern.chars().collect();
    let target: Vec<char> = target.chars().collect();
    let mut reachable = vec![false; target.len() + 1];
    reachable[0] = true;
    for token in pattern {
        let mut next = vec![false; target.len() + 1];
        match token {
            '*' => {
                let mut seen = false;
                for index in 0..=target.len() {
                    if reachable[index] {
                        seen = true;
                    }
                    next[index] = seen;
                }
            }
            '?' => {
                for index in 1..=target.len() {
                    if reachable[index - 1] {
                        next[index] = true;
                    }
                }
            }
            literal => {
                for index in 1..=target.len() {
                    if reachable[index - 1] && target[index - 1] == literal {
                        next[index] = true;
                    }
                }
            }
        }
        reachable = next;
    }
    reachable[target.len()]
}
