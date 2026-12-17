//! Single-active lease for the evolution process.
//!
//! `hold` tries the Postgres session advisory lock once and refuses to start a
//! second active evolution process. `wait` blocks until the current holder's
//! connection dies or releases the lock, then runs. The lock lives on one
//! dedicated connection kept for the process lifetime; dropping it releases the
//! role without a TTL grace period.

use sqlx::PgPool;

use cog_core::SFResult;

/// Fixed advisory-lock key name for the evolution leader role.
const EVOLUTION_LOCK_KEY: &str = cog_core::topology::EVOLUTION;
const STANDBY_ACTIVE_LOCK_KEY: &str = cog_core::topology::EVOLUTION_STANDBY;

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
    let mut conn = pool
        .acquire()
        .await
        .map_err(|e| cog_core::SFError::Database(e.to_string()))?;
    match mode.as_str() {
        "hold" => {
            let held: bool =
                sqlx::query_scalar("SELECT pg_try_advisory_lock(hashtextextended($1, 0))")
                    .bind(EVOLUTION_LOCK_KEY)
                    .fetch_one(&mut *conn)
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
        "wait" => {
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
        other => {
            return Err(cog_core::SFError::Config(format!(
                "unknown {}={other:?}; expected hold or wait",
                cog_core::env::EVOLUTION_LEASE_MODE
            )))
        }
    }
    tokio::spawn(async move {
        if let Some(signal) = shutdown {
            signal.wait().await;
        } else {
            std::future::pending::<()>().await;
        }
        drop(conn);
    });
    Ok(())
}
