//! Worker-side preparation service.
//!
//! A blank candidate node runs this small HTTP service from its join-agent
//! path. It lets the control node that is forming a new multi-node cluster do
//! three things without assuming SSH already exists on the candidate:
//!
//! - read the candidate's measured hardware and whether it is still blank;
//! - install the SSH server / python3 and authorize the control node's public
//!   key, so the control node can then run kubespray over SSH;
//! - report readiness after those packages are installed.
//!
//! Only overlay peers (or loopback) may call `POST /prep/prepare`; the overlay
//! network is the same trust root the admitter already uses. Package installs
//! use the same package-manager command as kubespray and therefore follow the
//! host's configured mirrors.

use std::path::Path;

use anyhow::{bail, Context, Result};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Fixed worker-preparation HTTP port (protocol convention, not a tunable).
// cap: fixed — worker prep HTTP port is a protocol convention shared by candidate nodes and the control node
pub const PREP_PORT: u16 = 47895;

const REQUESTS: &[&str] = &["ssh-", "ecdsa-", "sk-ssh-", "sk-ecdsa-"];

/// Shared Kubernetes marker paths (declared once; prep and kubespray both use).
pub(crate) const KUBERNETES_ADMIN_CONF: &str = "/etc/kubernetes/admin.conf";
pub(crate) const KUBERNETES_KUBELET_CONF: &str = "/etc/kubernetes/kubelet.conf";

fn blank_machine() -> bool {
    !Path::new("/var/lib/rancher/k3s").exists()
        && !Path::new(KUBERNETES_KUBELET_CONF).exists()
        && !Path::new(KUBERNETES_ADMIN_CONF).exists()
        && !Path::new("/etc/kubernetes/static-pod-resources/kube-apiserver.yaml").exists()
}

fn mem_total_mb() -> u64 {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|text| cogneva_bootstrap::mem_total_kb(&text))
        .map(|kb| kb / 1024)
        .unwrap_or(0)
}

async fn status_json() -> serde_json::Value {
    let sshd_ready = crate::command_exists("sshd").await;
    let hostname = match std::fs::read_to_string("/proc/sys/kernel/hostname") {
        Ok(name) => name.trim().to_string(),
        Err(error) => {
            tracing::warn!(%error, "read hostname failed");
            String::new()
        }
    };
    serde_json::json!({
        "peer_id": cogneva_bootstrap::discovery::local_peer_id(),
        "hostname": hostname,
        "mem_total_mb": mem_total_mb(),
        "cpu_cores": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
        "arch": std::env::consts::ARCH,
        "blank": blank_machine(),
        "sshd_ready": sshd_ready,
    })
}

fn validate_public_key(raw: &str) -> Result<String> {
    let key = raw.trim();
    if key.is_empty()
        || key.len() > 8192
        || key.contains('\n')
        || key.contains('\r')
        || !REQUESTS.iter().any(|prefix| key.starts_with(prefix))
    {
        bail!("public key is empty, too long, or not an OpenSSH public key");
    }
    Ok(key.to_string())
}

async fn authorize_key(key: &str) -> Result<()> {
    crate::apt::ensure_cn_apt_mirror(crate::cn_mirror()).await?;
    let sshd = "command -v sshd >/dev/null 2>&1 || (";
    let install_sshd = crate::kubespray::package_install_command("openssh-server");
    let install_python = crate::kubespray::package_install_command("python3");
    let script = format!(
        "{sshd}{install_sshd}) ; \
         python3 --version >/dev/null 2>&1 || ({install_python}) ; \
         (systemctl start ssh 2>/dev/null || systemctl start sshd 2>/dev/null || service ssh start 2>/dev/null || service sshd start 2>/dev/null || true)"
    );
    crate::run("sh", &["-c", &script]).await?;
    let ssh_dir = Path::new("/root/.ssh");
    std::fs::create_dir_all(ssh_dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(ssh_dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let auth = ssh_dir.join("authorized_keys");
    let existing = match std::fs::read_to_string(&auth) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error).with_context(|| format!("read {}", auth.display())),
    };
    if !existing.lines().any(|line| line.trim() == key) {
        let mut updated = existing;
        if !updated.is_empty() && !updated.ends_with('\n') {
            updated.push('\n');
        }
        updated.push_str(key);
        updated.push('\n');
        std::fs::write(&auth, updated)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&auth, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

async fn peer_allowed(remote_ip: std::net::IpAddr) -> bool {
    if remote_ip.is_loopback() {
        return true;
    }
    cogneva_bootstrap::discovery::overlay_peers()
        .await
        .iter()
        .filter_map(|peer| peer.address.parse::<std::net::IpAddr>().ok())
        .any(|address| address == remote_ip)
}

fn response(status: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

async fn handle(mut stream: tokio::net::TcpStream) -> Result<()> {
    let remote_ip = stream.peer_addr()?.ip();
    let mut buf = vec![0u8; 4096];
    let mut total = Vec::new();
    let mut header_end = None;
    while total.len() < cogneva_bootstrap::admitter::MAX_REQUEST_BYTES {
        // roundtrip: 一次 prep HTTP 请求头读取
        let n = tokio::time::timeout(
            cogneva_bootstrap::admitter::CONNECTION_TIMEOUT,
            stream.read(&mut buf),
        )
        .await
        .context("prep request read timeout")??;
        if n == 0 {
            break;
        }
        total.extend_from_slice(&buf[..n]);
        if let Some(pos) = total.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = Some(pos + 4);
            break;
        }
    }
    let Some(header_end) = header_end else {
        let _ = stream
            .write_all(response("400 Bad Request", "{\"error\":\"bad request\"}").as_bytes())
            .await;
        return Ok(());
    };
    let head = String::from_utf8_lossy(&total[..header_end]).to_string();
    let mut lines = head.lines();
    let request = lines.next().unwrap_or_default();
    let mut parts = request.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");
    let content_length = lines
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse::<usize>().ok())
        .unwrap_or(0);
    if content_length > cogneva_bootstrap::admitter::MAX_REQUEST_BYTES {
        let _ = stream
            .write_all(response("413 Payload Too Large", "{\"error\":\"too large\"}").as_bytes())
            .await;
        return Ok(());
    }
    let initial = content_length.min(total.len().saturating_sub(header_end));
    let mut body = Vec::with_capacity(content_length);
    body.extend_from_slice(&total[header_end..header_end + initial]);
    let mut more = vec![0u8; 4096];
    while body.len() < content_length {
        let remaining = content_length - body.len();
        let cap = remaining.min(more.len());
        let n = stream.read(&mut more[..cap]).await?;
        if n == 0 {
            let _ = stream
                .write_all(response("400 Bad Request", "{\"error\":\"short body\"}").as_bytes())
                .await;
            return Ok(());
        }
        body.extend_from_slice(&more[..n]);
    }
    match (method, path) {
        ("GET", "/prep/status") => {
            let body = status_json().await.to_string();
            stream
                .write_all(response("200 OK", &body).as_bytes())
                .await?;
        }
        ("POST", "/prep/prepare") => {
            if !peer_allowed(remote_ip).await {
                stream
                    .write_all(
                        response("403 Forbidden", "{\"error\":\"peer not in overlay\"}").as_bytes(),
                    )
                    .await?;
                return Ok(());
            }
            let request: serde_json::Value = match serde_json::from_slice(&body) {
                Ok(value) => value,
                Err(_) => {
                    stream
                        .write_all(
                            response("400 Bad Request", "{\"error\":\"bad json\"}").as_bytes(),
                        )
                        .await?;
                    return Ok(());
                }
            };
            let raw_key = request
                .get("ssh_public_key")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let key = match validate_public_key(raw_key) {
                Ok(key) => key,
                Err(error) => {
                    let body = serde_json::json!({"error": error.to_string()}).to_string();
                    stream
                        .write_all(response("400 Bad Request", &body).as_bytes())
                        .await?;
                    return Ok(());
                }
            };
            match authorize_key(&key).await {
                Ok(()) => {
                    let body = serde_json::json!({
                        "ok": true,
                        "sshd_ready": crate::command_exists("sshd").await,
                    })
                    .to_string();
                    stream
                        .write_all(response("200 OK", &body).as_bytes())
                        .await?;
                }
                Err(error) => {
                    let body = serde_json::json!({"error": format!("{error:#}")}).to_string();
                    stream
                        .write_all(response("500 Internal Server Error", &body).as_bytes())
                        .await?;
                }
            }
        }
        _ => {
            stream
                .write_all(response("404 Not Found", "{\"error\":\"not found\"}").as_bytes())
                .await?;
        }
    }
    Ok(())
}

/// Serve the worker preparation API until the process is stopped.
pub async fn serve() -> Result<()> {
    let listener = TcpListener::bind(("0.0.0.0", PREP_PORT))
        .await
        .with_context(|| format!("bind prep port {PREP_PORT}"))?;
    tracing::info!(port = PREP_PORT, "worker prep service listening");
    loop {
        let (stream, _) = listener.accept().await?;
        tokio::spawn(async move {
            if let Err(error) = handle(stream).await {
                tracing::warn!(%error, "worker prep request failed");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_key_validation_rejects_injected_lines() {
        assert!(validate_public_key("ssh-ed25519 AAAA test@host").is_ok());
        assert!(validate_public_key("ssh-ed25519 AAAA\nInjected").is_err());
        assert!(validate_public_key("").is_err());
    }
}
