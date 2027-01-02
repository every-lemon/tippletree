use std::collections::VecDeque;
use std::pin::Pin;

use futures_util::{stream::unfold, Stream, StreamExt};

use crate::sse::{SseEvent, SseParser};
use tokio::sync::broadcast::Receiver;

use crate::types::{
    is_context_overflow_text, ChatRequest, ModelInfo, ProviderError, ProviderProbe, ProviderQuota,
    ProviderWaitNotice, StreamEvent,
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

    async fn probe(&self) -> Result<ProviderProbe, ProviderError> {
        Ok(ProviderProbe {
            models: self.list_models().await?,
            quota: None,
        })
    }

    async fn stream_chat(&self, request: ChatRequest) -> Result<ChatStream, ProviderError>;

    fn subscribe_waits(&self) -> Option<Receiver<ProviderWaitNotice>> {
        None
    }
}

pub fn quota_from_headers(
    headers: &reqwest::header::HeaderMap,
    prefix: &str,
) -> Option<ProviderQuota> {
    let read = |name: &str| {
        headers
            .get(format!("{prefix}{name}"))
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<u64>().ok())
    };
    let quota = ProviderQuota {
        requests_limit: read("limit-requests"),
        requests_remaining: read("remaining-requests"),
        tokens_limit: read("limit-tokens"),
        tokens_remaining: read("remaining-tokens"),
    };
    if quota.is_empty() {
        None
    } else {
        Some(quota)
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
    let mut parts: Vec<&str> = value.split_whitespace().collect();
    if parts.len() == 6 && parts[0].ends_with(',') {
        parts.remove(0);
    }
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
    if (status == 400 || status == 413 || status == 422) && is_context_overflow_text(&detail) {
        return ProviderError::ContextOverflow(detail);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::StopReason;
    use serde_json::json;

    #[derive(Default)]
    struct EchoDecoder {
        done: bool,
    }

    impl StreamDecoder for EchoDecoder {
        fn decode(&mut self, event: &SseEvent) -> Vec<Result<StreamEvent, ProviderError>> {
            let mut out = Vec::new();
            if event.data == "[DONE]" {
                self.done = true;
                out.push(Ok(StreamEvent::Done {
                    stop_reason: StopReason::EndTurn,
                }));
                return out;
            }
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&event.data) {
                if let Some(text) = value.get("text").and_then(|value| value.as_str()) {
                    out.push(Ok(StreamEvent::TextDelta {
                        text: text.to_string(),
                    }));
                }
            }
            out
        }

        fn finish(&mut self) -> Vec<Result<StreamEvent, ProviderError>> {
            if self.done {
                return Vec::new();
            }
            vec![Ok(StreamEvent::Done {
                stop_reason: StopReason::MaxTokens,
            })]
        }
    }

    struct FailingDecoder;

    impl StreamDecoder for FailingDecoder {
        fn decode(&mut self, _event: &SseEvent) -> Vec<Result<StreamEvent, ProviderError>> {
            vec![Err(ProviderError::Protocol {
                status: None,
                message: "bad chunk".to_string(),
            })]
        }
    }

    #[test]
    fn parse_retry_after_reads_seconds_and_http_dates() {
        assert_eq!(parse_retry_after(Some("2")), Some(2_000));
        assert_eq!(parse_retry_after(Some(" 1.5 ")), Some(1_500));
        assert_eq!(parse_retry_after(Some("0")), Some(0));
        assert_eq!(parse_retry_after(Some("")), None);
        assert_eq!(parse_retry_after(None), None);
        assert_eq!(parse_retry_after(Some("-1")), None);
        assert_eq!(parse_retry_after(Some("soon")), None);
        assert_eq!(parse_retry_after(Some("NaN")), None);
        assert_eq!(parse_retry_after(Some("21 Oct 2015 07:28:00 GMT")), Some(0));
        assert_eq!(
            parse_retry_after(Some("Wed, 21 Oct 2015 07:28:00 GMT")),
            Some(0)
        );
        assert!(
            parse_retry_after(Some("Wed, 21 Oct 2099 07:28:00 GMT"))
                .is_some_and(|millis| millis > 1_000_000_000_000),
            "a future http date should resolve to a delay"
        );
        assert_eq!(parse_retry_after(Some("21 Oct 2015 07:28")), None);
        assert_eq!(parse_retry_after(Some("21 Oct")), None);
        assert_eq!(parse_retry_after(Some("21 Foo 2015 07:28:00 GMT")), None);
    }

    #[test]
    fn status_error_maps_authentication_rate_limit_and_overflow() {
        assert_eq!(
            status_error(401, "  bad key \n".to_string(), None),
            ProviderError::Auth("bad key".to_string())
        );
        assert_eq!(
            status_error(403, "forbidden".to_string(), None),
            ProviderError::Auth("forbidden".to_string())
        );
        assert_eq!(
            status_error(429, "slow down".to_string(), Some("3")),
            ProviderError::RateLimit {
                message: "slow down".to_string(),
                retry_after_ms: Some(3_000),
            }
        );
        assert_eq!(
            status_error(529, "overloaded".to_string(), None),
            ProviderError::RateLimit {
                message: "overloaded".to_string(),
                retry_after_ms: None,
            }
        );
        assert_eq!(
            status_error(
                400,
                "This model's maximum context length is 8192".to_string(),
                None
            ),
            ProviderError::ContextOverflow(
                "This model's maximum context length is 8192".to_string()
            )
        );
        assert_eq!(
            status_error(413, "request too large".to_string(), None),
            ProviderError::ContextOverflow("request too large".to_string())
        );
        assert_eq!(
            status_error(422, "too many tokens".to_string(), None),
            ProviderError::ContextOverflow("too many tokens".to_string())
        );
        assert_eq!(
            status_error(400, "invalid request".to_string(), None),
            ProviderError::Protocol {
                status: Some(400),
                message: "invalid request".to_string(),
            }
        );
        assert_eq!(
            status_error(502, "   ".to_string(), None),
            ProviderError::Protocol {
                status: Some(502),
                message: "http status 502".to_string(),
            }
        );
    }

    #[test]
    fn normalize_error_rewrites_transport_and_status_errors() {
        assert_eq!(
            normalize_error(ProviderError::Status {
                status: 429,
                body: "slow".to_string(),
            }),
            ProviderError::RateLimit {
                message: "slow".to_string(),
                retry_after_ms: None,
            }
        );
        assert_eq!(
            normalize_error(ProviderError::Http("reset".to_string())),
            ProviderError::Network("reset".to_string())
        );
        assert_eq!(
            normalize_error(ProviderError::Parse("truncated".to_string())),
            ProviderError::Protocol {
                status: None,
                message: "truncated".to_string(),
            }
        );
        assert_eq!(
            normalize_error(ProviderError::Auth("expired".to_string())),
            ProviderError::Auth("expired".to_string())
        );
        assert_eq!(
            normalize_error(ProviderError::Status {
                status: 400,
                body: "bad".to_string(),
            }),
            ProviderError::Protocol {
                status: Some(400),
                message: "bad".to_string(),
            }
        );
    }

    #[test]
    fn parse_error_payload_extracts_message_and_retryable_codes() {
        assert_eq!(
            parse_error_payload(&json!({"message": "boom"}), "fallback"),
            ("boom".to_string(), false)
        );
        assert_eq!(
            parse_error_payload(&json!({"error": {"message": "nested"}}), "fallback"),
            ("nested".to_string(), false)
        );
        assert_eq!(
            parse_error_payload(&json!({}), "fallback"),
            ("fallback".to_string(), false)
        );
        for code in [
            "rate_limit_error",
            "rate_limit_exceeded",
            "overloaded_error",
            "server_error",
            "api_error",
            "timeout_error",
            "service_unavailable",
        ] {
            let (_, retryable) = parse_error_payload(&json!({"message": "m", "code": code}), "f");
            assert!(retryable, "code {code} should be retryable");
        }
        let (_, retryable) = parse_error_payload(
            &json!({"error": {"type": "overloaded_error", "message": "later"}}),
            "f",
        );
        assert!(retryable);
        let (_, retryable) = parse_error_payload(&json!({"type": "api_error"}), "f");
        assert!(retryable);
        let (_, retryable) = parse_error_payload(&json!({"code": "invalid_request_error"}), "f");
        assert!(!retryable);
        let (message, retryable) = parse_error_payload(
            &json!({"message": "custom", "error": {"code": "server_error"}}),
            "f",
        );
        assert_eq!(message, "custom");
        assert!(retryable);
    }

    #[tokio::test]
    async fn sse_response_stream_decodes_chunks_until_done() {
        let chunks: Vec<reqwest::Result<bytes::Bytes>> = vec![
            Ok(bytes::Bytes::from_static(
                b"data: {\"text\":\"hel\"}\n\ndata: {\"text\":\"lo\"}\n\ndata: [DONE]\n\n",
            )),
            Ok(bytes::Bytes::from_static(
                b"data: {\"text\":\"ignored\"}\n\n",
            )),
        ];
        let stream =
            sse_response_stream(futures_util::stream::iter(chunks), EchoDecoder::default());
        let events: Vec<Result<StreamEvent, ProviderError>> = stream.collect().await;
        let events: Vec<StreamEvent> = events.into_iter().map(|item| item.unwrap()).collect();
        assert_eq!(
            events,
            vec![
                StreamEvent::TextDelta {
                    text: "hel".to_string()
                },
                StreamEvent::TextDelta {
                    text: "lo".to_string()
                },
                StreamEvent::Done {
                    stop_reason: StopReason::EndTurn
                },
                StreamEvent::TextDelta {
                    text: "ignored".to_string()
                }
            ]
        );
    }

    #[tokio::test]
    async fn sse_response_stream_flushes_trailing_data_and_decoder_finish() {
        let chunks: Vec<reqwest::Result<bytes::Bytes>> =
            vec![Ok(bytes::Bytes::from_static(b"data: {\"text\":\"tail\"}"))];
        let stream =
            sse_response_stream(futures_util::stream::iter(chunks), EchoDecoder::default());
        let events: Vec<Result<StreamEvent, ProviderError>> = stream.collect().await;
        let events: Vec<StreamEvent> = events.into_iter().map(|item| item.unwrap()).collect();
        assert_eq!(
            events,
            vec![
                StreamEvent::TextDelta {
                    text: "tail".to_string()
                },
                StreamEvent::Done {
                    stop_reason: StopReason::MaxTokens
                }
            ]
        );
    }

    #[tokio::test]
    async fn sse_response_stream_surfaces_decoder_errors() {
        let chunks: Vec<reqwest::Result<bytes::Bytes>> =
            vec![Ok(bytes::Bytes::from_static(b"data: whatever\n\n"))];
        let stream = sse_response_stream(futures_util::stream::iter(chunks), FailingDecoder);
        let events: Vec<Result<StreamEvent, ProviderError>> = stream.collect().await;
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].as_ref().unwrap_err(),
            &ProviderError::Protocol {
                status: None,
                message: "bad chunk".to_string(),
            }
        );
    }
}
