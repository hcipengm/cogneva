//! The shared-database lease behind [`cog_core::OwnerLease`].
//!
//! A row per role, holding who has it and when their term ends. Taking a role
//! is one statement: insert the row, or update it if the same holder is asking
//! again or the term in it has run out. Everything the arbitration needs is in
//! that statement, and that is the point — a read followed by a write would
//! leave a window between them in which two processes each see a free role and
//! each take it, and the window is wide enough to be hit by exactly the event
//! this is here to survive, two replicas starting at once.
//!
//! **The database's clock is the only clock.** Both the term's end and the
//! comparison against it are `now()` inside the server, so two pods whose own
//! clocks disagree — which is what pod clocks are, on a node that has been up
//! long enough — still agree on whose term has expired. A client-side `now()`
//! would make the term's length a property of the asked-for value rather than
//! of the answer.
//!
//! **A row, not an advisory lock.** An advisory lock is held by the connection
//! that took it, so a pooled connection going back to the pool would carry the
//! lock with it, and the role would belong to whichever task next borrowed that
//! connection. It is also invisible without a query the arbiters themselves do
//! not run, and it has no term: a process that stops without its connection
//! closing would hold the role until the connection is reaped, with nothing
//! saying when. The row has a term written on its face, so both the takeover
//! and an operator asking "who has this" read the same two columns.
//!
//! **The holder is the process.** See [`lease_holder`] for why that is the pod
//! name rather than the instance identity everything else here is named by.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use sqlx::{PgConnection, PgPool, Row};

use cog_core::{OwnerLease, OwnerLeaseBroker, SFError, SFResult};

/// The table the roles are held in. One row per role, so its size is bounded by
/// the loops that take a lease rather than by anything they do.
pub const LEASE_TABLE: &str = "cogneva_owner_leases";

/// This store's schema, and the one a restore replays. Spelled with the table
/// name inline because a schema run through the simple-query path cannot bind
/// a parameter into a statement.
pub const DDL: &str = "CREATE TABLE IF NOT EXISTS cogneva_owner_leases (
                 role TEXT PRIMARY KEY,
                 holder TEXT NOT NULL,
                 acquired_at TIMESTAMPTZ NOT NULL DEFAULT now(),
                 expires_at TIMESTAMPTZ NOT NULL
             )";

/// The identity a lease is held under: the process, not the instance.
///
/// Every other name in this system that has to survive a restart is derived
/// from the instance fingerprint, and this one must deliberately not be: a
/// lease is a claim on a term, and a term that survived the process would be a
/// role held by nobody — the row would look renewed after a restart while
/// nothing had renewed it. The pod name, or the pid where there is no pod, dies
/// with the process that wrote it, which is exactly what makes the takeover
/// work. An empty `HOSTNAME` counts as absent: a deployment that sets the
/// variable to nothing would otherwise hand every replica the same identity and
/// make each of them renew the other's term.
pub fn lease_holder() -> String {
    match std::env::var("HOSTNAME") {
        Ok(name) if !name.trim().is_empty() => name.trim().to_string(),
        _ => format!("pid-{}", std::process::id()),
    }
}

/// The statement that takes or renews a role.
///
/// The `WHERE` on the conflict path is the arbitration: an update happens only
/// if the row already names this holder, or if its term has run out. Without the
/// second half every ask would take the role and the lease would be a formality;
/// without the first, a holder asking again would have to win against itself.
const TAKE_ROLE_SQL: &str = "\
INSERT INTO cogneva_owner_leases (role, holder, acquired_at, expires_at)
VALUES ($1, $2, now(), now() + ($3::bigint * interval '1 second'))
ON CONFLICT (role) DO UPDATE SET
    holder = EXCLUDED.holder,
    acquired_at = CASE
        WHEN cogneva_owner_leases.holder = EXCLUDED.holder
        THEN cogneva_owner_leases.acquired_at
        ELSE now()
    END,
    expires_at = EXCLUDED.expires_at
WHERE cogneva_owner_leases.holder = EXCLUDED.holder
   OR cogneva_owner_leases.expires_at <= now()
RETURNING holder";

/// The statement that publishes a term for a role whose exclusion was already
/// decided by a live session lock.
///
/// Unlike [`TAKE_ROLE_SQL`] this overwrites a live term without arbitration:
/// the caller holds the evolution advisory lock, which proves the previous
/// holder's session is gone. The row is the term an outside observer waits out
/// before taking over from a process that stopped renewing, so a planned
/// restart gets a grace window instead of racing a new pod.
const PUBLISH_HELD_TERM_SQL: &str = "\
INSERT INTO cogneva_owner_leases (role, holder, acquired_at, expires_at)
VALUES ($1, $2, now(), now() + ($3::bigint * interval '1 second'))
ON CONFLICT (role) DO UPDATE SET
    holder = EXCLUDED.holder,
    acquired_at = CASE
        WHEN cogneva_owner_leases.holder = EXCLUDED.holder
        THEN cogneva_owner_leases.acquired_at
        ELSE now()
    END,
    expires_at = EXCLUDED.expires_at";

/// Seed a term only when the role has no row at all.
///
/// Used when an observer first sees a free role with no published term (for
/// example while upgrading from a process that did not write terms): the first
/// observation starts the grace window instead of handing over immediately.
const SEED_ABSENT_TERM_SQL: &str = "\
INSERT INTO cogneva_owner_leases (role, holder, acquired_at, expires_at)
VALUES ($1, $2, now(), now() + ($3::bigint * interval '1 second'))
ON CONFLICT (role) DO NOTHING";

/// Publish a live term for a role already held under a stronger session lock.
///
/// Runs on the same connection that holds the session lock: if that session
/// dies, this query fails with it instead of letting an old process overwrite
/// a newer holder's term from a pooled connection.
pub async fn publish_held_role_term(
    conn: &mut PgConnection,
    role: &str,
    holder: &str,
    ttl: Duration,
) -> SFResult<()> {
    let seconds = ttl.as_secs().max(1) as i64;
    sqlx::query(PUBLISH_HELD_TERM_SQL)
        .bind(role)
        .bind(holder)
        .bind(seconds)
        .execute(&mut *conn)
        .await
        .map_err(|e| SFError::Database(format!("publish term on role {role}: {e}")))?;
    Ok(())
}

/// Read a role's published term on an existing connection.
pub async fn read_role_term(conn: &mut PgConnection, role: &str) -> SFResult<Option<LeaseRow>> {
    let row = sqlx::query(&read_role_sql())
        .bind(role)
        .fetch_optional(&mut *conn)
        .await
        .map_err(|e| SFError::Database(format!("read {LEASE_TABLE}: {e}")))?;
    Ok(row.map(|r| LeaseRow {
        holder: r.get::<String, _>("holder"),
        seconds_left: r.get::<i64, _>("seconds_left"),
    }))
}

/// Start a grace term on a role that has never had a row on this connection.
pub async fn seed_absent_role_term(
    conn: &mut PgConnection,
    role: &str,
    holder: &str,
    ttl: Duration,
) -> SFResult<()> {
    let seconds = ttl.as_secs().max(1) as i64;
    sqlx::query(SEED_ABSENT_TERM_SQL)
        .bind(role)
        .bind(holder)
        .bind(seconds)
        .execute(&mut *conn)
        .await
        .map_err(|e| SFError::Database(format!("seed term on role {role}: {e}")))?;
    Ok(())
}

/// A role's lease, as one process's side of it.
pub struct PgOwnerLease {
    pool: PgPool,
    role: String,
    holder: String,
    ttl: Duration,
}

#[async_trait]
impl OwnerLease for PgOwnerLease {
    fn role(&self) -> &str {
        &self.role
    }

    async fn try_hold(&self) -> SFResult<bool> {
        let seconds = self.ttl.as_secs().max(1) as i64;
        let row = sqlx::query(TAKE_ROLE_SQL)
            .bind(&self.role)
            .bind(&self.holder)
            .bind(seconds)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("lease on role {}: {e}", self.role)))?;
        // No row back means the conflict path's `WHERE` refused: a live term
        // belongs to another holder. A row back means this process holds it,
        // whether the insert created it or the update took it over.
        Ok(row.is_some_and(|r| r.get::<String, _>("holder") == self.holder))
    }
}

/// The statement that reads one role's term.
///
/// The term is measured against the server's `now()`, the same clock the take
/// compares against, so the remaining term a reader is told is the one the
/// arbiter will act on. It does not filter a used-up term out: the row is what
/// names the holder that stopped asking, and that is the handover's evidence.
fn read_role_sql() -> String {
    format!(
        "SELECT holder, extract(epoch from (expires_at - now()))::bigint AS seconds_left \
         FROM {LEASE_TABLE} WHERE role = $1"
    )
}

/// One role's row, with the term still on it, as a reader outside the loops
/// sees it. See [`PgOwnerLeaseBroker::read`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseRow {
    /// Who the row names right now.
    pub holder: String,
    /// Seconds until that holder's term runs out, by the database's clock.
    /// Zero or below is a term that ran out and was not renewed.
    pub seconds_left: i64,
}

/// The leases this deployment can arbitrate, backed by the shared database.
pub struct PgOwnerLeaseBroker {
    pool: PgPool,
    holder: String,
}

impl PgOwnerLeaseBroker {
    /// Open the broker, creating the table if it is not there.
    ///
    /// Failing here is the caller's to weigh: without the broker the loops run
    /// unarbitrated, which is the right answer for a deployment that has no
    /// shared database and the wrong one for a deployment whose database is
    /// merely unreachable this second.
    pub async fn new(pool: PgPool) -> SFResult<Self> {
        Self::with_holder(pool, lease_holder()).await
    }

    /// Open the broker under an identity given here rather than read from the
    /// environment.
    ///
    /// Exists so two holders can contend inside one process. A test that had to
    /// be two processes to prove the arbitration would be a test the gates do
    /// not run, and the arbitration is precisely the thing that must not rest on
    /// a reading taken by hand.
    pub async fn with_holder(pool: PgPool, holder: impl Into<String>) -> SFResult<Self> {
        crate::schema_ddl::apply(&pool, DDL).await?;
        Ok(Self {
            pool,
            holder: holder.into(),
        })
    }

    /// The identity this broker's leases are held under, for a log line that
    /// has to say which pod a takeover displaced.
    pub fn holder(&self) -> &str {
        &self.holder
    }

    /// The row for one role, as a reader outside the loops sees it.
    ///
    /// Separate from [`Self::holders`] because a caller deciding whether to ask
    /// needs the term, not only the name: a row whose term has run out is a
    /// role nobody is holding, and one that still has time on it is the other
    /// writer. A row that has run out is still reported as a row rather than as
    /// absent — the holder that stopped asking is a reading, and a takeover that
    /// erased it would leave "just gave it up" and "nobody ever asked" spelled
    /// the same way.
    ///
    /// `seconds_left` is the database's arithmetic, not this process's: the
    /// term's end and the comparison against it come off one clock, and a reader
    /// that subtracted a local one would report a different remaining term than
    /// the arbiter will act on.
    pub async fn read(&self, role: &str) -> SFResult<Option<LeaseRow>> {
        let mut conn = self
            .pool
            .acquire()
            .await
            .map_err(|e| SFError::Database(format!("read {LEASE_TABLE}: {e}")))?;
        read_role_term(&mut conn, role).await
    }

    /// The row as an operator would read it, for the log line that reports what
    /// is actually held right now rather than what this process believes.
    pub async fn holders(&self) -> SFResult<Vec<(String, String)>> {
        let rows = sqlx::query(&format!(
            "SELECT role, holder FROM {LEASE_TABLE} ORDER BY role"
        ))
        .fetch_all(&self.pool)
        .await
        .map_err(|e| SFError::Database(format!("read {LEASE_TABLE}: {e}")))?;
        Ok(rows
            .into_iter()
            .map(|r| (r.get::<String, _>("role"), r.get::<String, _>("holder")))
            .collect())
    }
}

impl OwnerLeaseBroker for PgOwnerLeaseBroker {
    fn lease(&self, role: &str, ttl: Duration) -> Arc<dyn OwnerLease> {
        Arc::new(PgOwnerLease {
            pool: self.pool.clone(),
            role: role.to_string(),
            holder: self.holder.clone(),
            ttl,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The holder falls back to the pid when there is no pod name, and never to
    /// an empty string: an identity every replica shares is one they would all
    /// renew, which is a lease that holds nothing.
    #[test]
    fn the_holder_is_never_empty() {
        let holder = lease_holder();
        assert!(!holder.trim().is_empty());
    }

    /// The statement takes the role only from a free term or from itself.
    ///
    /// A text-level reading of the one edit that leaves the statement valid and
    /// the arbitration gone: dropping the `WHERE` turns every ask into a
    /// takeover, and the compiler, the types and the shape of the query all
    /// stay exactly as they were. What holds the behaviour itself is the live
    /// two-holder test in `tests/owner_lease.rs`; this is the cheap half that
    /// runs everywhere.
    #[test]
    fn the_take_statement_yields_to_a_live_holder() {
        assert!(
            TAKE_ROLE_SQL.contains("ON CONFLICT (role) DO UPDATE"),
            "the take must be one statement, not a read and a write"
        );
        assert!(
            TAKE_ROLE_SQL.contains("cogneva_owner_leases.expires_at <= now()"),
            "a live term must be able to refuse the take"
        );
        assert!(
            TAKE_ROLE_SQL.contains("cogneva_owner_leases.holder = EXCLUDED.holder"),
            "the holder must be able to renew its own term"
        );
        assert!(
            TAKE_ROLE_SQL.contains("RETURNING holder"),
            "the answer must be the row's, not the caller's belief"
        );
    }

    /// The read's statement measures the term against the database's clock.
    ///
    /// The half of the read that can be read off the text: subtracting a local
    /// `now()` would make the remaining term a property of this process's clock
    /// rather than of the one the arbiter compares against. What the text
    /// cannot carry — that a term which has run out is still reported as a row
    /// — is the live case in `tests/owner_lease.rs`.
    #[test]
    fn the_read_measures_the_term_against_the_database_clock() {
        let sql = read_role_sql();
        assert!(
            sql.contains("expires_at - now()"),
            "the term has to be measured by the server's clock"
        );
        assert!(
            !sql.contains("AND expires_at"),
            "a term that has run out is a row the caller must see, not a filter"
        );
        assert!(
            sql.contains(LEASE_TABLE) && sql.contains("WHERE role = $1"),
            "the read has to be scoped to one role: {sql}"
        );
    }
}
