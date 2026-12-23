//! Per-node cluster access: publish a host-readable kubeconfig from the pod's
//! projected ServiceAccount token.
//!
//! Nodes in one cluster must learn where the control plane, the database
//! Service and the task facts are through the cluster itself, not through an
//! operator's SSH session to a server node. This mode runs as a DaemonSet on
//! every node (including nodes that join later) and writes the kubeconfig to
//! the host paths the host tools and `kubectl` already read. Existing host
//! configurations are never overwritten: a server node keeps its admin
//! kubeconfig, and any pre-existing file or foreign symlink stays untouched.
//!
//! The token is copied with the kubeconfig and refreshed on a fixed cadence so
//! a rotated projected token does not leave the host holding a stale credential.

// file-axis: one-axis — 触发: `run_from_env` 的同一次周期同步；写入与刷新同一个进程

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use cog_core::atomic_write::{write_bytes, Durability};
use cog_core::topology::{SERVICE_ACCOUNT_DIR, SERVICE_HOST_ENV, SERVICE_PORT_ENV};
use serde_json::json;

use crate::node_access_discovery::{
    discover_once, health_metrics, health_ready, write_status, HealthSnapshot, HEALTH_PORT,
};

/// Host directory holding the node-access kubeconfig and CA copy. It lives
/// under the declared configuration root so moving the root moves this too.
pub fn host_dir() -> String {
    format!("{}/node-access", cog_core::paths::CONFIG_DIR)
}
/// Kubeconfig filename inside [`host_dir`].
pub const KUBECONFIG_FILE: &str = "kubeconfig";
/// CA copy filename inside [`host_dir`].
pub const CA_FILE: &str = "ca.crt";
/// Projected ServiceAccount token filename inside the source directory.
pub const TOKEN_FILE: &str = "token";
/// Projected ServiceAccount namespace filename inside the source directory.
pub const NAMESPACE_FILE: &str = "namespace";
/// Rancher's k3s configuration directory on the host.
pub const RANCHER_K3S_DIR: &str = "/etc/rancher/k3s";
/// Root's home directory on the host; the DaemonSet mounts this directory so
/// the binary can place `/root/.kube/config` next to the other host paths
/// without baking a home-directory literal into the rendered manifests.
pub const ROOT_HOME_DIR: &str = "/root";
/// Root's standard kubeconfig directory on the host.
pub fn root_kube_dir() -> String {
    format!("{ROOT_HOME_DIR}/.kube")
}
/// Name of the k3s kubeconfig link written when absent.
pub const K3S_LINK_NAME: &str = "k3s.yaml";
/// Name of the root kubeconfig link written when absent.
pub const ROOT_LINK_NAME: &str = "config";

/// Override for the ServiceAccount token source directory (tests and offline probes).
pub const SOURCE_DIR_ENV: &str = "COGNEVA_NODE_ACCESS_SOURCE";
/// Override for the host target directory (tests and offline probes).
pub const TARGET_DIR_ENV: &str = "COGNEVA_NODE_ACCESS_TARGET";

// cap: fixed — kubelet rotates projected tokens on its own sync cadence
// (about an hour TTL); checking once a minute keeps the host copy fresh while
// keeping the loop's wakeups negligible. It is a protocol refresh interval,
// not a capacity dial.
const REFRESH_INTERVAL: Duration = Duration::from_secs(60);

/// Outcome of one synchronization pass.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SyncOutcome {
    pub kubeconfig_changed: bool,
    pub ca_changed: bool,
    pub links_created: Vec<PathBuf>,
    pub links_preserved: Vec<PathBuf>,
}

/// Render the kubeconfig document the host consumes.
///
/// The server is the in-cluster apiserver address from the kubelet's downward
/// environment; the CA is the host-visible copy under the target directory.
pub fn kubeconfig_yaml(
    server: &str,
    ca_path: &Path,
    token: &str,
    namespace: &str,
) -> Result<String> {
    let value = json!({
        "apiVersion": "v1",
        "kind": "Config",
        "clusters": [{
            "name": "cogneva",
            "cluster": {
                "server": server,
                "certificate-authority": ca_path.to_string_lossy(),
            }
        }],
        "users": [{
            "name": "cogneva-node-access",
            "user": {"token": token}
        }],
        "contexts": [{
            "name": "cogneva",
            "context": {
                "cluster": "cogneva",
                "user": "cogneva-node-access",
                "namespace": namespace,
            }
        }],
        "current-context": "cogneva",
    });
    serde_yaml::to_string(&value).context("serialize kubeconfig")
}

/// Build the apiserver URL from the two kubelet-injected environment values.
pub fn api_server_url(host: &str, port: &str) -> Result<String> {
    let host = host.trim();
    let port = port.trim();
    if host.is_empty() || port.is_empty() {
        bail!("apiserver host/port are empty");
    }
    let bracketed = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_string()
    };
    Ok(format!("https://{bracketed}:{port}"))
}

fn read_required(path: &Path, what: &str) -> Result<Vec<u8>> {
    let bytes = fs::read(path).with_context(|| format!("read {what} at {}", path.display()))?;
    if bytes.is_empty() {
        bail!("{what} at {} is empty", path.display());
    }
    Ok(bytes)
}

fn trimmed_text(bytes: &[u8], what: &str) -> Result<String> {
    let text = std::str::from_utf8(bytes).with_context(|| format!("{what} is not UTF-8"))?;
    let text = text.trim();
    if text.is_empty() {
        bail!("{what} is blank");
    }
    Ok(text.to_string())
}

fn write_if_changed(path: &Path, content: &[u8], mode: u32) -> Result<bool> {
    if let Ok(existing) = fs::read(path) {
        if existing == content {
            let current = fs::metadata(path)?.permissions().mode() & 0o777;
            if current != mode {
                fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
            }
            return Ok(false);
        }
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("create directory {}", parent.display()))?;
    }
    write_bytes(path, content, Durability::SurvivesPowerLoss)
        .map_err(|error| anyhow::anyhow!("write {}: {error}", path.display()))?;
    // The directory is root-only (0700), so the brief window between rename
    // and chmod cannot expose the token to another user.
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .with_context(|| format!("chmod {}", path.display()))?;
    Ok(true)
}

enum LinkOutcome {
    Created,
    AlreadyOurs,
    Preserved,
}

fn ensure_link(link: &Path, target: &Path) -> Result<LinkOutcome> {
    match fs::symlink_metadata(link) {
        Ok(meta) => {
            if meta.file_type().is_symlink() && fs::read_link(link).ok().as_deref() == Some(target)
            {
                Ok(LinkOutcome::AlreadyOurs)
            } else {
                Ok(LinkOutcome::Preserved)
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = link.parent() {
                fs::create_dir_all(parent)
                    .with_context(|| format!("create directory {}", parent.display()))?;
            }
            std::os::unix::fs::symlink(target, link)
                .with_context(|| format!("link {} -> {}", link.display(), target.display()))?;
            Ok(LinkOutcome::Created)
        }
        Err(error) => Err(error).with_context(|| format!("inspect {}", link.display())),
    }
}

/// Perform one synchronization pass from the projected ServiceAccount files to
/// the host directory and the two standard link locations.
pub fn sync_once(
    source_dir: &Path,
    target_dir: &Path,
    k3s_dir: &Path,
    kube_dir: &Path,
    server: &str,
) -> Result<SyncOutcome> {
    let token = trimmed_text(
        &read_required(&source_dir.join(TOKEN_FILE), "token")?,
        "token",
    )?;
    let namespace = trimmed_text(
        &read_required(&source_dir.join(NAMESPACE_FILE), "namespace")?,
        "namespace",
    )?;
    let ca = read_required(&source_dir.join(CA_FILE), "ca.crt")?;

    fs::create_dir_all(target_dir).with_context(|| format!("create {}", target_dir.display()))?;
    fs::set_permissions(target_dir, fs::Permissions::from_mode(0o700))
        .with_context(|| format!("chmod {}", target_dir.display()))?;
    let ca_path = target_dir.join(CA_FILE);
    let kubeconfig_path = target_dir.join(KUBECONFIG_FILE);
    let ca_changed = write_if_changed(&ca_path, &ca, 0o644)?;
    let rendered = kubeconfig_yaml(server, &ca_path, &token, &namespace)?;
    let kubeconfig_changed = write_if_changed(&kubeconfig_path, rendered.as_bytes(), 0o600)?;
    let mut outcome = SyncOutcome {
        kubeconfig_changed,
        ca_changed,
        ..Default::default()
    };

    for link in [k3s_dir.join(K3S_LINK_NAME), kube_dir.join(ROOT_LINK_NAME)] {
        match ensure_link(&link, &kubeconfig_path)? {
            LinkOutcome::Created => outcome.links_created.push(link),
            LinkOutcome::AlreadyOurs => {}
            LinkOutcome::Preserved => outcome.links_preserved.push(link),
        }
    }
    Ok(outcome)
}

fn env_path(name: &str, default: impl Into<PathBuf>) -> PathBuf {
    match std::env::var(name) {
        Ok(value) if !value.trim().is_empty() => PathBuf::from(value.trim()),
        _ => default.into(),
    }
}

/// Entry point for the `node-access` subcommand.
fn health_router(state: std::sync::Arc<std::sync::RwLock<HealthSnapshot>>) -> axum::Router {
    use axum::routing::get;
    axum::Router::new()
        .route(
            "/health/live",
            get(crate::node_access_discovery::health_live),
        )
        .route("/health/ready", get(health_ready))
        .route(
            cog_core::contract::observability::METRICS_PATH,
            get(health_metrics),
        )
        .with_state(state)
}

pub async fn run_from_env() -> Result<(), Box<dyn std::error::Error>> {
    let source = env_path(SOURCE_DIR_ENV, SERVICE_ACCOUNT_DIR);
    let target = env_path(TARGET_DIR_ENV, host_dir());
    let host = std::env::var(SERVICE_HOST_ENV).context("KUBERNETES_SERVICE_HOST is not set")?;
    let port = std::env::var(SERVICE_PORT_ENV).context("KUBERNETES_SERVICE_PORT is not set")?;
    let server = api_server_url(&host, &port)?;
    let node = std::env::var(cog_core::env::NODE_NAME).unwrap_or_default();

    let health = std::sync::Arc::new(std::sync::RwLock::new(HealthSnapshot::default()));
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::UNSPECIFIED, HEALTH_PORT))
        .await
        .with_context(|| format!("bind node-access health port {HEALTH_PORT}"))?;
    let router = health_router(health.clone());
    tokio::spawn(async move {
        if let Err(error) = axum::serve(listener, router).await {
            tracing::error!(error = %error, "node-access health server stopped");
        }
    });

    loop {
        let sync_result = sync_once(
            &source,
            &target,
            Path::new(RANCHER_K3S_DIR),
            Path::new(&root_kube_dir()),
            &server,
        );
        let (kubeconfig_ok, sync_error) = match sync_result {
            Ok(outcome) => {
                if outcome.kubeconfig_changed
                    || outcome.ca_changed
                    || !outcome.links_created.is_empty()
                {
                    tracing::info!(
                        kubeconfig_changed = outcome.kubeconfig_changed,
                        ca_changed = outcome.ca_changed,
                        links_created = outcome.links_created.len(),
                        links_preserved = outcome.links_preserved.len(),
                        "node-access kubeconfig published"
                    );
                }
                (true, None)
            }
            Err(error) => {
                tracing::warn!(error = %error, "node-access kubeconfig sync failed");
                (false, Some(format!("{error:#}")))
            }
        };

        let mut report = discover_once(&source, &server, &node, kubeconfig_ok).await;
        if let Some(error) = sync_error {
            report.errors.push(format!("kubeconfig: {error}"));
            report.ready = false;
        }
        if let Err(error) = write_status(&target, &report) {
            tracing::warn!(error = %error, "node-access status file could not be written");
            report.errors.push(format!("status: {error:#}"));
            report.ready = false;
        }
        let snapshot = HealthSnapshot::from(&report);
        if let Ok(mut guard) = health.write() {
            *guard = snapshot.clone();
        }
        if report.ready {
            tracing::info!(
                node = %node,
                postgres_primary = report.postgres.primary.len(),
                latest_task_event_at = report.tasks.latest_task_event_at.map(|t| t.to_rfc3339()),
                "node-access discovery ready"
            );
        } else {
            tracing::warn!(
                node = %node,
                errors = %report.errors.join("; "),
                "node-access discovery not ready"
            );
        }
        tokio::time::sleep(REFRESH_INTERVAL).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> cog_test_support::ScratchDir {
        cog_test_support::ScratchDir::new(&format!("node-access-{name}"))
    }

    fn seed_source(dir: &Path, token: &str, namespace: &str, ca: &[u8]) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("token"), token).unwrap();
        fs::write(dir.join("namespace"), namespace).unwrap();
        fs::write(dir.join("ca.crt"), ca).unwrap();
    }

    #[test]
    fn the_kubeconfig_names_the_in_cluster_api_ca_token_and_namespace() {
        let text = kubeconfig_yaml(
            "https://10.43.0.1:443",
            Path::new("/etc/cogneva/node-access/ca.crt"),
            "token-abc",
            "cogneva",
        )
        .unwrap();
        let value: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        assert_eq!(value["current-context"], "cogneva");
        assert_eq!(
            value["clusters"][0]["cluster"]["server"],
            "https://10.43.0.1:443"
        );
        assert_eq!(
            value["clusters"][0]["cluster"]["certificate-authority"],
            "/etc/cogneva/node-access/ca.crt"
        );
        assert_eq!(value["users"][0]["user"]["token"], "token-abc");
        assert_eq!(value["contexts"][0]["context"]["namespace"], "cogneva");
    }

    #[test]
    fn an_ipv6_apiserver_host_is_bracketed() {
        assert_eq!(
            api_server_url("fd00::1", "6443").unwrap(),
            "https://[fd00::1]:6443"
        );
        assert_eq!(
            api_server_url("10.43.0.1", "443").unwrap(),
            "https://10.43.0.1:443"
        );
        assert!(api_server_url(" ", "443").is_err());
    }

    #[test]
    fn sync_publishes_root_only_files_and_links_absent_host_configs() {
        let root = scratch("sync");
        let base = root.path();
        let (source, target, k3s, kube) = (
            base.join("sa"),
            base.join("node-access"),
            base.join("rancher-k3s"),
            base.join("root-kube"),
        );
        seed_source(&source, "token-1", "delivery-ns", b"CA-1");
        let outcome = sync_once(&source, &target, &k3s, &kube, "https://10.43.0.1:443").unwrap();
        assert!(outcome.kubeconfig_changed);
        assert!(outcome.ca_changed);
        assert_eq!(outcome.links_created.len(), 2);

        let kubeconfig = target.join(KUBECONFIG_FILE);
        assert_eq!(
            fs::metadata(&kubeconfig).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(fs::read(target.join(CA_FILE)).unwrap(), b"CA-1");
        let link = k3s.join(K3S_LINK_NAME);
        assert_eq!(fs::read_link(&link).unwrap(), kubeconfig);
        assert_eq!(
            fs::read_link(kube.join(ROOT_LINK_NAME)).unwrap(),
            kubeconfig
        );
        let text = fs::read_to_string(&kubeconfig).unwrap();
        assert!(text.contains("token-1"));
        assert!(text.contains("delivery-ns"));
        assert!(text.contains("10.43.0.1:443"));
    }

    #[test]
    fn a_rotated_token_rewrites_the_host_kubeconfig() {
        let root = scratch("rotate");
        let base = root.path();
        let (source, target, k3s, kube) = (
            base.join("sa"),
            base.join("node-access"),
            base.join("rancher-k3s"),
            base.join("root-kube"),
        );
        seed_source(&source, "token-1", "cogneva", b"CA-1");
        sync_once(&source, &target, &k3s, &kube, "https://10.43.0.1:443").unwrap();
        fs::write(source.join("token"), "token-2").unwrap();
        let outcome = sync_once(&source, &target, &k3s, &kube, "https://10.43.0.1:443").unwrap();
        assert!(outcome.kubeconfig_changed);
        assert!(!outcome.ca_changed);
        let text = fs::read_to_string(target.join(KUBECONFIG_FILE)).unwrap();
        assert!(text.contains("token-2"));
        assert!(!text.contains("token-1"));
        assert!(outcome.links_created.is_empty());
    }

    #[test]
    fn existing_host_kubeconfigs_are_preserved() {
        let root = scratch("preserve");
        let base = root.path();
        let (source, target, k3s, kube) = (
            base.join("sa"),
            base.join("node-access"),
            base.join("rancher-k3s"),
            base.join("root-kube"),
        );
        seed_source(&source, "token-1", "cogneva", b"CA-1");
        fs::create_dir_all(&k3s).unwrap();
        fs::create_dir_all(&kube).unwrap();
        fs::write(k3s.join(K3S_LINK_NAME), "admin-k3s").unwrap();
        fs::write(kube.join(ROOT_LINK_NAME), "admin-root").unwrap();
        let outcome = sync_once(&source, &target, &k3s, &kube, "https://10.43.0.1:443").unwrap();
        assert_eq!(outcome.links_created.len(), 0);
        assert_eq!(outcome.links_preserved.len(), 2);
        assert_eq!(
            fs::read_to_string(k3s.join(K3S_LINK_NAME)).unwrap(),
            "admin-k3s"
        );
        assert_eq!(
            fs::read_to_string(kube.join(ROOT_LINK_NAME)).unwrap(),
            "admin-root"
        );
        assert!(target.join(KUBECONFIG_FILE).is_file());
    }

    #[test]
    fn a_foreign_symlink_at_the_standard_path_is_preserved() {
        let root = scratch("foreign-link");
        let base = root.path();
        let (source, target, k3s, kube) = (
            base.join("sa"),
            base.join("node-access"),
            base.join("rancher-k3s"),
            base.join("root-kube"),
        );
        seed_source(&source, "token-1", "cogneva", b"CA-1");
        fs::create_dir_all(&k3s).unwrap();
        fs::create_dir_all(&kube).unwrap();
        std::os::unix::fs::symlink("/etc/other/kubeconfig", k3s.join(K3S_LINK_NAME)).unwrap();
        let outcome = sync_once(&source, &target, &k3s, &kube, "https://10.43.0.1:443").unwrap();
        assert_eq!(
            fs::read_link(k3s.join(K3S_LINK_NAME)).unwrap(),
            Path::new("/etc/other/kubeconfig")
        );
        assert_eq!(outcome.links_preserved.len(), 1);
        assert_eq!(outcome.links_created.len(), 1);
    }

    #[test]
    fn a_missing_source_token_fails_closed_without_writing_a_kubeconfig() {
        let root = scratch("missing");
        let base = root.path();
        let (source, target, k3s, kube) = (
            base.join("sa"),
            base.join("node-access"),
            base.join("rancher-k3s"),
            base.join("root-kube"),
        );
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("namespace"), "cogneva").unwrap();
        fs::write(source.join("ca.crt"), b"CA").unwrap();
        let result = sync_once(&source, &target, &k3s, &kube, "https://10.43.0.1:443");
        assert!(result.is_err());
        assert!(!target.join(KUBECONFIG_FILE).exists());
        assert!(!k3s.join(K3S_LINK_NAME).exists());
    }
}
