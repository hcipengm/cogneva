use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

/// A shutdown signal that can be awaited by multiple concurrent tasks.
/// When the shutdown process is triggered (e.g. by SIGTERM), all tasks
/// awaiting the signal will be woken so they can perform graceful cleanup.
#[derive(Clone, Debug)]
pub struct ShutdownSignal {
    inner: Arc<Notify>,
    triggered: Arc<AtomicBool>,
    /// When the signal first fired: separate shutdown phases share one drain
    /// budget, so a later phase has to know how much of it is already spent.
    triggered_at: Arc<OnceLock<Instant>>,
}

impl ShutdownSignal {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Notify::new()),
            triggered: Arc::new(AtomicBool::new(false)),
            triggered_at: Arc::new(OnceLock::new()),
        }
    }

    /// Trigger the shutdown signal, waking all waiters.
    pub fn trigger(&self) {
        if self
            .triggered
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            let _ = self.triggered_at.set(Instant::now());
            self.inner.notify_waiters();
        }
    }

    /// Returns true if shutdown has been triggered.
    pub fn is_triggered(&self) -> bool {
        self.triggered.load(Ordering::SeqCst)
    }

    /// How long ago shutdown fired, or `None` while it has not fired.
    pub fn elapsed_since_trigger(&self) -> Option<Duration> {
        self.triggered_at.get().map(Instant::elapsed)
    }

    /// What is left of a drain budget counted from the moment shutdown fired.
    pub fn remaining_of(&self, budget: Duration) -> Duration {
        budget.saturating_sub(self.elapsed_since_trigger().unwrap_or_default())
    }

    /// Wait for the shutdown signal.
    pub async fn wait(&self) {
        if self.is_triggered() {
            return;
        }
        self.inner.notified().await;
    }
}

impl Default for ShutdownSignal {
    fn default() -> Self {
        Self::new()
    }
}

/// Holder so `broadcast::Sender<()>` can be stored in
/// [`crate::contract::system_plugin::PluginContext`].
#[derive(Clone)]
pub struct ShutdownBroadcastTx(pub tokio::sync::broadcast::Sender<()>);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_triggered_signal_spends_the_shared_drain_budget_from_its_trigger_time() {
        let signal = ShutdownSignal::new();
        let budget = Duration::from_secs(30);
        assert_eq!(signal.elapsed_since_trigger(), None);
        assert_eq!(signal.remaining_of(budget), budget);

        signal.trigger();
        let elapsed = signal
            .elapsed_since_trigger()
            .expect("triggering stamps the instant");
        assert!(elapsed <= Duration::from_secs(30));
        assert!(signal.remaining_of(budget) <= budget);
        assert_eq!(signal.remaining_of(Duration::ZERO), Duration::ZERO);
    }
}
