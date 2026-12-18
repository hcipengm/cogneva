//! Replay a node-local outbox into the canonical event stream.
//!
//! The relay is the only process in this path that holds the database
//! credential. It takes a session advisory lock per station, then applies each
//! envelope through the same transaction functions the online writers use:
//! `task.defined` goes through the ledger definition writer and `append_on`; every
//! other kind goes through `append_on` alone. The cursor is written only after
//! the transaction commits, and a crash between those steps is repaired by the
//! existing `(writer, idempotency_key)` identity on the next pass.

use sqlx::{Connection as _, PgPool};

use crate::local_outbox::{LocalOutbox, OutboxSnapshot};
use crate::postgres::{event_log, task_ledger};
use cog_core::{SFError, SFResult};

/// What one relay pass did. `lag` is read from the same cursor that gates the
/// next pass, so a caller cannot report "caught up" from a stale count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayReading {
    pub replayed: u64,
    pub last_replayed_seq: Option<u64>,
    pub as_of_seq: u64,
    pub depth: u64,
    pub lag: u64,
}

/// Replay every unacknowledged record in one outbox.
///
/// `relay_id` names the single writer for this station. If another relay holds
/// the advisory lock, this pass refuses instead of racing it: two relays
/// replaying the same outbox is exactly the duplicate-writer shape the outbox
/// exists to prevent.
pub async fn relay_outbox(
    pool: &PgPool,
    outbox: &LocalOutbox,
    relay_id: &str,
) -> SFResult<RelayReading> {
    let snapshot = outbox.read_snapshot()?;
    let OutboxSnapshot::At { as_of_seq, records } = snapshot else {
        return Err(SFError::IO(format!(
            "outbox is unread: {} does not exist",
            outbox.dir().display()
        )));
    };

    let mut conn = pool
        .acquire()
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
    let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock(hashtextextended($1, 0))")
        .bind(format!("outbox-relay:{relay_id}"))
        .fetch_one(&mut *conn)
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
    if !locked {
        return Err(SFError::Validation(format!(
            "another relay holds the station lock for {relay_id}"
        )));
    }

    let outcome = replay_locked(&mut conn, outbox, as_of_seq, records).await;

    // The advisory lock is session-scoped: a pooled connection keeps it until
    // the session ends, so every pass must release it before returning. If it
    // is left held, the next pass lands on a different pooled connection and
    // is refused as if another relay were running.
    let unlock: Result<bool, sqlx::Error> =
        sqlx::query_scalar("SELECT pg_advisory_unlock(hashtextextended($1, 0))")
            .bind(format!("outbox-relay:{relay_id}"))
            .fetch_one(&mut *conn)
            .await;
    match (outcome, unlock) {
        (Ok(reading), Ok(_)) => Ok(reading),
        (Ok(_), Err(e)) => Err(SFError::Database(format!(
            "outbox relay finished but could not release the station lock: {e}"
        ))),
        (Err(e), Ok(_)) => Err(e),
        (Err(e), Err(unlock)) => Err(SFError::Database(format!(
            "{e}; additionally the station lock release failed: {unlock}"
        ))),
    }
}

async fn replay_locked(
    conn: &mut sqlx::PgConnection,
    outbox: &LocalOutbox,
    as_of_seq: u64,
    records: Vec<crate::local_outbox::OutboxRecord>,
) -> SFResult<RelayReading> {
    let cursor = outbox.last_replayed_seq()?.unwrap_or(0);
    let mut replayed = 0u64;
    for record in records.into_iter().filter(|record| record.seq > cursor) {
        let mut tx = conn
            .begin()
            .await
            .map_err(|e| SFError::Database(e.to_string()))?;
        if record.envelope.kind == "task.defined" || record.envelope.kind == "task_defined" {
            task_ledger::apply_definition_envelope(&mut tx, &record.envelope).await?;
        } else {
            event_log::append_on(&mut tx, &record.envelope).await?;
        }
        tx.commit()
            .await
            .map_err(|e| SFError::Database(e.to_string()))?;
        outbox.write_cursor(record.seq)?;
        replayed += 1;
    }

    let status = outbox.status()?;
    Ok(RelayReading {
        replayed,
        last_replayed_seq: status.last_replayed_seq,
        as_of_seq,
        depth: status.depth,
        lag: status.lag,
    })
}
