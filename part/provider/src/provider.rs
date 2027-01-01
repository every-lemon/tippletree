use std::collections::VecDeque;
use std::pin::Pin;

use futures_util::{stream::unfold, Stream, StreamExt};

use crate::sse::{SseEvent, SseParser};
use tokio::sync::broadcast::Receiver;

use crate::types::{
    is_context_overflow_text, ChatRequest, ModelInfo, ProviderError, ProviderWaitNotice,
    StreamEvent,
};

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

    fn subscribe_waits(&self) -> Option<Receiver<ProviderWaitNotice>> {
        None
    }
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
                        pending.push_back(Err(ProviderError::Network(err.to_string())));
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

pub fn parse_retry_after(value: Option<&str>) -> Option<u64> {
    let value = value?.trim();
    if value.is_empty() {
        return None;
    }
    if let Ok(seconds) = value.parse::<f64>() {
        if seconds.is_finite() && seconds >= 0.0 {
            return Some((seconds * 1000.0) as u64);
        }
    }
    let date = chrono_free_http_date_ms(value)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis() as u64;
    Some(date.saturating_sub(now))
}

fn chrono_free_http_date_ms(value: &str) -> Option<u64> {
    let parts: Vec<&str> = value.split_whitespace().collect();
    if parts.len() < 4 {
        return None;
    }
    let time: Vec<&str> = parts[3].split(':').collect();
    if time.len() != 3 {
        return None;
    }
    let hour: u64 = time[0].parse().ok()?;
    let minute: u64 = time[1].parse().ok()?;
    let second: u64 = time[2].parse().ok()?;
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month = months.iter().position(|month| *month == parts[1])? + 1;
    let day: u64 = parts[0].parse().ok()?;
    let year: u64 = parts[2].parse().ok()?;
    let days = days_from_civil(year as i64, month as i64, day as i64) as u64;
    Some((days * 86_400 + hour * 3_600 + minute * 60 + second) * 1000)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = year - if month <= 2 { 1 } else { 0 };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let month_shift = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * month_shift + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn status_error(status: u16, body: String, retry_after: Option<&str>) -> ProviderError {
    let detail = body.trim().to_string();
    let detail = if detail.is_empty() {
        format!("http status {status}")
    } else {
        detail
    };
    if status == 401 || status == 403 {
        return ProviderError::Auth(detail);
    }
    if status == 429 || status == 529 {
        return ProviderError::RateLimit {
            message: detail,
            retry_after_ms: parse_retry_after(retry_after),
        };
    }
    if status == 400 || status == 413 || status == 422 {
        if is_context_overflow_text(&detail) {
            return ProviderError::ContextOverflow(detail);
        }
    }
    ProviderError::Protocol {
        status: Some(status),
        message: detail,
    }
}

pub fn normalize_error(error: ProviderError) -> ProviderError {
    match error {
        ProviderError::Status { status, body } => status_error(status, body, None),
        ProviderError::Http(message) => ProviderError::Network(message),
        ProviderError::Parse(message) => ProviderError::Protocol {
            status: None,
            message,
        },
        other => other,
    }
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
