use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use futures_util::StreamExt;
use serde_json::{json, Value};
use tipple_config::{AuditLogConfig, Permission, TeamConfig, TeamMemberConfig};
use tipple_loop::audit::read_entries;
use tipple_loop::{AgentLoop, Cancellation, LoopConfig};
use tipple_provider::{
    ChatRequest, ChatStream, ModelInfo, Provider, ProviderError, Role, StopReason, StreamEvent,
    TokenUsage,
};
use tipple_swarm::{MergeQueue, QueueStatus, SwarmBoard, TaskStatus};
use tipple_tools::builtins::swarm::{SwarmBoardTool, SwarmQueueTool};
use tipple_tools::{Tool, ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput, ToolRegistry};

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
        "mock"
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

struct NamedTool {
    name: &'static str,
}

#[async_trait::async_trait]
impl Tool for NamedTool {
    fn name(&self) -> &str {
        self.name
    }

    fn description(&self) -> &str {
        "named mock"
    }

    fn input_schema(&self) -> Value {
        json!({"type": "object"})
    }

    async fn execute(&self, _input: Value, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        Ok(ToolOutput::new(
            format!("{} ran", self.name),
            ToolDisplay::new(ToolKind::Other, self.name),
        ))
    }
}

fn temp_dir(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "tipple-lane-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&path).unwrap();
    path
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

fn tool_events(id: &str, name: &str, input: Value) -> Vec<Result<StreamEvent, ProviderError>> {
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

fn tool_results(messages: &[tipple_provider::Message]) -> Vec<String> {
    messages
        .iter()
        .filter(|message| message.role == Role::Tool)
        .flat_map(|message| {
            message
                .content
                .iter()
                .filter_map(|content| match content {
                    tipple_provider::Content::ToolResult { content, .. } => Some(content.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

#[tokio::test]
async fn team_dispatch_runs_a_named_member_through_the_loop() {
    let dir = temp_dir("teams");
    let provider = Arc::new(MockProvider::new(vec![
        tool_events(
            "call_1",
            "team_task",
            json!({"team": "review", "member": "scout", "prompt": "map the repo"}),
        ),
        text_events("scout report"),
        text_events("parent final"),
    ]));
    let mut teams = BTreeMap::new();
    teams.insert(
        "review".to_string(),
        TeamConfig {
            description: "review crew".to_string(),
            members: vec![TeamMemberConfig {
                name: "scout".to_string(),
                agent: "explore".to_string(),
                description: "maps the codebase".to_string(),
                model: None,
                max_turns: None,
            }],
        },
    );
    let config = LoopConfig::new("parent-model")
        .with_teams(&teams)
        .with_active_team("review");
    let agent = AgentLoop::new(
        provider.clone(),
        Arc::new(ToolRegistry::new()),
        config,
        dir.clone(),
    );
    let cancel = Cancellation::new();
    let (mut rx, handle) =
        agent.run_in_background(vec![tipple_provider::Message::user("go")], cancel);
    let outcome = handle.await.unwrap();
    while rx.try_recv().is_ok() {}
    assert_eq!(outcome.stop_reason, StopReason::EndTurn);

    let results = tool_results(&outcome.messages);
    assert!(
        results.iter().any(|result| result.contains("scout report")),
        "results: {results:?}"
    );
    let requests = provider.requests();
    assert_eq!(requests.len(), 3);
    let parent_system = requests[0].system.as_deref().unwrap_or("");
    assert!(
        parent_system.contains("Agent teams are configured"),
        "parent system: {parent_system}"
    );
    assert!(
        parent_system.contains("You are the orchestrator of team review"),
        "parent system: {parent_system}"
    );
    let child_system = requests[1].system.as_deref().unwrap_or("");
    assert!(
        child_system.contains("You are scout — maps the codebase on the review team"),
        "child system: {child_system}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn swarm_tools_drive_the_board_and_queue_through_the_loop() {
    let dir = temp_dir("swarm");
    let board_dir = dir.join("swarm");
    let mut registry = ToolRegistry::new();
    registry.register(Arc::new(SwarmBoardTool::with_board(SwarmBoard::new(
        &board_dir,
    ))));
    registry.register(Arc::new(SwarmQueueTool::with_queue(MergeQueue::new(
        &board_dir,
    ))));
    registry.set_permission("swarm_board", Permission::Allow);
    registry.set_permission("swarm_queue", Permission::Allow);
    let provider = Arc::new(MockProvider::new(vec![
        tool_events(
            "call_1",
            "swarm_board",
            json!({"action": "add", "title": "port parser"}),
        ),
        tool_events(
            "call_2",
            "swarm_board",
            json!({"action": "claim", "id": "T-1", "owner": "alice"}),
        ),
        tool_events(
            "call_3",
            "swarm_queue",
            json!({"action": "enqueue", "branch": "agent/alice", "task_id": "T-1"}),
        ),
        text_events("board updated"),
    ]));
    let agent = AgentLoop::new(
        provider.clone(),
        Arc::new(registry),
        LoopConfig::new("parent-model"),
        dir.clone(),
    );
    let cancel = Cancellation::new();
    let (mut rx, handle) =
        agent.run_in_background(vec![tipple_provider::Message::user("go")], cancel);
    let outcome = handle.await.unwrap();
    while rx.try_recv().is_ok() {}
    assert_eq!(outcome.stop_reason, StopReason::EndTurn);

    let results = tool_results(&outcome.messages);
    assert!(results
        .iter()
        .any(|result| result.contains("T-1 [open] port parser")));
    assert!(results.iter().any(|result| result.contains("owner: alice")));
    assert!(results
        .iter()
        .any(|result| result.contains("Q-1 [queued] agent/alice")));

    let task = SwarmBoard::new(&board_dir)
        .get("T-1")
        .unwrap()
        .expect("task persisted");
    assert_eq!(task.status, TaskStatus::Claimed);
    assert_eq!(task.owner.as_deref(), Some("alice"));
    let queue = MergeQueue::new(&board_dir);
    let items = queue.list().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].status, QueueStatus::Queued);
    assert_eq!(items[0].task_id.as_deref(), Some("T-1"));
    let _ = std::fs::remove_dir_all(&dir);
}

fn audit_config(path: &PathBuf) -> AuditLogConfig {
    AuditLogConfig {
        enabled: true,
        path: Some(path.to_string_lossy().to_string()),
    }
}

#[tokio::test]
async fn audit_log_records_ask_allow_and_deny_decisions_in_the_loop() {
    let dir = temp_dir("audit");
    let audit_path = dir.join("audit.jsonl");
    let audit = audit_config(&audit_path);
    let context = ToolContext::new(".");

    let mut ask_registry = ToolRegistry::new();
    ask_registry.register(Arc::new(NamedTool { name: "write" }));
    ask_registry.set_permission("write", Permission::Ask);
    let provider = Arc::new(MockProvider::new(vec![tool_events(
        "call_1",
        "write",
        json!({"path": "a.txt"}),
    )]));
    let agent = AgentLoop::new(
        provider,
        Arc::new(ask_registry),
        LoopConfig::new("m").with_audit(&audit),
        dir.clone(),
    );
    let (mut rx, handle) = agent.run_in_background(
        vec![tipple_provider::Message::user("go")],
        Cancellation::new(),
    );
    let outcome = handle.await.unwrap();
    while rx.try_recv().is_ok() {}
    assert!(
        outcome.permission_required.is_some(),
        "ask decision pauses the turn"
    );
    let entries = read_entries(&audit_path);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].tool, "write");
    assert_eq!(entries[0].decision, "ask");
    assert!(
        entries[0].args.contains("a.txt"),
        "args: {}",
        entries[0].args
    );

    let mut allow_registry = ToolRegistry::new();
    allow_registry.register(Arc::new(NamedTool { name: "write" }));
    allow_registry.set_permission("write", Permission::Allow);
    let provider = Arc::new(MockProvider::new(vec![
        tool_events("call_2", "write", json!({"path": "b.txt"})),
        text_events("done"),
    ]));
    let agent = AgentLoop::new(
        provider,
        Arc::new(allow_registry),
        LoopConfig::new("m").with_audit(&audit),
        dir.clone(),
    );
    let (mut rx, handle) = agent.run_in_background(
        vec![tipple_provider::Message::user("go")],
        Cancellation::new(),
    );
    let outcome = handle.await.unwrap();
    while rx.try_recv().is_ok() {}
    assert_eq!(outcome.stop_reason, StopReason::EndTurn);

    let mut deny_registry = ToolRegistry::new();
    deny_registry.register(Arc::new(NamedTool { name: "write" }));
    deny_registry.set_permission("write", Permission::Deny);
    let provider = Arc::new(MockProvider::new(vec![
        tool_events("call_3", "write", json!({"path": "c.txt"})),
        text_events("gave up"),
    ]));
    let agent = AgentLoop::new(
        provider,
        Arc::new(deny_registry),
        LoopConfig::new("m").with_audit(&audit),
        dir.clone(),
    );
    let (mut rx, handle) = agent.run_in_background(
        vec![tipple_provider::Message::user("go")],
        Cancellation::new(),
    );
    let outcome = handle.await.unwrap();
    while rx.try_recv().is_ok() {}
    assert_eq!(outcome.stop_reason, StopReason::EndTurn);

    let entries = read_entries(&audit_path);
    let decisions: Vec<(String, String)> = entries
        .iter()
        .map(|entry| (entry.tool.clone(), entry.decision.clone()))
        .collect();
    assert_eq!(
        decisions,
        vec![
            ("write".to_string(), "ask".to_string()),
            ("write".to_string(), "allow".to_string()),
            ("write".to_string(), "deny".to_string()),
        ]
    );
    let denied = entries.last().unwrap();
    assert!(denied.error.is_some(), "deny entries carry a reason");
    let _ = context;
    let _ = std::fs::remove_dir_all(&dir);
}
