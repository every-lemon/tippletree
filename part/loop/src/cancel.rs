use std::sync::Arc;

use tokio::sync::watch;

#[derive(Clone)]
pub struct Cancellation {
    tx: Arc<watch::Sender<bool>>,
    rx: watch::Receiver<bool>,
}

impl Default for Cancellation {
    fn default() -> Self {
        Self::new()
    }
}

impl Cancellation {
    pub fn new() -> Self {
        let (tx, rx) = watch::channel(false);
        Self {
            tx: Arc::new(tx),
            rx,
        }
    }

    pub fn cancel(&self) {
        let _ = self.tx.send(true);
    }

    pub fn is_cancelled(&self) -> bool {
        *self.rx.borrow()
    }

    pub async fn cancelled(&self) {
        let mut rx = self.rx.clone();
        if *rx.borrow() {
            return;
        }
        while rx.changed().await.is_ok() {
            if *rx.borrow() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn new_default_and_clones_share_state() {
        let token = Cancellation::new();
        assert!(!token.is_cancelled());
        assert!(!Cancellation::default().is_cancelled());

        let clone = token.clone();
        token.cancel();
        assert!(token.is_cancelled());
        assert!(clone.is_cancelled());

        clone.cancel();
        assert!(token.is_cancelled());
    }

    #[tokio::test]
    async fn canceled_waiter_returns_without_blocking() {
        let token = Cancellation::new();
        token.cancel();
        tokio::time::timeout(Duration::from_millis(200), token.cancelled())
            .await
            .expect("already-cancelled token resolves immediately");
    }

    #[tokio::test]
    async fn waiter_resolves_only_after_cancel() {
        let token = Cancellation::new();
        let waiter = {
            let token = token.clone();
            tokio::spawn(async move { token.cancelled().await })
        };
        assert!(
            tokio::time::timeout(Duration::from_millis(100), async {
                tokio::task::yield_now().await;
            })
            .await
            .is_ok(),
            "yield completes"
        );
        assert!(
            !waiter.is_finished(),
            "waiter must not finish before cancel"
        );
        token.cancel();
        tokio::time::timeout(Duration::from_secs(2), waiter)
            .await
            .expect("waiter resolves after cancel")
            .expect("waiter task completes");
    }

    #[tokio::test]
    async fn cancel_is_idempotent_and_notifies_every_waiter() {
        let token = Cancellation::new();
        let first = {
            let token = token.clone();
            tokio::spawn(async move { token.cancelled().await })
        };
        let second = {
            let token = token.clone();
            tokio::spawn(async move { token.cancelled().await })
        };
        token.cancel();
        token.cancel();
        for waiter in [first, second] {
            tokio::time::timeout(Duration::from_secs(2), waiter)
                .await
                .expect("waiter resolves")
                .expect("waiter task completes");
        }
    }
}
