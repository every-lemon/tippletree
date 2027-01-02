use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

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

pub const OPENAI_API_VERSION: &str = "2024-06-01";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenAiAuth {
    Bearer,
    ApiKeyHeader,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenAiApiMode {
    Chat,
    Responses,
}

impl OpenAiApiMode {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "" | "chat" | "chat_completions" => Some(Self::Chat),
            "responses" => Some(Self::Responses),
            _ => None,
        }
    }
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
        "llamacpp" => Some("http://localhost:8080/v1"),
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub struct OpenAiProvider {
    name: String,
    api_key: Option<String>,
    base_url: String,
    auth: OpenAiAuth,
    api: OpenAiApiMode,
    api_version: String,
    deployment: Option<String>,
    fallback_chat: Arc<AtomicBool>,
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
            api: OpenAiApiMode::Chat,
            api_version: OPENAI_API_VERSION.to_string(),
            deployment: None,
            fallback_chat: Arc::new(AtomicBool::new(false)),
            client: reqwest::Client::new(),
        })
    }

    pub fn with_api(mut self, api: OpenAiApiMode) -> Self {
        self.api = api;
        self
    }

    pub fn with_api_version(mut self, api_version: impl Into<String>) -> Self {
        let version = api_version.into();
        if !version.trim().is_empty() {
            self.api_version = version;
        }
        self
    }

    pub fn with_deployment(mut self, deployment: Option<String>) -> Self {
        self.deployment = deployment.filter(|value| !value.trim().is_empty());
        self
    }

    pub fn auth(&self) -> OpenAiAuth {
        self.auth
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn api_mode(&self) -> OpenAiApiMode {
        self.api
    }

    pub fn api_version(&self) -> &str {
        &self.api_version
    }

    pub fn deployment(&self) -> Option<&str> {
        self.deployment.as_deref()
    }

    fn azure_deployment(&self, model: &str) -> Result<String, ProviderError> {
        if self.name != "azure" {
            return Ok(model.to_string());
        }
        if let Some(deployment) = &self.deployment {
            return Ok(deployment.clone());
        }
        let model = model.trim();
        if model.is_empty() {
            return Err(ProviderError::Config(
                "azure openai requires a deployment name; set [providers.azure] deployment or use a deployment model id".to_string(),
            ));
        }
        Ok(model.to_string())
    }

    pub fn chat_endpoint(&self, model: &str) -> String {
        if self.name == "azure" {
            if self.base_url.contains("/chat/completions") {
                return self.base_url.clone();
            }
            let deployment = self
                .deployment
                .clone()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| model.to_string());
            return format!(
                "{}/openai/deployments/{}/chat/completions?api-version={}",
                self.base_url, deployment, self.api_version
            );
        }
        format!("{}/chat/completions", self.base_url)
    }

    pub fn responses_endpoint(&self, model: &str) -> Result<String, ProviderError> {
        if self.name == "azure" {
            let deployment = self.azure_deployment(model)?;
            return Ok(format!(
                "{}/openai/deployments/{}/responses?api-version={}",
                self.base_url, deployment, self.api_version
            ));
        }
        Ok(format!(
            "{}{}",
            self.base_url,
            crate::responses::RESPONSES_API_PATH
        ))
    }

    pub fn models_endpoint(&self) -> String {
        format!("{}/models", self.base_url)
    }

    pub fn deployments_endpoint(&self) -> String {
        format!(
            "{}/openai/deployments?api-version={}",
            self.base_url, self.api_version
        )
    }

    fn authorize(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match (&self.auth, &self.api_key) {
            (OpenAiAuth::Bearer, Some(key)) => {
                builder.header("authorization", format!("Bearer {key}"))
            }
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
    body.insert(
        "messages".to_string(),
        Value::Array(message_values(request)),
    );
    body.insert("stream".to_string(), Value::Bool(true));
    body.insert("stream_options".to_string(), json!({"include_usage": true}));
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
        self.probe().await.map(|probe| probe.models)
    }

    async fn probe(&self) -> Result<ProviderProbe, ProviderError> {
        let endpoint = if self.name == "azure" {
            self.deployments_endpoint()
        } else {
            self.models_endpoint()
        };
        let response = self
            .authorize(self.client.get(endpoint))
            .send()
            .await
            .map_err(|err| ProviderError::Network(err.to_string()))?;
        let quota = crate::provider::quota_from_headers(response.headers(), "x-ratelimit-");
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
        if self.api == OpenAiApiMode::Responses && !self.fallback_chat.load(Ordering::SeqCst) {
            match self.stream_responses(&request).await {
                Ok(stream) => return Ok(stream),
                Err(err) if crate::responses::is_responses_unsupported(&err) => {
                    self.fallback_chat.store(true, Ordering::SeqCst);
                }
                Err(err) => return Err(err),
            }
        }
        self.stream_chat_completions(&request).await
    }
}

impl OpenAiProvider {
    async fn stream_chat_completions(
        &self,
        request: &ChatRequest,
    ) -> Result<ChatStream, ProviderError> {
        if self.name == "azure" {
            let _ = self.azure_deployment(&request.model)?;
        }
        let body = build_request_body(request);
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
            return Err(crate::provider::status_error(
                status,
                body,
                retry_after.as_deref(),
            ));
        }
        Ok(sse_response_stream(
            response.bytes_stream(),
            OpenAiDecoder::new(),
        ))
    }

    async fn stream_responses(&self, request: &ChatRequest) -> Result<ChatStream, ProviderError> {
        let endpoint = self.responses_endpoint(&request.model)?;
        let body = crate::responses::build_request_body(request);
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
            return Err(crate::provider::status_error(
                status,
                body,
                retry_after.as_deref(),
            ));
        }
        Ok(sse_response_stream(
            response.bytes_stream(),
            crate::responses::ResponsesDecoder::new(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Message, ToolDef};

    fn collect(
        decoder: &mut OpenAiDecoder,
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
    fn preset_urls_cover_providers() {
        assert_eq!(preset_base_url("openai"), Some("https://api.openai.com/v1"));
        assert_eq!(
            preset_base_url("openrouter"),
            Some("https://openrouter.ai/api/v1")
        );
        assert_eq!(preset_base_url("ollama"), Some("http://localhost:11434/v1"));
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
        assert_eq!(
            body["messages"][2]["tool_calls"][0]["function"]["name"],
            "shell"
        );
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
        assert!(
            matches!(&events[3], StreamEvent::Usage(usage) if usage.input_tokens == 8 && usage.output_tokens == 4 && usage.cache_read_input_tokens == 2)
        );
        assert!(matches!(
            &events[4],
            StreamEvent::Done {
                stop_reason: StopReason::EndTurn
            }
        ));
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
        assert!(
            matches!(&events[1], StreamEvent::ToolCallDelta { arguments_delta, .. } if arguments_delta == "{\"cmd\":")
        );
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
    fn azure_config_overrides_deployment_and_version() {
        let provider = OpenAiProvider::new(
            "azure",
            Some("k".to_string()),
            Some("https://example.openai.azure.com/".to_string()),
        )
        .unwrap()
        .with_deployment(Some("prod-deploy".to_string()))
        .with_api_version("2024-10-21");
        assert_eq!(provider.auth(), OpenAiAuth::ApiKeyHeader);
        assert_eq!(provider.deployment(), Some("prod-deploy"));
        assert_eq!(provider.api_version(), "2024-10-21");
        assert_eq!(
            provider.chat_endpoint("ignored-model"),
            "https://example.openai.azure.com/openai/deployments/prod-deploy/chat/completions?api-version=2024-10-21"
        );
        assert_eq!(
            provider.responses_endpoint("ignored-model").unwrap(),
            "https://example.openai.azure.com/openai/deployments/prod-deploy/responses?api-version=2024-10-21"
        );
        assert_eq!(
            provider.deployments_endpoint(),
            "https://example.openai.azure.com/openai/deployments?api-version=2024-10-21"
        );
    }

    #[test]
    fn azure_missing_deployment_is_a_clear_error() {
        let provider = OpenAiProvider::new(
            "azure",
            Some("k".to_string()),
            Some("https://example.openai.azure.com".to_string()),
        )
        .unwrap();
        let err = provider.responses_endpoint("").unwrap_err();
        assert!(err.to_string().contains("requires a deployment name"));
    }

    #[test]
    fn responses_mode_falls_back_to_chat_when_unsupported() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::time::Duration;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut data = Vec::new();
                let mut buf = [0u8; 4096];
                loop {
                    let count = stream.read(&mut buf).unwrap();
                    if count == 0 {
                        break;
                    }
                    data.extend_from_slice(&buf[..count]);
                    if let Some(position) = data.windows(4).position(|window| window == b"\r\n\r\n")
                    {
                        let head = String::from_utf8_lossy(&data[..position]);
                        let content_length = head
                            .lines()
                            .find_map(|line| {
                                let lower = line.to_ascii_lowercase();
                                lower
                                    .strip_prefix("content-length:")
                                    .and_then(|value| value.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if data.len() >= position + 4 + content_length {
                            break;
                        }
                    }
                }
                let request = String::from_utf8_lossy(&data);
                let (status, content_type, body) = if request.starts_with("POST /v1/responses") {
                    (
                        "404 Not Found",
                        "application/json",
                        r#"{"error":{"message":"responses endpoint not supported"}}"#.to_string(),
                    )
                } else if request.starts_with("POST /v1/chat/completions") {
                    (
                        "200 OK",
                        "text/event-stream",
                        "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".to_string(),
                    )
                } else {
                    (
                        "404 Not Found",
                        "application/json",
                        r#"{"error":"unknown"}"#.to_string(),
                    )
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            use futures_util::StreamExt;
            let provider = OpenAiProvider::new(
                "openai",
                Some("key".to_string()),
                Some(format!("http://{addr}/v1")),
            )
            .unwrap()
            .with_api(OpenAiApiMode::Responses);
            let request = ChatRequest {
                model: "gpt-5".to_string(),
                messages: vec![Message::user("hello")],
                ..ChatRequest::default()
            };
            let mut stream =
                tokio::time::timeout(Duration::from_secs(5), provider.stream_chat(request))
                    .await
                    .unwrap()
                    .unwrap();
            let mut saw_text = false;
            let mut saw_done = false;
            while let Some(item) = stream.next().await {
                match item.unwrap() {
                    StreamEvent::TextDelta { text } if text == "ok" => saw_text = true,
                    StreamEvent::Done { .. } => saw_done = true,
                    _ => {}
                }
            }
            assert!(saw_text);
            assert!(saw_done);
        });
        server.join().unwrap();
    }

    #[test]
    fn transport_429_honors_retry_after_seconds() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let arrived = Arc::new(std::sync::Mutex::new(Vec::new()));
        let server_arrived = arrived.clone();
        let server = std::thread::spawn(move || {
            for index in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut data = Vec::new();
                let mut buf = [0u8; 4096];
                loop {
                    let count = stream.read(&mut buf).unwrap();
                    if count == 0 {
                        break;
                    }
                    data.extend_from_slice(&buf[..count]);
                    if let Some(position) = data.windows(4).position(|window| window == b"\r\n\r\n")
                    {
                        let head = String::from_utf8_lossy(&data[..position]);
                        let content_length = head
                            .lines()
                            .find_map(|line| {
                                let lower = line.to_ascii_lowercase();
                                lower
                                    .strip_prefix("content-length:")
                                    .and_then(|value| value.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if data.len() >= position + 4 + content_length {
                            break;
                        }
                    }
                }
                server_arrived.lock().unwrap().push(Instant::now());
                let response = if index == 0 {
                    let body = r#"{"error":{"message":"rate limited"}}"#;
                    format!(
                        "HTTP/1.1 429 Too Many Requests\r\nretry-after: 1\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    )
                } else {
                    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n";
                    format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    )
                };
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            use futures_util::StreamExt;

            use crate::retry::{RetryPolicy, RetryingProvider};

            let inner = OpenAiProvider::new(
                "openai",
                Some("key".to_string()),
                Some(format!("http://{addr}/v1")),
            )
            .unwrap();
            let provider = RetryingProvider::new(
                Arc::new(inner),
                RetryPolicy {
                    max_attempts: 2,
                    base_delay_ms: 1,
                    max_delay_ms: 5,
                },
            );
            let request = ChatRequest {
                model: "gpt-5".to_string(),
                messages: vec![Message::user("hello")],
                ..ChatRequest::default()
            };
            let mut stream = provider.stream_chat(request).await.unwrap();
            let mut saw_text = false;
            while let Some(item) = stream.next().await {
                if matches!(item.unwrap(), StreamEvent::TextDelta { text } if text == "ok") {
                    saw_text = true;
                }
            }
            assert!(saw_text);
        });
        server.join().unwrap();
        let times = arrived.lock().unwrap();
        assert_eq!(times.len(), 2);
        let gap = times[1].duration_since(times[0]);
        assert!(
            gap >= Duration::from_millis(900),
            "retry ignored Retry-After: {gap:?}"
        );
        assert!(
            gap < Duration::from_millis(4000),
            "retry waited much longer than Retry-After: {gap:?}"
        );
    }

    #[test]
    fn finish_emits_done_without_done_marker() {
        let mut decoder = OpenAiDecoder::new();
        let _ = collect(
            &mut decoder,
            &[r#"{"choices":[{"delta":{"content":"x"}}]}"#],
        );
        let tail = decoder.finish();
        assert!(matches!(tail.last(), Some(Ok(StreamEvent::Done { .. }))));
    }

    #[test]
    fn probe_returns_models_and_rate_limit_quota() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::time::Duration;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut data = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let count = stream.read(&mut buf).unwrap();
                if count == 0 {
                    break;
                }
                data.extend_from_slice(&buf[..count]);
                if data.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            let body = r#"{"data":[{"id":"gpt-5"},{"id":"gpt-5-mini"}]}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nx-ratelimit-limit-requests: 500\r\nx-ratelimit-remaining-requests: 499\r\nx-ratelimit-limit-tokens: 30000\r\nx-ratelimit-remaining-tokens: 29950\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let provider = OpenAiProvider::new(
                "openai",
                Some("key".to_string()),
                Some(format!("http://{addr}/v1")),
            )
            .unwrap();
            let probe = tokio::time::timeout(Duration::from_secs(5), provider.probe())
                .await
                .unwrap()
                .unwrap();
            let ids: Vec<&str> = probe.models.iter().map(|m| m.id.as_str()).collect();
            assert_eq!(ids, vec!["gpt-5", "gpt-5-mini"]);
            let quota = probe.quota.expect("quota headers were parsed");
            assert_eq!(quota.requests_limit, Some(500));
            assert_eq!(quota.requests_remaining, Some(499));
            assert_eq!(quota.tokens_limit, Some(30000));
            assert_eq!(quota.tokens_remaining, Some(29950));
            assert_eq!(quota.summary(), "requests 499/500, tokens 29950/30000");
        });
        server.join().unwrap();
    }
}
