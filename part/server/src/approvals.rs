use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tipple_config::ApprovalPushConfig;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::{broadcast, mpsc};

pub const APPROVAL_PAGE: &str = include_str!("approval_ui.html");

const MAX_PENDING_ENTRIES: usize = 256;
const INPUT_PREVIEW_CHARS: usize = 400;
const PUSH_TIMEOUT_SECS: &str = "15";

pub struct ApprovalRelay {
    config: ApprovalPushConfig,
    public_url: String,
    token: String,
    in_tx: mpsc::UnboundedSender<String>,
    events: broadcast::Sender<Value>,
    pending: Mutex<HashMap<String, PendingApproval>>,
    by_request: Mutex<HashMap<String, String>>,
    next_id: AtomicU64,
}

#[derive(Debug, Clone)]
pub struct PendingApproval {
    pub id: String,
    pub request_id: Value,
    pub tool: String,
    pub input: Value,
    pub session_id: Option<String>,
    pub created_at: u64,
    pub expires_at: u64,
    pub status: String,
    pub decision: Option<String>,
}

impl PendingApproval {
    pub fn approval_url(&self, public_url: &str, token: &str) -> String {
        format!(
            "{}/approve?id={}&token={}",
            public_url.trim_end_matches('/'),
            self.id,
            encode_component(token)
        )
    }

    pub fn to_json(&self, public_url: &str, token: &str) -> Value {
        json!({
            "approvalId": self.id,
            "requestId": self.request_id,
            "tool": self.tool,
            "input": self.input,
            "sessionId": self.session_id,
            "createdAt": self.created_at,
            "expiresAt": self.expires_at,
            "status": self.status,
            "decision": self.decision,
            "url": self.approval_url(public_url, token),
        })
    }
}

impl ApprovalRelay {
    pub fn new(
        config: ApprovalPushConfig,
        public_url: String,
        token: String,
        in_tx: mpsc::UnboundedSender<String>,
        events: broadcast::Sender<Value>,
    ) -> Self {
        Self {
            config,
            public_url,
            token,
            in_tx,
            events,
            pending: Mutex::new(HashMap::new()),
            by_request: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
        }
    }

    pub fn push_enabled(&self) -> bool {
        self.config.enabled && !self.config.url.trim().is_empty()
    }

    pub fn forward(self: &Arc<Self>, request: &Value) {
        let Some(request_id) = request.get("id").cloned() else {
            return;
        };
        let params = request.get("params").cloned().unwrap_or(Value::Null);
        let tool = params
            .get("tool")
            .and_then(Value::as_str)
            .unwrap_or("tool")
            .to_string();
        let input = params.get("input").cloned().unwrap_or_else(|| json!({}));
        let session_id = params
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_string);
        let id = format!("apr-{}", self.next_id.fetch_add(1, Ordering::SeqCst));
        let now = now_millis();
        let timeout = self.config.timeout_secs;
        let expires_at = if timeout > 0 {
            now + timeout.saturating_mul(1000)
        } else {
            0
        };
        let approval = PendingApproval {
            id: id.clone(),
            request_id: request_id.clone(),
            tool,
            input,
            session_id,
            created_at: now,
            expires_at,
            status: "pending".to_string(),
            decision: None,
        };
        {
            let mut pending = self.pending.lock().unwrap();
            if pending.len() >= MAX_PENDING_ENTRIES {
                pending.retain(|_, entry| entry.status == "pending");
            }
            pending.insert(id.clone(), approval.clone());
        }
        self.by_request
            .lock()
            .unwrap()
            .insert(id_key(&request_id), id.clone());
        let _ = self.events.send(json!({
            "jsonrpc": "2.0",
            "method": "approval/pending",
            "params": approval.to_json(&self.public_url, &self.token),
        }));
        if self.push_enabled() {
            let relay = Arc::clone(self);
            let approval_for_push = approval.clone();
            tokio::spawn(async move {
                let result = send_push(
                    &relay.config,
                    &approval_for_push,
                    &relay.public_url,
                    &relay.token,
                )
                .await;
                let _ = relay.events.send(json!({
                    "jsonrpc": "2.0",
                    "method": "approval/pushed",
                    "params": {
                        "approvalId": approval_for_push.id,
                        "requestId": approval_for_push.request_id,
                        "ok": result.is_ok(),
                        "error": result.err(),
                    },
                }));
            });
        } else {
            let _ = self.events.send(json!({
                "jsonrpc": "2.0",
                "method": "approval/pushed",
                "params": {
                    "approvalId": id,
                    "requestId": request_id,
                    "ok": false,
                    "error": "approval push is disabled",
                },
            }));
        }
        if timeout > 0 {
            let relay = Arc::clone(self);
            let id = id.clone();
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(timeout)).await;
                relay.expire(&id);
            });
        }
    }

    pub fn expire(&self, approval_id: &str) -> bool {
        self.finish(approval_id, "deny", "expired", "timeout", true)
            .is_some()
    }

    pub fn resolve_from_response(&self, response: &Value) {
        if response.get("method").is_some() {
            return;
        }
        let Some(id) = response.get("id") else {
            return;
        };
        let approval_id = self.by_request.lock().unwrap().get(&id_key(id)).cloned();
        let Some(approval_id) = approval_id else {
            return;
        };
        let decision = response_decision(response);
        self.finish(&approval_id, &decision, "resolved", "web", false);
    }

    pub fn decide(&self, approval_id: &str, decision: &str, source: &str) -> Result<Value, String> {
        let decision = normalize_decision(decision)?;
        let status = if decision == "deny" {
            "denied"
        } else {
            "approved"
        };
        let approval = self
            .finish(approval_id, &decision, status, source, true)
            .ok_or_else(|| {
                let pending = self.pending.lock().unwrap();
                match pending.get(approval_id) {
                    Some(entry) => format!("approval already {}", entry.status),
                    None => "approval not found".to_string(),
                }
            })?;
        Ok(approval.to_json(&self.public_url, &self.token))
    }

    fn finish(
        &self,
        approval_id: &str,
        decision: &str,
        status: &str,
        source: &str,
        respond: bool,
    ) -> Option<PendingApproval> {
        let approval = {
            let mut pending = self.pending.lock().unwrap();
            let entry = pending.get_mut(approval_id)?;
            if entry.status != "pending" {
                return None;
            }
            entry.status = status.to_string();
            entry.decision = Some(decision.to_string());
            entry.clone()
        };
        self.by_request
            .lock()
            .unwrap()
            .remove(&id_key(&approval.request_id));
        if respond {
            let response = json!({
                "jsonrpc": "2.0",
                "id": approval.request_id,
                "result": decision,
            });
            let _ = self.in_tx.send(response.to_string());
        }
        let _ = self.events.send(json!({
            "jsonrpc": "2.0",
            "method": "approval/resolved",
            "params": {
                "approvalId": approval.id,
                "requestId": approval.request_id,
                "tool": approval.tool,
                "decision": approval.decision,
                "status": approval.status,
                "source": source,
            },
        }));
        Some(approval)
    }

    pub fn get(&self, approval_id: &str) -> Option<Value> {
        let pending = self.pending.lock().unwrap();
        pending
            .get(approval_id)
            .map(|entry| entry.to_json(&self.public_url, &self.token))
    }

    pub fn list_pending(&self) -> Vec<Value> {
        let pending = self.pending.lock().unwrap();
        let mut entries: Vec<&PendingApproval> = pending
            .values()
            .filter(|entry| entry.status == "pending")
            .collect();
        entries.sort_by_key(|entry| entry.created_at);
        entries
            .into_iter()
            .map(|entry| entry.to_json(&self.public_url, &self.token))
            .collect()
    }
}

pub fn normalize_decision(decision: &str) -> Result<String, String> {
    let value = decision.trim().to_ascii_lowercase();
    match value.as_str() {
        "" => Err("missing decision".to_string()),
        "allow" | "allow_once" | "allowonce" | "once" | "approve" | "approved" => {
            Ok("allow_once".to_string())
        }
        "always" | "always_allow" | "alwaysallow" | "allow_always" => Ok("always".to_string()),
        "deny" | "denied" | "reject" | "rejected" => Ok("deny".to_string()),
        other => Err(format!("unknown decision: {other}")),
    }
}

fn response_decision(response: &Value) -> String {
    let result = response.get("result");
    if response.get("error").is_some() {
        return "deny".to_string();
    }
    let value = match result {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Object(map)) => map
            .get("decision")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        _ => String::new(),
    };
    normalize_decision(&value).unwrap_or_else(|_| "deny".to_string())
}

fn id_key(id: &Value) -> String {
    serde_json::to_string(id).unwrap_or_else(|_| "null".to_string())
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn encode_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

fn preview_input(input: &Value) -> String {
    let text = serde_json::to_string(input).unwrap_or_else(|_| "{}".to_string());
    let compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.chars().count() <= INPUT_PREVIEW_CHARS {
        return compact;
    }
    let mut truncated: String = compact.chars().take(INPUT_PREVIEW_CHARS).collect();
    truncated.push('…');
    truncated
}

async fn send_push(
    config: &ApprovalPushConfig,
    approval: &PendingApproval,
    public_url: &str,
    token: &str,
) -> Result<(), String> {
    let url = approval.approval_url(public_url, token);
    let provider = config.provider.trim().to_ascii_lowercase();
    if provider == "json" {
        let payload = json!({
            "type": "tipple.approval",
            "approvalId": approval.id,
            "requestId": approval.request_id,
            "tool": approval.tool,
            "input": approval.input,
            "sessionId": approval.session_id,
            "createdAt": approval.created_at,
            "expiresAt": approval.expires_at,
            "url": url,
        })
        .to_string();
        curl_post(
            config.url.trim(),
            &[("Content-Type", "application/json")],
            &payload,
        )
        .await
    } else {
        let title = format!("TippleTree approval: {}", sanitize_header(&approval.tool));
        let actions = format!("view, Approve or deny, {url}, clear=true");
        let body = format!(
            "Approval needed for tool `{}`.\n{}\n\nApprove or deny: {}",
            approval.tool,
            preview_input(&approval.input),
            url
        );
        curl_post(
            config.url.trim(),
            &[
                ("Title", title.as_str()),
                ("Click", url.as_str()),
                ("Actions", actions.as_str()),
                ("Priority", "high"),
                ("Tags", "warning"),
            ],
            &body,
        )
        .await
    }
}

fn sanitize_header(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_ascii_graphic() || character == ' ' {
                character
            } else {
                ' '
            }
        })
        .collect()
}

async fn curl_post(url: &str, headers: &[(&str, &str)], body: &str) -> Result<(), String> {
    if url.is_empty() {
        return Err("approval push url is empty".to_string());
    }
    let mut command = Command::new("curl");
    command
        .arg("-sS")
        .arg("-m")
        .arg(PUSH_TIMEOUT_SECS)
        .arg("-o")
        .arg("/dev/null")
        .arg("-w")
        .arg("%{http_code}")
        .arg("-X")
        .arg("POST");
    for (name, value) in headers {
        command.arg("-H").arg(format!("{name}: {value}"));
    }
    command
        .arg("--data-binary")
        .arg("@-")
        .arg(url)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|err| format!("failed to run curl: {err}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(body.as_bytes())
            .await
            .map_err(|err| format!("failed to write push body: {err}"))?;
    }
    let output = child
        .wait_with_output()
        .await
        .map_err(|err| format!("curl failed: {err}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("curl exited with {:?}", output.status.code())
        } else {
            stderr
        });
    }
    let code = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if !code.is_empty() && !code.starts_with('2') {
        return Err(format!("push endpoint returned HTTP {code}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relay() -> (
        Arc<ApprovalRelay>,
        mpsc::UnboundedReceiver<String>,
        broadcast::Receiver<Value>,
    ) {
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let (events, events_rx) = broadcast::channel(32);
        let relay = Arc::new(ApprovalRelay::new(
            ApprovalPushConfig::default(),
            "http://127.0.0.1:8787".to_string(),
            "tok".to_string(),
            in_tx,
            events,
        ));
        (relay, in_rx, events_rx)
    }

    #[tokio::test]
    async fn decide_sends_permission_response_and_announces_resolution() {
        let (relay, mut in_rx, mut events) = relay();
        relay.forward(&json!({
            "jsonrpc": "2.0",
            "id": "perm-1",
            "method": "permission/request",
            "params": {"requestId": "perm-1", "tool": "shell", "input": {"command": "ls"}}
        }));
        let pending = events.recv().await.unwrap();
        assert_eq!(pending["method"], "approval/pending");
        let approval_id = pending["params"]["approvalId"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(pending["params"]["tool"], "shell");
        assert!(pending["params"]["url"]
            .as_str()
            .unwrap()
            .starts_with("http://127.0.0.1:8787/approve?id=apr-1&token=tok"));
        let pushed = events.recv().await.unwrap();
        assert_eq!(pushed["method"], "approval/pushed");
        assert_eq!(pushed["params"]["ok"], false);

        let resolved = relay.decide(&approval_id, "allow_once", "phone").unwrap();
        assert_eq!(resolved["status"], "approved");
        assert_eq!(resolved["decision"], "allow_once");
        let sent: Value = serde_json::from_str(&in_rx.recv().await.unwrap()).unwrap();
        assert_eq!(sent["id"], "perm-1");
        assert_eq!(sent["result"], "allow_once");
        let announced = events.recv().await.unwrap();
        assert_eq!(announced["method"], "approval/resolved");
        assert_eq!(announced["params"]["source"], "phone");
        assert_eq!(announced["params"]["decision"], "allow_once");
        assert!(relay.decide(&approval_id, "deny", "phone").is_err());
        assert!(relay.list_pending().is_empty());
        assert_eq!(relay.get(&approval_id).unwrap()["status"], "approved");
    }

    #[tokio::test]
    async fn web_response_marks_forwarded_approval_resolved() {
        let (relay, _in_rx, mut events) = relay();
        relay.forward(&json!({
            "jsonrpc": "2.0",
            "id": "perm-7",
            "method": "permission/request",
            "params": {"tool": "write", "input": {"path": "a.txt"}}
        }));
        let pending = events.recv().await.unwrap();
        let approval_id = pending["params"]["approvalId"]
            .as_str()
            .unwrap()
            .to_string();
        let _ = events.recv().await.unwrap();
        relay.resolve_from_response(&json!({
            "jsonrpc": "2.0",
            "id": "perm-7",
            "result": "deny"
        }));
        let announced = events.recv().await.unwrap();
        assert_eq!(announced["method"], "approval/resolved");
        assert_eq!(announced["params"]["source"], "web");
        assert_eq!(announced["params"]["decision"], "deny");
        assert_eq!(announced["params"]["approvalId"], approval_id);
    }

    #[tokio::test]
    async fn timeout_expires_pending_approval_with_deny() {
        let (in_tx, mut in_rx) = mpsc::unbounded_channel();
        let (events, _events_rx) = broadcast::channel(32);
        let relay = Arc::new(ApprovalRelay::new(
            ApprovalPushConfig {
                enabled: false,
                provider: "ntfy".to_string(),
                url: String::new(),
                public_url: String::new(),
                timeout_secs: 1,
            },
            "http://127.0.0.1:8787".to_string(),
            "tok".to_string(),
            in_tx,
            events,
        ));
        relay.forward(&json!({
            "jsonrpc": "2.0",
            "id": "perm-9",
            "method": "permission/request",
            "params": {"tool": "shell", "input": {}}
        }));
        loop {
            let sent: Value = serde_json::from_str(&in_rx.recv().await.unwrap()).unwrap();
            assert_eq!(sent["result"], "deny");
            break;
        }
        let pending = relay.list_pending();
        assert!(pending.is_empty());
        assert_eq!(relay.get("apr-1").unwrap()["status"], "expired");
    }
}
