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
    pub stop_reason: StopReason,
}

impl ReplayOutcome {
    pub fn failed(&self) -> bool {
        self.stop_reason == StopReason::Unknown
    }

    pub fn to_json(&self) -> Value {
        serde_json::json!({
            "text": self.text,
            "transcript": self.transcript,
            "events": self.events,
            "stop_reason": stop_reason_key(&self.stop_reason),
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
    let mut text_start = 0usize;
    for event in events {
        match event {
            AgentEvent::TextDelta { text } => out.push_str(text),
            AgentEvent::StreamReset { text, .. } => {
                out.truncate(text_start);
                out.push_str(text);
            }
            AgentEvent::ToolOutput { content, .. } => {
                out.push_str(content);
                out.push('\n');
                text_start = out.len();
            }
            AgentEvent::Error { message } => {
                out.push_str(&format!("error: {message}\n"));
                text_start = out.len();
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
    let outcome = agent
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
        stop_reason: outcome.stop_reason,
    })
}

pub fn default_cwd() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn usage() -> TokenUsage {
        TokenUsage {
            input_tokens: 12,
            output_tokens: 3,
            cache_creation_input_tokens: 1,
            cache_read_input_tokens: 2,
        }
    }

    #[test]
    fn recorded_events_round_trip_through_stream_events() {
        let events = vec![
            StreamEvent::TextDelta {
                text: "hello".to_string(),
            },
            StreamEvent::ReasoningDelta {
                text: "thinking".to_string(),
            },
            StreamEvent::ToolCallDone {
                id: "call-1".to_string(),
                name: "read".to_string(),
                arguments: json!({"path": "src/lib.rs"}),
            },
            StreamEvent::Usage(usage()),
            StreamEvent::Done {
                stop_reason: StopReason::MaxTokens,
            },
            StreamEvent::Error {
                message: "boom".to_string(),
                retryable: true,
            },
        ];
        for event in events {
            let recorded = RecordedEvent::from_stream_event(&event).expect("recorded");
            assert_eq!(recorded.to_stream_event(), event);
        }
        assert!(
            RecordedEvent::from_stream_event(&StreamEvent::ToolCallStart {
                id: "call-1".to_string(),
                name: "read".to_string(),
            })
            .is_none()
        );
        assert!(
            RecordedEvent::from_stream_event(&StreamEvent::ToolCallDelta {
                id: "call-1".to_string(),
                arguments_delta: "{}".to_string(),
            })
            .is_none()
        );
    }

    #[test]
    fn stop_reason_keys_round_trip_and_fall_back_to_unknown() {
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
        assert_eq!(stop_reason_key(&StopReason::Unknown), "unknown");
        assert_eq!(stop_reason_from_key("not-a-reason"), StopReason::Unknown);
        assert_eq!(stop_reason_from_key(""), StopReason::Unknown);
    }

    #[test]
    fn replay_outcome_json_uses_canonical_stop_reason_keys() {
        let outcome = ReplayOutcome {
            events: Vec::new(),
            transcript: String::new(),
            text: String::new(),
            stop_reason: StopReason::EndTurn,
        };
        assert_eq!(outcome.to_json()["stop_reason"], json!("end_turn"));
        let max = ReplayOutcome {
            stop_reason: StopReason::MaxTokens,
            ..outcome
        };
        assert_eq!(max.to_json()["stop_reason"], json!("max_tokens"));
    }

    #[test]
    fn transcript_text_reports_error_events() {
        let events = vec![
            AgentEvent::TextDelta {
                text: "partial ".to_string(),
            },
            AgentEvent::Error {
                message: "replay fixture exhausted: no recorded provider response remains"
                    .to_string(),
            },
            AgentEvent::ToolOutput {
                id: "call_1".to_string(),
                name: "glob".to_string(),
                content: "alpha.txt".to_string(),
                is_error: false,
                display: ToolDisplay::new(ToolKind::Glob, "glob"),
            },
        ];
        let text = transcript_text(&events);
        assert!(
            text.starts_with("partial error: replay fixture exhausted"),
            "{text}"
        );
        assert!(text.ends_with("alpha.txt\n"), "{text}");
    }

    #[test]
    fn fixtures_use_tagged_events_and_reject_other_versions() {
        let recorded = RecordedEvent::Text {
            text: "hi".to_string(),
        };
        let value = serde_json::to_value(&recorded).unwrap();
        assert_eq!(value, json!({"type": "text", "text": "hi"}));
        let parsed: RecordedEvent =
            serde_json::from_value(json!({"type": "done", "stop_reason": "end_turn"})).unwrap();
        assert_eq!(
            parsed,
            RecordedEvent::Done {
                stop_reason: "end_turn".to_string()
            }
        );

        let dir = std::env::temp_dir().join(format!("tipple-replay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("fixture.json");
        let mut fixture = SessionFixture::new("mock", "mock-1", "hello");
        fixture.responses.push(RecordedResponse {
            events: vec![recorded],
        });
        fixture.tools.push(RecordedToolResult {
            name: "echo".to_string(),
            input: json!({}),
            content: "echoed".to_string(),
            is_error: false,
            display: None,
        });
        fixture.save(&path).unwrap();
        let loaded = SessionFixture::load(&path).unwrap();
        assert_eq!(loaded, fixture);
        assert_eq!(loaded.version, FIXTURE_VERSION);

        let mut future = loaded.clone();
        future.version = FIXTURE_VERSION + 1;
        future.save(&path).unwrap();
        let error = SessionFixture::load(&path).unwrap_err();
        assert!(error.contains("unsupported fixture version"));
        assert!(SessionFixture::load(&dir.join("missing.json"))
            .unwrap_err()
            .contains("failed to read fixture"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
