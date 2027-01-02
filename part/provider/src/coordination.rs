use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

#[derive(Debug)]
pub struct ProviderCoordinator {
    semaphore: Arc<Semaphore>,
    cooldown_until: Mutex<Option<Instant>>,
}

impl ProviderCoordinator {
    pub fn new(max_concurrent: usize) -> Self {
        Self {
            semaphore: Arc::new(Semaphore::new(max_concurrent.max(1))),
            cooldown_until: Mutex::new(None),
        }
    }

    pub fn try_acquire(&self) -> Option<OwnedSemaphorePermit> {
        self.semaphore.clone().try_acquire_owned().ok()
    }

    pub async fn acquire(&self) -> Option<OwnedSemaphorePermit> {
        self.semaphore.clone().acquire_owned().await.ok()
    }

    pub fn remaining_cooldown(&self) -> Option<Duration> {
        let mut guard = self
            .cooldown_until
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        match *guard {
            Some(deadline) => {
                let now = Instant::now();
                if deadline > now {
                    Some(deadline - now)
                } else {
                    *guard = None;
                    None
                }
            }
            None => None,
        }
    }

    pub fn record_cooldown(&self, delay_ms: u64) {
        if delay_ms == 0 {
            return;
        }
        let Some(deadline) = Instant::now().checked_add(Duration::from_millis(delay_ms)) else {
            return;
        };
        let mut guard = self
            .cooldown_until
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if guard.map_or(true, |current| deadline > current) {
            *guard = Some(deadline);
        }
    }
}

static COORDINATORS: OnceLock<Mutex<HashMap<String, Arc<ProviderCoordinator>>>> = OnceLock::new();

pub fn shared_coordinator(provider: &str, max_concurrent: usize) -> Arc<ProviderCoordinator> {
    let coordinators = COORDINATORS.get_or_init(|| Mutex::new(HashMap::new()));
    let key = provider.to_ascii_lowercase();
    let mut guard = coordinators
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    guard
        .entry(key)
        .or_insert_with(|| Arc::new(ProviderCoordinator::new(max_concurrent)))
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permits_are_bounded_and_returned() {
        let coordinator = ProviderCoordinator::new(2);
        let first = coordinator.try_acquire().expect("first permit");
        let second = coordinator.try_acquire().expect("second permit");
        assert!(coordinator.try_acquire().is_none());
        drop(second);
        let third = coordinator
            .try_acquire()
            .expect("permit returned after drop");
        drop(first);
        drop(third);
        assert!(coordinator.try_acquire().is_some());
    }

    #[test]
    fn zero_concurrency_still_allows_one_request() {
        let coordinator = ProviderCoordinator::new(0);
        let permit = coordinator.try_acquire().expect("clamped to one permit");
        assert!(coordinator.try_acquire().is_none());
        drop(permit);
    }

    #[tokio::test]
    async fn acquire_waits_for_a_released_permit() {
        let coordinator = Arc::new(ProviderCoordinator::new(1));
        let held = coordinator.try_acquire().expect("initial permit");
        let waiting = {
            let coordinator = coordinator.clone();
            tokio::spawn(async move {
                let permit = coordinator.acquire().await;
                drop(permit);
            })
        };
        tokio::task::yield_now().await;
        assert!(!waiting.is_finished());
        drop(held);
        tokio::time::timeout(Duration::from_secs(2), waiting)
            .await
            .expect("waiter resumed")
            .expect("waiter task completed");
    }

    #[test]
    fn zero_delay_does_not_start_a_cooldown() {
        let coordinator = ProviderCoordinator::new(1);
        coordinator.record_cooldown(0);
        assert!(coordinator.remaining_cooldown().is_none());
    }

    #[test]
    fn cooldown_only_extends_and_expires() {
        let coordinator = ProviderCoordinator::new(1);
        coordinator.record_cooldown(300);
        let remaining = coordinator.remaining_cooldown().expect("cooldown active");
        assert!(remaining <= Duration::from_millis(300));
        assert!(remaining > Duration::from_millis(100));

        coordinator.record_cooldown(1);
        let remaining = coordinator
            .remaining_cooldown()
            .expect("short cooldown does not cancel the longer one");
        assert!(remaining > Duration::from_millis(50));

        std::thread::sleep(Duration::from_millis(320));
        assert!(coordinator.remaining_cooldown().is_none());
    }

    #[test]
    fn shared_coordinators_are_cached_per_provider_name_case_insensitively() {
        let first = shared_coordinator("Anthropic-Test", 2);
        let same = shared_coordinator("anthropic-test", 5);
        let other = shared_coordinator("other-provider-test", 2);
        assert!(Arc::ptr_eq(&first, &same));
        assert!(!Arc::ptr_eq(&first, &other));
    }
}
