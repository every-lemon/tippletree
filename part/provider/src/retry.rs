use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::Stream;
use tokio::sync::broadcast;
use tokio::sync::OwnedSemaphorePermit;

use crate::coordination::{shared_coordinator, ProviderCoordinator};
use crate::provider::{normalize_error, ChatStream, Provider};
use crate::types::{
    ChatRequest, ModelInfo, ProviderError, ProviderProbe, ProviderWaitNotice, StreamEvent,
};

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

struct PermitStream {
    inner: ChatStream,
    _permit: Option<OwnedSemaphorePermit>,
}

impl Stream for PermitStream {
    type Item = Result<StreamEvent, ProviderError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.inner.as_mut().poll_next(cx)
    }
}

pub struct RetryingProvider {
    inner: Arc<dyn Provider>,
    policy: RetryPolicy,
    jitter_counter: AtomicU64,
    coordinator: Arc<ProviderCoordinator>,
    wait_tx: broadcast::Sender<ProviderWaitNotice>,
}

impl RetryingProvider {
    pub fn new(inner: Arc<dyn Provider>, policy: RetryPolicy) -> Self {
        Self::with_limit(inner, policy, 2)
    }

    pub fn with_limit(
        inner: Arc<dyn Provider>,
        policy: RetryPolicy,
        max_concurrent: usize,
    ) -> Self {
        let coordinator = shared_coordinator(inner.name(), max_concurrent);
        Self::with_coordinator(inner, policy, coordinator)
    }

    pub fn with_coordinator(
        inner: Arc<dyn Provider>,
        policy: RetryPolicy,
        coordinator: Arc<ProviderCoordinator>,
    ) -> Self {
        let (wait_tx, _) = broadcast::channel(64);
        Self {
            inner,
            policy,
            jitter_counter: AtomicU64::new(0),
            coordinator,
            wait_tx,
        }
    }

    pub fn policy(&self) -> RetryPolicy {
        self.policy
    }

    pub fn coordinator(&self) -> Arc<ProviderCoordinator> {
        self.coordinator.clone()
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
        let jitter = (counter
            .wrapping_mul(6364136223846793005)
            .wrapping_add(nanos))
            % span;
        (base + jitter).min(self.policy.max_delay_ms.max(base))
    }

    fn emit_wait(&self, reason: &str, delay_ms: u64) {
        let _ = self.wait_tx.send(ProviderWaitNotice {
            provider: self.inner.name().to_string(),
            reason: reason.to_string(),
            delay_ms,
        });
    }

    async fn wait_for_cooldown(&self) {
        while let Some(remaining) = self.coordinator.remaining_cooldown() {
            self.emit_wait("rate limit", remaining.as_millis() as u64);
            tokio::time::sleep(remaining).await;
        }
    }

    async fn acquire_permit(&self) -> Option<OwnedSemaphorePermit> {
        if let Some(permit) = self.coordinator.try_acquire() {
            return Some(permit);
        }
        self.emit_wait("provider concurrency limit", 0);
        self.coordinator.acquire().await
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

    fn subscribe_waits(&self) -> Option<broadcast::Receiver<ProviderWaitNotice>> {
        Some(self.wait_tx.subscribe())
    }

    async fn probe(&self) -> Result<ProviderProbe, ProviderError> {
        let max_attempts = self.policy.max_attempts.max(1);
        let mut attempt = 1;
        loop {
            self.wait_for_cooldown().await;
            let permit = self.acquire_permit().await;
            match self.inner.probe().await {
                Ok(probe) => return Ok(probe),
                Err(error) => {
                    drop(permit);
                    let error = normalize_error(error);
                    let rate_limited = error.is_rate_limit();
                    if rate_limited {
                        let delay = self.delay_ms(attempt, &error);
                        self.coordinator.record_cooldown(delay);
                    }
                    if attempt >= max_attempts || !error.retryable() {
                        return Err(error);
                    }
                    if !rate_limited {
                        self.wait_before_retry(attempt, &error).await;
                    }
                    attempt += 1;
                }
            }
        }
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        let max_attempts = self.policy.max_attempts.max(1);
        let mut attempt = 1;
        loop {
            self.wait_for_cooldown().await;
            let permit = self.acquire_permit().await;
            match self.inner.list_models().await {
                Ok(models) => return Ok(models),
                Err(error) => {
                    drop(permit);
                    let error = normalize_error(error);
                    let rate_limited = error.is_rate_limit();
                    if rate_limited {
                        let delay = self.delay_ms(attempt, &error);
                        self.coordinator.record_cooldown(delay);
                    }
                    if attempt >= max_attempts || !error.retryable() {
                        return Err(error);
                    }
                    if !rate_limited {
                        self.wait_before_retry(attempt, &error).await;
                    }
                    attempt += 1;
                }
            }
        }
    }

    async fn stream_chat(&self, request: ChatRequest) -> Result<ChatStream, ProviderError> {
        let max_attempts = self.policy.max_attempts.max(1);
        let mut attempt = 1;
        loop {
            self.wait_for_cooldown().await;
            let permit = self.acquire_permit().await;
            match self.inner.stream_chat(request.clone()).await {
                Ok(stream) => {
                    return Ok(Box::pin(PermitStream {
                        inner: stream,
                        _permit: permit,
                    }));
                }
                Err(error) => {
                    drop(permit);
                    let error = normalize_error(error);
                    let rate_limited = error.is_rate_limit();
                    if rate_limited {
                        let delay = self.delay_ms(attempt, &error);
                        self.coordinator.record_cooldown(delay);
                    }
                    if attempt >= max_attempts || !error.retryable() {
                        return Err(error);
                    }
                    if !rate_limited {
                        self.wait_before_retry(attempt, &error).await;
                    }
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
            let next = self
                .responses
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Ok(vec![StreamEvent::Done {
                    stop_reason: StopReason::EndTurn,
                }]));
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
        assert!(matches!(
            error,
            ProviderError::Protocol {
                status: Some(400),
                ..
            }
        ));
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

    struct ConcurrencyProvider {
        active: std::sync::atomic::AtomicUsize,
        max_active: std::sync::atomic::AtomicUsize,
        delay_ms: u64,
    }

    #[async_trait::async_trait]
    impl Provider for ConcurrencyProvider {
        fn name(&self) -> &str {
            "concurrency-test"
        }

        async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
            Ok(Vec::new())
        }

        async fn stream_chat(&self, _request: ChatRequest) -> Result<ChatStream, ProviderError> {
            let current = self
                .active
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                + 1;
            self.max_active
                .fetch_max(current, std::sync::atomic::Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
            self.active
                .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            Ok(futures_util::stream::iter(vec![Ok(StreamEvent::Done {
                stop_reason: StopReason::EndTurn,
            })])
            .boxed())
        }
    }

    struct TimedProvider {
        name: &'static str,
        responses: Mutex<VecDeque<Result<Vec<StreamEvent>, ProviderError>>>,
        call_times: Mutex<Vec<std::time::Instant>>,
    }

    impl TimedProvider {
        fn new(
            name: &'static str,
            responses: Vec<Result<Vec<StreamEvent>, ProviderError>>,
        ) -> Self {
            Self {
                name,
                responses: Mutex::new(VecDeque::from(responses)),
                call_times: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait::async_trait]
    impl Provider for TimedProvider {
        fn name(&self) -> &str {
            self.name
        }

        async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
            Ok(Vec::new())
        }

        async fn stream_chat(&self, _request: ChatRequest) -> Result<ChatStream, ProviderError> {
            self.call_times
                .lock()
                .unwrap()
                .push(std::time::Instant::now());
            let next = self
                .responses
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Ok(vec![StreamEvent::Done {
                    stop_reason: StopReason::EndTurn,
                }]));
            match next {
                Ok(events) => Ok(futures_util::stream::iter(events.into_iter().map(Ok)).boxed()),
                Err(error) => Err(error),
            }
        }
    }

    #[tokio::test]
    async fn enforces_provider_concurrency_cap() {
        let mock = Arc::new(ConcurrencyProvider {
            active: std::sync::atomic::AtomicUsize::new(0),
            max_active: std::sync::atomic::AtomicUsize::new(0),
            delay_ms: 20,
        });
        let provider = Arc::new(RetryingProvider::with_coordinator(
            mock.clone(),
            RetryPolicy {
                max_attempts: 1,
                base_delay_ms: 1,
                max_delay_ms: 5,
            },
            Arc::new(ProviderCoordinator::new(2)),
        ));
        let mut tasks = Vec::new();
        for _ in 0..6 {
            let provider = provider.clone();
            tasks.push(tokio::spawn(async move {
                let stream = provider.stream_chat(request()).await.unwrap();
                drop(stream);
            }));
        }
        for task in tasks {
            task.await.unwrap();
        }
        assert_eq!(mock.max_active.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn shared_cooldown_respects_retry_after() {
        let coordinator = Arc::new(ProviderCoordinator::new(2));
        let first = Arc::new(TimedProvider::new(
            "cooldown-test",
            vec![Err(ProviderError::RateLimit {
                message: "limited".to_string(),
                retry_after_ms: Some(150),
            })],
        ));
        let first_provider = RetryingProvider::with_coordinator(
            first.clone(),
            RetryPolicy {
                max_attempts: 1,
                base_delay_ms: 1,
                max_delay_ms: 5,
            },
            coordinator.clone(),
        );
        let error = expect_error(first_provider.stream_chat(request()).await);
        assert!(error.is_rate_limit());
        assert!(coordinator.remaining_cooldown().is_some());
        let second = Arc::new(TimedProvider::new(
            "cooldown-test",
            vec![Ok(vec![StreamEvent::Done {
                stop_reason: StopReason::EndTurn,
            }])],
        ));
        let second_provider = RetryingProvider::with_coordinator(
            second.clone(),
            RetryPolicy {
                max_attempts: 1,
                base_delay_ms: 1,
                max_delay_ms: 5,
            },
            coordinator,
        );
        let started = std::time::Instant::now();
        let stream = second_provider.stream_chat(request()).await.unwrap();
        drop(stream);
        assert!(started.elapsed() >= Duration::from_millis(100));
        assert_eq!(second.call_times.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn emits_notice_when_waiting_for_rate_limit() {
        let coordinator = Arc::new(ProviderCoordinator::new(2));
        coordinator.record_cooldown(40);
        let mock = Arc::new(TimedProvider::new(
            "notice-test",
            vec![Ok(vec![StreamEvent::Done {
                stop_reason: StopReason::EndTurn,
            }])],
        ));
        let provider = Arc::new(RetryingProvider::with_coordinator(
            mock,
            RetryPolicy {
                max_attempts: 1,
                base_delay_ms: 1,
                max_delay_ms: 5,
            },
            coordinator,
        ));
        let mut receiver = provider.subscribe_waits().unwrap();
        let task = tokio::spawn({
            let provider = provider.clone();
            async move {
                let stream = provider.stream_chat(request()).await.unwrap();
                drop(stream);
            }
        });
        let notice = receiver.recv().await.unwrap();
        assert_eq!(notice.provider, "notice-test");
        assert_eq!(notice.reason, "rate limit");
        task.await.unwrap();
    }
}
