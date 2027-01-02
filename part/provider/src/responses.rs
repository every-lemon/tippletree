use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Map, Value};

use crate::catalog::model_with_fallback;
use crate::provider::{parse_error_payload, StreamDecoder};
use crate::sse::SseEvent;
use crate::types::{
    ChatRequest, Content, ModelInfo, ProviderError, Role, StopReason, StreamEvent, TokenUsage,
};

pub const RESPONSES_API_PATH: &str = "/responses";

pub fn models_endpoint(base_url: &str) -> String {
    format!("{}/models", base_url.trim_end_matches('/'))
}

fn input_text(text: &str) -> Value {
    json!({"type": "input_text", "text": text})
}

fn input_image(image: &crate::image::ImageContent) -> Value {
    let data = image.base64().unwrap_or_default();
    json!({
        "type": "input_image",
        "image_url": format!("data:{};base64,{}", image.media_type, data)
    })
}

fn function_call_output(call_id: &str, output: &str) -> Value {
    json!({
        "type": "function_call_output",
        "call_id": call_id,
        "output": output
    })
}

fn function_call(id: &str, name: &str, input: &Value) -> Value {
    json!({
        "type": "function_call",
        "call_id": id,
        "name": name,
        "arguments": input.to_string()
    })
}

fn input_items(request: &ChatRequest) -> (Option<String>, Vec<Value>) {
    let mut instructions = Vec::new();
    if let Some(system) = &request.system {
        if !system.trim().is_empty() {
            instructions.push(system.clone());
        }
    }
    let mut items = Vec::new();
    for message in &request.messages {
        match message.role {
            Role::System => {
                let text = message.text();
                if !text.trim().is_empty() {
                    instructions.push(text);
                }
            }
            Role::User => {
                let mut parts = Vec::new();
                for block in &message.content {
                    match block {
                        Content::Text { text } => parts.push(input_text(text)),
                        Content::Image(image) => parts.push(input_image(image)),
                        Content::ToolResult {
                            tool_use_id,
                            content,
                            ..
                        } => {
                            if !parts.is_empty() {
                                items.push(
                                    json!({"role": "user", "content": std::mem::take(&mut parts)}),
                                );
                            }
                            items.push(function_call_output(tool_use_id, content));
                        }
                        Content::ToolUse { id, name, input } => {
                            if !parts.is_empty() {
                                items.push(
                                    json!({"role": "user", "content": std::mem::take(&mut parts)}),
                                );
                            }
                            items.push(function_call(id, name, input));
                        }
                        Content::Thinking { .. } => {}
                    }
                }
                if !parts.is_empty() {
                    items.push(json!({"role": "user", "content": parts}));
                }
            }
            Role::Assistant => {
                let mut text_parts = Vec::new();
                for block in &message.content {
                    match block {
                        Content::Text { text } => text_parts.push(text.clone()),
                        Content::ToolUse { id, name, input } => {
                            if !text_parts.is_empty() {
                                items.push(json!({
                                    "role": "assistant",
                                    "content": text_parts.join("\n")
                                }));
                                text_parts.clear();
                            }
                            items.push(function_call(id, name, input));
                        }
                        _ => {}
                    }
                }
                if !text_parts.is_empty() {
                    items.push(json!({
                        "role": "assistant",
                        "content": text_parts.join("\n")
                    }));
                }
            }
            Role::Tool => {
                for block in &message.content {
                    if let Content::ToolResult {
                        tool_use_id,
                        content,
                        ..
                    } = block
                    {
                        items.push(function_call_output(tool_use_id, content));
                    }
                }
            }
        }
    }
    let instructions = if instructions.is_empty() {
        None
    } else {
        Some(instructions.join("\n\n"))
    };
    (instructions, items)
}

pub fn build_request_body(request: &ChatRequest) -> Value {
    let (instructions, input) = input_items(request);
    let mut body = Map::new();
    body.insert("model".to_string(), Value::String(request.model.clone()));
    body.insert("input".to_string(), Value::Array(input));
    body.insert("stream".to_string(), Value::Bool(true));
    if let Some(instructions) = instructions {
        body.insert("instructions".to_string(), Value::String(instructions));
    }
    if let Some(max_tokens) = request.max_tokens {
        body.insert("max_output_tokens".to_string(), json!(max_tokens));
    }
    if let Some(temperature) = request.temperature {
        body.insert("temperature".to_string(), json!(temperature));
    }
    if !request.tools.is_empty() {
        let tools: Vec<Value> = request
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "type": "function",
                    "name": tool.name,
                    "description": tool.description,
                    "parameters": tool.input_schema
                })
            })
            .collect();
        body.insert("tools".to_string(), Value::Array(tools));
    }
    Value::Object(body)
}

fn parse_usage(usage: &Value) -> TokenUsage {
    let cached = usage
        .pointer("/input_tokens_details/cached_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let input = usage
        .get("input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let output = usage
        .get("output_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    TokenUsage {
        input_tokens: input.saturating_sub(cached),
        output_tokens: output,
        cache_creation_input_tokens: 0,
        cache_read_input_tokens: cached,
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
pub struct ResponsesDecoder {
    tools: BTreeMap<String, ToolAccum>,
    completed_items: BTreeSet<String>,
    finish_reason: Option<StopReason>,
    done_sent: bool,
    error_sent: bool,
    had_tool_call: bool,
}

impl ResponsesDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    fn update_tool(
        &mut self,
        key: &str,
        item: &Value,
        out: &mut Vec<Result<StreamEvent, ProviderError>>,
    ) {
        let call_id = item
            .get("call_id")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .or_else(|| item.get("id").and_then(Value::as_str))
            .unwrap_or(key)
            .to_string();
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let arguments = item.get("arguments").and_then(Value::as_str).unwrap_or("");
        let entry = self.tools.entry(key.to_string()).or_default();
        if !call_id.is_empty() && (entry.id.is_empty() || entry.id.as_str() == key) {
            entry.id = call_id;
        }
        if !name.is_empty() {
            entry.name = name;
        }
        if !arguments.is_empty() && entry.arguments.is_empty() {
            entry.arguments = arguments.to_string();
        }
        if !entry.started && !entry.name.is_empty() {
            entry.started = true;
            out.push(Ok(StreamEvent::ToolCallStart {
                id: entry.id.clone(),
                name: entry.name.clone(),
            }));
        }
    }

    fn complete_tool(
        &mut self,
        key: &str,
        item: &Value,
        out: &mut Vec<Result<StreamEvent, ProviderError>>,
    ) {
        if self.completed_items.contains(key) {
            return;
        }
        self.update_tool(key, item, out);
        self.completed_items.insert(key.to_string());
        let Some(accumulator) = self.tools.remove(key) else {
            return;
        };
        if accumulator.name.is_empty() {
            return;
        }
        let arguments = if accumulator.arguments.trim().is_empty() {
            json!({})
        } else {
            match serde_json::from_str(&accumulator.arguments) {
                Ok(value) => value,
                Err(err) => {
                    out.push(Err(ProviderError::Parse(format!(
                        "responses tool arguments json: {err}"
                    ))));
                    return;
                }
            }
        };
        self.had_tool_call = true;
        out.push(Ok(StreamEvent::ToolCallDone {
            id: accumulator.id,
            name: accumulator.name,
            arguments,
        }));
    }

    fn finalize(&mut self) -> Vec<Result<StreamEvent, ProviderError>> {
        let mut out = Vec::new();
        if self.error_sent {
            return out;
        }
        let tools = std::mem::take(&mut self.tools);
        for (key, accumulator) in tools {
            if self.completed_items.contains(&key) {
                continue;
            }
            if !accumulator.name.is_empty() {
                if !accumulator.started {
                    out.push(Ok(StreamEvent::ToolCallStart {
                        id: accumulator.id.clone(),
                        name: accumulator.name.clone(),
                    }));
                }
                let arguments = if accumulator.arguments.trim().is_empty() {
                    json!({})
                } else {
                    match serde_json::from_str(&accumulator.arguments) {
                        Ok(value) => value,
                        Err(err) => {
                            out.push(Err(ProviderError::Parse(format!(
                                "responses tool arguments json: {err}"
                            ))));
                            continue;
                        }
                    }
                };
                self.had_tool_call = true;
                out.push(Ok(StreamEvent::ToolCallDone {
                    id: accumulator.id,
                    name: accumulator.name,
                    arguments,
                }));
            }
        }
        if !self.done_sent {
            self.done_sent = true;
            let reason = self.finish_reason.clone().unwrap_or(if self.had_tool_call {
                StopReason::ToolUse
            } else {
                StopReason::EndTurn
            });
            out.push(Ok(StreamEvent::Done {
                stop_reason: reason,
            }));
        }
        out
    }
}

impl StreamDecoder for ResponsesDecoder {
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
                    "responses event json: {err}"
                )))];
            }
        };
        let kind = payload
            .get("type")
            .and_then(Value::as_str)
            .or(event.event.as_deref())
            .unwrap_or("");
        if let Some(error) = payload.get("error") {
            if !error.is_null() {
                let (message, retryable) = parse_error_payload(&payload, "unknown responses error");
                self.error_sent = true;
                out.push(Ok(StreamEvent::Error { message, retryable }));
                return out;
            }
        }
        match kind {
            "response.output_text.delta" => {
                if let Some(delta) = payload.get("delta").and_then(Value::as_str) {
                    if !delta.is_empty() {
                        out.push(Ok(StreamEvent::TextDelta {
                            text: delta.to_string(),
                        }));
                    }
                }
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                if let Some(delta) = payload.get("delta").and_then(Value::as_str) {
                    if !delta.is_empty() {
                        out.push(Ok(StreamEvent::ReasoningDelta {
                            text: delta.to_string(),
                        }));
                    }
                }
            }
            "response.output_item.added" => {
                if let Some(item) = payload.get("item") {
                    if item.get("type").and_then(Value::as_str) == Some("function_call") {
                        let key = item
                            .get("id")
                            .and_then(Value::as_str)
                            .or_else(|| item.get("call_id").and_then(Value::as_str))
                            .unwrap_or("")
                            .to_string();
                        self.update_tool(&key, item, &mut out);
                    }
                }
            }
            "response.function_call_arguments.delta" => {
                let key = payload
                    .get("item_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let delta = payload.get("delta").and_then(Value::as_str).unwrap_or("");
                if !delta.is_empty() {
                    let entry = self.tools.entry(key.clone()).or_default();
                    if entry.id.is_empty() {
                        entry.id = key;
                    }
                    let id = entry.id.clone();
                    entry.arguments.push_str(delta);
                    out.push(Ok(StreamEvent::ToolCallDelta {
                        id,
                        arguments_delta: delta.to_string(),
                    }));
                }
            }
            "response.output_item.done" => {
                if let Some(item) = payload.get("item") {
                    if item.get("type").and_then(Value::as_str) == Some("function_call") {
                        let key = item
                            .get("id")
                            .and_then(Value::as_str)
                            .or_else(|| item.get("call_id").and_then(Value::as_str))
                            .unwrap_or("")
                            .to_string();
                        self.complete_tool(&key, item, &mut out);
                    }
                }
            }
            "response.completed" | "response.incomplete" => {
                if let Some(response) = payload.get("response") {
                    if let Some(usage) = response.get("usage") {
                        out.push(Ok(StreamEvent::Usage(parse_usage(usage))));
                    }
                    if let Some(items) = response.get("output").and_then(Value::as_array) {
                        for item in items {
                            if item.get("type").and_then(Value::as_str) == Some("function_call") {
                                let key = item
                                    .get("id")
                                    .and_then(Value::as_str)
                                    .or_else(|| item.get("call_id").and_then(Value::as_str))
                                    .unwrap_or("")
                                    .to_string();
                                self.complete_tool(&key, item, &mut out);
                            }
                        }
                    }
                    if kind == "response.incomplete" {
                        self.finish_reason = Some(StopReason::MaxTokens);
                    }
                }
                out.extend(self.finalize());
            }
            "response.failed" => {
                let (message, retryable) = parse_error_payload(
                    payload.get("response").unwrap_or(&payload),
                    "responses failed",
                );
                self.error_sent = true;
                out.push(Ok(StreamEvent::Error { message, retryable }));
            }
            _ => {}
        }
        out
    }

    fn finish(&mut self) -> Vec<Result<StreamEvent, ProviderError>> {
        self.finalize()
    }
}

pub fn is_responses_unsupported(error: &ProviderError) -> bool {
    match error {
        ProviderError::Unsupported(_) => true,
        ProviderError::Protocol { status, message } => {
            let lowered = message.to_ascii_lowercase();
            if matches!(status, Some(404 | 405)) {
                return true;
            }
            matches!(status, Some(400 | 422))
                && (lowered.contains("unsupported")
                    || lowered.contains("not supported")
                    || lowered.contains("unknown endpoint")
                    || lowered.contains("responses api"))
        }
        _ => false,
    }
}

pub fn model_list_from_payload(payload: &Value) -> Vec<ModelInfo> {
    let mut models = Vec::new();
    if let Some(items) = payload.get("data").and_then(Value::as_array) {
        for item in items {
            if let Some(id) = item.get("id").and_then(Value::as_str) {
                models.push(model_with_fallback("openai", id));
            }
        }
    }
    models
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Message, ToolDef};

    fn collect(
        decoder: &mut ResponsesDecoder,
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
    fn builds_responses_request_body() {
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
            system: Some("be brief".to_string()),
            tools: vec![ToolDef {
                name: "shell".to_string(),
                description: "run".to_string(),
                input_schema: json!({"type": "object"}),
            }],
            max_tokens: Some(256),
            temperature: Some(0.5),
            stop_sequences: Vec::new(),
            thinking_budget_tokens: None,
        };
        let body = build_request_body(&request);
        assert_eq!(body["model"], "gpt-5");
        assert_eq!(body["stream"], true);
        assert_eq!(body["instructions"], "be brief");
        assert_eq!(body["max_output_tokens"], 256);
        assert_eq!(body["input"][0]["role"], "user");
        assert_eq!(body["input"][0]["content"][0]["type"], "input_text");
        assert_eq!(body["input"][1]["type"], "function_call");
        assert_eq!(body["input"][1]["call_id"], "call_1");
        assert_eq!(body["input"][2]["type"], "function_call_output");
        assert_eq!(body["input"][2]["output"], "out");
        assert_eq!(body["tools"][0]["type"], "function");
        assert_eq!(body["tools"][0]["name"], "shell");
        assert_eq!(body["tools"][0]["parameters"]["type"], "object");
    }

    #[test]
    fn decodes_text_tool_calls_and_usage() {
        let mut decoder = ResponsesDecoder::new();
        let events = collect(
            &mut decoder,
            &[
                r#"{"type":"response.output_text.delta","delta":"Hi"}"#,
                r#"{"type":"response.output_item.added","item":{"type":"function_call","id":"item_1","call_id":"call_1","name":"shell","arguments":""}}"#,
                r#"{"type":"response.function_call_arguments.delta","item_id":"item_1","delta":"{\"cmd\":"}"#,
                r#"{"type":"response.function_call_arguments.delta","item_id":"item_1","delta":"\"ls\"}"}"#,
                r#"{"type":"response.output_item.done","item":{"type":"function_call","id":"item_1","call_id":"call_1","name":"shell","arguments":"{\"cmd\":\"ls\"}"}}"#,
                r#"{"type":"response.completed","response":{"usage":{"input_tokens":12,"output_tokens":4,"input_tokens_details":{"cached_tokens":2}},"output":[]}}"#,
            ],
        );
        let events: Vec<StreamEvent> = events.into_iter().map(Result::unwrap).collect();
        assert!(matches!(&events[0], StreamEvent::TextDelta { text } if text == "Hi"));
        assert!(
            matches!(&events[1], StreamEvent::ToolCallStart { id, name } if id == "call_1" && name == "shell")
        );
        assert!(
            matches!(&events[2], StreamEvent::ToolCallDelta { arguments_delta, .. } if arguments_delta == "{\"cmd\":")
        );
        assert!(
            matches!(&events[4], StreamEvent::ToolCallDone { id, name, arguments } if id == "call_1" && name == "shell" && arguments == &json!({"cmd": "ls"}))
        );
        assert!(
            matches!(&events[5], StreamEvent::Usage(usage) if usage.input_tokens == 10 && usage.output_tokens == 4 && usage.cache_read_input_tokens == 2)
        );
        assert!(matches!(
            &events[6],
            StreamEvent::Done {
                stop_reason: StopReason::ToolUse
            }
        ));
    }

    #[test]
    fn tool_call_deltas_before_item_added_keep_call_id() {
        let mut decoder = ResponsesDecoder::new();
        let events = collect(
            &mut decoder,
            &[
                r#"{"type":"response.function_call_arguments.delta","item_id":"item_1","delta":"{\"cmd\":"}"#,
                r#"{"type":"response.function_call_arguments.delta","item_id":"item_1","delta":"\"ls\"}"}"#,
                r#"{"type":"response.output_item.done","item":{"type":"function_call","id":"item_1","call_id":"call_1","name":"shell","arguments":"{\"cmd\":\"ls\"}"}}"#,
            ],
        );
        let mut events: Vec<StreamEvent> = events.into_iter().map(Result::unwrap).collect();
        events.extend(decoder.finish().into_iter().map(Result::unwrap));
        assert!(events
            .iter()
            .any(|event| matches!(event, StreamEvent::ToolCallStart { id, .. } if id == "call_1")));
        let done = events
            .iter()
            .find_map(|event| match event {
                StreamEvent::ToolCallDone {
                    id,
                    name,
                    arguments,
                } => Some((id, name, arguments)),
                _ => None,
            })
            .expect("tool call done");
        assert_eq!(done.0, "call_1");
        assert_eq!(done.1, "shell");
        assert_eq!(done.2, &json!({"cmd": "ls"}));
        assert!(matches!(
            events.last(),
            Some(StreamEvent::Done {
                stop_reason: StopReason::ToolUse
            })
        ));
    }

    #[test]
    fn decodes_plain_completed_response() {
        let mut decoder = ResponsesDecoder::new();
        let events = collect(
            &mut decoder,
            &[
                r#"{"type":"response.output_text.delta","delta":"Hello"}"#,
                r#"{"type":"response.completed","response":{"usage":{"input_tokens":5,"output_tokens":2},"output":[]}}"#,
            ],
        );
        let events: Vec<StreamEvent> = events.into_iter().map(Result::unwrap).collect();
        assert!(matches!(&events[0], StreamEvent::TextDelta { text } if text == "Hello"));
        assert!(
            matches!(&events[1], StreamEvent::Usage(usage) if usage.input_tokens == 5 && usage.output_tokens == 2)
        );
        assert!(matches!(
            &events[2],
            StreamEvent::Done {
                stop_reason: StopReason::EndTurn
            }
        ));
    }
}
