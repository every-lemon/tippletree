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

pub const OPENAI_API_VERSION: &str = "2024-06-01";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenAiAuth {
    Bearer,
    ApiKeyHeader,
}

pub fn preset_base_url(name: &str) -> Option<&'static str> {
    match name {
        "openai" => Some("https://api.openai.com/v1"),
        "openrouter" => Some("https://openrouter.ai/api/v1"),
        "groq" => Some("https://api.groq.com/openai/v1"),
        "deepseek" => Some("https://api.deepseek.com/v1"),
        "xai" => Some("https://api.x.ai/v1"),
        "mistral" => Some("https://api.mistral.ai/v1"),
        "together" => Some("https://api.together.xyz/v1"),
        "gemini" => Some("https://generativelanguage.googleapis.com/v1beta/openai"),
        "ollama" => Some("http://localhost:11434/v1"),
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub struct OpenAiProvider {
    name: String,
    api_key: Option<String>,
    base_url: String,
    auth: OpenAiAuth,
    client: reqwest::Client,
}

impl OpenAiProvider {
    pub fn new(
        name: impl Into<String>,
        api_key: Option<String>,
        base_url: Option<String>,
    ) -> Result<Self, ProviderError> {
        let name = name.into();
        let base_url = match base_url {
            Some(url) if !url.trim().is_empty() => url,
            _ => preset_base_url(&name).map(str::to_string).ok_or_else(|| {
                ProviderError::Config(format!("provider {name} requires a base_url"))
            })?,
        };
        let auth = if name == "azure" {
            OpenAiAuth::ApiKeyHeader
        } else {
            OpenAiAuth::Bearer
        };
        Ok(Self {
            name,
            api_key,
            base_url: base_url.trim_end_matches('/').to_string(),
            auth,
            client: reqwest::Client::new(),
        })
    }

    pub fn auth(&self) -> OpenAiAuth {
        self.auth
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn chat_endpoint(&self, model: &str) -> String {
        if self.name == "azure" {
            if self.base_url.contains("/chat/completions") {
                return self.base_url.clone();
            }
            return format!(
                "{}/openai/deployments/{}/chat/completions?api-version={}",
                self.base_url, model, OPENAI_API_VERSION
            );
        }
        format!("{}/chat/completions", self.base_url)
    }

    pub fn models_endpoint(&self) -> String {
        format!("{}/models", self.base_url)
    }

    fn authorize(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match (&self.auth, &self.api_key) {
            (OpenAiAuth::Bearer, Some(key)) => builder.header("authorization", format!("Bearer {key}")),
            (OpenAiAuth::ApiKeyHeader, Some(key)) => builder.header("api-key", key),
            _ => builder,
        }
    }
}

fn message_values(request: &ChatRequest) -> Vec<Value> {
    let mut messages = Vec::new();
    if let Some(system) = &request.system {
        if !system.trim().is_empty() {
            messages.push(json!({"role": "system", "content": system}));
        }
    }
    for message in &request.messages {
        match message.role {
            Role::System => {
                messages.push(json!({"role": "system", "content": message.text()}));
            }
            Role::User => {
                let mut text_parts = Vec::new();
                let mut parts = Vec::new();
                let mut has_image = false;
                for block in &message.content {
                    match block {
                        Content::Text { text } => {
                            text_parts.push(text.clone());
                            parts.push(json!({"type": "text", "text": text}));
                        }
                        Content::Image(image) => {
                            has_image = true;
                            let data = image.base64().unwrap_or_default();
                            parts.push(json!({
                                "type": "image_url",
                                "image_url": {
                                    "url": format!("data:{};base64,{}", image.media_type, data)
                                }
                            }));
                        }
                        Content::ToolResult {
                            tool_use_id,
                            content,
                            ..
                        } => {
                            messages.push(json!({
                                "role": "tool",
                                "tool_call_id": tool_use_id,
                                "content": content,
                            }));
                        }
                        Content::ToolUse { id, name, input } => {
                            messages.push(json!({
                                "role": "assistant",
                                "content": null,
                                "tool_calls": [{
                                    "id": id,
                                    "type": "function",
                                    "function": {"name": name, "arguments": input.to_string()}
                                }]
                            }));
                        }
                        Content::Thinking { .. } => {}
                    }
                }
                if has_image {
                    if !parts.is_empty() {
                        messages.push(json!({"role": "user", "content": parts}));
                    }
                } else if !text_parts.is_empty() {
                    messages.push(json!({"role": "user", "content": text_parts.join("\n")}));
                }
            }
            Role::Assistant => {
                let mut text_parts = Vec::new();
                let mut tool_calls = Vec::new();
                for block in &message.content {
                    match block {
                        Content::Text { text } => text_parts.push(text.clone()),
                        Content::ToolUse { id, name, input } => tool_calls.push(json!({
                            "id": id,
                            "type": "function",
                            "function": {"name": name, "arguments": input.to_string()}
                        })),
                        _ => {}
                    }
                }
                let mut entry = Map::new();
                entry.insert("role".to_string(), Value::String("assistant".to_string()));
                let content = text_parts.join("\n");
                if !content.is_empty() {
                    entry.insert("content".to_string(), Value::String(content));
                } else if tool_calls.is_empty() {
                    entry.insert("content".to_string(), Value::String(String::new()));
                } else {
                    entry.insert("content".to_string(), Value::Null);
                }
                if !tool_calls.is_empty() {
                    entry.insert("tool_calls".to_string(), Value::Array(tool_calls));
                }
                messages.push(Value::Object(entry));
            }
            Role::Tool => {
                for block in &message.content {
                    match block {
                        Content::ToolResult {
                            tool_use_id,
                            content,
                            ..
                        } => {
                            messages.push(json!({
                                "role": "tool",
                                "tool_call_id": tool_use_id,
                                "content": content,
                            }));
                        }
                        Content::Image(image) => {
                            let data = image.base64().unwrap_or_default();
                            messages.push(json!({
                                "role": "user",
                                "content": [{
                                    "type": "image_url",
                                    "image_url": {
                                        "url": format!("data:{};base64,{}", image.media_type, data)
                                    }
                                }]
                            }));
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    messages
}

pub fn build_request_body(request: &ChatRequest) -> Value {
    let mut body = Map::new();
    body.insert("model".to_string(), Value::String(request.model.clone()));
    body.insert("messages".to_string(), Value::Array(message_values(request)));
    body.insert("stream".to_string(), Value::Bool(true));
    body.insert(
        "stream_options".to_string(),
        json!({"include_usage": true}),
    );
    if let Some(max_tokens) = request.max_tokens {
        body.insert("max_tokens".to_string(), json!(max_tokens));
    }
    if let Some(temperature) = request.temperature {
        body.insert("temperature".to_string(), json!(temperature));
    }
    if !request.stop_sequences.is_empty() {
        body.insert("stop".to_string(), json!(request.stop_sequences));
    }
    if !request.tools.is_empty() {
        let tools: Vec<Value> = request
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "type": "function",
                    "function": {
                        "name": tool.name,
                        "description": tool.description,
                        "parameters": tool.input_schema,
                    }
                })
            })
            .collect();
        body.insert("tools".to_string(), Value::Array(tools));
    }
    Value::Object(body)
}

fn parse_stop_reason(reason: &str) -> StopReason {
    match reason {
        "stop" => StopReason::EndTurn,
        "length" => StopReason::MaxTokens,
        "tool_calls" | "function_call" => StopReason::ToolUse,
        "content_filter" => StopReason::ContentFilter,
        _ => StopReason::Unknown,
    }
}

#[derive(Debug, Clone, Default)]
struct ToolAccum {
    id: String,
    name: String,
    arguments: String,
    started: bool,
}

#[derive(Debug, Default)]
pub struct OpenAiDecoder {
    tool_calls: BTreeMap<u64, ToolAccum>,
    finish_reason: Option<StopReason>,
    done_sent: bool,
    error_sent: bool,
}

impl OpenAiDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    fn finalize(&mut self) -> Vec<Result<StreamEvent, ProviderError>> {
        let mut out = Vec::new();
        if self.error_sent {
            return out;
        }
        let calls = std::mem::take(&mut self.tool_calls);
        for (_, accumulator) in calls {
            let arguments = if accumulator.arguments.trim().is_empty() {
                json!({})
            } else {
                match serde_json::from_str(&accumulator.arguments) {
                    Ok(value) => value,
                    Err(err) => {
                        out.push(Err(ProviderError::Parse(format!(
                            "openai tool arguments json: {err}"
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
        if !self.done_sent {
            self.done_sent = true;
            out.push(Ok(StreamEvent::Done {
                stop_reason: self.finish_reason.clone().unwrap_or(StopReason::EndTurn),
            }));
        }
        out
    }
}

impl StreamDecoder for OpenAiDecoder {
    fn decode(&mut self, event: &SseEvent) -> Vec<Result<StreamEvent, ProviderError>> {
        let mut out = Vec::new();
        let data = event.data.trim();
        if data.is_empty() {
            return out;
        }
        if data == "[DONE]" {
            return self.finalize();
        }
        let payload: Value = match serde_json::from_str(data) {
            Ok(value) => value,
            Err(err) => {
                return vec![Err(ProviderError::Parse(format!(
                    "openai event json: {err}"
                )))];
            }
        };
        if let Some(error) = payload.get("error") {
            if !error.is_null() {
                let (message, retryable) = parse_error_payload(&payload, "unknown openai error");
                self.error_sent = true;
                out.push(Ok(StreamEvent::Error { message, retryable }));
                return out;
            }
        }
        if let Some(usage) = payload.get("usage") {
            if !usage.is_null() {
                let cached = usage
                    .pointer("/prompt_tokens_details/cached_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as u32;
                let prompt = usage
                    .get("prompt_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as u32;
                let usage = TokenUsage {
                    input_tokens: prompt.saturating_sub(cached),
                    output_tokens: usage
                        .get("completion_tokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(0) as u32,
                    cache_creation_input_tokens: 0,
                    cache_read_input_tokens: cached,
                };
                out.push(Ok(StreamEvent::Usage(usage)));
            }
        }
        let choices = match payload.get("choices").and_then(Value::as_array) {
            Some(choices) => choices,
            None => return out,
        };
        for choice in choices {
            if let Some(delta) = choice.get("delta") {
                if let Some(reasoning) = delta
                    .get("reasoning_content")
                    .or_else(|| delta.get("reasoning"))
                    .and_then(Value::as_str)
                {
                    if !reasoning.is_empty() {
                        out.push(Ok(StreamEvent::ReasoningDelta {
                            text: reasoning.to_string(),
                        }));
                    }
                }
                if let Some(content) = delta.get("content").and_then(Value::as_str) {
                    if !content.is_empty() {
                        out.push(Ok(StreamEvent::TextDelta {
                            text: content.to_string(),
                        }));
                    }
                }
                if let Some(tool_calls) = delta.get("tool_calls").and_then(Value::as_array) {
                    for tool_call in tool_calls {
                        let index = tool_call.get("index").and_then(Value::as_u64).unwrap_or(0);
                        let accumulator = self.tool_calls.entry(index).or_default();
                        if let Some(id) = tool_call.get("id").and_then(Value::as_str) {
                            if !id.is_empty() {
                                accumulator.id = id.to_string();
                            }
                        }
                        if let Some(name) = tool_call
                            .get("function")
                            .and_then(|function| function.get("name"))
                            .and_then(Value::as_str)
                        {
                            if !name.is_empty() {
                                accumulator.name = name.to_string();
                            }
                        }
                        if !accumulator.started && !accumulator.name.is_empty() {
                            accumulator.started = true;
                            out.push(Ok(StreamEvent::ToolCallStart {
                                id: accumulator.id.clone(),
                                name: accumulator.name.clone(),
                            }));
                        }
                        if let Some(arguments) = tool_call
                            .get("function")
                            .and_then(|function| function.get("arguments"))
                            .and_then(Value::as_str)
                        {
                            if !arguments.is_empty() {
                                accumulator.arguments.push_str(arguments);
                                out.push(Ok(StreamEvent::ToolCallDelta {
                                    id: accumulator.id.clone(),
                                    arguments_delta: arguments.to_string(),
                                }));
                            }
                        }
                    }
                }
            }
            if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
                self.finish_reason = Some(parse_stop_reason(reason));
            }
        }
        out
    }

    fn finish(&mut self) -> Vec<Result<StreamEvent, ProviderError>> {
        self.finalize()
    }
}

#[async_trait::async_trait]
impl Provider for OpenAiProvider {
    fn name(&self) -> &str {
        &self.name
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        if self.name == "azure" {
            return Err(ProviderError::Unsupported(
                "azure model listing requires a deployment catalog".to_string(),
            ));
        }
        let response = self
            .authorize(self.client.get(self.models_endpoint()))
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
            return Err(crate::provider::status_error(status, body, retry_after.as_deref()));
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
        Ok(models)
    }

    async fn stream_chat(&self, request: ChatRequest) -> Result<ChatStream, ProviderError> {
        let body = build_request_body(&request);
        let endpoint = self.chat_endpoint(&request.model);
        let response = self
            .authorize(
                self.client
                    .post(endpoint)
                    .header("content-type", "application/json")
                    .json(&body),
            )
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
            return Err(crate::provider::status_error(status, body, retry_after.as_deref()));
        }
        Ok(sse_response_stream(
            response.bytes_stream(),
            OpenAiDecoder::new(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Message, ToolDef};

    fn collect(decoder: &mut OpenAiDecoder, events: &[&str]) -> Vec<Result<StreamEvent, ProviderError>> {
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
    fn preset_urls_cover_providers() {
        assert_eq!(preset_base_url("openai"), Some("https://api.openai.com/v1"));
        assert_eq!(
            preset_base_url("openrouter"),
            Some("https://openrouter.ai/api/v1")
        );
        assert_eq!(
            preset_base_url("ollama"),
            Some("http://localhost:11434/v1")
        );
        assert_eq!(preset_base_url("azure"), None);
    }

    #[test]
    fn azure_requires_base_url_and_uses_api_key_header() {
        assert!(OpenAiProvider::new("azure", Some("k".to_string()), None).is_err());
        let provider = OpenAiProvider::new(
            "azure",
            Some("k".to_string()),
            Some("https://example.openai.azure.com/".to_string()),
        )
        .unwrap();
        assert_eq!(provider.base_url(), "https://example.openai.azure.com");
        assert_eq!(provider.auth(), OpenAiAuth::ApiKeyHeader);
        assert_eq!(
            provider.chat_endpoint("deploy1"),
            "https://example.openai.azure.com/openai/deployments/deploy1/chat/completions?api-version=2024-06-01"
        );
    }

    #[test]
    fn builds_request_body_with_tools_and_tool_results() {
        let request = ChatRequest {
            model: "gpt-5".to_string(),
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
            system: Some("system prompt".to_string()),
            tools: vec![ToolDef {
                name: "shell".to_string(),
                description: "run".to_string(),
                input_schema: json!({"type": "object"}),
            }],
            max_tokens: Some(256),
            temperature: Some(0.5),
            stop_sequences: vec!["END".to_string()],
            thinking_budget_tokens: None,
        };
        let body = build_request_body(&request);
        assert_eq!(body["model"], "gpt-5");
        assert_eq!(body["stream"], true);
        assert_eq!(body["stream_options"]["include_usage"], true);
        assert_eq!(body["max_tokens"], 256);
        assert_eq!(body["stop"][0], "END");
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][2]["tool_calls"][0]["function"]["name"], "shell");
        assert_eq!(body["messages"][3]["role"], "tool");
        assert_eq!(body["messages"][3]["tool_call_id"], "call_1");
        assert_eq!(body["tools"][0]["type"], "function");
        assert_eq!(body["tools"][0]["function"]["parameters"]["type"], "object");
    }

    #[test]
    fn decodes_text_reasoning_and_usage() {
        let mut decoder = OpenAiDecoder::new();
        let events = collect(
            &mut decoder,
            &[
                r#"{"choices":[{"delta":{"reasoning_content":"thinking"}}]}"#,
                r#"{"choices":[{"delta":{"content":"Hello"}}]}"#,
                r#"{"choices":[{"delta":{"content":" world"},"finish_reason":"stop"}]}"#,
                r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":4,"prompt_tokens_details":{"cached_tokens":2}}}"#,
                "[DONE]",
            ],
        );
        let events: Vec<StreamEvent> = events.into_iter().map(Result::unwrap).collect();
        assert!(matches!(&events[0], StreamEvent::ReasoningDelta { text } if text == "thinking"));
        assert!(matches!(&events[1], StreamEvent::TextDelta { text } if text == "Hello"));
        assert!(matches!(&events[2], StreamEvent::TextDelta { text } if text == " world"));
        assert!(matches!(&events[3], StreamEvent::Usage(usage) if usage.input_tokens == 8 && usage.output_tokens == 4 && usage.cache_read_input_tokens == 2));
        assert!(matches!(&events[4], StreamEvent::Done { stop_reason: StopReason::EndTurn }));
    }

    #[test]
    fn decodes_streamed_tool_calls() {
        let mut decoder = OpenAiDecoder::new();
        let events = collect(
            &mut decoder,
            &[
                r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"shell","arguments":""}}]}}]}"#,
                r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"cmd\":"}}]}}]}"#,
                r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"ls\"}"}}]}}]}"#,
                r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
                "[DONE]",
            ],
        );
        let events: Vec<StreamEvent> = events.into_iter().map(Result::unwrap).collect();
        assert_eq!(
            events[0],
            StreamEvent::ToolCallStart {
                id: "call_1".to_string(),
                name: "shell".to_string()
            }
        );
        assert!(matches!(&events[1], StreamEvent::ToolCallDelta { arguments_delta, .. } if arguments_delta == "{\"cmd\":"));
        assert_eq!(
            events.last().unwrap(),
            &StreamEvent::Done {
                stop_reason: StopReason::ToolUse
            }
        );
        assert!(events.iter().any(|event| matches!(
            event,
            StreamEvent::ToolCallDone { id, name, arguments }
                if id == "call_1" && name == "shell" && arguments == &json!({"cmd": "ls"})
        )));
    }

    #[test]
    fn surfaces_error_payloads() {
        let mut decoder = OpenAiDecoder::new();
        let events = collect(
            &mut decoder,
            &[r#"{"error":{"message":"Rate limited","type":"rate_limit_exceeded"}}"#],
        );
        match &events[0] {
            Ok(StreamEvent::Error { message, retryable }) => {
                assert_eq!(message, "Rate limited");
                assert!(retryable);
            }
            other => panic!("unexpected event: {other:?}"),
        }
        assert!(decoder.finish().is_empty());
    }

    #[test]
    fn finish_emits_done_without_done_marker() {
        let mut decoder = OpenAiDecoder::new();
        let _ = collect(&mut decoder, &[r#"{"choices":[{"delta":{"content":"x"}}]}"#]);
        let tail = decoder.finish();
        assert!(matches!(tail.last(), Some(Ok(StreamEvent::Done { .. }))));
    }
}
