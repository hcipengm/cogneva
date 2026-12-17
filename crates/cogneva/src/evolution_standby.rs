//! Reconcile the evolution standby Deployment against the Postgres advisory
//! lock held by the active evolution process.
//!
//! Run as a short-lived CronJob. When the primary role is free, scale the
//! standby to one; when the active standby marker is held, leave it alone;
//! when the main process holds the role, keep the standby at zero.

use std::env;

pub const STANDBY_DEFAULT_DEPLOYMENT: &str = crate::render::evolution::STANDBY_NAME;
use cog_core::topology::{SERVICE_ACCOUNT_DIR, SERVICE_HOST_ENV, SERVICE_PORT_ENV};
const LOCK_KEY: &str = cog_core::topology::EVOLUTION;
const STANDBY_KEY: &str = cog_core::topology::EVOLUTION_STANDBY;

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

/// Decide the standby replica count from the two advisory-lock probes.
pub async fn desired_replicas(conn: &mut sqlx::PgConnection) -> Result<i32, String> {
    if !try_lock(conn, STANDBY_KEY).await? {
        // A standby already holds the active marker; do not fight it.
        return Ok(1);
    }
    unlock(conn, STANDBY_KEY).await?;
    if try_lock(conn, LOCK_KEY).await? {
        unlock(conn, LOCK_KEY).await?;
        // Nobody holds the primary role: the main pod is gone.
        Ok(1)
    } else {
        // Primary is alive; the standby stays at zero.
        Ok(0)
    }
}

fn api_base() -> String {
    let host = env::var(SERVICE_HOST_ENV).unwrap_or_else(|_| "kubernetes.default.svc".into());
    let port = env::var(SERVICE_PORT_ENV).unwrap_or_else(|_| "443".into());
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host
    };
    format!("https://{host}:{port}")
}

async fn patch_standby_replicas(replicas: i32) -> Result<(), String> {
    let namespace = std::fs::read_to_string(cog_core::topology::SERVICE_ACCOUNT_NAMESPACE_FILE)
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| cog_core::topology::namespace());
    let token = std::fs::read_to_string(cog_core::topology::SERVICE_ACCOUNT_TOKEN_FILE)
        .map_err(|e| format!("cannot read service account token: {e}"))?;
    let ca = std::fs::read(format!("{SERVICE_ACCOUNT_DIR}/ca.crt"))
        .map_err(|e| format!("cannot read service account CA: {e}"))?;
    let cert =
        reqwest::Certificate::from_pem(&ca).map_err(|e| format!("cannot parse cluster CA: {e}"))?;
    let deployment = env::var("COGNEVA_EVOLUTION_STANDBY_DEPLOYMENT")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| STANDBY_DEFAULT_DEPLOYMENT.to_string());
    let url = format!(
        "{}/apis/apps/v1/namespaces/{namespace}/deployments/{deployment}/scale",
        api_base()
    );
    let client = reqwest::Client::builder()
        .add_root_certificate(cert)
        .build()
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
    let mut conn = pool.acquire().await.map_err(|e| e.to_string())?;
    let replicas = desired_replicas(&mut conn).await?;
    drop(conn);
    patch_standby_replicas(replicas).await
}
