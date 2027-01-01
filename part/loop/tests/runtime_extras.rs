use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::{json, Value};
use tipple_config::{Config, Permission};
use tipple_loop::{AgentLoop, Cancellation, LoopConfig};
use tipple_provider::{
    ChatRequest, ChatStream, Content, Message, ModelInfo, Provider, ProviderError, Role,
    StopReason, StreamEvent, TokenUsage,
};
use tipple_session::{Session, SessionStore};
use tipple_tools::builtins::tool_output::ToolOutputTool;
use tipple_tools::{
    CheckpointStore, OutputStore, Tool, ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput,
    ToolRegistry,
};

static DIR_COUNTER: AtomicUsize = AtomicUsize::new(0);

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

fn tool_events(id: &str, name: &str, input: Value) -> Vec<Result<StreamEvent, ProviderError>> {
    vec![
        Ok(StreamEvent::ToolCallStart {
            id: id.to_string(),
            name: name.to_string(),
        }),
        Ok(StreamEvent::ToolCallDelta {
            id: id.to_string(),
            arguments_delta: input.to_string(),
        }),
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

fn temp_dir(label: &str) -> PathBuf {
    let id = DIR_COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "tipple-runtime-extras-{label}-{}-{id}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn allow_registry(workspace: &Path) -> ToolRegistry {
    let mut config = Config::default();
    config.tools.default = Permission::Allow;
    ToolRegistry::from_config_in(&config, workspace)
}

fn tool_result_for(messages: &[Message], call_id: &str) -> String {
    for message in messages {
        for block in &message.content {
            if let Content::ToolResult {
                tool_use_id,
                content,
                ..
            } = block
            {
                if tool_use_id == call_id {
                    return content.clone();
                }
            }
        }
    }
    panic!("no tool result for {call_id}");
}

async fn run(agent: AgentLoop, messages: Vec<Message>) -> tipple_loop::LoopOutcome {
    let cancel = Cancellation::new();
    let (mut rx, handle) = agent.run_in_background(messages, cancel);
    let outcome = handle.await.unwrap();
    while rx.try_recv().is_ok() {}
    outcome
}

struct HugeTool;

#[async_trait::async_trait]
impl Tool for HugeTool {
    fn name(&self) -> &str {
        "huge"
    }

    fn description(&self) -> &str {
        "mock tool that returns a very large output"
    }

    fn input_schema(&self) -> Value {
        json!({"type": "object"})
    }

    async fn execute(&self, _input: Value, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let text = (1..=2000)
            .map(|line| format!("row {line} with enough padding to be large"))
            .collect::<Vec<String>>()
            .join("\n");
        Ok(ToolOutput::new(
            text,
            ToolDisplay::new(ToolKind::Other, "huge"),
        ))
    }
}

#[tokio::test]
async fn tool_output_compression_round_trips_through_the_loop() {
    let dir = temp_dir("output");
    let outputs = dir.join("outputs");
    let mut registry = allow_registry(&dir);
    registry.register(Arc::new(HugeTool));
    registry.register(Arc::new(ToolOutputTool::new(OutputStore::new(&outputs))));
    let registry = Arc::new(registry);
    let provider = Arc::new(MockProvider::new(vec![
        tool_events("call_1", "huge", json!({})),
        text_events("done"),
    ]));
    let config = LoopConfig::new("model")
        .with_tool_output_dir(&outputs)
        .with_tool_output_max_chars(500);
    let agent = AgentLoop::new(provider, registry.clone(), config.clone(), &dir);
    let outcome = run(agent, vec![Message::user("run the huge tool")]).await;

    let compressed = tool_result_for(&outcome.messages, "call_1");
    assert!(compressed.contains("[tool output compressed:"));
    assert!(compressed.contains("row 1 with enough padding"));
    assert!(compressed.contains("row 2000 with enough padding"));
    assert!(!compressed.contains("row 1000 with enough padding"));
    let marker = "full text saved as ";
    let start = compressed.find(marker).expect("stored id marker") + marker.len();
    let id: String = compressed[start..]
        .chars()
        .take_while(|ch| *ch != '.')
        .collect();
    assert!(id.starts_with("out-"), "unexpected stored id {id}");

    let store = OutputStore::new(&outputs);
    let stored = store.list();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].id, id);
    let full = store.load(&id).unwrap();
    assert!(full.contains("row 1000 with enough padding"));

    let provider = Arc::new(MockProvider::new(vec![
        tool_events(
            "call_2",
            "tool_output",
            json!({"id": id, "action": "grep", "pattern": "row 1500"}),
        ),
        text_events("found it"),
    ]));
    let agent = AgentLoop::new(provider, registry, config, &dir);
    let outcome = run(agent, vec![Message::user("find row 1500")]).await;
    let page = tool_result_for(&outcome.messages, "call_2");
    assert!(page.contains("1500: row 1500 with enough padding"));
    assert_eq!(outcome.stop_reason, StopReason::EndTurn);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn rewind_restores_workspace_and_transcript_together() {
    let dir = temp_dir("rewind");
    let workspace = dir.join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let checkpoints = dir.join("checkpoints");
    let store = SessionStore::new(dir.join("sessions"));
    let session: Arc<Session> =
        Arc::new(store.create(workspace.to_string_lossy(), "model").unwrap());
    let registry = Arc::new(allow_registry(&workspace));
    let config = LoopConfig::new("model").with_checkpoint_dir(&checkpoints);

    let provider = Arc::new(MockProvider::new(vec![
        tool_events(
            "call_1",
            "write",
            json!({"path": "notes.txt", "content": "v1"}),
        ),
        text_events("wrote v1"),
    ]));
    let agent = AgentLoop::new(provider, registry.clone(), config.clone(), &workspace)
        .with_session(session.clone());
    let first = run(agent, vec![Message::user("make notes")]).await;
    assert_eq!(
        std::fs::read_to_string(workspace.join("notes.txt")).unwrap(),
        "v1"
    );

    tokio::time::sleep(Duration::from_millis(20)).await;
    let provider = Arc::new(MockProvider::new(vec![
        tool_events(
            "call_2",
            "write",
            json!({"path": "notes.txt", "content": "v2"}),
        ),
        text_events("wrote v2"),
    ]));
    let mut history = first.messages.clone();
    history.push(Message::user("update notes"));
    let agent =
        AgentLoop::new(provider, registry, config, &workspace).with_session(session.clone());
    let second = run(agent, history).await;
    assert_eq!(second.stop_reason, StopReason::EndTurn);
    assert_eq!(
        std::fs::read_to_string(workspace.join("notes.txt")).unwrap(),
        "v2"
    );

    let rewind = session.rewind_to_turn(1).unwrap();
    assert_eq!(rewind.kept_turns, 1);
    assert_eq!(rewind.removed_turns, 1);
    assert!(rewind.removed_messages >= 3);
    let cutoff = rewind
        .cutoff_ts
        .expect("cutoff timestamp of the discarded turn");

    let reverted = CheckpointStore::new(&checkpoints)
        .revert_after(session.id(), cutoff)
        .unwrap();
    assert_eq!(reverted.len(), 1);
    assert_eq!(reverted[0].tool, "write");
    assert_eq!(
        std::fs::read_to_string(workspace.join("notes.txt")).unwrap(),
        "v1"
    );

    let state = store.load(session.id()).unwrap();
    assert_eq!(state.messages.len(), 4);
    assert_eq!(state.messages[0].text(), "make notes");
    assert_eq!(state.messages[3].text(), "wrote v1");
    assert_eq!(session.turns().unwrap().len(), 1);
    let raw = std::fs::read_to_string(session.path()).unwrap();
    assert!(raw.contains("session_rewind"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn handoff_note_reaches_the_next_turn_after_a_turn_limit() {
    let dir = temp_dir("handoff");
    let store = SessionStore::new(dir.join("sessions"));
    let session: Arc<Session> = Arc::new(store.create(dir.to_string_lossy(), "model").unwrap());
    let registry = Arc::new(allow_registry(&dir));
    let config = LoopConfig::new("model").with_max_turns(1);
    let provider = Arc::new(MockProvider::new(vec![
        tool_events(
            "call_1",
            "write",
            json!({"path": "app.txt", "content": "hello"}),
        ),
        text_events("should not be reached"),
    ]));
    let agent = AgentLoop::new(provider, registry.clone(), config.clone(), &dir)
        .with_session(session.clone());
    let outcome = run(agent, vec![Message::user("create the app file")]).await;
    assert_eq!(outcome.stop_reason, StopReason::MaxTurns);
    let note = outcome.messages.last().expect("handoff note");
    assert_eq!(note.role, Role::System);
    assert!(note.text().contains("Handoff note (turn limit)"));
    assert!(note.text().contains("Goal: create the app file"));
    assert!(note.text().contains("Last step: tool result:"));

    let state = store.load(session.id()).unwrap();
    assert_eq!(state.messages.last().unwrap().role, Role::System);
    assert!(state
        .messages
        .last()
        .unwrap()
        .text()
        .contains("Handoff note (turn limit)"));

    let provider = Arc::new(MockProvider::new(vec![text_events("continuing")]));
    let agent = AgentLoop::new(provider.clone(), registry, config, &dir).with_session(session);
    let resumed = run(agent, state.messages).await;
    assert_eq!(resumed.stop_reason, StopReason::EndTurn);
    let requests = provider.requests();
    assert!(requests[0]
        .messages
        .iter()
        .any(|message| message.role == Role::System && message.text().starts_with("Handoff note")));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn todo_graph_and_plan_tool_survive_a_session_round_trip() {
    let dir = temp_dir("todo");
    let store = SessionStore::new(dir.join("sessions"));
    let session: Arc<Session> = Arc::new(store.create(dir.to_string_lossy(), "model").unwrap());
    let registry = Arc::new(allow_registry(&dir));
    let provider = Arc::new(MockProvider::new(vec![
        tool_events(
            "call_1",
            "plan",
            json!({
                "action": "create",
                "tasks": [
                    {"id": "tests", "content": "write parser tests", "after": ["impl"]},
                    {"id": "impl", "content": "implement the parser"}
                ]
            }),
        ),
        text_events("planned"),
    ]));
    let agent = AgentLoop::new(provider, registry.clone(), LoopConfig::new("model"), &dir)
        .with_session(session.clone());
    let outcome = run(agent, vec![Message::user("plan the parser work")]).await;
    let plan = tool_result_for(&outcome.messages, "call_1");
    assert!(plan.contains("Ready: impl"));
    assert!(plan.contains("Blocked: tests (waiting on impl)"));
    assert!(plan.contains("next tasks:\nimpl: implement the parser"));

    let state = store.load(session.id()).unwrap();
    assert_eq!(state.todos.len(), 2);
    let tests = state
        .todos
        .iter()
        .find(|todo| todo.id == "tests")
        .expect("tests todo persisted");
    assert_eq!(tests.depends_on, vec!["impl".to_string()]);

    let provider = Arc::new(MockProvider::new(vec![
        tool_events(
            "call_2",
            "todo",
            json!({"todos": [
                {"id": "impl", "content": "implement the parser", "status": "completed"},
                {"id": "tests", "content": "write parser tests", "depends_on": ["impl"]}
            ]}),
        ),
        tool_events("call_3", "plan", json!({"action": "next"})),
        text_events("tests are next"),
    ]));
    let mut history = outcome.messages.clone();
    history.push(Message::user("mark impl done and continue"));
    let agent =
        AgentLoop::new(provider, registry, LoopConfig::new("model"), &dir).with_session(session);
    let outcome = run(agent, history).await;
    let updated = tool_result_for(&outcome.messages, "call_2");
    assert!(updated.contains("Ready: tests"));
    let next = tool_result_for(&outcome.messages, "call_3");
    assert!(next.contains("tests: write parser tests"));
    let _ = std::fs::remove_dir_all(&dir);
}
