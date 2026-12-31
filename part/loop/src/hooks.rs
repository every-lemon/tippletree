use std::process::Stdio;
use std::time::Duration;

use serde_json::{json, Value};
use tipple_config::{HookEntry, HookEvent, HooksConfig};
use tipple_sandbox::{kill_process_group, Sandbox};
use tokio::io::AsyncWriteExt;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct HookOutcome {
    pub denied: Option<String>,
    pub args: Option<Value>,
    pub context: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct HookEngine {
    entries: Vec<HookEntry>,
}

#[derive(Debug, Clone, Default)]
struct HookReply {
    denied: Option<String>,
    args: Option<Value>,
    context: Option<String>,
}

#[derive(Debug, Clone)]
struct HookFailure {
    message: String,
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
                if let Some(args) = &current_args {
                    object.insert("tool_args".to_string(), args.clone());
                }
            }
            match run_hook(entry, &request, sandbox).await {
                Ok(reply) => {
                    if let Some(context) = reply.context {
                        if !context.trim().is_empty() {
                            outcome.context.push(context);
                        }
                    }
                    if let Some(args) = reply.args {
                        current_args = Some(args.clone());
                        outcome.args = Some(args);
                    }
                    if let Some(reason) = reply.denied {
                        if event == HookEvent::PreToolUse {
                            outcome.denied = Some(reason);
                            break;
                        }
                        outcome.warnings.push(format!(
                            "hook for {} requested denial and was ignored: {reason}",
                            event.as_str()
                        ));
                    }
                }
                Err(failure) => {
                    let message = format!(
                        "hook for {} ({}) failed: {}",
                        event.as_str(),
                        entry.command,
                        failure.message
                    );
                    if event == HookEvent::PreToolUse {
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
    payload: &Value,
    sandbox: &Sandbox,
) -> Result<HookReply, HookFailure> {
    if entry.command.trim().is_empty() {
        return Err(HookFailure {
            message: "empty command".to_string(),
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
    let mut child = command.spawn().map_err(|err| HookFailure {
        message: format!("spawn failed: {err}"),
    })?;
    let payload_text = payload.to_string();
    if let Some(mut stdin) = child.stdin.take() {
        if let Err(err) = stdin.write_all(payload_text.as_bytes()).await {
            return Err(HookFailure {
                message: format!("stdin write failed: {err}"),
            });
        }
    }
    let pid = child.id();
    let timeout_ms = entry.timeout.max(1);
    let output = match tokio::time::timeout(
        Duration::from_millis(timeout_ms),
        child.wait_with_output(),
    )
    .await
    {
        Ok(Ok(output)) => output,
        Ok(Err(err)) => {
            return Err(HookFailure {
                message: format!("wait failed: {err}"),
            })
        }
        Err(_) => {
            if let Some(pid) = pid {
                kill_process_group(pid);
            }
            return Err(HookFailure {
                message: format!("timed out after {timeout_ms} ms"),
            });
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if !output.status.success() {
        let code = output.status.code().unwrap_or(-1);
        let detail = if stderr.is_empty() { stdout } else { stderr };
        return Err(HookFailure {
            message: if detail.is_empty() {
                format!("exited with status {code}")
            } else {
                format!("exited with status {code}: {detail}")
            },
        });
    }
    if stdout.is_empty() {
        return Ok(HookReply::default());
    }
    let value: Value = serde_json::from_str(&stdout).map_err(|err| HookFailure {
        message: format!("invalid JSON response: {err}"),
    })?;
    let object = value.as_object().ok_or_else(|| HookFailure {
        message: "hook response must be a JSON object".to_string(),
    })?;
    let mut reply = HookReply::default();
    if let Some(decision) = object.get("decision").and_then(Value::as_str) {
        match decision.trim().to_ascii_lowercase().as_str() {
            "allow" | "" => {}
            "deny" => {
                let reason = object
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("denied by hook")
                    .to_string();
                reply.denied = Some(reason);
            }
            other => {
                return Err(HookFailure {
                    message: format!("unknown decision: {other}"),
                })
            }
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
