//! Reconcile the evolution standby Deployment against the Postgres advisory
//! lock held by the active evolution process.
//!
//! Run as a short-lived CronJob. When the primary role is held, keep the
//! standby at zero; when the active standby marker is held, leave it at one;
//! when the primary lock is gone, wait out the term the primary published
//! before scaling the standby to one, so a scheduled pod replacement gets a
//! grace window and does not race the standby for the lock.

use std::env;

pub const STANDBY_DEFAULT_DEPLOYMENT: &str = crate::render::evolution::STANDBY_NAME;
use cog_core::owner_lease::TERM;
use cog_core::topology::{SERVICE_ACCOUNT_DIR, SERVICE_HOST_ENV, SERVICE_PORT_ENV};
use cog_storage::owner_lease::{read_role_term, seed_absent_role_term};
const LOCK_KEY: &str = cog_core::topology::EVOLUTION;
const STANDBY_KEY: &str = cog_core::topology::EVOLUTION_STANDBY;
const GRACE_HOLDER: &str = "standby-reconcile";

async fn try_lock(conn: &mut sqlx::PgConnection, key: &str) -> Result<bool, String> {
    sqlx::query_scalar("SELECT pg_try_advisory_lock(hashtextextended($1, 0))")
        .bind(key)
        .fetch_one(&mut *conn)
        .await
        .map_err(|e| e.to_string())
}

async fn unlock(conn: &mut sqlx::PgConnection, key: &str) -> Result<(), String> {
    sqlx::query("SELECT pg_advisory_unlock(hashtextextended($1, 0))")
        .bind(key)
        .execute(&mut *conn)
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Replica count implied by the observed lease facts.
///
/// An active standby stays at one; a held primary keeps the standby at zero.
/// With both session locks free, the published primary term keeps the standby
/// at zero until it expires: that is the grace window for a primary pod that is
/// being replaced, not failed.
fn standby_replicas(standby_active: bool, primary_active: bool, primary_term_live: bool) -> i32 {
    if standby_active || (!primary_active && !primary_term_live) {
        1
    } else {
        0
    }
}

/// Decide the standby replica count from the advisory-lock probes and the
/// primary's published term.
pub async fn desired_replicas(conn: &mut sqlx::PgConnection) -> Result<i32, String> {
    if !try_lock(conn, STANDBY_KEY).await? {
        return Ok(standby_replicas(true, false, false));
    }
    unlock(conn, STANDBY_KEY).await?;
    if !try_lock(conn, LOCK_KEY).await? {
        return Ok(standby_replicas(false, true, false));
    }
    unlock(conn, LOCK_KEY).await?;
    match read_role_term(conn, LOCK_KEY)
        .await
        .map_err(|e| e.to_string())?
    {
        Some(row) if row.seconds_left > 0 => Ok(standby_replicas(false, false, true)),
        Some(_) => Ok(standby_replicas(false, false, false)),
        None => {
            // A primary that predates term publishing has no row yet; start
            // the grace window on first observation instead of racing it.
            seed_absent_role_term(conn, LOCK_KEY, GRACE_HOLDER, TERM)
                .await
                .map_err(|e| e.to_string())?;
            Ok(standby_replicas(false, false, true))
        }
    }
}

fn api_base() -> String {
    let host = env::var(SERVICE_HOST_ENV)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "kubernetes.default.svc".into());
    let port = env::var(SERVICE_PORT_ENV)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "443".into());
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host
    };
    format!("https://{host}:{port}")
}

async fn patch_standby_replicas(replicas: i32) -> Result<(), String> {
    let namespace = std::fs::read_to_string(cog_core::topology::SERVICE_ACCOUNT_NAMESPACE_FILE)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(cog_core::topology::namespace);
    let token = std::fs::read_to_string(cog_core::topology::SERVICE_ACCOUNT_TOKEN_FILE)
        .map_err(|e| format!("cannot read service account token: {e}"))?;
    let ca = std::fs::read(format!("{SERVICE_ACCOUNT_DIR}/ca.crt"))
        .map_err(|e| format!("cannot read service account CA: {e}"))?;
    let deployment = env::var("COGNEVA_EVOLUTION_STANDBY_DEPLOYMENT")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| STANDBY_DEFAULT_DEPLOYMENT.to_string());
    let url = format!(
        "{}/apis/apps/v1/namespaces/{namespace}/deployments/{deployment}/scale",
        api_base()
    );
    let http_config = cog_net::HttpClientConfig::load().map_err(|e| e.to_string())?;
    let client = cog_net::build_client_with_root_certificate(&http_config, &ca)
        .map_err(|e| e.to_string())?;
    let response = client
        .patch(url)
        .bearer_auth(token.trim())
        .header("content-type", "application/merge-patch+json")
        .json(&serde_json::json!({"spec": {"replicas": replicas}}))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.map_err(|e| {
            format!("scale patch failed: {status}; could not read response body: {e}")
        })?;
        return Err(format!("scale patch failed: {status} {body}"));
    }
    Ok(())
}

pub async fn reconcile_from_env() -> Result<(), String> {
    let database = env::var(cog_core::env::DATABASE_URL)
        .map_err(|_| format!("{} is required", cog_core::env::DATABASE_URL))?;
    let pool = sqlx::PgPool::connect(&database)
        .await
        .map_err(|e| e.to_string())?;
    cog_storage::schema_ddl::apply(&pool, cog_storage::owner_lease::DDL)
        .await
        .map_err(|e| e.to_string())?;
    let mut conn = pool.acquire().await.map_err(|e| e.to_string())?;
    let replicas = desired_replicas(&mut conn).await?;
    drop(conn);
    patch_standby_replicas(replicas).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standby_replicas_follows_the_observed_lease_holders() {
        assert_eq!(standby_replicas(true, true, true), 1);
        assert_eq!(standby_replicas(true, false, true), 1);
        assert_eq!(standby_replicas(true, false, false), 1);
        assert_eq!(standby_replicas(false, false, false), 1);
        assert_eq!(standby_replicas(false, false, true), 0);
        assert_eq!(standby_replicas(false, true, false), 0);
        assert_eq!(standby_replicas(false, true, true), 0);
    }
}
