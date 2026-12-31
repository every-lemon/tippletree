use std::collections::VecDeque;
use std::pin::Pin;

use futures_util::{stream::unfold, Stream, StreamExt};

use crate::sse::{SseEvent, SseParser};
use crate::types::{ChatRequest, ModelInfo, ProviderError, StreamEvent};

pub type ChatStream = Pin<Box<dyn Stream<Item = Result<StreamEvent, ProviderError>> + Send>>;

pub trait StreamDecoder: Send {
    fn decode(&mut self, event: &SseEvent) -> Vec<Result<StreamEvent, ProviderError>>;

    fn finish(&mut self) -> Vec<Result<StreamEvent, ProviderError>> {
        Vec::new()
    }
}

#[async_trait::async_trait]
pub trait Provider: Send + Sync {
    fn name(&self) -> &str;

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError>;

    async fn stream_chat(&self, request: ChatRequest) -> Result<ChatStream, ProviderError>;
}

pub fn sse_response_stream<S, D>(stream: S, decoder: D) -> ChatStream
where
    S: Stream<Item = reqwest::Result<bytes::Bytes>> + Send + 'static,
    D: StreamDecoder + 'static,
{
    let stream = Box::pin(stream);
    let parser = SseParser::new();
    let pending: VecDeque<Result<StreamEvent, ProviderError>> = VecDeque::new();
    let unfolded = unfold(
        (stream, parser, decoder, pending, false),
        |(mut stream, mut parser, mut decoder, mut pending, mut finished)| async move {
            loop {
                if let Some(item) = pending.pop_front() {
                    return Some((item, (stream, parser, decoder, pending, finished)));
                }
                if finished {
                    return None;
                }
                match stream.next().await {
                    Some(Ok(chunk)) => {
                        for event in parser.push_bytes(&chunk) {
                            pending.extend(decoder.decode(&event));
                        }
                    }
                    Some(Err(err)) => {
                        pending.push_back(Err(ProviderError::Http(err.to_string())));
                        finished = true;
                    }
                    None => {
                        for event in parser.finish() {
                            pending.extend(decoder.decode(&event));
                        }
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

pub fn parse_error_payload(value: &serde_json::Value, fallback: &str) -> (String, bool) {
    let message = value
        .get("message")
        .and_then(serde_json::Value::as_str)
        .or_else(|| {
            value
                .get("error")
                .and_then(|error| error.get("message"))
                .and_then(serde_json::Value::as_str)
        })
        .unwrap_or(fallback)
        .to_string();
    let code = value
        .get("code")
        .and_then(serde_json::Value::as_str)
        .or_else(|| value.get("type").and_then(serde_json::Value::as_str))
        .or_else(|| {
            value
                .get("error")
                .and_then(|error| error.get("code"))
                .and_then(serde_json::Value::as_str)
        })
        .or_else(|| {
            value
                .get("error")
                .and_then(|error| error.get("type"))
                .and_then(serde_json::Value::as_str)
        })
        .unwrap_or("");
    let retryable = matches!(
        code,
        "rate_limit_error"
            | "rate_limit_exceeded"
            | "overloaded_error"
            | "server_error"
            | "api_error"
            | "timeout_error"
            | "service_unavailable"
    );
    (message, retryable)
}
