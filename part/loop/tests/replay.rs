use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tipple_config::Permission;
use tipple_loop::event::AgentEvent;
use tipple_loop::replay::Recorder;
use tipple_loop::replay::{render_transcript, replay_fixture, ReplayOutcome, SessionFixture};
use tipple_loop::{AgentLoop, Cancellation, LoopConfig};
use tipple_provider::{
    ChatRequest, ChatStream, ModelInfo, Provider, ProviderError, StopReason, StreamEvent,
};
use tipple_tools::{Tool, ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

fn scratch_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tipple-replay-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn run_and_collect(agent: &AgentLoop, prompt: &str) -> Vec<AgentEvent> {
    let (sink, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    let cancel = Cancellation::new();
    let _ = agent
        .run(vec![tipple_provider::Message::user(prompt)], &sink, &cancel)
        .await;
    drop(sink);
    let mut events = Vec::new();
    while let Ok(event) = receiver.try_recv() {
        events.push(event);
    }
    events
}

#[tokio::test]
async fn committed_fixture_replays_byte_identically() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/replay/session.json");
    let fixture = SessionFixture::load(&path).unwrap();
    let cwd = scratch_dir("committed");
    let first: ReplayOutcome = replay_fixture(&fixture, &cwd, None).await.unwrap();
    let second = replay_fixture(&fixture, &cwd, None).await.unwrap();
    assert_eq!(first.transcript, second.transcript);
    assert!(
        first.transcript == render_transcript(&first.events),
        "transcript and event list disagree"
    );
    assert!(first.text.contains("alpha.txt\nbeta.txt"));
    assert!(first.text.contains("recorded reply"));
    assert!(first
        .events
        .iter()
        .any(|event| matches!(event, AgentEvent::ToolOutput { name, .. } if name == "glob")));
    let _ = std::fs::remove_dir_all(&cwd);
}

struct ScriptedProvider {
    responses: Mutex<VecDeque<Vec<Result<StreamEvent, ProviderError>>>>,
}

#[async_trait::async_trait]
impl Provider for ScriptedProvider {
    fn name(&self) -> &str {
        "scripted"
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(Vec::new())
    }

    async fn stream_chat(&self, _request: ChatRequest) -> Result<ChatStream, ProviderError> {
        let events =
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .ok_or_else(|| ProviderError::Protocol {
                    status: None,
                    message: "scripted provider exhausted".to_string(),
                })?;
        Ok(Box::pin(futures_util::stream::iter(events)))
    }
}

struct EchoTool;

#[async_trait::async_trait]
impl Tool for EchoTool {
    fn name(&self) -> &str {
        "glob"
    }

    fn description(&self) -> &str {
        "scripted glob"
    }

    fn input_schema(&self) -> Value {
        json!({"type": "object"})
    }

    fn default_permission(&self) -> Option<Permission> {
        None
    }

    async fn execute(&self, _input: Value, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        Ok(ToolOutput::new(
            "alpha.txt\nbeta.txt",
            ToolDisplay::new(ToolKind::Glob, "glob"),
        ))
    }
}

#[tokio::test]
async fn recording_round_trips_through_replay() {
    let cwd = scratch_dir("roundtrip");
    let fixture_path = cwd.join("fixture.json");
    let prompt = "list the text files";
    let provider = Arc::new(ScriptedProvider {
        responses: Mutex::new(
            vec![
                vec![
                    Ok(StreamEvent::ToolCallDone {
                        id: "call_1".to_string(),
                        name: "glob".to_string(),
                        arguments: json!({"pattern": "*.txt"}),
                    }),
                    Ok(StreamEvent::Done {
                        stop_reason: StopReason::ToolUse,
                    }),
                ],
                vec![
                    Ok(StreamEvent::TextDelta {
                        text: "recorded reply".to_string(),
                    }),
                    Ok(StreamEvent::Usage(tipple_provider::TokenUsage {
                        input_tokens: 12,
                        output_tokens: 4,
                        cache_creation_input_tokens: 0,
                        cache_read_input_tokens: 0,
                    })),
                    Ok(StreamEvent::Done {
                        stop_reason: StopReason::EndTurn,
                    }),
                ],
            ]
            .into(),
        ),
    });

    let recorder = Recorder::new("scripted", "scripted-model", prompt);
    let mut registry = tipple_tools::ToolRegistry::with_sandbox(Arc::new(
        tipple_sandbox::Sandbox::new(cwd.clone()),
    ));
    registry.set_default_permission(Permission::Allow);
    registry.register(recorder.tool(Arc::new(EchoTool)));
    let agent = AgentLoop::new(
        recorder.provider(provider),
        Arc::new(registry),
        LoopConfig::new("scripted-model"),
        cwd.clone(),
    );
    let recorded_events = run_and_collect(&agent, prompt).await;
    let recorded = render_transcript(&recorded_events);
    assert!(recorded.contains("recorded reply"));

    recorder.save(&fixture_path).unwrap();
    let fixture = SessionFixture::load(&fixture_path).unwrap();
    assert_eq!(fixture.responses.len(), 2);
    assert_eq!(fixture.tools.len(), 1);
    assert_eq!(fixture.tools[0].name, "glob");

    let replayed = replay_fixture(&fixture, &cwd, None).await.unwrap();
    assert_eq!(
        without_context_usage(&recorded),
        without_context_usage(&replayed.transcript)
    );
    let _ = std::fs::remove_dir_all(&cwd);
}

fn without_context_usage(transcript: &str) -> String {
    transcript
        .lines()
        .filter(|line| !line.starts_with("{\"ContextUsage\""))
        .collect::<Vec<_>>()
        .join("\n")
}
