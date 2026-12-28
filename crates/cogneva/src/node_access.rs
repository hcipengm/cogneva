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

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use cog_core::atomic_write::{write_bytes, Durability};
use cog_core::topology::{SERVICE_ACCOUNT_DIR, SERVICE_HOST_ENV, SERVICE_PORT_ENV};
use serde_json::json;

use crate::node_access_discovery::{
    discover_once, health_metrics, health_ready, write_status, HealthSnapshot, QosDiscovery,
    HEALTH_PORT,
};

pub use cog_core::host::K3S_KUBELET_DROPIN_DIR;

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

/// Host-visible record of which QoS drop-in content the host's kubelet has
/// already been restarted onto. A `pending` prefix means the drop-in was
/// written but the restart has not succeeded yet, so the next pass retries it
/// instead of treating matching bytes as converged.
pub const QOS_APPLIED_FILE: &str = "qos-applied";

const HOST_ROOT: &str = "/proc/1/root";
const CHROOT_BIN: &str = "/usr/sbin/chroot";
const HOST_SYSTEMCTL: &str = "/usr/bin/systemctl";
const K3S_SERVER_UNIT: &str = "k3s";
const K3S_AGENT_UNIT: &str = "k3s-agent";

fn read_qos_applied(path: &Path) -> Result<Option<(bool, String)>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    if let Some(content) = text.strip_prefix("applied\n") {
        return Ok(Some((true, content.to_string())));
    }
    if let Some(content) = text.strip_prefix("pending\n") {
        return Ok(Some((false, content.to_string())));
    }
    bail!(
        "{} does not carry an applied/pending record",
        path.display()
    );
}

fn write_qos_applied(path: &Path, content: &str, applied: bool) -> Result<()> {
    let prefix = if applied { "applied\n" } else { "pending\n" };
    let body = format!("{prefix}{content}");
    write_bytes(path, body.as_bytes(), Durability::SurvivesPowerLoss)
        .map_err(|error| anyhow::anyhow!("write {}: {error}", path.display()))
}

fn host_mem_total_mb() -> Option<u64> {
    fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|text| cog_core::host::mem_total_kb(&text))
        .map(|kb| kb / 1024)
        .filter(|mb| *mb > 0)
}

fn host_cpu_cores() -> Option<u32> {
    std::thread::available_parallelism()
        .ok()
        .map(|n| n.get() as u32)
        .filter(|cores| *cores > 0)
}

/// Which host service carries this node's kubelet, decided by the host's own
/// active unit. A leftover server state directory on an agent node is not
/// evidence that the server unit is running.
pub fn k3s_host_unit_from_activity(
    server_active: bool,
    agent_active: bool,
) -> Result<&'static str> {
    match (server_active, agent_active) {
        (true, false) => Ok(K3S_SERVER_UNIT),
        (false, true) => Ok(K3S_AGENT_UNIT),
        (true, true) => bail!("both {K3S_SERVER_UNIT} and {K3S_AGENT_UNIT} are active on the host"),
        (false, false) => {
            bail!("neither {K3S_SERVER_UNIT} nor {K3S_AGENT_UNIT} is active on the host")
        }
    }
}

fn host_unit_active(unit: &str) -> Result<bool> {
    let status = Command::new(CHROOT_BIN)
        .args([HOST_ROOT, HOST_SYSTEMCTL, "is-active", "--quiet", unit])
        .status()
        .with_context(|| format!("probe host {unit}"))?;
    Ok(status.success())
}

fn probe_host_k3s_unit() -> Result<&'static str> {
    let server = host_unit_active(K3S_SERVER_UNIT)?;
    let agent = host_unit_active(K3S_AGENT_UNIT)?;
    k3s_host_unit_from_activity(server, agent)
}

/// Restart the host's K3s unit so the kubelet reads the drop-in just written.
/// Runs through the host root because the node-access pod has the host PID
/// namespace and is the only cluster process that reaches every node.
pub fn restart_host_k3s() -> Result<()> {
    let unit = probe_host_k3s_unit()?;
    let status = Command::new(CHROOT_BIN)
        .args([HOST_ROOT, HOST_SYSTEMCTL, "restart", unit])
        .status()
        .with_context(|| format!("restart host {unit}"))?;
    if !status.success() {
        bail!("host systemctl restart {unit} exited with {status}");
    }
    Ok(())
}

/// Converge the managed QoS drop-in and restart the node's K3s only when the
/// running kubelet has not yet loaded the desired bytes.
///
/// `restart` is injected so the convergence state machine can be tested
/// without touching a host. Returns `(changed, restarted)`.
pub fn converge_qos_with<F>(
    dropin_dir: &Path,
    target_dir: &Path,
    mem_total_mb: u64,
    cpu_cores: u32,
    restart: F,
) -> Result<(bool, bool)>
where
    F: FnOnce() -> Result<()>,
{
    let qos = cog_core::host::node_qos(mem_total_mb, cpu_cores);
    let desired = cog_core::host::k3s_qos_dropin_yaml(&qos);
    let path = dropin_dir.join(cog_core::host::K3S_QOS_DROPIN_FILE);
    let outcome = cog_core::host::write_managed_dropin(&path, &desired)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    if outcome == cog_core::host::ManagedWrite::Foreign {
        bail!(
            "{} exists without our marker; preserving the operator's file",
            path.display()
        );
    }
    let changed = outcome == cog_core::host::ManagedWrite::Written;
    let applied_path = target_dir.join(QOS_APPLIED_FILE);
    let applied = read_qos_applied(&applied_path)?;
    let needs_restart = changed
        || match &applied {
            None => false,
            Some((false, _)) => true,
            Some((true, content)) => content != &desired,
        };
    if needs_restart {
        write_qos_applied(&applied_path, &desired, false)?;
        restart()?;
        write_qos_applied(&applied_path, &desired, true)?;
    } else if !matches!(&applied, Some((true, content)) if content == &desired) {
        write_qos_applied(&applied_path, &desired, true)?;
    }
    Ok((changed, needs_restart))
}

/// Run one QoS convergence pass from this node's own readings.
pub fn converge_host_qos(target_dir: &Path) -> QosDiscovery {
    let (Some(mem_total_mb), Some(cpu_cores)) = (host_mem_total_mb(), host_cpu_cores()) else {
        return QosDiscovery {
            measured: false,
            ok: false,
            changed: false,
            restarted: false,
            error: Some("host memory/CPU readings unavailable".into()),
        };
    };
    match converge_qos_with(
        Path::new(K3S_KUBELET_DROPIN_DIR),
        target_dir,
        mem_total_mb,
        cpu_cores,
        restart_host_k3s,
    ) {
        Ok((changed, restarted)) => QosDiscovery {
            measured: true,
            ok: true,
            changed,
            restarted,
            error: None,
        },
        Err(error) => QosDiscovery {
            measured: true,
            ok: false,
            changed: false,
            restarted: false,
            error: Some(format!("{error:#}")),
        },
    }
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

        let qos_dir = target.clone();
        let qos = tokio::task::spawn_blocking(move || converge_host_qos(&qos_dir))
            .await
            .unwrap_or_else(|error| QosDiscovery {
                measured: false,
                ok: false,
                changed: false,
                restarted: false,
                error: Some(format!("qos task failed: {error}")),
            });
        if qos.changed || qos.restarted || !qos.ok {
            tracing::info!(
                node = %node,
                measured = qos.measured,
                ok = qos.ok,
                changed = qos.changed,
                restarted = qos.restarted,
                error = qos.error.as_deref().unwrap_or(""),
                "node-access qos convergence pass"
            );
        }

        let mut report = discover_once(&source, &server, &node, kubeconfig_ok).await;
        report.qos = qos;
        if let Some(error) = report.qos.error.clone() {
            report.errors.push(format!("qos: {error}"));
            report.ready = false;
            report.complete = false;
        }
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

    #[test]
    fn qos_convergence_adopts_a_matching_dropin_and_restarts_only_on_change() {
        let root = scratch("qos-converge");
        let base = root.path();
        let dropin = base.join("dropin");
        let target = base.join("node-access");
        fs::create_dir_all(&dropin).unwrap();
        fs::create_dir_all(&target).unwrap();
        let path = dropin.join(cog_core::host::K3S_QOS_DROPIN_FILE);
        let baseline = cog_core::host::k3s_qos_dropin_yaml(&cog_core::host::node_qos(31775, 20));
        fs::write(&path, &baseline).unwrap();

        let mut restarts = 0;
        let (changed, restarted) = converge_qos_with(&dropin, &target, 31775, 20, || {
            restarts += 1;
            Ok(())
        })
        .unwrap();
        assert!(!changed && !restarted && restarts == 0);
        assert!(read_qos_applied(&target.join(QOS_APPLIED_FILE))
            .unwrap()
            .is_some_and(|(applied, content)| applied && content == baseline));

        let (changed, restarted) = converge_qos_with(&dropin, &target, 31775, 20, || {
            restarts += 1;
            Ok(())
        })
        .unwrap();
        assert!(!changed && !restarted && restarts == 0);

        let moved = cog_core::host::k3s_qos_dropin_yaml(&cog_core::host::node_qos(64199, 24));
        let (changed, restarted) = converge_qos_with(&dropin, &target, 64199, 24, || {
            restarts += 1;
            Ok(())
        })
        .unwrap();
        assert!(changed && restarted && restarts == 1);
        assert_eq!(fs::read_to_string(&path).unwrap(), moved);
        assert!(read_qos_applied(&target.join(QOS_APPLIED_FILE))
            .unwrap()
            .is_some_and(|(applied, content)| applied && content == moved));

        let (changed, restarted) = converge_qos_with(&dropin, &target, 64199, 24, || {
            restarts += 1;
            Ok(())
        })
        .unwrap();
        assert!(!changed && !restarted && restarts == 1);
    }

    #[test]
    fn a_failed_qos_restart_stays_pending_and_is_retried_on_the_next_pass() {
        let root = scratch("qos-pending");
        let base = root.path();
        let dropin = base.join("dropin");
        let target = base.join("node-access");
        fs::create_dir_all(&dropin).unwrap();
        fs::create_dir_all(&target).unwrap();

        let error = converge_qos_with(&dropin, &target, 31775, 20, || {
            bail!("systemctl restart failed")
        })
        .unwrap_err();
        assert!(format!("{error:#}").contains("systemctl restart failed"));
        let desired = cog_core::host::k3s_qos_dropin_yaml(&cog_core::host::node_qos(31775, 20));
        assert_eq!(
            fs::read_to_string(dropin.join(cog_core::host::K3S_QOS_DROPIN_FILE)).unwrap(),
            desired
        );
        assert!(read_qos_applied(&target.join(QOS_APPLIED_FILE))
            .unwrap()
            .is_some_and(|(applied, content)| !applied && content == desired));

        let mut restarts = 0;
        let (changed, restarted) = converge_qos_with(&dropin, &target, 31775, 20, || {
            restarts += 1;
            Ok(())
        })
        .unwrap();
        assert!(!changed && restarted && restarts == 1);
        assert!(read_qos_applied(&target.join(QOS_APPLIED_FILE))
            .unwrap()
            .is_some_and(|(applied, content)| applied && content == desired));

        let (changed, restarted) = converge_qos_with(&dropin, &target, 31775, 20, || {
            restarts += 1;
            Ok(())
        })
        .unwrap();
        assert!(!changed && !restarted && restarts == 1);
    }

    #[test]
    fn a_foreign_qos_dropin_is_preserved_without_restart() {
        let root = scratch("qos-foreign");
        let base = root.path();
        let dropin = base.join("dropin");
        let target = base.join("node-access");
        fs::create_dir_all(&dropin).unwrap();
        fs::create_dir_all(&target).unwrap();
        let path = dropin.join(cog_core::host::K3S_QOS_DROPIN_FILE);
        fs::write(
            &path,
            "# operator's own config\nkind: KubeletConfiguration\n",
        )
        .unwrap();

        let mut restarts = 0;
        let error = converge_qos_with(&dropin, &target, 31775, 20, || {
            restarts += 1;
            Ok(())
        })
        .unwrap_err();
        assert!(format!("{error:#}").contains("preserving"));
        assert_eq!(restarts, 0);
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "# operator's own config\nkind: KubeletConfiguration\n"
        );
        assert!(!target.join(QOS_APPLIED_FILE).exists());
    }

    #[test]
    fn the_k3s_host_unit_follows_the_node_role_not_a_guess() {
        assert_eq!(k3s_host_unit_from_activity(true, false).unwrap(), "k3s");
        assert_eq!(
            k3s_host_unit_from_activity(false, true).unwrap(),
            "k3s-agent"
        );
        assert!(k3s_host_unit_from_activity(true, true).is_err());
        assert!(k3s_host_unit_from_activity(false, false).is_err());
    }
}
