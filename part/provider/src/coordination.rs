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
