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
    batch_members: Mutex<HashMap<String, Vec<String>>>,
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
            batch_members: Mutex::new(HashMap::new()),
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
        let _ = self.register(request_id, tool, input, session_id);
    }

    pub fn forward_batch(self: &Arc<Self>, request: &Value) {
        let Some(batch_id) = request.get("id") else {
            return;
        };
        let params = request.get("params").cloned().unwrap_or(Value::Null);
        let session_id = params
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_string);
        let Some(items) = params.get("requests").and_then(Value::as_array) else {
            return;
        };
        let mut members = Vec::new();
        for item in items {
            let Some(request_id) = item.get("requestId").or_else(|| item.get("id")).cloned() else {
                continue;
            };
            let tool = item
                .get("tool")
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let input = item.get("input").cloned().unwrap_or_else(|| json!({}));
            if let Some(approval_id) = self.register(request_id, tool, input, session_id.clone()) {
                members.push(approval_id);
            }
        }
        if !members.is_empty() {
            self.batch_members
                .lock()
                .unwrap()
                .insert(id_key(batch_id), members);
        }
    }

    fn register(
        self: &Arc<Self>,
        request_id: Value,
        tool: String,
        input: Value,
        session_id: Option<String>,
    ) -> Option<String> {
        let id = format!("apr-{}", self.next_id.fetch_add(1, Ordering::SeqCst));
        let now = now_millis();
        let timeout = self.config.timeout_secs;
        let expires_at = if timeout > 0 {
            now + timeout.saturating_mul(1000)
        } else {
            0
        };
        let mut approval = PendingApproval {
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
            let latest = pending
                .values()
                .map(|entry| entry.created_at)
                .max()
                .unwrap_or(0);
            if approval.created_at <= latest {
                approval.created_at = latest + 1;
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
        Some(id)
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
        let key = id_key(id);
        let members = self
            .batch_members
            .lock()
            .unwrap()
            .remove(&key)
            .unwrap_or_default();
        let decisions = response
            .get("result")
            .and_then(|result| result.get("decisions"))
            .and_then(Value::as_object);
        if let Some(decisions) = decisions {
            for (request_id, value) in decisions {
                let member_key = id_key(&Value::String(request_id.clone()));
                let approval_id = self.by_request.lock().unwrap().get(&member_key).cloned();
                if let Some(approval_id) = approval_id {
                    let decision = decision_from_result(Some(value));
                    self.finish(&approval_id, &decision, "resolved", "web", false);
                }
            }
        } else {
            let approval_id = self.by_request.lock().unwrap().get(&key).cloned();
            let decision = response_decision(response);
            if let Some(approval_id) = approval_id {
                self.finish(&approval_id, &decision, "resolved", "web", false);
            }
        }
        for approval_id in members {
            self.finish(&approval_id, "deny", "resolved", "web", false);
        }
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
                "source": source,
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
        entries.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| approval_sequence(&left.id).cmp(&approval_sequence(&right.id)))
        });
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
    if response.get("error").is_some() {
        return "deny".to_string();
    }
    decision_from_result(response.get("result"))
}

fn decision_from_result(result: Option<&Value>) -> String {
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

fn approval_sequence(id: &str) -> u64 {
    id.rsplit('-')
        .next()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(u64::MAX)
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
    async fn decide_reports_the_source_on_the_permission_response() {
        let (relay, mut in_rx, mut events) = relay();
        relay.forward(&json!({"id": "perm-7", "params": {"tool": "shell", "input": {}}}));
        let pending = events.recv().await.unwrap();
        let approval_id = pending["params"]["approvalId"]
            .as_str()
            .unwrap()
            .to_string();
        let _pushed = events.recv().await.unwrap();
        relay.decide(&approval_id, "allow_once", "phone").unwrap();
        let sent: Value = serde_json::from_str(&in_rx.recv().await.unwrap()).unwrap();
        assert_eq!(sent["result"], "allow_once");
        assert_eq!(sent["source"], "phone");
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
        let sent: Value = serde_json::from_str(&in_rx.recv().await.unwrap()).unwrap();
        assert_eq!(sent["result"], "deny");
        assert!(relay.list_pending().is_empty());
        assert_eq!(relay.get("apr-1").unwrap()["status"], "expired");
    }

    fn relay_with(
        config: ApprovalPushConfig,
    ) -> (
        Arc<ApprovalRelay>,
        mpsc::UnboundedReceiver<String>,
        broadcast::Receiver<Value>,
    ) {
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let (events, events_rx) = broadcast::channel(64);
        let relay = Arc::new(ApprovalRelay::new(
            config,
            "https://push.example.com/".to_string(),
            "a/b c+d".to_string(),
            in_tx,
            events,
        ));
        (relay, in_rx, events_rx)
    }

    fn pending_approval(id: &str) -> PendingApproval {
        PendingApproval {
            id: id.to_string(),
            request_id: json!("perm-42"),
            tool: "shell".to_string(),
            input: json!({"command": "ls"}),
            session_id: Some("sess-1".to_string()),
            created_at: 10,
            expires_at: 20,
            status: "pending".to_string(),
            decision: None,
        }
    }

    #[test]
    fn normalize_decision_accepts_aliases_and_rejects_unknown_values() {
        for alias in [
            "allow",
            "allow_once",
            "allowonce",
            "once",
            "approve",
            "approved",
        ] {
            assert_eq!(normalize_decision(alias).unwrap(), "allow_once");
            assert_eq!(
                normalize_decision(&alias.to_uppercase()).unwrap(),
                "allow_once"
            );
        }
        for alias in ["always", "always_allow", "alwaysallow", "allow_always"] {
            assert_eq!(normalize_decision(alias).unwrap(), "always");
        }
        for alias in ["deny", "denied", "reject", "rejected"] {
            assert_eq!(normalize_decision(alias).unwrap(), "deny");
        }
        assert_eq!(normalize_decision("  Approve \n").unwrap(), "allow_once");
        assert_eq!(normalize_decision("").unwrap_err(), "missing decision");
        assert_eq!(normalize_decision("   ").unwrap_err(), "missing decision");
        assert_eq!(
            normalize_decision("Maybe").unwrap_err(),
            "unknown decision: maybe"
        );
    }

    #[test]
    fn response_decision_treats_errors_and_unknown_results_as_deny() {
        assert_eq!(
            response_decision(&json!({"id": "p", "error": {"code": -1, "message": "no"}})),
            "deny"
        );
        assert_eq!(
            response_decision(&json!({"id": "p", "result": "approve"})),
            "allow_once"
        );
        assert_eq!(
            response_decision(&json!({"id": "p", "result": {"decision": "Always"}})),
            "always"
        );
        assert_eq!(
            response_decision(&json!({"id": "p", "result": {"decision": "deny"}})),
            "deny"
        );
        assert_eq!(
            response_decision(&json!({"id": "p", "result": "bogus"})),
            "deny"
        );
        assert_eq!(response_decision(&json!({"id": "p"})), "deny");
    }

    #[test]
    fn approval_url_and_json_encode_tokens_and_trim_public_url() {
        let entry = pending_approval("apr-9");
        assert_eq!(
            entry.approval_url("https://push.example.com/", "a/b c+d"),
            "https://push.example.com/approve?id=apr-9&token=a%2Fb%20c%2Bd"
        );
        let value = entry.to_json("https://push.example.com/", "tok~1");
        assert_eq!(value["approvalId"], "apr-9");
        assert_eq!(value["requestId"], "perm-42");
        assert_eq!(value["tool"], "shell");
        assert_eq!(value["input"]["command"], "ls");
        assert_eq!(value["sessionId"], "sess-1");
        assert_eq!(value["createdAt"], 10);
        assert_eq!(value["expiresAt"], 20);
        assert_eq!(value["status"], "pending");
        assert!(value["decision"].is_null());
        assert_eq!(
            value["url"],
            "https://push.example.com/approve?id=apr-9&token=tok~1"
        );
    }

    #[test]
    fn preview_input_keeps_compact_json_and_truncates_long_payloads() {
        assert_eq!(
            preview_input(&json!({"command": "ls -la"})),
            "{\"command\":\"ls -la\"}"
        );
        assert_eq!(
            preview_input(&json!({"command": "a\nb"})),
            "{\"command\":\"a\\nb\"}"
        );
        let long = preview_input(&json!({"command": "x".repeat(INPUT_PREVIEW_CHARS * 2)}));
        assert_eq!(long.chars().count(), INPUT_PREVIEW_CHARS + 1);
        assert!(long.ends_with('…'));
        assert!(long.starts_with("{\"command\":\""));
    }

    #[test]
    fn sanitize_header_replaces_control_and_non_ascii_characters() {
        assert_eq!(sanitize_header("shell tool"), "shell tool");
        assert_eq!(sanitize_header("a\nb\rc\0d"), "a b c d");
        assert_eq!(sanitize_header("caf\u{e9}"), "caf ");
    }

    #[test]
    fn push_enabled_requires_the_flag_and_a_url() {
        let mut config = ApprovalPushConfig {
            enabled: false,
            provider: "ntfy".to_string(),
            url: "https://ntfy.example.com/topic".to_string(),
            public_url: String::new(),
            timeout_secs: 0,
        };
        let (relay, _in_rx, _events) = relay_with(config.clone());
        assert!(!relay.push_enabled());
        config.enabled = true;
        let (relay, _in_rx, _events) = relay_with(config.clone());
        assert!(relay.push_enabled());
        config.url = "   ".to_string();
        let (relay, _in_rx, _events) = relay_with(config);
        assert!(!relay.push_enabled());
    }

    #[tokio::test]
    async fn forward_ignores_requests_without_an_id() {
        let (relay, _in_rx, mut events) = relay();
        relay.forward(&json!({
            "jsonrpc": "2.0",
            "method": "permission/request",
            "params": {"tool": "shell"}
        }));
        assert!(relay.list_pending().is_empty());
        assert!(events.try_recv().is_err());
    }

    #[tokio::test]
    async fn forward_defaults_missing_params_and_records_session() {
        let (relay, _in_rx, mut events) = relay();
        relay.forward(&json!({"jsonrpc": "2.0", "id": 12}));
        let pending = events.recv().await.unwrap();
        assert_eq!(pending["params"]["tool"], "tool");
        assert_eq!(pending["params"]["input"], json!({}));
        assert!(pending["params"]["sessionId"].is_null());
        let pushed = events.recv().await.unwrap();
        assert_eq!(pushed["params"]["requestId"], json!(12));
        assert!(pushed["params"]["error"]
            .as_str()
            .unwrap()
            .contains("disabled"));
        relay.forward(&json!({
            "id": 13,
            "params": {"tool": "write", "input": {"path": "a"}, "sessionId": "s-9"}
        }));
        let pending = events.recv().await.unwrap();
        assert_eq!(pending["params"]["sessionId"], "s-9");
        assert_eq!(pending["params"]["input"]["path"], "a");
        let listed = relay.list_pending();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0]["requestId"], json!(12));
        assert_eq!(listed[1]["requestId"], json!(13));
    }

    #[tokio::test]
    async fn pending_approvals_keep_insertion_order_within_one_millisecond() {
        let (relay, _in_rx, _events) = relay();
        for id in 1..=5 {
            relay.forward(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "params": {"tool": "shell", "input": {"command": format!("echo {id}")}}
            }));
        }
        let listed = relay.list_pending();
        let request_ids: Vec<Value> = listed
            .iter()
            .map(|entry| entry["requestId"].clone())
            .collect();
        assert_eq!(
            request_ids,
            vec![json!(1), json!(2), json!(3), json!(4), json!(5)]
        );
    }

    #[tokio::test]
    async fn decide_rejects_unknown_decisions_and_missing_or_finished_approvals() {
        let (relay, mut in_rx, mut events) = relay();
        relay.forward(&json!({
            "id": "perm-1",
            "params": {"tool": "shell", "input": {"command": "rm -rf /"}}
        }));
        let pending = events.recv().await.unwrap();
        let approval_id = pending["params"]["approvalId"]
            .as_str()
            .unwrap()
            .to_string();
        let _ = events.recv().await.unwrap();
        assert_eq!(
            relay.decide("apr-404", "allow", "web").unwrap_err(),
            "approval not found"
        );
        assert_eq!(
            relay.decide(&approval_id, "maybe", "web").unwrap_err(),
            "unknown decision: maybe"
        );
        assert_eq!(relay.get(&approval_id).unwrap()["status"], "pending");
        assert!(relay.decide(&approval_id, "deny", "web").is_ok());
        let sent: Value = serde_json::from_str(&in_rx.recv().await.unwrap()).unwrap();
        assert_eq!(sent["result"], "deny");
        let _ = events.recv().await.unwrap();
        assert_eq!(
            relay.decide(&approval_id, "allow", "web").unwrap_err(),
            "approval already denied"
        );
        assert!(!relay.expire(&approval_id));
        assert!(!relay.expire("apr-404"));
        assert!(in_rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn resolve_from_response_ignores_notifications_and_unknown_ids() {
        let (relay, mut in_rx, mut events) = relay();
        relay.forward(&json!({
            "id": "perm-7",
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
            "method": "approval/pending",
            "params": {"requestId": "perm-7", "result": "deny"}
        }));
        relay.resolve_from_response(
            &json!({"jsonrpc": "2.0", "id": "perm-unknown", "result": "deny"}),
        );
        relay.resolve_from_response(&json!({"jsonrpc": "2.0", "result": "deny"}));
        assert!(events.try_recv().is_err());
        assert_eq!(relay.get(&approval_id).unwrap()["status"], "pending");
        relay.resolve_from_response(&json!({
            "jsonrpc": "2.0",
            "id": "perm-7",
            "result": {"decision": "always"}
        }));
        let announced = events.recv().await.unwrap();
        assert_eq!(announced["params"]["decision"], "always");
        assert_eq!(announced["params"]["status"], "resolved");
        assert_eq!(announced["params"]["source"], "web");
        assert!(in_rx.try_recv().is_err());
        relay.resolve_from_response(&json!({"jsonrpc": "2.0", "id": "perm-7", "result": "deny"}));
        assert!(events.try_recv().is_err());
        assert_eq!(relay.get(&approval_id).unwrap()["status"], "resolved");
    }

    #[tokio::test]
    async fn list_pending_breaks_created_at_ties_by_insertion_sequence() {
        let (relay, _in_rx, _events) = relay_with(ApprovalPushConfig::default());
        {
            let mut pending = relay.pending.lock().unwrap();
            let mut second = pending_approval("apr-2");
            second.created_at = 500;
            second.expires_at = 0;
            let mut first = pending_approval("apr-1");
            first.created_at = 500;
            first.expires_at = 0;
            let mut later = pending_approval("apr-10");
            later.created_at = 900;
            later.expires_at = 0;
            pending.insert("apr-2".to_string(), second);
            pending.insert("apr-10".to_string(), later);
            pending.insert("apr-1".to_string(), first);
        }
        let listed = relay.list_pending();
        let ids: Vec<&str> = listed
            .iter()
            .map(|entry| entry["approvalId"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["apr-1", "apr-2", "apr-10"]);
    }

    #[tokio::test]
    async fn pending_capacity_prunes_resolved_entries_on_overflow() {
        let (relay, _in_rx, _events) = relay();
        for index in 0..MAX_PENDING_ENTRIES {
            relay.forward(&json!({
                "id": format!("perm-{index}"),
                "params": {"tool": "shell", "input": {}}
            }));
        }
        assert_eq!(relay.list_pending().len(), MAX_PENDING_ENTRIES);
        assert_eq!(relay.get("apr-1").unwrap()["status"], "pending");
        relay.decide("apr-1", "deny", "web").unwrap();
        relay.forward(&json!({"id": "perm-overflow", "params": {"tool": "shell"}}));
        assert!(relay.get("apr-1").is_none());
        assert_eq!(relay.list_pending().len(), MAX_PENDING_ENTRIES);
        assert_eq!(
            relay
                .get(&format!("apr-{}", MAX_PENDING_ENTRIES + 1))
                .unwrap()["requestId"],
            "perm-overflow"
        );
    }

    #[tokio::test]
    async fn forward_batch_registers_each_item_for_approval() {
        let (relay, mut in_rx, mut events) = relay();
        relay.forward_batch(&json!({
            "jsonrpc": "2.0",
            "id": "batch-1",
            "method": "permission/batchRequest",
            "params": {
                "requestId": "batch-1",
                "sessionId": "sess-1",
                "requests": [
                    {"requestId": "perm-1", "tool": "write", "input": {"path": "a.txt"}},
                    {"requestId": "perm-2", "tool": "shell", "input": {"command": "cargo test"}}
                ]
            }
        }));
        let mut pending_events = Vec::new();
        while pending_events.len() < 2 {
            let event = events.recv().await.unwrap();
            if event["method"] == "approval/pending" {
                pending_events.push(event);
            }
        }
        let listed = relay.list_pending();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0]["requestId"], "perm-1");
        assert_eq!(listed[0]["tool"], "write");
        assert_eq!(listed[0]["sessionId"], "sess-1");
        assert_eq!(listed[1]["requestId"], "perm-2");
        assert_eq!(listed[1]["tool"], "shell");
        assert_eq!(listed[1]["input"]["command"], "cargo test");
        let first_id = listed[0]["approvalId"].as_str().unwrap().to_string();
        relay.decide(&first_id, "allow_once", "phone").unwrap();
        let sent: Value = serde_json::from_str(&in_rx.recv().await.unwrap()).unwrap();
        assert_eq!(sent["id"], "perm-1");
        assert_eq!(sent["result"], "allow_once");
        assert_eq!(relay.list_pending().len(), 1);
        assert_eq!(relay.list_pending()[0]["requestId"], "perm-2");
    }

    #[tokio::test]
    async fn batch_response_resolves_members_and_denies_undecided_items() {
        let (relay, _in_rx, mut events) = relay();
        relay.forward_batch(&json!({
            "jsonrpc": "2.0",
            "id": "batch-7",
            "method": "permission/batchRequest",
            "params": {
                "requestId": "batch-7",
                "requests": [
                    {"requestId": "perm-4", "tool": "write", "input": {"path": "a.txt"}},
                    {"requestId": "perm-5", "tool": "shell", "input": {"command": "ls"}}
                ]
            }
        }));
        assert_eq!(relay.list_pending().len(), 2);
        relay.resolve_from_response(&json!({
            "jsonrpc": "2.0",
            "id": "batch-7",
            "result": {"decisions": {"perm-4": "always"}}
        }));
        assert!(relay.list_pending().is_empty());
        assert_eq!(relay.get("apr-1").unwrap()["decision"], "always");
        assert_eq!(relay.get("apr-1").unwrap()["status"], "resolved");
        assert_eq!(relay.get("apr-2").unwrap()["decision"], "deny");
        assert_eq!(relay.get("apr-2").unwrap()["status"], "resolved");
        let mut resolved = Vec::new();
        while resolved.len() < 2 {
            let event = events.recv().await.unwrap();
            if event["method"] == "approval/resolved" {
                resolved.push(event);
            }
        }
        assert!(resolved
            .iter()
            .any(|event| event["params"]["requestId"] == "perm-4"
                && event["params"]["decision"] == "always"));
        assert!(resolved
            .iter()
            .any(|event| event["params"]["requestId"] == "perm-5"
                && event["params"]["decision"] == "deny"));
    }

    #[tokio::test]
    async fn zero_timeout_sets_no_expiry_and_keeps_approval_pending() {
        let config = ApprovalPushConfig {
            enabled: false,
            provider: "json".to_string(),
            url: String::new(),
            public_url: String::new(),
            timeout_secs: 0,
        };
        let (relay, _in_rx, mut events) = relay_with(config);
        relay.forward(&json!({"id": "perm-3", "params": {"tool": "shell"}}));
        let pending = events.recv().await.unwrap();
        let approval_id = pending["params"]["approvalId"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(pending["params"]["expiresAt"], 0);
        let _ = events.recv().await.unwrap();
        assert_eq!(relay.get(&approval_id).unwrap()["status"], "pending");
        assert_eq!(relay.list_pending().len(), 1);
    }
}
