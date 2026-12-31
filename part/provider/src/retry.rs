use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::provider::{normalize_error, ChatStream, Provider};
use crate::types::{ChatRequest, ModelInfo, ProviderError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    pub max_attempts: usize,
    pub base_delay_ms: u64,
    pub max_delay_ms: u64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 4,
            base_delay_ms: 250,
            max_delay_ms: 8_000,
        }
    }
}

pub struct RetryingProvider {
    inner: Arc<dyn Provider>,
    policy: RetryPolicy,
    jitter_counter: AtomicU64,
}

impl RetryingProvider {
    pub fn new(inner: Arc<dyn Provider>, policy: RetryPolicy) -> Self {
        Self {
            inner,
            policy,
            jitter_counter: AtomicU64::new(0),
        }
    }

    pub fn policy(&self) -> RetryPolicy {
        self.policy
    }

    fn delay_ms(&self, attempt: usize, error: &ProviderError) -> u64 {
        if let Some(retry_after) = error.retry_after_ms() {
            return retry_after.min(self.policy.max_delay_ms.max(retry_after));
        }
        let exponent = (attempt.saturating_sub(1)).min(10) as u32;
        let base = self
            .policy
            .base_delay_ms
            .saturating_mul(1u64 << exponent)
            .min(self.policy.max_delay_ms);
        let counter = self.jitter_counter.fetch_add(1, Ordering::SeqCst);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.subsec_nanos() as u64)
            .unwrap_or(0);
        let span = (base / 4).max(1);
        let jitter = (counter.wrapping_mul(6364136223846793005).wrapping_add(nanos)) % span;
        (base + jitter).min(self.policy.max_delay_ms.max(base))
    }

    async fn wait_before_retry(&self, attempt: usize, error: &ProviderError) {
        let delay = self.delay_ms(attempt, error);
        if delay > 0 {
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
    }
}

#[async_trait::async_trait]
impl Provider for RetryingProvider {
    fn name(&self) -> &str {
        self.inner.name()
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        let max_attempts = self.policy.max_attempts.max(1);
        let mut attempt = 1;
        loop {
            match self.inner.list_models().await {
                Ok(models) => return Ok(models),
                Err(error) => {
                    let error = normalize_error(error);
                    if attempt >= max_attempts || !error.retryable() {
                        return Err(error);
                    }
                    self.wait_before_retry(attempt, &error).await;
                    attempt += 1;
                }
            }
        }
    }

    async fn stream_chat(&self, request: ChatRequest) -> Result<ChatStream, ProviderError> {
        let max_attempts = self.policy.max_attempts.max(1);
        let mut attempt = 1;
        loop {
            match self.inner.stream_chat(request.clone()).await {
                Ok(stream) => return Ok(stream),
                Err(error) => {
                    let error = normalize_error(error);
                    if attempt >= max_attempts || !error.retryable() {
                        return Err(error);
                    }
                    self.wait_before_retry(attempt, &error).await;
                    attempt += 1;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use futures_util::StreamExt;

    use super::*;
    use crate::types::{StopReason, StreamEvent};

    struct MockProvider {
        responses: Mutex<VecDeque<Result<Vec<StreamEvent>, ProviderError>>>,
        calls: Mutex<usize>,
    }

    #[async_trait::async_trait]
    impl Provider for MockProvider {
        fn name(&self) -> &str {
            "mock"
        }

        async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
            Ok(Vec::new())
        }

        async fn stream_chat(&self, _request: ChatRequest) -> Result<ChatStream, ProviderError> {
            *self.calls.lock().unwrap() += 1;
            let next = self.responses.lock().unwrap().pop_front().unwrap_or(Ok(vec![
                StreamEvent::Done {
                    stop_reason: StopReason::EndTurn,
                },
            ]));
            match next {
                Ok(events) => Ok(futures_util::stream::iter(events.into_iter().map(Ok)).boxed()),
                Err(error) => Err(error),
            }
        }
    }

    fn expect_error(result: Result<ChatStream, ProviderError>) -> ProviderError {
        match result {
            Ok(_) => panic!("expected provider error"),
            Err(error) => error,
        }
    }

    fn request() -> ChatRequest {
        ChatRequest {
            model: "m".to_string(),
            messages: Vec::new(),
            system: None,
            tools: Vec::new(),
            max_tokens: None,
            temperature: None,
            stop_sequences: Vec::new(),
            thinking_budget_tokens: None,
        }
    }

    #[tokio::test]
    async fn retries_429_and_5xx_until_success() {
        let mock = Arc::new(MockProvider {
            responses: Mutex::new(VecDeque::from(vec![
                Err(ProviderError::Status {
                    status: 429,
                    body: "slow down".to_string(),
                }),
                Err(ProviderError::Status {
                    status: 503,
                    body: "unavailable".to_string(),
                }),
                Ok(vec![StreamEvent::Done {
                    stop_reason: StopReason::EndTurn,
                }]),
            ])),
            calls: Mutex::new(0),
        });
        let provider = RetryingProvider::new(
            mock.clone(),
            RetryPolicy {
                max_attempts: 4,
                base_delay_ms: 1,
                max_delay_ms: 5,
            },
        );
        let mut stream = provider.stream_chat(request()).await.unwrap();
        let event = stream.next().await.unwrap().unwrap();
        assert!(matches!(event, StreamEvent::Done { .. }));
        assert_eq!(*mock.calls.lock().unwrap(), 3);
    }

    #[tokio::test]
    async fn does_not_retry_client_errors_and_classifies_them() {
        let mock = Arc::new(MockProvider {
            responses: Mutex::new(VecDeque::from(vec![Err(ProviderError::Status {
                status: 400,
                body: "bad request".to_string(),
            })])),
            calls: Mutex::new(0),
        });
        let provider = RetryingProvider::new(
            mock.clone(),
            RetryPolicy {
                max_attempts: 4,
                base_delay_ms: 1,
                max_delay_ms: 5,
            },
        );
        let error = expect_error(provider.stream_chat(request()).await);
        assert!(matches!(error, ProviderError::Protocol { status: Some(400), .. }));
        assert_eq!(*mock.calls.lock().unwrap(), 1);
    }

    #[tokio::test]
    async fn honors_retry_after_and_caps_attempts() {
        let mock = Arc::new(MockProvider {
            responses: Mutex::new(VecDeque::from(vec![
                Err(ProviderError::RateLimit {
                    message: "limited".to_string(),
                    retry_after_ms: Some(2),
                }),
                Err(ProviderError::RateLimit {
                    message: "limited".to_string(),
                    retry_after_ms: Some(2),
                }),
            ])),
            calls: Mutex::new(0),
        });
        let provider = RetryingProvider::new(
            mock.clone(),
            RetryPolicy {
                max_attempts: 2,
                base_delay_ms: 1,
                max_delay_ms: 5,
            },
        );
        let error = expect_error(provider.stream_chat(request()).await);
        assert!(matches!(error, ProviderError::RateLimit { .. }));
        assert_eq!(*mock.calls.lock().unwrap(), 2);
    }

    #[tokio::test]
    async fn auth_and_context_overflow_are_typed_and_not_retried() {
        let mock = Arc::new(MockProvider {
            responses: Mutex::new(VecDeque::from(vec![
                Err(ProviderError::Status {
                    status: 401,
                    body: "invalid key".to_string(),
                }),
                Err(ProviderError::Status {
                    status: 400,
                    body: "prompt is too long: maximum context length exceeded".to_string(),
                }),
            ])),
            calls: Mutex::new(0),
        });
        let provider = RetryingProvider::new(
            mock.clone(),
            RetryPolicy {
                max_attempts: 3,
                base_delay_ms: 1,
                max_delay_ms: 5,
            },
        );
        let auth = expect_error(provider.stream_chat(request()).await);
        assert!(auth.is_auth());
        let overflow = expect_error(provider.stream_chat(request()).await);
        assert!(overflow.is_context_overflow());
        assert_eq!(*mock.calls.lock().unwrap(), 2);
    }
}
