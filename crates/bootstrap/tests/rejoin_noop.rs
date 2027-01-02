//! A second join on an already-joined host writes no k3s config and starts no
//! installer. The decision table is unit-tested in `discovery` and the
//! installer harness in `main`; this test runs the real binary twice and
//! asserts the observable transition:
//!
//! 1. the host reports no active agent and no node object, so the first join
//!    writes the agent config and calls the installer (stubbed);
//! 2. the installer marks the host joined, so the second join takes the
//!    already-joined branch and writes nothing.
//!
//! The explicit server rung only probes TCP reachability, and an explicit
//! `COGNEVA_JOIN_TOKEN` skips the HTTP admitter, so a loopback listener is
//! enough. No TLS fake is needed.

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
    sh_log: PathBuf,
    curl_log: PathBuf,
    joined: PathBuf,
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
    let sh_log = root.join("sh.log");
    let curl_log = root.join("curl.log");
    let joined = root.join("joined");
    write_stub(
        &bin,
        "systemctl",
        &format!(
            r#"#!/usr/bin/env bash
printf '%s\n' "$*" >> '{}'
case "$*" in
  "is-active k3s-agent") [ -f '{}' ] ;;
  "is-active k3s") exit 1 ;;
  *) exit 0 ;;
esac
"#,
            systemctl_log.display(),
            joined.display()
        ),
    );
    write_stub(
        &bin,
        "kubectl",
        &format!(
            r#"#!/usr/bin/env bash
printf '%s\n' "$*" >> '{}'
case "$*" in
  *"get node"*"-o name"*) [ -f '{}' ] ;;
  *"get node"*"-o jsonpath="*) [ -f '{}' ] && printf '127.0.0.1\ntrue\n' ;;
  *"get node"*) [ -f '{}' ] ;;
  annotate*|label*) exit 0 ;;
  *) exit 0 ;;
esac
"#,
            kubectl_log.display(),
            joined.display(),
            joined.display(),
            joined.display()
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
        "sh",
        &format!(
            r#"#!/usr/bin/env bash
printf '%s\n' "$*" >> '{}'
case "$*" in
  *"sh /tmp/cogneva-k3s-install.sh"*) : > '{}' ;;
esac
exit 0
"#,
            sh_log.display(),
            joined.display()
        ),
    );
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
        sh_log,
        curl_log,
        joined,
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
        .env(
            "COGNEVA_K3S_CERTS_D_DIR",
            config.parent().expect("config temp dir").join("certs.d"),
        )
        .env("COGNEVA_REGISTRY_MIRROR_HOST", "writer.test:5000")
        .env(
            "COGNEVA_REGISTRY_MIRROR_ENDPOINT",
            "http://writer.test:5000",
        )
        .env("COGNEVA_CN_MIRROR", "0")
        .env("COGNEVA_BOOTSTRAP_NONINTERACTIVE", "1")
        // The assertions read log lines by their text; the formatter emits ANSI
        // colour codes when it thinks the terminal wants them, which splits the
        // fields the test matches on (`token_source=` becomes two pieces). Pin
        // the plain format for the child instead of parsing around colour.
        .env("NO_COLOR", "1")
        .env_remove("COGNEVA_JOIN_TOKEN_FILE")
        .env_remove("COGNEVA_JOIN_TOKEN_URL")
        .env_remove("KUBECONFIG")
        .output()
        .expect("run cogneva-bootstrap join")
}

fn install_calls(stubs: &Stubs) -> usize {
    std::fs::read_to_string(&stubs.sh_log)
        .unwrap_or_default()
        .lines()
        .filter(|line| line.contains("sh /tmp/cogneva-k3s-install.sh"))
        .count()
}

#[test]
fn the_first_join_installs_and_the_second_writes_nothing() {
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
    let backup = root.join("config.yaml.bak-join");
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
    assert!(
        first.status.success(),
        "first join failed: {} / {}",
        String::from_utf8_lossy(&first.stdout),
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(
        stubs.joined.exists(),
        "the first join never reached the installer stub"
    );
    let after_first = std::fs::read(&config).expect("read config after first join");
    assert_ne!(
        after_first, b"sentinel: keep\n",
        "the first join did not write the agent config"
    );
    let first_text = String::from_utf8_lossy(&after_first).into_owned();
    assert!(first_text.contains("test-token"), "{first_text}");
    assert!(
        backup.exists(),
        "the first join did not back up the existing config"
    );
    assert!(
        String::from_utf8_lossy(&first.stdout).contains("token_source=COGNEVA_JOIN_TOKEN"),
        "the first join did not log the token rung: {}",
        String::from_utf8_lossy(&first.stdout)
    );
    assert_eq!(
        install_calls(&stubs),
        1,
        "the installer was not called once"
    );
    let registries_after_first =
        std::fs::read(&registries).expect("read registries after first join");
    let registries_mtime_after_first = std::fs::metadata(&registries)
        .and_then(|metadata| metadata.modified())
        .expect("registries mtime");

    let second = run_join(&stubs, &server, &config, &registries);
    let second_config = std::fs::read(&config).expect("read config after second join");
    let backup_after = std::fs::read(&backup).expect("read backup");
    let registries_after_second =
        std::fs::read(&registries).expect("read registries after second join");
    let registries_mtime_after_second = std::fs::metadata(&registries)
        .and_then(|metadata| metadata.modified())
        .expect("registries mtime");
    stop.store(true, Ordering::Relaxed);
    server_thread.join().expect("join listener");

    assert!(
        second.status.success(),
        "second join failed: {} / {}",
        String::from_utf8_lossy(&second.stdout),
        String::from_utf8_lossy(&second.stderr)
    );
    assert_eq!(
        second_config, after_first,
        "the already-joined path rewrote config.yaml"
    );
    assert_eq!(
        backup_after,
        b"sentinel: keep
",
        "the second join overwrote the first join's backup"
    );
    assert_eq!(
        registries_after_second, registries_after_first,
        "the already-joined path rewrote registries.yaml"
    );
    assert_eq!(
        registries_mtime_after_second, registries_mtime_after_first,
        "the already-joined path touched registries.yaml despite identical content"
    );
    assert_eq!(
        install_calls(&stubs),
        1,
        "the second join called the installer again"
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
        "a join downloaded the installer outside the sh stub"
    );
    let kubectl_calls = std::fs::read_to_string(&stubs.kubectl_log).unwrap_or_default();
    assert!(
        !kubectl_calls.contains("apply") && !kubectl_calls.contains("create"),
        "a join mutated the node list: {kubectl_calls}"
    );
    assert!(
        kubectl_calls.contains("get node"),
        "the test never reached the membership probe"
    );
}
