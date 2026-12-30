//! Process-local cancellation registry fed by a database notification.
//!
//! A task cancellation is persisted as a `task.transitioned` fact. The writer
//! also emits `pg_notify('task_cancelled', task_id)` in the same transaction;
//! every process listens on that channel and wakes the local execution future
//! that owns the task. There is no polling bound and no second source of truth:
//! if the database has the cancellation, the notification is delivered after
//! commit, and the local registry only carries the wake-up.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use tokio::sync::Notify;

struct Inner {
    cancelled: AtomicBool,
    notify: Notify,
}

#[derive(Clone)]
pub struct TaskCancelToken {
    inner: Arc<Inner>,
}

impl TaskCancelToken {
    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::Acquire)
    }

    /// Resolves once this task has been cancelled.
    pub async fn cancelled(&self) {
        loop {
            if self.is_cancelled() {
                return;
            }
            let notified = self.inner.notify.notified();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

impl Inner {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.notify.notify_waiters();
    }
}

fn registry() -> &'static Mutex<HashMap<String, Arc<Inner>>> {
    static REGISTRY: OnceLock<Mutex<HashMap<String, Arc<Inner>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Register the task while its execution future is alive. Dropping the
/// registration removes the entry, so the registry only holds running tasks.
pub fn register_task_cancel(task_id: &str) -> TaskCancelRegistration {
    let inner = Arc::new(Inner {
        cancelled: AtomicBool::new(false),
        notify: Notify::new(),
    });
    if let Ok(mut map) = registry().lock() {
        map.insert(task_id.to_string(), inner.clone());
    }
    TaskCancelRegistration {
        task_id: task_id.to_string(),
        inner,
    }
}

/// Wake the local execution of `task_id`, when this process owns it.
pub fn cancel_task_local(task_id: &str) {
    if let Ok(map) = registry().lock() {
        if let Some(inner) = map.get(task_id) {
            inner.cancel();
        }
    }
}

/// Whether the local execution of `task_id` has been cancelled.
///
/// Agent turn loops check this before opening another model call: cancelling
/// the outer task future alone stops awaiting, not a loop that was handed off
/// to a seat, so the in-flight attempt has to ask the same local registry.
pub fn is_cancelled(task_id: &str) -> bool {
    registry()
        .lock()
        .ok()
        .and_then(|map| {
            map.get(task_id)
                .map(|inner| inner.cancelled.load(Ordering::Acquire))
        })
        .unwrap_or(false)
}

pub struct TaskCancelRegistration {
    task_id: String,
    inner: Arc<Inner>,
}

impl TaskCancelRegistration {
    pub fn token(&self) -> TaskCancelToken {
        TaskCancelToken {
            inner: self.inner.clone(),
        }
    }
}

impl Drop for TaskCancelRegistration {
    fn drop(&mut self) {
        if let Ok(mut map) = registry().lock() {
            if map
                .get(&self.task_id)
                .is_some_and(|current| Arc::ptr_eq(current, &self.inner))
            {
                map.remove(&self.task_id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancelling_a_registered_task_wakes_its_waiter() {
        let reg = register_task_cancel("t-cancel-unit");
        let token = reg.token();
        assert!(!is_cancelled("t-cancel-unit"));
        let waiter = tokio::spawn(async move { token.cancelled().await });
        tokio::task::yield_now().await;
        cancel_task_local("t-cancel-unit");
        assert!(waiter.await.is_ok());
        assert!(is_cancelled("t-cancel-unit"));
        drop(reg);
        assert!(registry().lock().unwrap().get("t-cancel-unit").is_none());
        assert!(!is_cancelled("t-cancel-unit"));
    }

    /// is_cancelled must not wake or invent a task that this process never registered:
    /// another process's task id is simply not ours to cancel.
    #[test]
    fn an_unregistered_task_is_not_reported_cancelled() {
        cancel_task_local("t-cancel-never-registered");
        assert!(!is_cancelled("t-cancel-never-registered"));
    }
}
