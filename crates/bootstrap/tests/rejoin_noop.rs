//! A second join on an already-joined host writes no k3s config and starts no
//! installer. This is the process-level half of A13's "a second join is a
//! no-op": the decision table is unit-tested in `discovery`, and the installer
//! harness is unit-tested in `main`; this test runs the real binary against a
//! stub host and asserts the observable effect.
//!
//! The explicit server rung only probes TCP reachability, and an explicit
//! `COGNEVA_JOIN_TOKEN` skips the HTTP admitter, so a loopback listener is
//! enough to enter the join path. The host reports itself already joined
//! (`systemctl is-active k3s-agent` and `kubectl get node <name>` both
//! succeed), so the no-op branch is the one under test.

use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

struct Stubs {
    path: std::ffi::OsString,
    systemctl_log: PathBuf,
    kubectl_log: PathBuf,
    curl_log: PathBuf,
}

fn write_stub(dir: &Path, name: &str, body: &str) {
    let path = dir.join(name);
    std::fs::write(&path, body).expect("write stub");
    let mut perms = std::fs::metadata(&path).expect("stat stub").permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&path, perms).expect("chmod stub");
}

fn stubs(root: &Path) -> Stubs {
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).expect("create bin");
    let systemctl_log = root.join("systemctl.log");
    let kubectl_log = root.join("kubectl.log");
    let curl_log = root.join("curl.log");
    write_stub(
        &bin,
        "systemctl",
        &format!(
            "#!/usr/bin/env bash\nprintf '%s\\n' \"$*\" >> '{}'\nexit 0\n",
            systemctl_log.display()
        ),
    );
    write_stub(
        &bin,
        "kubectl",
        &format!(
            r#"#!/usr/bin/env bash
printf '%s\n' "$*" >> '{}'
case "$*" in
  *"get node"*"-o jsonpath="*) printf '127.0.0.1\ntrue\n' ;;
  *"get node"*) exit 0 ;;
  annotate*|label*) exit 0 ;;
  *) exit 0 ;;
esac
"#,
            kubectl_log.display()
        ),
    );
    write_stub(
        &bin,
        "ip",
        "#!/usr/bin/env bash\nprintf '1: lo    inet 127.0.0.1/8 scope host lo\\n2: eth0    inet 192.0.2.10/24 brd 192.0.2.255 scope global eth0\\n'\n",
    );
    write_stub(&bin, "easytier-cli", "#!/usr/bin/env bash\nexit 1\n");
    write_stub(
        &bin,
        "curl",
        &format!(
            "#!/usr/bin/env bash\nprintf '%s\\n' \"$*\" >> '{}'\nexit 1\n",
            curl_log.display()
        ),
    );
    let path = {
        let mut value = std::ffi::OsString::from(bin.as_os_str());
        value.push(":");
        value.push(std::env::var_os("PATH").unwrap_or_default());
        value
    };
    Stubs {
        path,
        systemctl_log,
        kubectl_log,
        curl_log,
    }
}

fn serve_until(listener: TcpListener, stop: Arc<AtomicBool>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        while !stop.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((_stream, _)) => {}
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    })
}

fn run_join(stubs: &Stubs, server: &str, config: &Path, registries: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_cogneva-bootstrap"))
        .arg("join")
        .env("PATH", &stubs.path)
        .env("COGNEVA_JOIN_SERVER", server)
        .env("COGNEVA_JOIN_TOKEN", "test-token")
        .env("COGNEVA_K3S_CONFIG_PATH", config)
        .env("COGNEVA_K3S_REGISTRIES_PATH", registries)
        .env("COGNEVA_REGISTRY_MIRROR_HOST", "writer.test:5000")
        .env(
            "COGNEVA_REGISTRY_MIRROR_ENDPOINT",
            "http://writer.test:5000",
        )
        .env("COGNEVA_CN_MIRROR", "0")
        .env("COGNEVA_BOOTSTRAP_NONINTERACTIVE", "1")
        .env_remove("COGNEVA_JOIN_TOKEN_FILE")
        .env_remove("COGNEVA_JOIN_TOKEN_URL")
        .env_remove("KUBECONFIG")
        .output()
        .expect("run cogneva-bootstrap join")
}

#[test]
fn a_second_join_writes_no_k3s_config_and_starts_nothing() {
    let root = std::env::temp_dir().join(format!(
        "cogneva-rejoin-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).expect("create temp root");
    let stubs = stubs(&root);

    let config = root.join("config.yaml");
    let registries = root.join("registries.yaml");
    std::fs::write(&config, "sentinel: keep\n").expect("write sentinel config");
    std::fs::write(
        &registries,
        "mirrors:\n  docker.io:\n    endpoint:\n      - \"https://mirror.example\"\n",
    )
    .expect("write sentinel registries");

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().expect("listener addr").port();
    let stop = Arc::new(AtomicBool::new(false));
    let server_thread = serve_until(listener, Arc::clone(&stop));
    let server = format!("https://127.0.0.1:{port}");

    let first = run_join(&stubs, &server, &config, &registries);
    let second = run_join(&stubs, &server, &config, &registries);
    stop.store(true, Ordering::Relaxed);
    server_thread.join().expect("join listener");

    for (label, output) in [("first", &first), ("second", &second)] {
        assert!(
            output.status.success(),
            "{label} join failed: {} / {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert_eq!(
        std::fs::read_to_string(&config).expect("read config"),
        "sentinel: keep\n",
        "the already-joined path rewrote config.yaml"
    );
    assert!(
        !config.with_extension("yaml.bak-join").exists(),
        "the already-joined path made a config backup"
    );
    let registries_text = std::fs::read_to_string(&registries).expect("read registries");
    assert!(
        registries_text.contains("writer.test:5000"),
        "the second join did not refresh the site mirror: {registries_text}"
    );
    assert!(
        !std::fs::read_to_string(&stubs.systemctl_log)
            .unwrap_or_default()
            .contains("daemon-reload"),
        "the already-joined path asked systemd to reload units"
    );
    assert!(
        !std::fs::read_to_string(&stubs.curl_log)
            .unwrap_or_default()
            .contains("k3s-install"),
        "the already-joined path downloaded the k3s installer"
    );
    let kubectl_calls = std::fs::read_to_string(&stubs.kubectl_log).unwrap_or_default();
    assert!(
        !kubectl_calls.contains("apply") && !kubectl_calls.contains("create"),
        "the already-joined path mutated the node list: {kubectl_calls}"
    );
    assert!(
        kubectl_calls.contains("get node"),
        "the test never reached the membership probe"
    );
}
