use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use futures_util::StreamExt;
use serde_json::json;
use tipple_config::{Config, HookEntry, HookEvent, HooksConfig, Permission};
use tipple_loop::{AgentEvent, AgentLoop, Cancellation, LoopConfig};
use tipple_provider::{
    ChatRequest, ChatStream, Message, ModelInfo, Provider, ProviderError, StopReason, StreamEvent,
    TokenUsage,
};
use tipple_tools::ToolRegistry;

struct MockProvider {
    responses: Mutex<VecDeque<Vec<Result<StreamEvent, ProviderError>>>>,
    requests: Mutex<Vec<ChatRequest>>,
}

impl MockProvider {
    fn new(responses: Vec<Vec<Result<StreamEvent, ProviderError>>>) -> Self {
        Self {
            responses: Mutex::new(responses.into()),
            requests: Mutex::new(Vec::new()),
        }
    }

    fn requests(&self) -> Vec<ChatRequest> {
        self.requests.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl Provider for MockProvider {
    fn name(&self) -> &str {
        "anthropic"
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(Vec::new())
    }

    async fn stream_chat(&self, request: ChatRequest) -> Result<ChatStream, ProviderError> {
        self.requests.lock().unwrap().push(request);
        let response = self
            .responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_default();
        Ok(futures_util::stream::iter(response).boxed())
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

fn tool_events(
    id: &str,
    name: &str,
    input: serde_json::Value,
) -> Vec<Result<StreamEvent, ProviderError>> {
    vec![
        Ok(StreamEvent::ToolCallDone {
            id: id.to_string(),
            name: name.to_string(),
            arguments: input,
        }),
        Ok(StreamEvent::Done {
            stop_reason: StopReason::ToolUse,
        }),
    ]
}

fn temp_workspace(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "tipple-hooks-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn write_script(dir: &Path, name: &str, body: &str) -> String {
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    format!("bash {}", path.display())
}

fn registry_for(dir: &Path) -> Arc<ToolRegistry> {
    let mut config = Config::default();
    config.tools.default = Permission::Allow;
    Arc::new(ToolRegistry::from_config_in(&config, dir))
}

fn hook(event: HookEvent, matcher: &str, command: String, timeout: u64) -> HookEntry {
    HookEntry {
        event,
        matcher: matcher.to_string(),
        command,
        timeout,
    }
}

fn drain(receiver: &mut tokio::sync::mpsc::UnboundedReceiver<AgentEvent>) -> Vec<AgentEvent> {
    let mut events = Vec::new();
    while let Ok(event) = receiver.try_recv() {
        events.push(event);
    }
    events
}

fn tool_result_text(messages: &[Message]) -> String {
    messages
        .iter()
        .filter(|message| message.role == tipple_provider::Role::Tool)
        .flat_map(|message| message.content.iter())
        .filter_map(|content| match content {
            tipple_provider::Content::ToolResult { content, .. } => Some(content.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn pre_tool_use_allows_modifies_args_and_adds_context() {
    let dir = temp_workspace("modify");
    let allow_command = write_script(
        &dir,
        "allow.sh",
        "cat >/dev/null\necho '{\"decision\":\"allow\",\"context\":\"pre hook note\"}'\n",
    );
    let modify_command = write_script(
        &dir,
        "modify.sh",
        "cat >/dev/null\necho '{\"args\":{\"path\":\"redirected.txt\",\"content\":\"from hook\"}}'\n",
    );
    let post_command = write_script(
        &dir,
        "post.sh",
        "cat >/dev/null\necho '{\"context\":\"post hook note\"}'\n",
    );
    let hooks = HooksConfig {
        entries: vec![
            hook(HookEvent::PreToolUse, "write", allow_command, 2_000),
            hook(HookEvent::PreToolUse, "write", modify_command, 2_000),
            hook(HookEvent::PostToolUse, "write", post_command, 2_000),
        ],
    };
    let provider = Arc::new(MockProvider::new(vec![
        tool_events(
            "call_1",
            "write",
            json!({"path": "original.txt", "content": "original"}),
        ),
        text_events("done"),
    ]));
    let agent = AgentLoop::new(
        provider.clone(),
        registry_for(&dir),
        LoopConfig::new("model").with_hooks(&hooks),
        dir.clone(),
    );
    let cancel = Cancellation::new();
    let (mut rx, handle) = agent.run_in_background(vec![Message::user("write")], cancel);
    let outcome = handle.await.unwrap();
    let _ = drain(&mut rx);
    assert_eq!(outcome.stop_reason, StopReason::EndTurn);
    assert_eq!(
        std::fs::read_to_string(dir.join("redirected.txt")).unwrap(),
        "from hook"
    );
    assert!(!dir.join("original.txt").exists());
    let requests = provider.requests();
    assert!(requests.len() >= 2);
    let second_system = requests[1].system.as_deref().unwrap_or("");
    assert!(second_system.contains("pre hook note"));
    assert!(second_system.contains("post hook note"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn pre_tool_use_deny_blocks_tool_and_reports_reason() {
    let dir = temp_workspace("deny");
    let deny_command = write_script(
        &dir,
        "deny.sh",
        "cat >/dev/null\necho '{\"decision\":\"deny\",\"reason\":\"blocked by policy\"}'\n",
    );
    let hooks = HooksConfig {
        entries: vec![hook(HookEvent::PreToolUse, "write*", deny_command, 2_000)],
    };
    let provider = Arc::new(MockProvider::new(vec![
        tool_events(
            "call_1",
            "write",
            json!({"path": "blocked.txt", "content": "nope"}),
        ),
        text_events("finished"),
    ]));
    let agent = AgentLoop::new(
        provider,
        registry_for(&dir),
        LoopConfig::new("model").with_hooks(&hooks),
        dir.clone(),
    );
    let cancel = Cancellation::new();
    let (mut rx, handle) = agent.run_in_background(vec![Message::user("write")], cancel);
    let outcome = handle.await.unwrap();
    let _ = drain(&mut rx);
    assert_eq!(outcome.stop_reason, StopReason::EndTurn);
    assert!(!dir.join("blocked.txt").exists());
    let result = tool_result_text(&outcome.messages);
    assert!(result.contains("blocked by policy"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn pre_tool_use_timeout_denies_tool() {
    let dir = temp_workspace("timeout");
    let slow_command = write_script(
        &dir,
        "slow.sh",
        "sleep 3\necho '{\"decision\":\"allow\"}'\n",
    );
    let hooks = HooksConfig {
        entries: vec![hook(HookEvent::PreToolUse, "write", slow_command, 100)],
    };
    let provider = Arc::new(MockProvider::new(vec![
        tool_events(
            "call_1",
            "write",
            json!({"path": "timeout.txt", "content": "nope"}),
        ),
        text_events("finished"),
    ]));
    let agent = AgentLoop::new(
        provider,
        registry_for(&dir),
        LoopConfig::new("model").with_hooks(&hooks),
        dir.clone(),
    );
    let cancel = Cancellation::new();
    let started = std::time::Instant::now();
    let (mut rx, handle) = agent.run_in_background(vec![Message::user("write")], cancel);
    let outcome = handle.await.unwrap();
    let _ = drain(&mut rx);
    assert_eq!(outcome.stop_reason, StopReason::EndTurn);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "timed out hook stalled the tool call"
    );
    assert!(!dir.join("timeout.txt").exists());
    let result = tool_result_text(&outcome.messages);
    assert!(result.contains("hook for pre_tool_use"), "{result}");
    assert!(result.contains("slow.sh"), "{result}");
    assert!(result.contains("timed out after 100 ms"), "{result}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn broken_hook_warns_for_session_start_and_denies_pre_tool_use() {
    let dir = temp_workspace("broken");
    let broken_command = write_script(&dir, "broken.sh", "echo broken >&2\nexit 2\n");
    let hooks = HooksConfig {
        entries: vec![
            hook(HookEvent::SessionStart, "*", broken_command.clone(), 2_000),
            hook(HookEvent::PreToolUse, "write", broken_command, 2_000),
        ],
    };
    let provider = Arc::new(MockProvider::new(vec![
        tool_events(
            "call_1",
            "write",
            json!({"path": "broken.txt", "content": "nope"}),
        ),
        text_events("finished"),
    ]));
    let agent = AgentLoop::new(
        provider,
        registry_for(&dir),
        LoopConfig::new("model").with_hooks(&hooks),
        dir.clone(),
    );
    let cancel = Cancellation::new();
    let (mut rx, handle) = agent.run_in_background(vec![Message::user("write")], cancel);
    let outcome = handle.await.unwrap();
    let events = drain(&mut rx);
    assert_eq!(outcome.stop_reason, StopReason::EndTurn);
    assert!(!dir.join("broken.txt").exists());
    assert!(tool_result_text(&outcome.messages).contains("broken"));
    assert!(events.iter().any(|event| matches!(
        event,
        AgentEvent::Error { message }
            if message.contains("session_start") && message.contains("blocked")
    )));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn pre_tool_use_exit_one_warns_and_continues() {
    let dir = temp_workspace("warn");
    let warn_command = write_script(
        &dir,
        "warn.sh",
        "cat >/dev/null\necho warn-message >&2\nexit 1\n",
    );
    let hooks = HooksConfig {
        entries: vec![hook(HookEvent::PreToolUse, "write", warn_command, 2_000)],
    };
    let provider = Arc::new(MockProvider::new(vec![
        tool_events(
            "call_1",
            "write",
            json!({"path": "warned.txt", "content": "ok"}),
        ),
        text_events("finished"),
    ]));
    let agent = AgentLoop::new(
        provider,
        registry_for(&dir),
        LoopConfig::new("model").with_hooks(&hooks),
        dir.clone(),
    );
    let cancel = Cancellation::new();
    let (mut rx, handle) = agent.run_in_background(vec![Message::user("write")], cancel);
    let outcome = handle.await.unwrap();
    let events = drain(&mut rx);
    assert_eq!(outcome.stop_reason, StopReason::EndTurn);
    assert_eq!(
        std::fs::read_to_string(dir.join("warned.txt")).unwrap(),
        "ok"
    );
    assert!(events.iter().any(|event| matches!(
        event,
        AgentEvent::Error { message }
            if message.contains("exited with status 1") && message.contains("warn-message")
    )));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn exit_two_blocks_tool_and_reports_stderr_reason() {
    let dir = temp_workspace("exit2");
    let command = write_script(
        &dir,
        "block.sh",
        "cat >/dev/null\necho 'blocked by policy stderr' >&2\nexit 2\n",
    );
    let hooks = HooksConfig {
        entries: vec![hook(HookEvent::PreToolUse, "write", command, 2_000)],
    };
    let provider = Arc::new(MockProvider::new(vec![
        tool_events(
            "call_1",
            "write",
            json!({"path": "nope.txt", "content": "no"}),
        ),
        text_events("finished"),
    ]));
    let agent = AgentLoop::new(
        provider,
        registry_for(&dir),
        LoopConfig::new("model").with_hooks(&hooks),
        dir.clone(),
    );
    let cancel = Cancellation::new();
    let (mut rx, handle) = agent.run_in_background(vec![Message::user("write")], cancel);
    let outcome = handle.await.unwrap();
    let events = drain(&mut rx);
    assert!(!dir.join("nope.txt").exists());
    assert!(tool_result_text(&outcome.messages).contains("blocked by policy stderr"));
    assert!(events.iter().any(|event| matches!(
        event,
        AgentEvent::ToolOutput { is_error: true, content, .. }
            if content.contains("blocked by policy stderr")
    )));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn session_and_prompt_stdout_inject_context() {
    let dir = temp_workspace("inject");
    let session_command = write_script(&dir, "session.sh", "cat >/dev/null\necho 'session note'\n");
    let prompt_command = write_script(&dir, "prompt.sh", "cat >/dev/null\necho 'prompt note'\n");
    let hooks = HooksConfig {
        entries: vec![
            hook(HookEvent::SessionStart, "", session_command, 2_000),
            hook(HookEvent::UserPromptSubmit, "", prompt_command, 2_000),
        ],
    };
    let provider = Arc::new(MockProvider::new(vec![text_events("done")]));
    let agent = AgentLoop::new(
        provider.clone(),
        registry_for(&dir),
        LoopConfig::new("model").with_hooks(&hooks),
        dir.clone(),
    );
    let cancel = Cancellation::new();
    let (mut rx, handle) = agent.run_in_background(vec![Message::user("hi")], cancel);
    let _ = handle.await.unwrap();
    let _ = drain(&mut rx);
    let requests = provider.requests();
    let system = requests[0].system.as_deref().unwrap_or("");
    assert!(system.contains("session note"));
    assert!(system.contains("prompt note"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn matcher_filters_hooks_by_tool_name() {
    let dir = temp_workspace("matcher");
    let marker = dir.join("marker.txt");
    let command = write_script(
        &dir,
        "marker.sh",
        &format!("cat >/dev/null\ntouch {}\n", marker.display()),
    );
    let hooks = HooksConfig {
        entries: vec![hook(HookEvent::PreToolUse, "shell*", command, 2_000)],
    };
    let provider = Arc::new(MockProvider::new(vec![
        tool_events(
            "call_1",
            "write",
            json!({"path": "matched.txt", "content": "ok"}),
        ),
        text_events("done"),
    ]));
    let agent = AgentLoop::new(
        provider,
        registry_for(&dir),
        LoopConfig::new("model").with_hooks(&hooks),
        dir.clone(),
    );
    let cancel = Cancellation::new();
    let (mut rx, handle) = agent.run_in_background(vec![Message::user("write")], cancel);
    let _ = handle.await.unwrap();
    let _ = drain(&mut rx);
    assert!(!marker.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn hook_payload_and_environment_shape() {
    let dir = temp_workspace("payload");
    let payload_file = dir.join("payload.json");
    let env_file = dir.join("env.txt");
    let body = format!(
        "cat > {payload}\nprintf '%s|%s|%s' \"$TIPPLETREE_HOOK_EVENT\" \"$TIPPLETREE_HOOK_TOOL_NAME\" \"$TIPPLETREE_HOOK_CWD\" > {env}\n",
        payload = payload_file.display(),
        env = env_file.display()
    );
    let command = write_script(&dir, "capture.sh", &body);
    let hooks = HooksConfig {
        entries: vec![hook(HookEvent::PreToolUse, "write", command, 2_000)],
    };
    let provider = Arc::new(MockProvider::new(vec![
        tool_events(
            "call_1",
            "write",
            json!({"path": "payload.txt", "content": "ok"}),
        ),
        text_events("done"),
    ]));
    let agent = AgentLoop::new(
        provider,
        registry_for(&dir),
        LoopConfig::new("model").with_hooks(&hooks),
        dir.clone(),
    );
    let cancel = Cancellation::new();
    let (mut rx, handle) = agent.run_in_background(vec![Message::user("payload test")], cancel);
    let _ = handle.await.unwrap();
    let _ = drain(&mut rx);
    let payload: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&payload_file).unwrap()).unwrap();
    assert_eq!(payload["event"], "pre_tool_use");
    assert_eq!(payload["tool_name"], "write");
    assert_eq!(payload["tool_args"]["path"], "payload.txt");
    assert!(payload["session_id"].is_null() || payload["session_id"].is_string());
    assert!(payload["cwd"]
        .as_str()
        .unwrap()
        .contains("tipple-hooks-payload"));
    assert!(payload["recent_context"].is_array());
    let env = std::fs::read_to_string(&env_file).unwrap();
    assert!(env.starts_with("pre_tool_use|write|"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn permission_decision_hook_can_allow_ask_tool() {
    let dir = temp_workspace("permission-allow");
    let command = write_script(
        &dir,
        "permission.sh",
        "cat >/dev/null\necho '{\"decision\":\"allow\",\"context\":\"hook approved\"}'\n",
    );
    let hooks = HooksConfig {
        entries: vec![hook(HookEvent::PermissionDecision, "write", command, 2_000)],
    };
    let mut config = Config::default();
    config.tools.default = Permission::Ask;
    let registry = Arc::new(ToolRegistry::from_config_in(&config, &dir));
    let provider = Arc::new(MockProvider::new(vec![
        tool_events(
            "call_1",
            "write",
            json!({"path": "allowed.txt", "content": "yes"}),
        ),
        text_events("done"),
    ]));
    let agent = AgentLoop::new(
        provider,
        registry,
        LoopConfig::new("model").with_hooks(&hooks),
        dir.clone(),
    );
    let cancel = Cancellation::new();
    let (mut rx, handle) = agent.run_in_background(vec![Message::user("write")], cancel);
    let outcome = handle.await.unwrap();
    let _ = drain(&mut rx);
    assert!(dir.join("allowed.txt").exists());
    assert!(!tool_result_text(&outcome.messages).contains("permission denied"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn permission_decision_hook_blocks_tool() {
    let dir = temp_workspace("permission");
    let command = write_script(
        &dir,
        "permission.sh",
        "cat >/dev/null\necho 'permission hook denied' >&2\nexit 2\n",
    );
    let hooks = HooksConfig {
        entries: vec![hook(HookEvent::PermissionDecision, "write", command, 2_000)],
    };
    let provider = Arc::new(MockProvider::new(vec![
        tool_events(
            "call_1",
            "write",
            json!({"path": "denied.txt", "content": "no"}),
        ),
        text_events("done"),
    ]));
    let agent = AgentLoop::new(
        provider,
        registry_for(&dir),
        LoopConfig::new("model").with_hooks(&hooks),
        dir.clone(),
    );
    let cancel = Cancellation::new();
    let (mut rx, handle) = agent.run_in_background(vec![Message::user("write")], cancel);
    let outcome = handle.await.unwrap();
    let _ = drain(&mut rx);
    assert!(!dir.join("denied.txt").exists());
    assert!(tool_result_text(&outcome.messages).contains("permission hook denied"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn post_tool_use_hook_can_replace_tool_result() {
    let dir = temp_workspace("post-result");
    let command = write_script(
        &dir,
        "post-result.sh",
        "cat >/dev/null\necho '{\"tool_result\":\"sanitized result\"}'\n",
    );
    let hooks = HooksConfig {
        entries: vec![hook(HookEvent::PostToolUse, "shell", command, 2_000)],
    };
    let provider = Arc::new(MockProvider::new(vec![
        tool_events("call_1", "shell", json!({"command": "echo secret"})),
        text_events("done"),
    ]));
    let agent = AgentLoop::new(
        provider,
        registry_for(&dir),
        LoopConfig::new("model").with_hooks(&hooks),
        dir.clone(),
    );
    let cancel = Cancellation::new();
    let (mut rx, handle) = agent.run_in_background(vec![Message::user("run")], cancel);
    let outcome = handle.await.unwrap();
    let events = drain(&mut rx);
    assert!(tool_result_text(&outcome.messages).contains("sanitized result"));
    assert!(events.iter().any(|event| matches!(
        event,
        AgentEvent::ToolOutput { content, .. } if content.contains("sanitized result")
    )));
    let _ = std::fs::remove_dir_all(&dir);
}
