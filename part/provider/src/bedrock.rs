use std::collections::{BTreeMap, VecDeque};
use std::time::{SystemTime, UNIX_EPOCH};

use futures_util::{stream::unfold, Stream, StreamExt};
use serde_json::{json, Map, Value};
use tipple_config::Config;

use crate::catalog::model_with_fallback;
use crate::eventstream::EventStreamDecoder;
use crate::provider::{parse_error_payload, ChatStream, Provider, StreamDecoder};
use crate::sigv4::{format_amz_date, sign_headers, AwsCredentials};
use crate::types::{
    ChatRequest, Content, ModelInfo, ProviderError, Role, StopReason, StreamEvent, TokenUsage,
};

pub const DEFAULT_REGION: &str = "us-east-1";

pub fn credentials_from_lookup(lookup: &dyn Fn(&str) -> Option<String>) -> Option<AwsCredentials> {
    let access = lookup("AWS_ACCESS_KEY_ID")?;
    let secret = lookup("AWS_SECRET_ACCESS_KEY")?;
    let region = lookup("AWS_REGION")
        .or_else(|| lookup("AWS_DEFAULT_REGION"))
        .unwrap_or_else(|| DEFAULT_REGION.to_string());
    let mut credentials = AwsCredentials::new(access, secret, region);
    if let Some(token) = lookup("AWS_SESSION_TOKEN").or_else(|| lookup("AWS_SECURITY_TOKEN")) {
        credentials = credentials.with_session_token(token);
    }
    Some(credentials)
}

pub fn credentials_from_config(
    config: &Config,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Option<AwsCredentials> {
    if let Some(credentials) = credentials_from_lookup(lookup) {
        return Some(credentials);
    }
    let entry = config.provider_config("bedrock")?;
    let raw = entry.api_key.as_deref()?;
    let mut parts = raw.split(':');
    let access = parts.next()?.to_string();
    let secret = parts.next()?.to_string();
    let token = parts.next().map(str::to_string);
    let region = lookup("AWS_REGION")
        .or_else(|| lookup("AWS_DEFAULT_REGION"))
        .or_else(|| {
            entry
                .region
                .clone()
                .filter(|value| !value.trim().is_empty())
        })
        .unwrap_or_else(|| {
            entry
                .base_url
                .clone()
                .filter(|value| !value.starts_with("http"))
                .unwrap_or_else(|| DEFAULT_REGION.to_string())
        });
    let mut credentials = AwsCredentials::new(access, secret, region);
    if let Some(token) = token {
        credentials = credentials.with_session_token(token);
    }
    Some(credentials)
}

fn host_of(endpoint: &str) -> String {
    endpoint
        .strip_prefix("https://")
        .or_else(|| endpoint.strip_prefix("http://"))
        .unwrap_or(endpoint)
        .split('/')
        .next()
        .unwrap_or(endpoint)
        .to_string()
}

fn epoch_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, Clone)]
pub struct BedrockProvider {
    name: String,
    credentials: AwsCredentials,
    runtime_endpoint: String,
    control_endpoint: String,
    client: reqwest::Client,
}

impl BedrockProvider {
    pub fn new(credentials: AwsCredentials) -> Self {
        let region = credentials.region.clone();
        Self::with_endpoints(
            credentials,
            format!("https://bedrock-runtime.{region}.amazonaws.com"),
            format!("https://bedrock.{region}.amazonaws.com"),
        )
    }

    pub fn with_endpoints(
        credentials: AwsCredentials,
        runtime_endpoint: impl Into<String>,
        control_endpoint: impl Into<String>,
    ) -> Self {
        Self {
            name: "bedrock".to_string(),
            credentials,
            runtime_endpoint: runtime_endpoint.into().trim_end_matches('/').to_string(),
            control_endpoint: control_endpoint.into().trim_end_matches('/').to_string(),
            client: reqwest::Client::new(),
        }
    }

    pub fn from_config(config: &Config) -> Option<Self> {
        Self::from_config_with_env(config, &|key| std::env::var(key).ok())
    }

    pub fn from_config_with_env(
        config: &Config,
        lookup: &dyn Fn(&str) -> Option<String>,
    ) -> Option<Self> {
        let credentials = credentials_from_config(config, lookup)?;
        let mut provider = Self::new(credentials);
        if let Some(entry) = config.provider_config("bedrock") {
            if let Some(url) = &entry.base_url {
                if url.starts_with("http") {
                    let runtime = url.trim_end_matches('/').to_string();
                    let control = runtime.replace("bedrock-runtime", "bedrock");
                    provider.runtime_endpoint = runtime;
                    provider.control_endpoint = control;
                }
            }
        }
        Some(provider)
    }

    pub fn region(&self) -> &str {
        &self.credentials.region
    }

    pub fn converse_endpoint(&self, model: &str) -> String {
        format!("{}/model/{model}/converse-stream", self.runtime_endpoint)
    }

    pub fn foundation_models_endpoint(&self) -> String {
        format!("{}/foundation-models", self.control_endpoint)
    }

    fn authorization_headers(
        &self,
        method: &str,
        endpoint: &str,
        path: &str,
        extra_headers: &[(String, String)],
        body: &[u8],
    ) -> Vec<(String, String)> {
        let host = host_of(endpoint);
        let amz_date = format_amz_date(epoch_seconds());
        sign_headers(
            &self.credentials,
            "bedrock",
            method,
            &host,
            path,
            "",
            extra_headers,
            body,
            &amz_date,
        )
    }

    async fn signed_request(
        &self,
        method: &str,
        endpoint: &str,
        path: &str,
        body: Option<&[u8]>,
        accept: &str,
    ) -> Result<reqwest::Response, ProviderError> {
        let payload = body.unwrap_or(&[]);
        let extra_headers = vec![
            ("content-type".to_string(), "application/json".to_string()),
            ("accept".to_string(), accept.to_string()),
        ];
        let headers = self.authorization_headers(method, endpoint, path, &extra_headers, payload);
        let url = format!("{endpoint}{path}");
        let client = if let Some(body) = body {
            self.client.post(url).body(body.to_vec())
        } else {
            self.client.get(url)
        };
        let mut builder = client;
        for (name, value) in headers {
            if name == "host" {
                continue;
            }
            builder = builder.header(name, value);
        }
        let response = builder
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
        Ok(response)
    }
}

fn convertible_content(block: &Content) -> Option<Value> {
    match block {
        Content::Text { text } => Some(json!({"text": text})),
        Content::Thinking { .. } => None,
        Content::ToolUse { id, name, input } => Some(json!({
            "toolUse": {"toolUseId": id, "name": name, "input": input}
        })),
        Content::Image(image) => Some(json!({
            "image": {
                "format": match image.media_type.as_str() {
                    "image/png" => "png",
                    "image/jpeg" | "image/jpg" => "jpeg",
                    "image/gif" => "gif",
                    "image/webp" => "webp",
                    _ => "png",
                },
                "source": {
                    "bytes": image.base64().unwrap_or_default(),
                }
            }
        })),
        Content::ToolResult {
            tool_use_id,
            content,
            is_error,
        } => Some(json!({
            "toolResult": {
                "toolUseId": tool_use_id,
                "content": [{"text": content}],
                "status": if *is_error { "error" } else { "success" }
            }
        })),
    }
}

pub fn build_converse_body(request: &ChatRequest) -> Value {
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
        let blocks: Vec<Value> = message
            .content
            .iter()
            .filter_map(convertible_content)
            .collect();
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
    let mut body = Map::new();
    if !system_parts.is_empty() {
        body.insert(
            "system".to_string(),
            json!([{"text": system_parts.join("\n\n")}]),
        );
    }
    let converted: Vec<Value> = messages
        .into_iter()
        .map(|(role, content)| json!({"role": role, "content": content}))
        .collect();
    body.insert("messages".to_string(), Value::Array(converted));
    if !request.tools.is_empty() {
        let tools: Vec<Value> = request
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "toolSpec": {
                        "name": tool.name,
                        "description": tool.description,
                        "inputSchema": {"json": tool.input_schema}
                    }
                })
            })
            .collect();
        body.insert("toolConfig".to_string(), json!({"tools": tools}));
    }
    let mut inference = Map::new();
    if let Some(max_tokens) = request.max_tokens {
        inference.insert("maxTokens".to_string(), json!(max_tokens));
    }
    if let Some(temperature) = request.temperature {
        inference.insert("temperature".to_string(), json!(temperature));
    }
    if !request.stop_sequences.is_empty() {
        inference.insert("stopSequences".to_string(), json!(request.stop_sequences));
    }
    if !inference.is_empty() {
        body.insert("inferenceConfig".to_string(), Value::Object(inference));
    }
    Value::Object(body)
}

fn parse_stop_reason(reason: &str) -> StopReason {
    match reason {
        "end_turn" => StopReason::EndTurn,
        "max_tokens" => StopReason::MaxTokens,
        "stop_sequence" => StopReason::StopSequence,
        "tool_use" => StopReason::ToolUse,
        "guardrail_intervened" | "content_filtered" => StopReason::ContentFilter,
        _ => StopReason::Unknown,
    }
}

#[derive(Debug, Clone, Default)]
struct ToolAccum {
    id: String,
    name: String,
    raw: String,
}

#[derive(Debug, Default)]
pub struct BedrockDecoder {
    tool_calls: BTreeMap<u32, ToolAccum>,
    stop_reason: Option<StopReason>,
    done_sent: bool,
    error_sent: bool,
}

impl BedrockDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn decode_payload(&mut self, payload: &[u8]) -> Vec<Result<StreamEvent, ProviderError>> {
        let mut out = Vec::new();
        let value: Value = match serde_json::from_slice(payload) {
            Ok(value) => value,
            Err(err) => {
                return vec![Err(ProviderError::Parse(format!(
                    "bedrock event json: {err}"
                )))];
            }
        };
        if let Some(start) = value.get("contentBlockStart") {
            let index = start
                .get("contentBlockIndex")
                .and_then(Value::as_u64)
                .unwrap_or(0) as u32;
            if let Some(tool_use) = start.pointer("/start/toolUse") {
                let id = tool_use
                    .get("toolUseId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let name = tool_use
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                self.tool_calls.insert(
                    index,
                    ToolAccum {
                        id: id.clone(),
                        name: name.clone(),
                        raw: String::new(),
                    },
                );
                out.push(Ok(StreamEvent::ToolCallStart { id, name }));
            }
            return out;
        }
        if let Some(delta) = value.get("contentBlockDelta") {
            let index = delta
                .get("contentBlockIndex")
                .and_then(Value::as_u64)
                .unwrap_or(0) as u32;
            if let Some(content) = delta.get("delta") {
                if let Some(text) = content.get("text").and_then(Value::as_str) {
                    if !text.is_empty() {
                        out.push(Ok(StreamEvent::TextDelta {
                            text: text.to_string(),
                        }));
                    }
                }
                if let Some(reasoning) = content
                    .pointer("/reasoningContent/text")
                    .and_then(Value::as_str)
                {
                    if !reasoning.is_empty() {
                        out.push(Ok(StreamEvent::ReasoningDelta {
                            text: reasoning.to_string(),
                        }));
                    }
                }
                if let Some(partial) = content.pointer("/toolUse/input").and_then(Value::as_str) {
                    if let Some(accumulator) = self.tool_calls.get_mut(&index) {
                        accumulator.raw.push_str(partial);
                        out.push(Ok(StreamEvent::ToolCallDelta {
                            id: accumulator.id.clone(),
                            arguments_delta: partial.to_string(),
                        }));
                    }
                }
            }
            return out;
        }
        if let Some(stop) = value.get("contentBlockStop") {
            let index = stop
                .get("contentBlockIndex")
                .and_then(Value::as_u64)
                .unwrap_or(0) as u32;
            if let Some(accumulator) = self.tool_calls.remove(&index) {
                let arguments = if accumulator.raw.trim().is_empty() {
                    json!({})
                } else {
                    match serde_json::from_str(&accumulator.raw) {
                        Ok(value) => value,
                        Err(err) => {
                            return vec![Err(ProviderError::Parse(format!(
                                "bedrock tool input json: {err}"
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
            return out;
        }
        if let Some(stop) = value.get("messageStop") {
            if let Some(reason) = stop.get("stopReason").and_then(Value::as_str) {
                self.stop_reason = Some(parse_stop_reason(reason));
            }
            return out;
        }
        if let Some(metadata) = value.get("metadata") {
            if let Some(usage) = metadata.get("usage") {
                let usage = TokenUsage {
                    input_tokens: usage
                        .get("inputTokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(0) as u32,
                    output_tokens: usage
                        .get("outputTokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(0) as u32,
                    cache_creation_input_tokens: usage
                        .get("cacheWriteInputTokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(0) as u32,
                    cache_read_input_tokens: usage
                        .get("cacheReadInputTokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(0) as u32,
                };
                out.push(Ok(StreamEvent::Usage(usage)));
            }
            return out;
        }
        for key in [
            "throttlingException",
            "validationException",
            "internalServerException",
            "modelStreamErrorException",
            "serviceUnavailableException",
            "accessDeniedException",
        ] {
            if let Some(error) = value.get(key) {
                let (message, _) = parse_error_payload(error, key);
                let retryable = matches!(
                    key,
                    "throttlingException"
                        | "internalServerException"
                        | "serviceUnavailableException"
                );
                self.error_sent = true;
                out.push(Ok(StreamEvent::Error { message, retryable }));
                return out;
            }
        }
        out
    }
}

impl StreamDecoder for BedrockDecoder {
    fn decode(&mut self, event: &crate::sse::SseEvent) -> Vec<Result<StreamEvent, ProviderError>> {
        self.decode_payload(event.data.as_bytes())
    }

    fn finish(&mut self) -> Vec<Result<StreamEvent, ProviderError>> {
        let mut out = Vec::new();
        if self.error_sent || self.done_sent {
            return out;
        }
        self.done_sent = true;
        out.push(Ok(StreamEvent::Done {
            stop_reason: self.stop_reason.clone().unwrap_or(StopReason::EndTurn),
        }));
        out
    }
}

fn event_stream_response<S>(stream: S, decoder: BedrockDecoder) -> ChatStream
where
    S: Stream<Item = reqwest::Result<bytes::Bytes>> + Send + 'static,
{
    let stream = Box::pin(stream);
    let frames = EventStreamDecoder::new();
    let pending: VecDeque<Result<StreamEvent, ProviderError>> = VecDeque::new();
    let unfolded = unfold(
        (stream, frames, decoder, pending, false),
        |(mut stream, mut frames, mut decoder, mut pending, mut finished)| async move {
            loop {
                if let Some(item) = pending.pop_front() {
                    return Some((item, (stream, frames, decoder, pending, finished)));
                }
                if finished {
                    return None;
                }
                match stream.next().await {
                    Some(Ok(chunk)) => {
                        for payload in frames.push(&chunk) {
                            pending.extend(decoder.decode_payload(&payload));
                        }
                    }
                    Some(Err(err)) => {
                        pending.push_back(Err(ProviderError::Network(err.to_string())));
                        finished = true;
                    }
                    None => {
                        frames.finish();
                        pending.extend(decoder.finish());
                        finished = true;
                        if pending.is_empty() {
                            return None;
                        }
                    }
                }
            }
        },
    );
    Box::pin(unfolded)
}

#[async_trait::async_trait]
impl Provider for BedrockProvider {
    fn name(&self) -> &str {
        &self.name
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        let path = "/foundation-models";
        let endpoint = self.control_endpoint.clone();
        let response = self
            .signed_request("GET", &endpoint, path, None, "application/json")
            .await?;
        let payload: Value = response
            .json()
            .await
            .map_err(|err| ProviderError::Parse(err.to_string()))?;
        let mut models = Vec::new();
        if let Some(items) = payload.get("modelSummaries").and_then(Value::as_array) {
            for item in items {
                if let Some(id) = item.get("modelId").and_then(Value::as_str) {
                    models.push(model_with_fallback(&self.name, id));
                }
            }
        }
        Ok(models)
    }

    async fn stream_chat(&self, request: ChatRequest) -> Result<ChatStream, ProviderError> {
        let body = build_converse_body(&request);
        let body_bytes =
            serde_json::to_vec(&body).map_err(|err| ProviderError::Parse(err.to_string()))?;
        let path = format!("/model/{}/converse-stream", request.model);
        let endpoint = self.runtime_endpoint.clone();
        let response = self
            .signed_request(
                "POST",
                &endpoint,
                &path,
                Some(&body_bytes),
                "application/vnd.amazon.eventstream",
            )
            .await?;
        Ok(event_stream_response(
            response.bytes_stream(),
            BedrockDecoder::new(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Message;
    use bytes::Bytes;

    fn collect(
        decoder: &mut BedrockDecoder,
        payloads: &[&str],
    ) -> Vec<Result<StreamEvent, ProviderError>> {
        let mut out = Vec::new();
        for payload in payloads {
            out.extend(decoder.decode_payload(payload.as_bytes()));
        }
        out
    }

    fn env_from(pairs: Vec<(&'static str, &'static str)>) -> impl Fn(&str) -> Option<String> {
        move |key: &str| {
            pairs
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| (*value).to_string())
        }
    }

    #[test]
    fn builds_converse_body() {
        let request = ChatRequest {
            model: "anthropic.claude-sonnet-4-5-20250929-v1:0".to_string(),
            messages: vec![
                Message::user("hi"),
                Message::new(
                    Role::Assistant,
                    vec![Content::tool_use("t1", "shell", json!({"cmd": "ls"}))],
                ),
                Message::new(Role::Tool, vec![Content::tool_result("t1", "out", false)]),
            ],
            system: Some("system".to_string()),
            tools: vec![crate::types::ToolDef {
                name: "shell".to_string(),
                description: "run".to_string(),
                input_schema: json!({"type": "object"}),
            }],
            max_tokens: Some(128),
            temperature: Some(0.1),
            stop_sequences: vec!["STOP".to_string()],
            thinking_budget_tokens: None,
        };
        let body = build_converse_body(&request);
        assert_eq!(body["system"][0]["text"], "system");
        assert_eq!(
            body["messages"][1]["content"][0]["toolUse"]["name"],
            "shell"
        );
        assert_eq!(
            body["messages"][2]["content"][0]["toolResult"]["toolUseId"],
            "t1"
        );
        assert_eq!(body["toolConfig"]["tools"][0]["toolSpec"]["name"], "shell");
        assert_eq!(body["inferenceConfig"]["maxTokens"], 128);
    }

    #[test]
    fn decodes_converse_stream_chunks() {
        let mut decoder = BedrockDecoder::new();
        let events = collect(
            &mut decoder,
            &[
                r#"{"messageStart":{"role":"assistant"}}"#,
                r#"{"contentBlockStart":{"contentBlockIndex":0,"start":{"toolUse":{"toolUseId":"tu1","name":"shell"}}}}"#,
                r#"{"contentBlockDelta":{"contentBlockIndex":0,"delta":{"toolUse":{"input":"{\"cmd\":"}}}}"#,
                r#"{"contentBlockDelta":{"contentBlockIndex":0,"delta":{"toolUse":{"input":"\"ls\"}"}}}}"#,
                r#"{"contentBlockStop":{"contentBlockIndex":0}}"#,
                r#"{"contentBlockDelta":{"contentBlockIndex":1,"delta":{"text":"done"}}}"#,
                r#"{"contentBlockDelta":{"contentBlockIndex":2,"delta":{"reasoningContent":{"text":"hmm"}}}}"#,
                r#"{"metadata":{"usage":{"inputTokens":10,"outputTokens":5,"cacheReadInputTokens":2}}}"#,
                r#"{"messageStop":{"stopReason":"tool_use"}}"#,
            ],
        );
        let events: Vec<StreamEvent> = events.into_iter().map(Result::unwrap).collect();
        assert_eq!(
            events[0],
            StreamEvent::ToolCallStart {
                id: "tu1".to_string(),
                name: "shell".to_string()
            }
        );
        assert!(
            matches!(&events[1], StreamEvent::ToolCallDelta { arguments_delta, .. } if arguments_delta == "{\"cmd\":")
        );
        assert_eq!(
            events[3],
            StreamEvent::ToolCallDone {
                id: "tu1".to_string(),
                name: "shell".to_string(),
                arguments: json!({"cmd": "ls"})
            }
        );
        assert!(matches!(&events[4], StreamEvent::TextDelta { text } if text == "done"));
        assert!(matches!(&events[5], StreamEvent::ReasoningDelta { text } if text == "hmm"));
        assert!(
            matches!(&events[6], StreamEvent::Usage(usage) if usage.input_tokens == 10 && usage.output_tokens == 5 && usage.cache_read_input_tokens == 2)
        );
        let tail = decoder.finish();
        assert!(matches!(
            tail.last(),
            Some(Ok(StreamEvent::Done {
                stop_reason: StopReason::ToolUse
            }))
        ));
    }

    #[test]
    fn surfaces_bedrock_exceptions() {
        let mut decoder = BedrockDecoder::new();
        let events = collect(
            &mut decoder,
            &[r#"{"throttlingException":{"message":"slow down"}}"#],
        );
        match &events[0] {
            Ok(StreamEvent::Error { message, retryable }) => {
                assert_eq!(message, "slow down");
                assert!(retryable);
            }
            other => panic!("unexpected event: {other:?}"),
        }
        assert!(decoder.finish().is_empty());
    }

    #[test]
    fn reads_credentials_from_env_and_config() {
        let env = env_from(vec![
            ("AWS_ACCESS_KEY_ID", "AKIA"),
            ("AWS_SECRET_ACCESS_KEY", "SECRET"),
            ("AWS_SESSION_TOKEN", "TOKEN"),
            ("AWS_REGION", "eu-west-1"),
        ]);
        let credentials = credentials_from_lookup(&env).unwrap();
        assert_eq!(credentials.access_key_id, "AKIA");
        assert_eq!(credentials.secret_access_key, "SECRET");
        assert_eq!(credentials.session_token.as_deref(), Some("TOKEN"));
        assert_eq!(credentials.region, "eu-west-1");

        let mut config = Config::default();
        config.providers.insert(
            "bedrock".to_string(),
            tipple_config::ProviderConfig {
                region: None,
                project: None,
                location: None,
                credentials: None,
                max_concurrent: None,
                api: "chat".to_string(),
                deployment: None,
                api_version: None,
                prompt_cache: true,
                api_key: Some("CONFIGAK:CONFIGSK:CONFIGTOKEN".to_string()),
                base_url: Some("ap-southeast-1".to_string()),
            },
        );
        let empty = env_from(Vec::new());
        let credentials = credentials_from_config(&config, &empty).unwrap();
        assert_eq!(credentials.access_key_id, "CONFIGAK");
        assert_eq!(credentials.secret_access_key, "CONFIGSK");
        assert_eq!(credentials.session_token.as_deref(), Some("CONFIGTOKEN"));
        assert_eq!(credentials.region, "ap-southeast-1");
    }

    #[test]
    fn region_config_key_overrides_the_default_region() {
        let mut config = Config::default();
        config.providers.insert(
            "bedrock".to_string(),
            tipple_config::ProviderConfig {
                api_key: Some("AKIA:SECRET".to_string()),
                region: Some("eu-central-1".to_string()),
                ..Default::default()
            },
        );
        let empty = env_from(Vec::new());
        let credentials = credentials_from_config(&config, &empty).unwrap();
        assert_eq!(credentials.region, "eu-central-1");
        let provider = BedrockProvider::from_config_with_env(&config, &empty).unwrap();
        assert_eq!(
            provider.converse_endpoint("amazon.nova-pro-v1:0"),
            "https://bedrock-runtime.eu-central-1.amazonaws.com/model/amazon.nova-pro-v1:0/converse-stream"
        );
    }

    #[test]
    fn provider_builds_endpoints_from_region() {
        let credentials = AwsCredentials::new("AK", "SK", "us-west-2");
        let provider = BedrockProvider::new(credentials);
        assert_eq!(provider.name(), "bedrock");
        assert_eq!(provider.region(), "us-west-2");
        assert_eq!(
            provider.foundation_models_endpoint(),
            "https://bedrock.us-west-2.amazonaws.com/foundation-models"
        );
        assert_eq!(
            provider.converse_endpoint("amazon.nova-pro-v1:0"),
            "https://bedrock-runtime.us-west-2.amazonaws.com/model/amazon.nova-pro-v1:0/converse-stream"
        );
    }

    #[tokio::test]
    async fn decodes_event_stream_responses() {
        let payload = r#"{"contentBlockDelta":{"contentBlockIndex":0,"delta":{"text":"hello"}}}"#;
        let frame = {
            let total = 16 + payload.len();
            let mut frame = Vec::new();
            frame.extend_from_slice(&(total as u32).to_be_bytes());
            frame.extend_from_slice(&0u32.to_be_bytes());
            frame.extend_from_slice(&0u32.to_be_bytes());
            frame.extend_from_slice(payload.as_bytes());
            let mut hasher = crc32fast::Hasher::new();
            hasher.update(&frame);
            frame.extend_from_slice(&hasher.finalize().to_be_bytes());
            frame
        };
        let source =
            futures_util::stream::iter(vec![Ok::<Bytes, reqwest::Error>(Bytes::from(frame))]);
        let mut stream = event_stream_response(source, BedrockDecoder::new());
        let first = stream.next().await.unwrap().unwrap();
        assert_eq!(
            first,
            StreamEvent::TextDelta {
                text: "hello".to_string()
            }
        );
        let last = stream.next().await.unwrap().unwrap();
        assert!(matches!(last, StreamEvent::Done { .. }));
    }
}
