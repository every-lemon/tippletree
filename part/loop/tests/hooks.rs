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

fn tool_events(id: &str, name: &str, input: serde_json::Value) -> Vec<Result<StreamEvent, ProviderError>> {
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
    let slow_command = write_script(&dir, "slow.sh", "sleep 3\necho '{\"decision\":\"allow\"}'\n");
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
    let (mut rx, handle) = agent.run_in_background(vec![Message::user("write")], cancel);
    let outcome = handle.await.unwrap();
    let _ = drain(&mut rx);
    assert_eq!(outcome.stop_reason, StopReason::EndTurn);
    assert!(!dir.join("timeout.txt").exists());
    let result = tool_result_text(&outcome.messages);
    assert!(result.contains("timed out"));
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
    assert!(tool_result_text(&outcome.messages).contains("exited with status 2"));
    assert!(events.iter().any(|event| matches!(
        event,
        AgentEvent::Error { message }
            if message.contains("session_start") && message.contains("exited with status 2")
    )));
    let _ = std::fs::remove_dir_all(&dir);
}
