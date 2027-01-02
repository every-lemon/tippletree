use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use crate::catalog::model_with_fallback;
use crate::provider::{
    parse_error_payload, sse_response_stream, ChatStream, Provider, StreamDecoder,
};
use crate::sse::SseEvent;
use crate::types::{
    ChatRequest, Content, ModelInfo, ProviderError, ProviderProbe, Role, StopReason, StreamEvent,
    TokenUsage,
};

pub const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";
pub const ANTHROPIC_VERSION: &str = "2023-06-01";
pub const DEFAULT_MAX_TOKENS: u32 = 4096;

#[derive(Debug, Clone)]
pub struct AnthropicProvider {
    name: String,
    api_key: String,
    base_url: String,
    prompt_cache: bool,
    client: reqwest::Client,
}

impl AnthropicProvider {
    pub fn new(api_key: impl Into<String>) -> Self {
        Self::with_base_url(api_key, None)
    }

    pub fn with_base_url(api_key: impl Into<String>, base_url: Option<String>) -> Self {
        let base_url = base_url
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_string())
            .trim_end_matches('/')
            .to_string();
        Self {
            name: "anthropic".to_string(),
            api_key: api_key.into(),
            base_url,
            prompt_cache: true,
            client: reqwest::Client::new(),
        }
    }

    pub fn with_prompt_cache(mut self, prompt_cache: bool) -> Self {
        self.prompt_cache = prompt_cache;
        self
    }

    pub fn endpoint(&self) -> String {
        format!("{}/v1/messages", self.base_url)
    }

    pub fn models_endpoint(&self) -> String {
        format!("{}/v1/models", self.base_url)
    }
}

fn convert_content(block: &Content) -> Value {
    match block {
        Content::Text { text } => json!({"type": "text", "text": text}),
        Content::Thinking {
            thinking,
            signature,
        } => {
            let mut value = json!({"type": "thinking", "thinking": thinking});
            if let Some(signature) = signature {
                if let Some(map) = value.as_object_mut() {
                    map.insert("signature".to_string(), Value::String(signature.clone()));
                }
            }
            value
        }
        Content::ToolUse { id, name, input } => {
            json!({"type": "tool_use", "id": id, "name": name, "input": input})
        }
        Content::ToolResult {
            tool_use_id,
            content,
            is_error,
        } => json!({
            "type": "tool_result",
            "tool_use_id": tool_use_id,
            "content": content,
            "is_error": is_error,
        }),
        Content::Image(image) => json!({
            "type": "image",
            "source": {
                "type": "base64",
                "media_type": image.media_type,
                "data": image.base64().unwrap_or_default(),
            }
        }),
    }
}

fn convert_messages(request: &ChatRequest) -> (Option<String>, Vec<Value>) {
    let mut system_parts: Vec<String> = Vec::new();
    if let Some(system) = &request.system {
        if !system.trim().is_empty() {
            system_parts.push(system.clone());
        }
    }
    let mut messages: Vec<(String, Vec<Value>)> = Vec::new();
    for message in &request.messages {
        let role = match message.role {
            Role::System => {
                let text = message.text();
                if !text.is_empty() {
                    system_parts.push(text);
                }
                continue;
            }
            Role::User | Role::Tool => "user",
            Role::Assistant => "assistant",
        };
        let blocks: Vec<Value> = message.content.iter().map(convert_content).collect();
        if blocks.is_empty() {
            continue;
        }
        if let Some((last_role, last_blocks)) = messages.last_mut() {
            if last_role == role {
                last_blocks.extend(blocks);
                continue;
            }
        }
        messages.push((role.to_string(), blocks));
    }
    let system = if system_parts.is_empty() {
        None
    } else {
        Some(system_parts.join("\n\n"))
    };
    let converted = messages
        .into_iter()
        .map(|(role, blocks)| json!({"role": role, "content": blocks}))
        .collect();
    (system, converted)
}

pub fn build_request_body(request: &ChatRequest) -> Value {
    build_request_body_with_cache(request, true)
}

pub fn build_request_body_with_cache(request: &ChatRequest, prompt_cache: bool) -> Value {
    let (system, mut messages) = convert_messages(request);
    let mut body = Map::new();
    body.insert("model".to_string(), Value::String(request.model.clone()));
    body.insert(
        "max_tokens".to_string(),
        json!(request.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS)),
    );
    body.insert("stream".to_string(), Value::Bool(true));
    if prompt_cache {
        mark_last_message(&mut messages);
    }
    body.insert("messages".to_string(), Value::Array(messages));
    if let Some(system) = system {
        if prompt_cache {
            body.insert(
                "system".to_string(),
                json!([{"type": "text", "text": system, "cache_control": {"type": "ephemeral"}}]),
            );
        } else {
            body.insert("system".to_string(), Value::String(system));
        }
    }
    if !request.tools.is_empty() {
        let mut tools: Vec<Value> = request
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "name": tool.name,
                    "description": tool.description,
                    "input_schema": tool.input_schema,
                })
            })
            .collect();
        if prompt_cache {
            if let Some(last) = tools.last_mut().and_then(Value::as_object_mut) {
                last.insert("cache_control".to_string(), json!({"type": "ephemeral"}));
            }
        }
        body.insert("tools".to_string(), Value::Array(tools));
    }
    if let Some(temperature) = request.temperature {
        body.insert("temperature".to_string(), json!(temperature));
    }
    if !request.stop_sequences.is_empty() {
        body.insert("stop_sequences".to_string(), json!(request.stop_sequences));
    }
    if let Some(budget) = request.thinking_budget_tokens {
        body.insert(
            "thinking".to_string(),
            json!({"type": "enabled", "budget_tokens": budget}),
        );
    }
    Value::Object(body)
}

fn mark_last_message(messages: &mut [Value]) {
    if let Some(message) = messages.last_mut() {
        if let Some(blocks) = message.get_mut("content").and_then(Value::as_array_mut) {
            if let Some(block) = blocks.last_mut().and_then(Value::as_object_mut) {
                block.insert("cache_control".to_string(), json!({"type": "ephemeral"}));
            }
        }
    }
}

fn parse_stop_reason(reason: &str) -> StopReason {
    match reason {
        "end_turn" => StopReason::EndTurn,
        "max_tokens" => StopReason::MaxTokens,
        "stop_sequence" => StopReason::StopSequence,
        "tool_use" => StopReason::ToolUse,
        "pause_turn" => StopReason::PauseTurn,
        "refusal" => StopReason::ContentFilter,
        _ => StopReason::Unknown,
    }
}

#[derive(Debug, Clone, Default)]
struct ToolAccum {
    id: String,
    name: String,
    input_json: String,
}

#[derive(Debug, Default)]
pub struct AnthropicDecoder {
    tool_calls: BTreeMap<usize, ToolAccum>,
    usage: TokenUsage,
    stop_reason: Option<StopReason>,
    done_sent: bool,
    error_sent: bool,
}

impl AnthropicDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    fn absorb_usage(&mut self, usage: &Value) -> TokenUsage {
        if let Some(value) = usage.get("input_tokens").and_then(Value::as_u64) {
            self.usage.input_tokens = value as u32;
        }
        if let Some(value) = usage.get("output_tokens").and_then(Value::as_u64) {
            self.usage.output_tokens = value as u32;
        }
        if let Some(value) = usage
            .get("cache_creation_input_tokens")
            .and_then(Value::as_u64)
        {
            self.usage.cache_creation_input_tokens = value as u32;
        }
        if let Some(value) = usage.get("cache_read_input_tokens").and_then(Value::as_u64) {
            self.usage.cache_read_input_tokens = value as u32;
        }
        self.usage.clone()
    }

    fn emit_done(&mut self, out: &mut Vec<Result<StreamEvent, ProviderError>>) {
        if self.done_sent {
            return;
        }
        self.done_sent = true;
        out.push(Ok(StreamEvent::Done {
            stop_reason: self.stop_reason.clone().unwrap_or(StopReason::EndTurn),
        }));
    }
}

impl StreamDecoder for AnthropicDecoder {
    fn decode(&mut self, event: &SseEvent) -> Vec<Result<StreamEvent, ProviderError>> {
        let mut out = Vec::new();
        let data = event.data.trim();
        if data.is_empty() {
            return out;
        }
        let payload: Value = match serde_json::from_str(data) {
            Ok(value) => value,
            Err(err) => {
                return vec![Err(ProviderError::Parse(format!(
                    "anthropic event json: {err}"
                )))];
            }
        };
        let kind = payload
            .get("type")
            .and_then(Value::as_str)
            .or(event.event.as_deref())
            .unwrap_or("");
        match kind {
            "message_start" => {
                if let Some(usage) = payload.pointer("/message/usage") {
                    let merged = self.absorb_usage(usage);
                    out.push(Ok(StreamEvent::Usage(merged)));
                }
            }
            "content_block_start" => {
                let index = payload.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                let block = payload.get("content_block");
                let block_type = block
                    .and_then(|value| value.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                match block_type {
                    "text" => {
                        if let Some(text) = block
                            .and_then(|value| value.get("text"))
                            .and_then(Value::as_str)
                        {
                            if !text.is_empty() {
                                out.push(Ok(StreamEvent::TextDelta {
                                    text: text.to_string(),
                                }));
                            }
                        }
                    }
                    "thinking" => {
                        if let Some(text) = block
                            .and_then(|value| value.get("thinking"))
                            .and_then(Value::as_str)
                        {
                            if !text.is_empty() {
                                out.push(Ok(StreamEvent::ReasoningDelta {
                                    text: text.to_string(),
                                }));
                            }
                        }
                    }
                    "tool_use" => {
                        let id = block
                            .and_then(|value| value.get("id"))
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        let name = block
                            .and_then(|value| value.get("name"))
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        self.tool_calls.insert(
                            index,
                            ToolAccum {
                                id: id.clone(),
                                name: name.clone(),
                                input_json: String::new(),
                            },
                        );
                        out.push(Ok(StreamEvent::ToolCallStart { id, name }));
                    }
                    _ => {}
                }
            }
            "content_block_delta" => {
                let index = payload.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                let delta = payload.get("delta");
                let delta_type = delta
                    .and_then(|value| value.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                match delta_type {
                    "text_delta" => {
                        if let Some(text) = delta
                            .and_then(|value| value.get("text"))
                            .and_then(Value::as_str)
                        {
                            out.push(Ok(StreamEvent::TextDelta {
                                text: text.to_string(),
                            }));
                        }
                    }
                    "thinking_delta" => {
                        if let Some(text) = delta
                            .and_then(|value| value.get("thinking"))
                            .and_then(Value::as_str)
                        {
                            out.push(Ok(StreamEvent::ReasoningDelta {
                                text: text.to_string(),
                            }));
                        }
                    }
                    "input_json_delta" => {
                        if let Some(partial) = delta
                            .and_then(|value| value.get("partial_json"))
                            .and_then(Value::as_str)
                        {
                            if let Some(accumulator) = self.tool_calls.get_mut(&index) {
                                accumulator.input_json.push_str(partial);
                                out.push(Ok(StreamEvent::ToolCallDelta {
                                    id: accumulator.id.clone(),
                                    arguments_delta: partial.to_string(),
                                }));
                            }
                        }
                    }
                    _ => {}
                }
            }
            "content_block_stop" => {
                let index = payload.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                if let Some(accumulator) = self.tool_calls.remove(&index) {
                    let arguments = if accumulator.input_json.trim().is_empty() {
                        json!({})
                    } else {
                        match serde_json::from_str(&accumulator.input_json) {
                            Ok(value) => value,
                            Err(err) => {
                                return vec![Err(ProviderError::Parse(format!(
                                    "anthropic tool input json: {err}"
                                )))];
                            }
                        }
                    };
                    out.push(Ok(StreamEvent::ToolCallDone {
                        id: accumulator.id,
                        name: accumulator.name,
                        arguments,
                    }));
                }
            }
            "message_delta" => {
                if let Some(reason) = payload
                    .pointer("/delta/stop_reason")
                    .and_then(Value::as_str)
                {
                    self.stop_reason = Some(parse_stop_reason(reason));
                }
                if let Some(usage) = payload.get("usage") {
                    let merged = self.absorb_usage(usage);
                    out.push(Ok(StreamEvent::Usage(merged)));
                }
            }
            "message_stop" => {
                self.emit_done(&mut out);
            }
            "error" => {
                let error = payload.get("error").unwrap_or(&payload);
                let (message, retryable) = parse_error_payload(error, "unknown anthropic error");
                self.error_sent = true;
                out.push(Ok(StreamEvent::Error { message, retryable }));
            }
            "ping" => {}
            _ => {}
        }
        out
    }

    fn finish(&mut self) -> Vec<Result<StreamEvent, ProviderError>> {
        let mut out = Vec::new();
        if self.error_sent {
            return out;
        }
        let calls = std::mem::take(&mut self.tool_calls);
        for (_, accumulator) in calls {
            let arguments = if accumulator.input_json.trim().is_empty() {
                json!({})
            } else {
                match serde_json::from_str(&accumulator.input_json) {
                    Ok(value) => value,
                    Err(err) => {
                        out.push(Err(ProviderError::Parse(format!(
                            "anthropic tool input json: {err}"
                        ))));
                        continue;
                    }
                }
            };
            out.push(Ok(StreamEvent::ToolCallDone {
                id: accumulator.id,
                name: accumulator.name,
                arguments,
            }));
        }
        self.emit_done(&mut out);
        out
    }
}

#[async_trait::async_trait]
impl Provider for AnthropicProvider {
    fn name(&self) -> &str {
        &self.name
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        self.probe().await.map(|probe| probe.models)
    }

    async fn probe(&self) -> Result<ProviderProbe, ProviderError> {
        let response = self
            .client
            .get(self.models_endpoint())
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", ANTHROPIC_VERSION)
            .send()
            .await
            .map_err(|err| ProviderError::Network(err.to_string()))?;
        let quota = crate::provider::quota_from_headers(response.headers(), "anthropic-ratelimit-");
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok())
                .map(str::to_string);
            let body = response.text().await.unwrap_or_default();
            return Err(crate::provider::status_error(
                status,
                body,
                retry_after.as_deref(),
            ));
        }
        let payload: Value = response
            .json()
            .await
            .map_err(|err| ProviderError::Parse(err.to_string()))?;
        let mut models = Vec::new();
        if let Some(items) = payload.get("data").and_then(Value::as_array) {
            for item in items {
                if let Some(id) = item.get("id").and_then(Value::as_str) {
                    models.push(model_with_fallback(&self.name, id));
                }
            }
        }
        Ok(ProviderProbe { models, quota })
    }

    async fn stream_chat(&self, request: ChatRequest) -> Result<ChatStream, ProviderError> {
        let body = build_request_body_with_cache(&request, self.prompt_cache);
        let response = self
            .client
            .post(self.endpoint())
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", ANTHROPIC_VERSION)
            .header("content-type", "application/json")
            .json(&body)
            .send()
            .await
            .map_err(|err| ProviderError::Network(err.to_string()))?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok())
                .map(str::to_string);
            let body = response.text().await.unwrap_or_default();
            return Err(crate::provider::status_error(
                status,
                body,
                retry_after.as_deref(),
            ));
        }
        Ok(sse_response_stream(
            response.bytes_stream(),
            AnthropicDecoder::new(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Message, ToolDef};

    fn collect(
        decoder: &mut AnthropicDecoder,
        events: &[&str],
    ) -> Vec<Result<StreamEvent, ProviderError>> {
        let mut out = Vec::new();
        for data in events {
            out.extend(decoder.decode(&SseEvent {
                event: None,
                data: (*data).to_string(),
            }));
        }
        out
    }

    #[test]
    fn builds_request_body_with_system_tools_and_thinking() {
        let request = ChatRequest {
            model: "claude-sonnet-4-5".to_string(),
            messages: vec![
                Message::user("hello"),
                Message::new(
                    Role::Assistant,
                    vec![Content::tool_use("toolu_1", "shell", json!({"cmd": "ls"}))],
                ),
                Message::new(
                    Role::Tool,
                    vec![Content::tool_result("toolu_1", "ok", false)],
                ),
            ],
            system: Some("be brief".to_string()),
            tools: vec![ToolDef {
                name: "shell".to_string(),
                description: "run a command".to_string(),
                input_schema: json!({"type": "object"}),
            }],
            max_tokens: Some(512),
            temperature: Some(0.2),
            stop_sequences: vec!["STOP".to_string()],
            thinking_budget_tokens: Some(1024),
        };
        let body = build_request_body(&request);
        assert_eq!(body["model"], "claude-sonnet-4-5");
        assert_eq!(body["max_tokens"], 512);
        assert_eq!(body["stream"], true);
        assert_eq!(body["system"][0]["type"], "text");
        assert_eq!(body["system"][0]["text"], "be brief");
        assert_eq!(body["system"][0]["cache_control"]["type"], "ephemeral");
        assert_eq!(body["messages"][0]["role"], "user");
        assert_eq!(body["messages"][1]["content"][0]["type"], "tool_use");
        assert_eq!(body["messages"][2]["content"][0]["type"], "tool_result");
        assert_eq!(
            body["messages"][2]["content"][0]["cache_control"]["type"],
            "ephemeral"
        );
        assert_eq!(body["tools"][0]["input_schema"]["type"], "object");
        assert_eq!(body["tools"][0]["cache_control"]["type"], "ephemeral");
        assert_eq!(body["thinking"]["budget_tokens"], 1024);
        assert_eq!(body["stop_sequences"][0], "STOP");
    }

    #[test]
    fn cache_markers_can_be_disabled() {
        let request = ChatRequest {
            model: "claude-sonnet-4-5".to_string(),
            messages: vec![Message::user("hello")],
            system: Some("be brief".to_string()),
            tools: vec![ToolDef {
                name: "shell".to_string(),
                description: "run a command".to_string(),
                input_schema: json!({"type": "object"}),
            }],
            ..ChatRequest::default()
        };
        let body = build_request_body_with_cache(&request, false);
        assert_eq!(body["system"], "be brief");
        assert!(body["tools"][0].get("cache_control").is_none());
        assert!(body["messages"][0]["content"][0]
            .get("cache_control")
            .is_none());
    }

    #[test]
    fn decodes_cache_usage_fields() {
        let mut decoder = AnthropicDecoder::new();
        let events = collect(
            &mut decoder,
            &[
                r#"{"type":"message_start","message":{"usage":{"input_tokens":10,"output_tokens":0,"cache_creation_input_tokens":100,"cache_read_input_tokens":200}}}"#,
                r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":5}}"#,
                r#"{"type":"message_stop"}"#,
            ],
        );
        let events: Vec<StreamEvent> = events.into_iter().map(Result::unwrap).collect();
        assert!(
            matches!(&events[0], StreamEvent::Usage(usage) if usage.input_tokens == 10 && usage.cache_creation_input_tokens == 100 && usage.cache_read_input_tokens == 200)
        );
        assert!(
            matches!(&events[1], StreamEvent::Usage(usage) if usage.input_tokens == 10 && usage.output_tokens == 5 && usage.cache_creation_input_tokens == 100 && usage.cache_read_input_tokens == 200)
        );
    }

    #[test]
    fn decodes_text_and_thinking_stream() {
        let mut decoder = AnthropicDecoder::new();
        let events = collect(
            &mut decoder,
            &[
                r#"{"type":"message_start","message":{"usage":{"input_tokens":12,"output_tokens":0}}}"#,
                r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}"#,
                r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hmm"}}"#,
                r#"{"type":"content_block_stop","index":0}"#,
                r#"{"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}"#,
                r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Hi"}}"#,
                r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":" there"}}"#,
                r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":7}}"#,
                r#"{"type":"message_stop"}"#,
            ],
        );
        let events: Vec<StreamEvent> = events.into_iter().map(Result::unwrap).collect();
        assert!(matches!(&events[0], StreamEvent::Usage(usage) if usage.input_tokens == 12));
        assert!(matches!(&events[1], StreamEvent::ReasoningDelta { text } if text == "hmm"));
        assert!(matches!(&events[2], StreamEvent::TextDelta { text } if text == "Hi"));
        assert!(matches!(&events[3], StreamEvent::TextDelta { text } if text == " there"));
        assert!(
            matches!(&events[4], StreamEvent::Usage(usage) if usage.input_tokens == 12 && usage.output_tokens == 7)
        );
        assert!(matches!(
            &events[5],
            StreamEvent::Done {
                stop_reason: StopReason::EndTurn
            }
        ));
    }

    #[test]
    fn decodes_tool_use_blocks() {
        let mut decoder = AnthropicDecoder::new();
        let events = collect(
            &mut decoder,
            &[
                r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_1","name":"shell","input":{}}}"#,
                r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"cmd\":"}}"#,
                r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"\"ls\"}"}}"#,
                r#"{"type":"content_block_stop","index":0}"#,
                r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":3}}"#,
                r#"{"type":"message_stop"}"#,
            ],
        );
        let events: Vec<StreamEvent> = events.into_iter().map(Result::unwrap).collect();
        assert_eq!(
            events[0],
            StreamEvent::ToolCallStart {
                id: "toolu_1".to_string(),
                name: "shell".to_string()
            }
        );
        assert!(
            matches!(&events[1], StreamEvent::ToolCallDelta { arguments_delta, .. } if arguments_delta == "{\"cmd\":")
        );
        assert_eq!(
            events[3],
            StreamEvent::ToolCallDone {
                id: "toolu_1".to_string(),
                name: "shell".to_string(),
                arguments: json!({"cmd": "ls"})
            }
        );
        assert!(matches!(
            events.last(),
            Some(StreamEvent::Done {
                stop_reason: StopReason::ToolUse
            })
        ));
    }

    #[test]
    fn finish_flushes_tool_call_without_block_stop() {
        let mut decoder = AnthropicDecoder::new();
        let _ = collect(
            &mut decoder,
            &[
                r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_1","name":"shell","input":{}}}"#,
                r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"cmd\":\"ls\"}"}}"#,
            ],
        );
        let tail = decoder.finish();
        assert!(matches!(
            &tail[0],
            Ok(StreamEvent::ToolCallDone { id, name, arguments })
                if id == "toolu_1" && name == "shell" && arguments == &json!({"cmd": "ls"})
        ));
        assert!(matches!(
            tail.last(),
            Some(Ok(StreamEvent::Done {
                stop_reason: StopReason::EndTurn
            }))
        ));
        let mut decoder = AnthropicDecoder::new();
        let _ = collect(
            &mut decoder,
            &[
                r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_2","name":"shell","input":{}}}"#,
                r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"cmd\":"}}"#,
            ],
        );
        assert!(matches!(
            decoder.finish().first(),
            Some(Err(ProviderError::Parse(_)))
        ));
    }

    #[test]
    fn surfaces_error_payloads() {
        let mut decoder = AnthropicDecoder::new();
        let events = collect(
            &mut decoder,
            &[r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#],
        );
        match &events[0] {
            Ok(StreamEvent::Error { message, retryable }) => {
                assert_eq!(message, "Overloaded");
                assert!(retryable);
            }
            other => panic!("unexpected event: {other:?}"),
        }
        assert!(decoder.finish().is_empty());
    }

    #[test]
    fn invalid_json_reports_parse_error() {
        let mut decoder = AnthropicDecoder::new();
        let events = collect(&mut decoder, &["not json"]);
        assert!(matches!(events[0], Err(ProviderError::Parse(_))));
    }

    #[test]
    fn provider_exposes_endpoints() {
        let provider =
            AnthropicProvider::with_base_url("key", Some("https://example.test/".to_string()));
        assert_eq!(provider.name(), "anthropic");
        assert_eq!(provider.endpoint(), "https://example.test/v1/messages");
        assert_eq!(provider.models_endpoint(), "https://example.test/v1/models");
    }
}
