use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tipple_config::Permission;
use tipple_provider::{
    ChatRequest, ChatStream, ModelInfo, Provider, ProviderError, StopReason, StreamEvent,
    TokenUsage,
};
use tipple_tools::{
    Tool, ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput, ToolRegistry, ToolSource,
};

use crate::agent::AgentLoop;
use crate::cancel::Cancellation;
use crate::config::LoopConfig;
use crate::event::AgentEvent;

pub const FIXTURE_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionFixture {
    pub version: u32,
    pub provider: String,
    pub model: String,
    pub prompt: String,
    pub responses: Vec<RecordedResponse>,
    pub tools: Vec<RecordedToolResult>,
}

impl SessionFixture {
    pub fn new(
        provider: impl Into<String>,
        model: impl Into<String>,
        prompt: impl Into<String>,
    ) -> Self {
        Self {
            version: FIXTURE_VERSION,
            provider: provider.into(),
            model: model.into(),
            prompt: prompt.into(),
            responses: Vec::new(),
            tools: Vec::new(),
        }
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|err| format!("failed to read fixture {}: {err}", path.display()))?;
        let fixture: Self = serde_json::from_str(&text)
            .map_err(|err| format!("failed to parse fixture {}: {err}", path.display()))?;
        if fixture.version != FIXTURE_VERSION {
            return Err(format!(
                "unsupported fixture version {} in {} (expected {FIXTURE_VERSION})",
                fixture.version,
                path.display()
            ));
        }
        Ok(fixture)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self)
            .map_err(|err| format!("failed to encode fixture: {err}"))?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("failed to create {}: {err}", parent.display()))?;
        }
        std::fs::write(path, format!("{text}\n"))
            .map_err(|err| format!("failed to write fixture {}: {err}", path.display()))
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RecordedResponse {
    pub events: Vec<RecordedEvent>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecordedToolResult {
    pub name: String,
    pub input: Value,
    pub content: String,
    pub is_error: bool,
    #[serde(default)]
    pub display: Option<ToolDisplay>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RecordedEvent {
    Text {
        text: String,
    },
    Reasoning {
        text: String,
    },
    ToolCall {
        id: String,
        name: String,
        arguments: Value,
    },
    Usage {
        input_tokens: u32,
        output_tokens: u32,
        cache_creation_input_tokens: u32,
        cache_read_input_tokens: u32,
    },
    Done {
        stop_reason: String,
    },
    Error {
        message: String,
        retryable: bool,
    },
}

impl RecordedEvent {
    pub fn from_stream_event(event: &StreamEvent) -> Option<Self> {
        match event {
            StreamEvent::TextDelta { text } => Some(Self::Text { text: text.clone() }),
            StreamEvent::ReasoningDelta { text } => Some(Self::Reasoning { text: text.clone() }),
            StreamEvent::ToolCallStart { .. } | StreamEvent::ToolCallDelta { .. } => None,
            StreamEvent::ToolCallDone {
                id,
                name,
                arguments,
            } => Some(Self::ToolCall {
                id: id.clone(),
                name: name.clone(),
                arguments: arguments.clone(),
            }),
            StreamEvent::Usage(usage) => Some(Self::Usage {
                input_tokens: usage.input_tokens,
                output_tokens: usage.output_tokens,
                cache_creation_input_tokens: usage.cache_creation_input_tokens,
                cache_read_input_tokens: usage.cache_read_input_tokens,
            }),
            StreamEvent::Done { stop_reason } => Some(Self::Done {
                stop_reason: stop_reason_key(stop_reason).to_string(),
            }),
            StreamEvent::Error { message, retryable } => Some(Self::Error {
                message: message.clone(),
                retryable: *retryable,
            }),
        }
    }

    pub fn to_stream_event(&self) -> StreamEvent {
        match self {
            Self::Text { text } => StreamEvent::TextDelta { text: text.clone() },
            Self::Reasoning { text } => StreamEvent::ReasoningDelta { text: text.clone() },
            Self::ToolCall {
                id,
                name,
                arguments,
            } => StreamEvent::ToolCallDone {
                id: id.clone(),
                name: name.clone(),
                arguments: arguments.clone(),
            },
            Self::Usage {
                input_tokens,
                output_tokens,
                cache_creation_input_tokens,
                cache_read_input_tokens,
            } => StreamEvent::Usage(TokenUsage {
                input_tokens: *input_tokens,
                output_tokens: *output_tokens,
                cache_creation_input_tokens: *cache_creation_input_tokens,
                cache_read_input_tokens: *cache_read_input_tokens,
            }),
            Self::Done { stop_reason } => StreamEvent::Done {
                stop_reason: stop_reason_from_key(stop_reason),
            },
            Self::Error { message, retryable } => StreamEvent::Error {
                message: message.clone(),
                retryable: *retryable,
            },
        }
    }
}

pub fn stop_reason_key(reason: &StopReason) -> &'static str {
    match reason {
        StopReason::EndTurn => "end_turn",
        StopReason::MaxTokens => "max_tokens",
        StopReason::StopSequence => "stop_sequence",
        StopReason::ToolUse => "tool_use",
        StopReason::ContentFilter => "content_filter",
        StopReason::PauseTurn => "pause_turn",
        StopReason::MaxTurns => "max_turns",
        StopReason::Cancelled => "cancelled",
        StopReason::Unknown => "unknown",
    }
}

pub fn stop_reason_from_key(key: &str) -> StopReason {
    match key {
        "end_turn" => StopReason::EndTurn,
        "max_tokens" => StopReason::MaxTokens,
        "stop_sequence" => StopReason::StopSequence,
        "tool_use" => StopReason::ToolUse,
        "content_filter" => StopReason::ContentFilter,
        "pause_turn" => StopReason::PauseTurn,
        "max_turns" => StopReason::MaxTurns,
        "cancelled" => StopReason::Cancelled,
        _ => StopReason::Unknown,
    }
}

struct ReplayProvider {
    name: String,
    responses: Mutex<VecDeque<RecordedResponse>>,
}

impl ReplayProvider {
    fn new(name: String, responses: Vec<RecordedResponse>) -> Self {
        Self {
            name,
            responses: Mutex::new(responses.into()),
        }
    }
}

#[async_trait::async_trait]
impl Provider for ReplayProvider {
    fn name(&self) -> &str {
        &self.name
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(Vec::new())
    }

    async fn stream_chat(&self, _request: ChatRequest) -> Result<ChatStream, ProviderError> {
        let response = self.responses.lock().unwrap().pop_front();
        let Some(response) = response else {
            return Err(ProviderError::Protocol {
                status: None,
                message: "replay fixture exhausted: no recorded provider response remains"
                    .to_string(),
            });
        };
        let events: Vec<Result<StreamEvent, ProviderError>> = response
            .events
            .iter()
            .map(|event| Ok(event.to_stream_event()))
            .collect();
        Ok(Box::pin(futures_util::stream::iter(events)))
    }
}

struct RecordingProvider {
    inner: Arc<dyn Provider>,
    name: String,
    responses: Arc<Mutex<Vec<RecordedResponse>>>,
}

#[async_trait::async_trait]
impl Provider for RecordingProvider {
    fn name(&self) -> &str {
        &self.name
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        self.inner.list_models().await
    }

    async fn stream_chat(&self, request: ChatRequest) -> Result<ChatStream, ProviderError> {
        let stream = self.inner.stream_chat(request).await?;
        let responses = self.responses.clone();
        responses.lock().unwrap().push(RecordedResponse::default());
        let mapped = stream.map(move |item| {
            if let Ok(event) = &item {
                if let Some(record) = RecordedEvent::from_stream_event(event) {
                    if let Some(last) = responses.lock().unwrap().last_mut() {
                        last.events.push(record);
                    }
                }
            }
            item
        });
        Ok(Box::pin(mapped))
    }
}

struct RecordingTool {
    inner: Arc<dyn Tool>,
    results: Arc<Mutex<Vec<RecordedToolResult>>>,
}

#[async_trait::async_trait]
impl Tool for RecordingTool {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn description(&self) -> &str {
        self.inner.description()
    }

    fn input_schema(&self) -> Value {
        self.inner.input_schema()
    }

    fn is_available(&self) -> bool {
        self.inner.is_available()
    }

    fn default_permission(&self) -> Option<Permission> {
        self.inner.default_permission()
    }

    fn source(&self) -> ToolSource {
        self.inner.source()
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let result = self.inner.execute(input.clone(), ctx).await;
        let record = match &result {
            Ok(output) => RecordedToolResult {
                name: self.inner.name().to_string(),
                input: input.clone(),
                content: output.content.clone(),
                is_error: output.is_error,
                display: Some(output.display.clone()),
            },
            Err(error) => RecordedToolResult {
                name: self.inner.name().to_string(),
                input: input.clone(),
                content: error.to_string(),
                is_error: true,
                display: None,
            },
        };
        self.results.lock().unwrap().push(record);
        result
    }
}

struct ReplayTool {
    name: String,
    description: String,
    schema: Value,
    outputs: Arc<Mutex<VecDeque<RecordedToolResult>>>,
}

#[async_trait::async_trait]
impl Tool for ReplayTool {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn input_schema(&self) -> Value {
        self.schema.clone()
    }

    async fn execute(&self, input: Value, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let mut outputs = self.outputs.lock().unwrap();
        let Some(record) = outputs.pop_front() else {
            return Err(ToolError::Other(format!(
                "replay fixture exhausted: no recorded output remains for tool {}",
                self.name
            )));
        };
        if record.input != input {
            return Err(ToolError::InvalidArgs(format!(
                "replay fixture mismatch for tool {}: recorded input {} does not match {}",
                self.name, record.input, input
            )));
        }
        let mut output = ToolOutput::new(
            record.content.clone(),
            record
                .display
                .clone()
                .unwrap_or_else(|| ToolDisplay::new(ToolKind::Other, record.name.clone())),
        );
        output.is_error = record.is_error;
        Ok(output)
    }
}

pub struct Recorder {
    provider: String,
    model: String,
    prompt: String,
    responses: Arc<Mutex<Vec<RecordedResponse>>>,
    tools: Arc<Mutex<Vec<RecordedToolResult>>>,
}

impl Recorder {
    pub fn new(
        provider: impl Into<String>,
        model: impl Into<String>,
        prompt: impl Into<String>,
    ) -> Self {
        Self {
            provider: provider.into(),
            model: model.into(),
            prompt: prompt.into(),
            responses: Arc::new(Mutex::new(Vec::new())),
            tools: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn provider(&self, inner: Arc<dyn Provider>) -> Arc<dyn Provider> {
        Arc::new(RecordingProvider {
            name: self.provider.clone(),
            inner,
            responses: self.responses.clone(),
        })
    }

    pub fn tool(&self, inner: Arc<dyn Tool>) -> Arc<dyn Tool> {
        Arc::new(RecordingTool {
            inner,
            results: self.tools.clone(),
        })
    }

    pub fn snapshot(&self) -> SessionFixture {
        SessionFixture {
            version: FIXTURE_VERSION,
            provider: self.provider.clone(),
            model: self.model.clone(),
            prompt: self.prompt.clone(),
            responses: self.responses.lock().unwrap().clone(),
            tools: self.tools.lock().unwrap().clone(),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        self.snapshot().save(path)
    }
}

pub struct ReplayOutcome {
    pub events: Vec<AgentEvent>,
    pub transcript: String,
    pub text: String,
}

impl ReplayOutcome {
    pub fn to_json(&self) -> Value {
        serde_json::json!({
            "text": self.text,
            "transcript": self.transcript,
            "events": self.events,
        })
    }
}

pub fn render_transcript(events: &[AgentEvent]) -> String {
    let mut out = String::new();
    for event in events {
        let line = serde_json::to_string(event).unwrap_or_default();
        out.push_str(&line);
        out.push('\n');
    }
    out
}

pub fn transcript_text(events: &[AgentEvent]) -> String {
    let mut out = String::new();
    for event in events {
        match event {
            AgentEvent::TextDelta { text } => out.push_str(text),
            AgentEvent::ToolOutput { content, .. } => {
                out.push_str(content);
                out.push('\n');
            }
            _ => {}
        }
    }
    out
}

pub fn replay_tools(fixture: &SessionFixture) -> Vec<Arc<dyn Tool>> {
    let mut order: Vec<String> = Vec::new();
    let mut queues: std::collections::BTreeMap<String, Arc<Mutex<VecDeque<RecordedToolResult>>>> =
        std::collections::BTreeMap::new();
    for record in &fixture.tools {
        if !order.contains(&record.name) {
            order.push(record.name.clone());
        }
        let queue = queues
            .entry(record.name.clone())
            .or_insert_with(|| Arc::new(Mutex::new(VecDeque::new())));
        queue.lock().unwrap().push_back(record.clone());
    }
    order
        .into_iter()
        .map(|name| {
            let outputs = queues.remove(&name).unwrap_or_default();
            Arc::new(ReplayTool {
                description: format!("replayed output for {name}"),
                schema: serde_json::json!({"type": "object"}),
                name,
                outputs,
            }) as Arc<dyn Tool>
        })
        .collect()
}

pub fn replay_provider(fixture: &SessionFixture) -> Arc<dyn Provider> {
    Arc::new(ReplayProvider::new(
        fixture.provider.clone(),
        fixture.responses.clone(),
    ))
}

pub fn replay_loop(
    fixture: &SessionFixture,
    cwd: &Path,
    provider: Arc<dyn Provider>,
    tools: Vec<Arc<dyn Tool>>,
) -> AgentLoop {
    let mut registry =
        ToolRegistry::with_sandbox(Arc::new(tipple_sandbox::Sandbox::new(cwd.to_path_buf())));
    registry.set_default_permission(Permission::Allow);
    for tool in tools {
        let name = tool.name().to_string();
        registry.register(tool);
        registry.set_permission(name.clone(), Permission::Allow);
    }
    let config = LoopConfig::new(fixture.model.clone());
    AgentLoop::new(provider, Arc::new(registry), config, cwd)
}

pub async fn replay_fixture(
    fixture: &SessionFixture,
    cwd: &Path,
    prompt: Option<&str>,
) -> Result<ReplayOutcome, String> {
    let prompt = prompt.unwrap_or(fixture.prompt.as_str());
    let provider = replay_provider(fixture);
    let tools = replay_tools(fixture);
    let agent = replay_loop(fixture, cwd, provider, tools);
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
    let transcript = render_transcript(&events);
    let text = transcript_text(&events);
    Ok(ReplayOutcome {
        events,
        transcript,
        text,
    })
}

pub fn default_cwd() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static DIRS: AtomicUsize = AtomicUsize::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = DIRS.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir()
                .join(format!("tipple-replay-{label}-{}-{id}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn stop_reason_keys_round_trip_and_default_to_unknown() {
        let reasons = [
            StopReason::EndTurn,
            StopReason::MaxTokens,
            StopReason::StopSequence,
            StopReason::ToolUse,
            StopReason::ContentFilter,
            StopReason::PauseTurn,
            StopReason::MaxTurns,
            StopReason::Cancelled,
            StopReason::Unknown,
        ];
        for reason in reasons {
            let key = stop_reason_key(&reason);
            assert_eq!(stop_reason_from_key(key), reason);
        }
        assert_eq!(stop_reason_from_key("something_else"), StopReason::Unknown);
        assert_eq!(stop_reason_key(&StopReason::EndTurn), "end_turn");
        assert_eq!(stop_reason_key(&StopReason::Cancelled), "cancelled");
    }

    #[test]
    fn recorded_events_round_trip_stream_events() {
        let cases = vec![
            StreamEvent::TextDelta {
                text: "hello".to_string(),
            },
            StreamEvent::ReasoningDelta {
                text: "thinking".to_string(),
            },
            StreamEvent::ToolCallDone {
                id: "call_1".to_string(),
                name: "shell".to_string(),
                arguments: json!({"command": "ls"}),
            },
            StreamEvent::Usage(TokenUsage {
                input_tokens: 10,
                output_tokens: 5,
                cache_creation_input_tokens: 2,
                cache_read_input_tokens: 1,
            }),
            StreamEvent::Done {
                stop_reason: StopReason::ToolUse,
            },
            StreamEvent::Error {
                message: "boom".to_string(),
                retryable: true,
            },
        ];
        for event in cases {
            let recorded = RecordedEvent::from_stream_event(&event).unwrap();
            assert_eq!(recorded.to_stream_event(), event);
        }
        assert!(
            RecordedEvent::from_stream_event(&StreamEvent::ToolCallStart {
                id: "call_1".to_string(),
                name: "shell".to_string(),
            })
            .is_none()
        );
        assert!(
            RecordedEvent::from_stream_event(&StreamEvent::ToolCallDelta {
                id: "call_1".to_string(),
                arguments_delta: "{}".to_string(),
            })
            .is_none()
        );
    }

    #[test]
    fn recorded_events_serialize_with_tagged_type_names() {
        let text = RecordedEvent::Text {
            text: "hi".to_string(),
        };
        let encoded = serde_json::to_value(&text).unwrap();
        assert_eq!(encoded["type"], "text");
        assert_eq!(encoded["text"], "hi");
        let usage = RecordedEvent::Usage {
            input_tokens: 1,
            output_tokens: 2,
            cache_creation_input_tokens: 3,
            cache_read_input_tokens: 4,
        };
        assert_eq!(serde_json::to_value(&usage).unwrap()["type"], "usage");
        let done = RecordedEvent::Done {
            stop_reason: "end_turn".to_string(),
        };
        let decoded: RecordedEvent =
            serde_json::from_value(serde_json::to_value(&done).unwrap()).unwrap();
        assert_eq!(decoded, done);
    }

    #[test]
    fn fixture_saves_loads_and_validates_format() {
        let dir = TempDir::new("fixture");
        let path = dir.path.join("recording.json");
        let mut fixture = SessionFixture::new("openai", "gpt-5", "do the thing");
        fixture.responses.push(RecordedResponse {
            events: vec![
                RecordedEvent::Text {
                    text: "done".to_string(),
                },
                RecordedEvent::Done {
                    stop_reason: "end_turn".to_string(),
                },
            ],
        });
        fixture.tools.push(RecordedToolResult {
            name: "shell".to_string(),
            input: json!({"command": "ls"}),
            content: "a.txt".to_string(),
            is_error: false,
            display: None,
        });
        fixture.save(&path).unwrap();
        let loaded = SessionFixture::load(&path).unwrap();
        assert_eq!(loaded, fixture);
        assert_eq!(loaded.version, FIXTURE_VERSION);
        assert!(loaded.tools[0].display.is_none());

        let bad_version = dir.path.join("bad-version.json");
        fs::write(
            &bad_version,
            r#"{"version":99,"provider":"p","model":"m","prompt":"x","responses":[],"tools":[]}"#,
        )
        .unwrap();
        let error = SessionFixture::load(&bad_version).unwrap_err();
        assert!(error.contains("unsupported fixture version 99"), "{error}");

        let broken = dir.path.join("broken.json");
        fs::write(&broken, "{not json").unwrap();
        let error = SessionFixture::load(&broken).unwrap_err();
        assert!(error.contains("failed to parse fixture"), "{error}");

        let missing = dir.path.join("missing.json");
        let error = SessionFixture::load(&missing).unwrap_err();
        assert!(error.contains("failed to read fixture"), "{error}");
    }

    #[test]
    fn recorded_tool_results_fill_missing_display_from_json() {
        let record: RecordedToolResult = serde_json::from_value(json!({
            "name": "shell",
            "input": {"command": "ls"},
            "content": "out",
            "is_error": true
        }))
        .unwrap();
        assert_eq!(record.name, "shell");
        assert!(record.is_error);
        assert!(record.display.is_none());
    }

    #[test]
    fn recorder_snapshot_starts_empty_and_saves() {
        let dir = TempDir::new("recorder");
        let recorder = Recorder::new("anthropic", "claude", "explain this");
        let snapshot = recorder.snapshot();
        assert_eq!(snapshot.provider, "anthropic");
        assert_eq!(snapshot.model, "claude");
        assert_eq!(snapshot.prompt, "explain this");
        assert_eq!(snapshot.version, FIXTURE_VERSION);
        assert!(snapshot.responses.is_empty());
        assert!(snapshot.tools.is_empty());
        let path = dir.path.join("snapshot.json");
        recorder.save(&path).unwrap();
        let loaded = SessionFixture::load(&path).unwrap();
        assert_eq!(loaded, snapshot);
    }

    #[tokio::test]
    async fn replay_provider_streams_recorded_events_then_exhausts() {
        let mut fixture = SessionFixture::new("replay", "m", "hi");
        fixture.responses.push(RecordedResponse {
            events: vec![
                RecordedEvent::Text {
                    text: "hello".to_string(),
                },
                RecordedEvent::Done {
                    stop_reason: "end_turn".to_string(),
                },
            ],
        });
        let provider = replay_provider(&fixture);
        assert_eq!(provider.name(), "replay");
        assert!(provider.list_models().await.unwrap().is_empty());
        let mut stream = provider.stream_chat(ChatRequest::default()).await.unwrap();
        let mut events = Vec::new();
        while let Some(item) = stream.next().await {
            events.push(item.unwrap());
        }
        assert_eq!(
            events,
            vec![
                StreamEvent::TextDelta {
                    text: "hello".to_string()
                },
                StreamEvent::Done {
                    stop_reason: StopReason::EndTurn
                }
            ]
        );
        let error = provider
            .stream_chat(ChatRequest::default())
            .await
            .err()
            .unwrap();
        match error {
            ProviderError::Protocol { message, .. } => {
                assert!(message.contains("replay fixture exhausted"), "{message}");
            }
            other => panic!("expected protocol error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn replay_tools_serve_recorded_outputs_and_reject_mismatches() {
        let mut fixture = SessionFixture::new("replay", "m", "prompt");
        fixture.tools.push(RecordedToolResult {
            name: "shell".to_string(),
            input: json!({"command": "ls"}),
            content: "a.txt".to_string(),
            is_error: false,
            display: None,
        });
        fixture.tools.push(RecordedToolResult {
            name: "shell".to_string(),
            input: json!({"command": "pwd"}),
            content: "denied".to_string(),
            is_error: true,
            display: Some(ToolDisplay::new(ToolKind::Shell, "Shell").with_preview("pwd")),
        });
        fixture.tools.push(RecordedToolResult {
            name: "shell".to_string(),
            input: json!({"command": "rm"}),
            content: "danger".to_string(),
            is_error: false,
            display: None,
        });
        let tools = replay_tools(&fixture);
        assert_eq!(tools.len(), 1);
        let tool = &tools[0];
        assert_eq!(tool.name(), "shell");
        assert!(tool.description().contains("replayed output for shell"));
        assert_eq!(tool.input_schema(), json!({"type": "object"}));
        assert_eq!(tool.source(), ToolSource::Builtin);
        let ctx = ToolContext::new(std::env::temp_dir());
        let first = tool.execute(json!({"command": "ls"}), &ctx).await.unwrap();
        assert_eq!(first.content, "a.txt");
        assert!(!first.is_error);
        assert_eq!(first.display.kind, ToolKind::Other);
        let second = tool.execute(json!({"command": "pwd"}), &ctx).await.unwrap();
        assert_eq!(second.content, "denied");
        assert!(second.is_error);
        assert_eq!(second.display.kind, ToolKind::Shell);
        assert_eq!(second.display.preview.as_deref(), Some("pwd"));
        let mismatch = tool
            .execute(json!({"command": "whoami"}), &ctx)
            .await
            .unwrap_err();
        assert!(
            matches!(mismatch, ToolError::InvalidArgs(_)),
            "{mismatch:?}"
        );
        let exhausted = tool
            .execute(json!({"command": "rm"}), &ctx)
            .await
            .unwrap_err();
        assert!(matches!(exhausted, ToolError::Other(_)), "{exhausted:?}");
    }

    #[test]
    fn render_transcript_and_text_follow_events() {
        let events = vec![
            AgentEvent::TextDelta {
                text: "hello ".to_string(),
            },
            AgentEvent::ToolOutput {
                id: "call_1".to_string(),
                name: "shell".to_string(),
                content: "out".to_string(),
                is_error: false,
                display: ToolDisplay::new(ToolKind::Shell, "Shell"),
            },
            AgentEvent::TurnStarted {
                turn: 1,
                session_id: None,
            },
            AgentEvent::TextDelta {
                text: "world".to_string(),
            },
        ];
        let transcript = render_transcript(&events);
        assert_eq!(transcript.lines().count(), 4);
        for line in transcript.lines() {
            let parsed: Value = serde_json::from_str(line).unwrap();
            assert!(parsed.is_object());
        }
        assert!(transcript.ends_with('\n'));
        let text = transcript_text(&events);
        assert_eq!(text, "hello out\nworld");
    }

    #[tokio::test]
    async fn replay_fixture_runs_a_recorded_text_turn_end_to_end() {
        let dir = TempDir::new("run");
        let mut fixture = SessionFixture::new("replay", "fake-model", "hello there");
        fixture.responses.push(RecordedResponse {
            events: vec![
                RecordedEvent::Text {
                    text: "hi back".to_string(),
                },
                RecordedEvent::Done {
                    stop_reason: "end_turn".to_string(),
                },
            ],
        });
        let outcome = replay_fixture(&fixture, &dir.path, None).await.unwrap();
        assert_eq!(outcome.text, "hi back");
        assert!(!outcome.transcript.is_empty());
        let json = outcome.to_json();
        assert_eq!(json["text"], "hi back");
        assert!(json["events"].is_array());
        let overridden = replay_fixture(&fixture, &dir.path, Some("other"))
            .await
            .unwrap();
        assert_eq!(overridden.text, "hi back");
    }

    #[test]
    fn default_cwd_matches_the_process_directory() {
        assert_eq!(
            default_cwd(),
            std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
        );
    }
}
