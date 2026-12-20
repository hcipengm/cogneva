//! Single-active lease for the evolution process.
//!
//! `hold` tries the Postgres session advisory lock once and refuses to start a
//! second active evolution process. `wait` blocks until the current holder's
//! connection dies or releases the lock, then runs. The lock lives on one
//! dedicated connection kept for the process lifetime; dropping it releases the
//! role without a TTL grace period.
//!
//! A dedicated connection can die underneath a live process when Postgres
//! fails over or restarts (Patroni rolling a node). The lease task therefore
//! probes the session and reacquires the same locks on a fresh connection
//! before the external reconciler's next tick can mistake the holder for gone.
//! If another process took the role while the session was down, this process
//! stops serving instead of running without the lease.

use std::time::Duration;

use sqlx::pool::PoolConnection;
use sqlx::postgres::PgConnection;
use sqlx::{PgPool, Postgres};

use cog_core::SFResult;

/// Fixed advisory-lock key name for the evolution leader role.
const EVOLUTION_LOCK_KEY: &str = cog_core::topology::EVOLUTION;
const STANDBY_ACTIVE_LOCK_KEY: &str = cog_core::topology::EVOLUTION_STANDBY;

// cap: fixed — the standby reconciler observes the advisory lock on its
// once-per-minute CronJob tick (a deployment protocol convention); probing
// the held session several times inside that tick lets a dropped connection
// reacquire the lease before the observer can think the holder is gone.
const LEASE_PROBE_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LeaseMode {
    Hold,
    Wait,
}

impl LeaseMode {
    fn parse(raw: &str) -> Result<Self, cog_core::SFError> {
        match raw {
            "hold" => Ok(Self::Hold),
            "wait" => Ok(Self::Wait),
            other => Err(cog_core::SFError::Config(format!(
                "unknown {}={other:?}; expected hold or wait",
                cog_core::env::EVOLUTION_LEASE_MODE
            ))),
        }
    }
}

async fn try_lock(conn: &mut PgConnection, key: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT pg_try_advisory_lock(hashtextextended($1, 0))")
        .bind(key)
        .fetch_one(&mut *conn)
        .await
}

async fn acquire_startup(pool: &PgPool, mode: LeaseMode) -> SFResult<PoolConnection<Postgres>> {
    let mut conn = pool
        .acquire()
        .await
        .map_err(|e| cog_core::SFError::Database(e.to_string()))?;
    match mode {
        LeaseMode::Hold => {
            let held = try_lock(&mut conn, EVOLUTION_LOCK_KEY)
                .await
                .map_err(|e| cog_core::SFError::Database(e.to_string()))?;
            if !held {
                return Err(cog_core::SFError::Config(
                    "evolution lease is already held by another active process; \
                     this replica is configured as hold and will not start a second active evolution"
                        .into(),
                ));
            }
        }
        LeaseMode::Wait => {
            sqlx::query("SELECT pg_advisory_lock(hashtextextended($1, 0))")
                .bind(EVOLUTION_LOCK_KEY)
                .execute(&mut *conn)
                .await
                .map_err(|e| cog_core::SFError::Database(e.to_string()))?;
            // The standby-active marker lets the external observer distinguish
            // "main holds the role" from "the standby already took over".
            sqlx::query("SELECT pg_advisory_lock(hashtextextended($1, 0))")
                .bind(STANDBY_ACTIVE_LOCK_KEY)
                .execute(&mut *conn)
                .await
                .map_err(|e| cog_core::SFError::Database(e.to_string()))?;
        }
    }
    Ok(conn)
}

/// Re-attach to the lease after the dedicated session died. `Ok(None)` means
/// another process holds the role now, so this process must stop serving.
async fn reacquire(
    pool: &PgPool,
    mode: LeaseMode,
) -> Result<Option<PoolConnection<Postgres>>, String> {
    let mut conn = pool.acquire().await.map_err(|e| e.to_string())?;
    let held = try_lock(&mut conn, EVOLUTION_LOCK_KEY)
        .await
        .map_err(|e| e.to_string())?;
    if !held {
        return Ok(None);
    }
    if mode == LeaseMode::Wait {
        let active = try_lock(&mut conn, STANDBY_ACTIVE_LOCK_KEY)
            .await
            .map_err(|e| e.to_string())?;
        if !active {
            return Ok(None);
        }
    }
    Ok(Some(conn))
}

async fn wait_or_shutdown(shutdown: &Option<cog_core::ShutdownSignal>, duration: Duration) -> bool {
    match shutdown {
        Some(signal) => {
            tokio::select! {
                _ = signal.wait() => true,
                // select-sleep: pace — 一拍一次：那一支取消的是等待本身（tick 重来即可），不是一段做了一半的活；shutdown 分支接管退出
                _ = tokio::time::sleep(duration) => false,
            }
        }
        None => {
            tokio::time::sleep(duration).await;
            false
        }
    }
}

/// Acquire the configured lease and hold it until shutdown. Absent/empty
/// environment keeps the historical single-process behavior unchanged.
pub async fn hold_if_configured(
    pool: &PgPool,
    shutdown: Option<cog_core::ShutdownSignal>,
) -> SFResult<()> {
    let mode = match std::env::var(cog_core::env::EVOLUTION_LEASE_MODE) {
        Ok(value) if !value.trim().is_empty() => value.trim().to_string(),
        _ => return Ok(()),
    };
    let mode = LeaseMode::parse(&mode)?;
    let initial = acquire_startup(pool, mode).await?;
    let trigger = shutdown.clone();
    let pool = pool.clone();
    tokio::spawn(async move {
        let mut conn = initial;
        loop {
            if wait_or_shutdown(&shutdown, LEASE_PROBE_INTERVAL).await {
                drop(conn);
                return;
            }
            if sqlx::query("SELECT 1").execute(&mut *conn).await.is_ok() {
                continue;
            }
            tracing::warn!(
                mode = ?mode,
                "evolution lease session was lost; reacquiring the advisory lock on a fresh connection"
            );
            drop(conn);
            loop {
                if shutdown
                    .as_ref()
                    .is_some_and(|signal| signal.is_triggered())
                {
                    return;
                }
                match reacquire(&pool, mode).await {
                    Ok(Some(new_conn)) => {
                        tracing::info!(
                            mode = ?mode,
                            "evolution lease reacquired after the database session was lost"
                        );
                        conn = new_conn;
                        break;
                    }
                    Ok(None) => {
                        tracing::error!(
                            mode = ?mode,
                            "another process holds the evolution lease; stopping this process instead of serving without the lease"
                        );
                        if let Some(signal) = &trigger {
                            signal.trigger();
                        }
                        return;
                    }
                    Err(error) => {
                        tracing::warn!(
                            mode = ?mode,
                            %error,
                            "could not reconnect to reacquire the evolution lease; retrying"
                        );
                        if wait_or_shutdown(&shutdown, LEASE_PROBE_INTERVAL).await {
                            return;
                        }
                    }
                }
            }
        }
    });
    Ok(())
}
