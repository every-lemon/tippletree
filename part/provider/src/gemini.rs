use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use crate::catalog::model_with_fallback;
use crate::provider::{
    parse_error_payload, sse_response_stream, ChatStream, Provider, StreamDecoder,
};
use crate::sse::SseEvent;
use crate::types::{
    ChatRequest, Content, ModelInfo, ProviderError, Role, StopReason, StreamEvent, TokenUsage,
};

pub const DEFAULT_BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta";

#[derive(Debug, Clone)]
pub struct GeminiProvider {
    name: String,
    api_key: String,
    base_url: String,
    client: reqwest::Client,
}

impl GeminiProvider {
    pub fn new(api_key: impl Into<String>) -> Self {
        Self::with_base_url(api_key, None)
    }

    pub fn with_base_url(api_key: impl Into<String>, base_url: Option<String>) -> Self {
        let base_url = base_url
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_string())
            .trim_end_matches('/')
            .to_string();
        Self {
            name: "gemini".to_string(),
            api_key: api_key.into(),
            base_url,
            client: reqwest::Client::new(),
        }
    }

    pub fn stream_endpoint(&self, model: &str) -> String {
        format!(
            "{}/models/{}:streamGenerateContent?alt=sse",
            self.base_url, model
        )
    }

    pub fn models_endpoint(&self) -> String {
        format!("{}/models", self.base_url)
    }
}

fn content_parts(
    message: &crate::types::Message,
    tool_names: &BTreeMap<String, String>,
) -> Vec<Value> {
    let mut parts = Vec::new();
    for block in &message.content {
        match block {
            Content::Text { text } => {
                if !text.is_empty() {
                    parts.push(json!({"text": text}));
                }
            }
            Content::Thinking { .. } => {}
            Content::ToolUse { name, input, .. } => {
                parts.push(json!({"functionCall": {"name": name, "args": input}}));
            }
            Content::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => {
                let name = tool_names
                    .get(tool_use_id)
                    .cloned()
                    .unwrap_or_else(|| tool_use_id.clone());
                let mut response = Map::new();
                if *is_error {
                    response.insert("error".to_string(), Value::String(content.clone()));
                } else {
                    response.insert("content".to_string(), Value::String(content.clone()));
                }
                parts.push(json!({
                    "functionResponse": {"name": name, "response": Value::Object(response)}
                }));
            }
            Content::Image(image) => {
                parts.push(json!({
                    "inlineData": {
                        "mimeType": image.media_type,
                        "data": image.base64().unwrap_or_default(),
                    }
                }));
            }
        }
    }
    parts
}

pub fn build_request_body(request: &ChatRequest) -> Value {
    let mut tool_names = BTreeMap::new();
    for message in &request.messages {
        for block in &message.content {
            if let Content::ToolUse { id, name, .. } = block {
                tool_names.insert(id.clone(), name.clone());
            }
        }
    }
    let mut system_parts: Vec<String> = Vec::new();
    if let Some(system) = &request.system {
        if !system.trim().is_empty() {
            system_parts.push(system.clone());
        }
    }
    let mut contents: Vec<(String, Vec<Value>)> = Vec::new();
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
            Role::Assistant => "model",
        };
        let parts = content_parts(message, &tool_names);
        if parts.is_empty() {
            continue;
        }
        if let Some((last_role, last_parts)) = contents.last_mut() {
            if last_role == role {
                last_parts.extend(parts);
                continue;
            }
        }
        contents.push((role.to_string(), parts));
    }
    let mut body = Map::new();
    let messages: Vec<Value> = contents
        .into_iter()
        .map(|(role, parts)| json!({"role": role, "parts": parts}))
        .collect();
    body.insert("contents".to_string(), Value::Array(messages));
    if !system_parts.is_empty() {
        body.insert(
            "systemInstruction".to_string(),
            json!({"parts": [{"text": system_parts.join("\n\n")}]}),
        );
    }
    if !request.tools.is_empty() {
        let declarations: Vec<Value> = request
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "name": tool.name,
                    "description": tool.description,
                    "parameters": tool.input_schema,
                })
            })
            .collect();
        body.insert(
            "tools".to_string(),
            json!([{"functionDeclarations": declarations}]),
        );
    }
    let mut generation = Map::new();
    if let Some(max_tokens) = request.max_tokens {
        generation.insert("maxOutputTokens".to_string(), json!(max_tokens));
    }
    if let Some(temperature) = request.temperature {
        generation.insert("temperature".to_string(), json!(temperature));
    }
    if !request.stop_sequences.is_empty() {
        generation.insert("stopSequences".to_string(), json!(request.stop_sequences));
    }
    if let Some(budget) = request.thinking_budget_tokens {
        generation.insert(
            "thinkingConfig".to_string(),
            json!({"thinkingBudget": budget}),
        );
    }
    if !generation.is_empty() {
        body.insert("generationConfig".to_string(), Value::Object(generation));
    }
    Value::Object(body)
}

fn parse_stop_reason(reason: &str) -> StopReason {
    match reason {
        "STOP" => StopReason::EndTurn,
        "MAX_TOKENS" => StopReason::MaxTokens,
        "SAFETY" | "RECITATION" | "BLOCKLIST" | "PROHIBITED_CONTENT" | "SPII" => {
            StopReason::ContentFilter
        }
        _ => StopReason::Unknown,
    }
}

#[derive(Debug, Default)]
pub struct GeminiDecoder {
    finish_reason: Option<StopReason>,
    tool_counter: u32,
    done_sent: bool,
    error_sent: bool,
}

impl GeminiDecoder {
    pub fn new() -> Self {
        Self::default()
    }
}

impl StreamDecoder for GeminiDecoder {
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
                    "gemini event json: {err}"
                )))];
            }
        };
        if let Some(error) = payload.get("error") {
            if !error.is_null() {
                let (message, retryable) = parse_error_payload(error, "unknown gemini error");
                let retryable = retryable
                    || matches!(
                        error.get("status").and_then(Value::as_str),
                        Some("UNAVAILABLE" | "RESOURCE_EXHAUSTED" | "INTERNAL")
                    );
                self.error_sent = true;
                out.push(Ok(StreamEvent::Error { message, retryable }));
                return out;
            }
        }
        if let Some(usage) = payload.get("usageMetadata") {
            let cached = usage
                .get("cachedContentTokenCount")
                .and_then(Value::as_u64)
                .unwrap_or(0) as u32;
            let prompt = usage
                .get("promptTokenCount")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let candidates = usage
                .get("candidatesTokenCount")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let thoughts = usage
                .get("thoughtsTokenCount")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let tool_prompt = usage
                .get("toolUsePromptTokenCount")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let output = match usage.get("totalTokenCount").and_then(Value::as_u64) {
                Some(total) => total
                    .saturating_sub(prompt)
                    .saturating_sub(tool_prompt)
                    .min(u32::MAX as u64),
                None => candidates.saturating_add(thoughts).min(u32::MAX as u64),
            } as u32;
            let prompt = prompt.min(u32::MAX as u64) as u32;
            let usage = TokenUsage {
                input_tokens: prompt.saturating_sub(cached),
                output_tokens: output,
                cache_creation_input_tokens: 0,
                cache_read_input_tokens: cached,
            };
            out.push(Ok(StreamEvent::Usage(usage)));
        }
        if let Some(candidates) = payload.get("candidates").and_then(Value::as_array) {
            for candidate in candidates {
                if let Some(parts) = candidate
                    .pointer("/content/parts")
                    .and_then(Value::as_array)
                {
                    for part in parts {
                        if let Some(function_call) = part.get("functionCall") {
                            let name = function_call
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string();
                            let arguments = function_call
                                .get("args")
                                .cloned()
                                .unwrap_or_else(|| json!({}));
                            let id = format!("call_{}", self.tool_counter);
                            self.tool_counter += 1;
                            out.push(Ok(StreamEvent::ToolCallStart {
                                id: id.clone(),
                                name: name.clone(),
                            }));
                            out.push(Ok(StreamEvent::ToolCallDone {
                                id,
                                name,
                                arguments,
                            }));
                            continue;
                        }
                        if let Some(text) = part.get("text").and_then(Value::as_str) {
                            if text.is_empty() {
                                continue;
                            }
                            let is_thought = part
                                .get("thought")
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            if is_thought {
                                out.push(Ok(StreamEvent::ReasoningDelta {
                                    text: text.to_string(),
                                }));
                            } else {
                                out.push(Ok(StreamEvent::TextDelta {
                                    text: text.to_string(),
                                }));
                            }
                        }
                    }
                }
                if let Some(reason) = candidate.get("finishReason").and_then(Value::as_str) {
                    self.finish_reason = Some(parse_stop_reason(reason));
                }
            }
        }
        out
    }

    fn finish(&mut self) -> Vec<Result<StreamEvent, ProviderError>> {
        let mut out = Vec::new();
        if self.error_sent || self.done_sent {
            return out;
        }
        self.done_sent = true;
        out.push(Ok(StreamEvent::Done {
            stop_reason: self.finish_reason.clone().unwrap_or(StopReason::EndTurn),
        }));
        out
    }
}

#[async_trait::async_trait]
impl Provider for GeminiProvider {
    fn name(&self) -> &str {
        &self.name
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        let response = self
            .client
            .get(self.models_endpoint())
            .header("x-goog-api-key", &self.api_key)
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
        let payload: Value = response
            .json()
            .await
            .map_err(|err| ProviderError::Parse(err.to_string()))?;
        let mut models = Vec::new();
        if let Some(items) = payload.get("models").and_then(Value::as_array) {
            for item in items {
                if let Some(name) = item.get("name").and_then(Value::as_str) {
                    let id = name.strip_prefix("models/").unwrap_or(name);
                    models.push(model_with_fallback(&self.name, id));
                }
            }
        }
        Ok(models)
    }

    async fn stream_chat(&self, request: ChatRequest) -> Result<ChatStream, ProviderError> {
        let body = build_request_body(&request);
        let response = self
            .client
            .post(self.stream_endpoint(&request.model))
            .header("x-goog-api-key", &self.api_key)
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
            GeminiDecoder::new(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Message, ToolDef};

    fn collect(
        decoder: &mut GeminiDecoder,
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
    fn builds_request_body_with_tools_and_system() {
        let request = ChatRequest {
            model: "gemini-2.5-pro".to_string(),
            messages: vec![
                Message::user("hi"),
                Message::new(
                    Role::Assistant,
                    vec![Content::tool_use("call_1", "shell", json!({"cmd": "ls"}))],
                ),
                Message::new(
                    Role::Tool,
                    vec![Content::tool_result("call_1", "out", false)],
                ),
            ],
            system: Some("be nice".to_string()),
            tools: vec![ToolDef {
                name: "shell".to_string(),
                description: "run".to_string(),
                input_schema: json!({"type": "object"}),
            }],
            max_tokens: Some(256),
            temperature: Some(0.3),
            stop_sequences: vec!["END".to_string()],
            thinking_budget_tokens: Some(512),
        };
        let body = build_request_body(&request);
        assert_eq!(body["systemInstruction"]["parts"][0]["text"], "be nice");
        assert_eq!(body["contents"][0]["role"], "user");
        assert_eq!(body["contents"][1]["role"], "model");
        assert_eq!(
            body["contents"][1]["parts"][0]["functionCall"]["name"],
            "shell"
        );
        assert_eq!(
            body["contents"][2]["parts"][0]["functionResponse"]["name"],
            "shell"
        );
        assert_eq!(
            body["contents"][2]["parts"][0]["functionResponse"]["response"]["content"],
            "out"
        );
        assert_eq!(body["tools"][0]["functionDeclarations"][0]["name"], "shell");
        assert_eq!(body["generationConfig"]["maxOutputTokens"], 256);
        assert_eq!(
            body["generationConfig"]["thinkingConfig"]["thinkingBudget"],
            512
        );
    }

    #[test]
    fn decodes_text_thinking_tool_calls_and_usage() {
        let mut decoder = GeminiDecoder::new();
        let events = collect(
            &mut decoder,
            &[
                r#"{"candidates":[{"content":{"parts":[{"text":"hmm","thought":true}]}}]}"#,
                r#"{"candidates":[{"content":{"parts":[{"text":"Hello"}]}}]}"#,
                r#"{"candidates":[{"content":{"parts":[{"functionCall":{"name":"shell","args":{"cmd":"ls"}}}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":12,"candidatesTokenCount":4,"cachedContentTokenCount":2}}"#,
            ],
        );
        let events: Vec<StreamEvent> = events.into_iter().map(Result::unwrap).collect();
        assert!(matches!(&events[0], StreamEvent::ReasoningDelta { text } if text == "hmm"));
        assert!(matches!(&events[1], StreamEvent::TextDelta { text } if text == "Hello"));
        assert!(
            matches!(&events[2], StreamEvent::Usage(usage) if usage.input_tokens == 10 && usage.output_tokens == 4 && usage.cache_read_input_tokens == 2)
        );
        assert!(
            matches!(&events[3], StreamEvent::ToolCallStart { id, name } if name == "shell" && id == "call_0")
        );
        assert!(
            matches!(&events[4], StreamEvent::ToolCallDone { name, arguments, .. } if name == "shell" && arguments == &json!({"cmd": "ls"}))
        );
        let tail = decoder.finish();
        assert!(matches!(
            tail.last(),
            Some(Ok(StreamEvent::Done {
                stop_reason: StopReason::EndTurn
            }))
        ));
    }

    #[test]
    fn usage_counts_thought_tokens_as_output() {
        let mut decoder = GeminiDecoder::new();
        let events = collect(
            &mut decoder,
            &[
                r#"{"usageMetadata":{"promptTokenCount":100,"candidatesTokenCount":40,"thoughtsTokenCount":60,"cachedContentTokenCount":20,"totalTokenCount":200}}"#,
            ],
        );
        assert!(
            matches!(&events[0], Ok(StreamEvent::Usage(usage)) if usage.input_tokens == 80 && usage.output_tokens == 100 && usage.cache_read_input_tokens == 20),
            "unexpected event: {events:?}"
        );
        let mut decoder = GeminiDecoder::new();
        let events = collect(
            &mut decoder,
            &[
                r#"{"usageMetadata":{"promptTokenCount":100,"candidatesTokenCount":90,"thoughtsTokenCount":60,"totalTokenCount":190}}"#,
            ],
        );
        assert!(
            matches!(&events[0], Ok(StreamEvent::Usage(usage)) if usage.output_tokens == 90),
            "candidates already including thoughts must not be double counted: {events:?}"
        );
        let mut decoder = GeminiDecoder::new();
        let events = collect(
            &mut decoder,
            &[
                r#"{"usageMetadata":{"promptTokenCount":10,"candidatesTokenCount":4,"thoughtsTokenCount":6}}"#,
            ],
        );
        assert!(
            matches!(&events[0], Ok(StreamEvent::Usage(usage)) if usage.output_tokens == 10),
            "unexpected event: {events:?}"
        );
    }

    #[test]
    fn maps_safety_stop_reason() {
        let mut decoder = GeminiDecoder::new();
        let _ = collect(
            &mut decoder,
            &[r#"{"candidates":[{"content":{"parts":[]},"finishReason":"SAFETY"}]}"#],
        );
        let tail = decoder.finish();
        assert!(matches!(
            tail.last(),
            Some(Ok(StreamEvent::Done {
                stop_reason: StopReason::ContentFilter
            }))
        ));
    }

    #[test]
    fn surfaces_error_payload() {
        let mut decoder = GeminiDecoder::new();
        let events = collect(
            &mut decoder,
            &[r#"{"error":{"code":429,"message":"quota","status":"RESOURCE_EXHAUSTED"}}"#],
        );
        match &events[0] {
            Ok(StreamEvent::Error { message, retryable }) => {
                assert_eq!(message, "quota");
                assert!(retryable);
            }
            other => panic!("unexpected event: {other:?}"),
        }
        assert!(decoder.finish().is_empty());
    }

    #[test]
    fn exposes_endpoints() {
        let provider =
            GeminiProvider::with_base_url("key", Some("https://example.test/".to_string()));
        assert_eq!(provider.name(), "gemini");
        assert_eq!(
            provider.stream_endpoint("gemini-2.5-pro"),
            "https://example.test/models/gemini-2.5-pro:streamGenerateContent?alt=sse"
        );
        assert_eq!(provider.models_endpoint(), "https://example.test/models");
    }
}
