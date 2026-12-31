//! What happens when the token ledger cannot be written.
//!
//! The insert is awaited on the request path, not spawned: a spawned write means
//! the answer has already left while the row is still queued, and a process that
//! dies in between (roll, OOM, node drain) loses that call's spend for good. The
//! hourly fold is computed from these rows, so a row that never landed is not a
//! late number — it is spend that no window will ever count, and the hour reads
//! exactly like an hour with that many fewer calls. Nothing downstream can tell
//! the difference, which is why the loss has to be answered for at the write
//! itself.
//!
//! Two things do that. The write is retried a few times with backoff, because
//! what fails here in practice is a restart or a connection reset, and those
//! clear within a second; giving up on the first error turns a sub-second PG
//! hiccup into permanently missing spend. And a streak of failures
//! drives a durable alert through the same sink the pool alert uses, resolved by
//! the first write that lands — a metering outage is a thing someone has to be
//! told about while it is happening, not something to be inferred later from an
//! hour that looks quiet.

use std::sync::atomic::{AtomicBool, Ordering};

use cog_core::contract::alerts::{ALERT_FACE_LABEL, ALERT_LABEL_VALUE_MAX_CHARS};
use cog_core::PersistentAlertDraft;

/// The rule a metering write outage fires under. One rule, one row: the
/// condition is "the ledger cannot be written", not one row per lost write.
pub(crate) const WRITE_FAILED_RULE: &str = "llm_usage_ledger_write_failed";

/// Who is called when metering stops landing. The pool alert is filed under the
/// same face and for the same reason: the thing to change is the metering
/// path's own configuration or its database, not a reader.
const WRITE_FAILED_FACE: &str = "token 管理";

/// The `reason` label on `llm_usage_landing_dropped_total` when the deployment
/// configured no ledger at all.
///
/// This is the one state that cannot heal by itself: the database URL is read at
/// startup, so nothing short of a corrected deployment and a new pod turns it
/// into a ledger. The gateway keeps serving and every call it finishes is spend
/// no window will ever count. A deployment that named a database but could not
/// reach it is the other reason, not this one -- that slot retries in the
/// background and lands once the database answers.
pub(crate) const NO_LEDGER_REASON: &str = "no_ledger";

/// The `reason` label when a ledger was configured and the write did not land.
///
/// Covers both "the store refused every attempt" and "the slot has not connected
/// yet": in each case the next attempt is the one that might succeed, and the
/// repair is on the database or its schema, not on the deployment. The durable
/// alert fires once per streak and says who to call; this counts the calls it
/// cost, which the alert cannot. Read the two together: the alert says whether
/// it is still happening, this says how much is gone.
pub(crate) const WRITE_FAILED_REASON: &str = "write_failed";

/// The row landed and the call fact did not.
///
/// 两种落点各是一次丢失：行没了，读行的那一半读少；事件没了，读流的那一半读少，
/// 而且重建时这一笔调用不存在。它不混进 `write_failed`——那一个说的是库或 schema
/// 的问题，这一个说的是事件写口的问题，修法不同。
pub(crate) const EVENT_WRITE_FAILED_REASON: &str = "event_write_failed";

/// Every reason a completed call's spend can fail to reach the ledger, in the
/// order they are published at startup.
///
/// The list exists so the cells are created before the first drop rather than by
/// it: a series born with the event already inside its first sample reads as zero
/// to `increase()`, and the one loss a fresh process suffers would be the one the
/// rule cannot see. A reason added to a call site and not here leaves a blind
/// cell, so the vocabulary test compares this list against what is published.
pub(crate) const LANDING_DROP_REASONS: [&str; 3] = [
    NO_LEDGER_REASON,
    WRITE_FAILED_REASON,
    EVENT_WRITE_FAILED_REASON,
];

/// Whether a row has started failing to land, so that only the edges are acted
/// on.
///
/// The alert sink is durable and idempotent, but driving it on every write
/// would put a PG round trip behind every successful call. The streak is the
/// latch: the first failure in a run fires, the first success after it
/// resolves, and every write in between costs one atomic swap.
#[derive(Debug, Default)]
pub struct WriteHealth {
    failing: AtomicBool,
}

impl WriteHealth {
    /// Record a write that landed. `true` means it is the one that ends a
    /// failing streak — the only success the alert has to be resolved on.
    pub fn note_landed(&self) -> bool {
        self.failing.swap(false, Ordering::SeqCst)
    }

    /// Record a write that did not land after every attempt. `true` means the
    /// streak just started, which is when the alert fires.
    pub fn note_lost(&self) -> bool {
        !self.failing.swap(true, Ordering::SeqCst)
    }
}

/// The alert row this module drives, for whichever direction the edge goes.
///
/// The dedup key is the rule itself: there is one condition, and re-deriving a
/// per-event identity would open a new row per lost write while the resolve
/// closed only the last one.
pub(crate) fn write_failed_draft(message: String) -> PersistentAlertDraft {
    PersistentAlertDraft {
        rule: WRITE_FAILED_RULE.into(),
        dedup_key: WRITE_FAILED_RULE.into(),
        severity: "critical".into(),
        message,
        labels: serde_json::json!({ ALERT_FACE_LABEL: WRITE_FAILED_FACE }),
    }
}

/// The message a loss streak carries. It names the consequence, because the
/// person reading it has to know that an hour which looks quiet is not quiet.
pub(crate) fn write_failed_message(attempts: u32, last_error: &str) -> String {
    let tail: String = last_error
        .chars()
        .take(ALERT_LABEL_VALUE_MAX_CHARS)
        .collect();
    format!(
        "LLM 计量明细写不进账本：每行试了 {attempts} 次仍失败，这一段的花销不会出现在任何窗口里，而它读起来与「没人调用」完全一样。最后一次错误：{tail}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_edge_of_a_streak_is_a_transition() {
        let health = WriteHealth::default();
        assert!(health.note_lost(), "第一笔丢失要开一条告警");
        assert!(!health.note_lost(), "同一段故障里第二笔不再开第二条");
        assert!(!health.note_lost());
        assert!(health.note_landed(), "第一笔落地要把它关掉");
        assert!(
            !health.note_landed(),
            "恢复之后每一笔都去写一次告警就是噪声"
        );
        assert!(health.note_lost(), "再次丢失是新的那一段");
    }

    #[test]
    fn the_message_says_what_the_loss_looks_like_from_outside() {
        let message = write_failed_message(3, "pq: the database system is starting up");
        assert!(
            message.contains("与「没人调用」完全一样"),
            "读者要能从这句话知道安静的小时不是安静的：{message}"
        );
        assert!(message.contains("starting up"), "最后一次错误要带出去");
    }
}
