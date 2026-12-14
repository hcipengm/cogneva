//! The export face is what the delivery engine consumes.
//!
//! `cogneva::render::export` proves the object set in-process; this gate runs the
//! real binary because the process can still write a log line to stdout or
//! ignore `--out` while the library test passes. It also proves the reading
//! reaches the chart: ready 2 -> replicas 2, ready 3 -> replicas 3, and the
//! number is the one `deploy/scripts/ready-servers.sh` took off the node list
//! (one reader, one answer). A zero reading is a failed measurement, not a
//! one-member cluster: the delivery must refuse, exit non-zero, and name the
//! input rather than render zero replicas.

use serde::Deserialize;
use serde_yaml::Value;
use std::process::Command;

use crate::common::root::repo_root;

fn export(ready_servers: &str) -> (tempfile::TempDir, std::process::Output) {
    let dir = tempfile::tempdir().expect("a temporary chart directory");
    let output = Command::new(env!("CARGO_BIN_EXE_cogneva"))
        .args(["render-manifests", "--format=helm-chart", "--out"])
        .arg(dir.path())
        .env("COGNEVA_PROFILE", "multi")
        .env("COGNEVA_READY_SERVERS", ready_servers)
        .env("COGNEVA_IMAGE", "registry.example.invalid/cogneva:test")
        .env("COGNEVA_DEFAULT_CPU", "1437m")
        .env("COGNEVA_DEFAULT_MEMORY", "2669Mi")
        .env("COGNEVA_MIN_CPU", "10m")
        .env("COGNEVA_MIN_MEMORY", "16Mi")
        .env("COGNEVA_PVC_DEFAULT_STORAGE", "1Gi")
        .env("COGNEVA_PVC_MAX_STORAGE", "935Gi")
        .env("COGNEVA_PVC_MIN_STORAGE", "1Gi")
        .env("COGNEVA_LARGEST_LIMIT_CPU_MILLI", "8000")
        .env("COGNEVA_LARGEST_LIMIT_MEMORY_BYTES", "17179869184")
        .env("COGNEVA_LARGEST_LIMIT_SOURCE", "live")
        .env("COGNEVA_CONFIG_JSON", r#"{"app":{"name":"cogneva","log_level":"info","data_dir":"/var/lib/cogneva-data","app_dir":"/opt/cogneva"},"providers":{"db":{"provider":"mysql"},"pg":{"provider":"postgres"},"media":{"provider":"local-sfu"},"storage":{"provider":"seaweedfs"}},"dag_executor":{"workspace_id":"default","consumer_group":"cogneva"},"sandbox_executor_url":"http://cogneva-sandbox-executor:9090","redis_host":"redis-0.redis.cogneva.svc.cluster.local:6379"}"#)
        .env("COGNEVA_PROMPTS_JSON", r#"{"default.yaml":"prompts"}"#)
        .env(
            "COGNEVA_EVOLUTION_CONFIG_JSON",
            r#"{"COGNEVA_SELF_EVOLUTION_EXECUTOR_ENABLED":"true"}"#,
        )
        .env("COGNEVA_DB_ROLE_BOOTSTRAP_JSON", r##"{"db-role-bootstrap.sh":"#!/bin/sh"}"##)
        .env(
            "COGNEVA_REGISTRY_SITES_JSON",
            r#"{"writerSite":"server","siteLabel":"cogneva.io/site","mirrorHost":"localhost:30500","server":"http://127.0.0.1:30500"}"#,
        )
        .env("COGNEVA_TOTAL_NODES", "6")
        .env("COGNEVA_CLUSTER_DISK_CAPACITY_BYTES", "2477916286468")
        .env(
            "COGNEVA_WORKLOAD_RESOURCES_JSON",
            r#"{"cogneva":{"requests_cpu":"230m","requests_memory":"1104Mi","limits_cpu":"4","limits_memory":"12Gi"},"cogneva-edge":{"requests_cpu":"500m","requests_memory":"512Mi","limits_cpu":"2","limits_memory":"3Gi"},"cogneva-evolution":{"requests_cpu":"2050m","requests_memory":"3408Mi","limits_cpu":"8","limits_memory":"16Gi"},"cogneva-security-gateway":{"requests_cpu":"10m","requests_memory":"32Mi","limits_cpu":"500m","limits_memory":"512Mi"},"cogneva-sandbox-executor":{"requests_cpu":"50m","requests_memory":"144Mi","limits_cpu":"4","limits_memory":"8Gi"}}"#,
        )
        .env("COGNEVA_LOG_LEVEL", "debug")
        .env_remove("COGNEVA_LOKI_ENDPOINT")
        .env_remove("RUST_LOG")
        .output()
        .expect("run `cogneva render-manifests --format=helm-chart`");
    (dir, output)
}

fn chart_manifest(dir: &std::path::Path) -> String {
    std::fs::read_to_string(dir.join("templates/manifests.yaml"))
        .expect("the generated chart carries templates/manifests.yaml")
}

fn documents(manifest: &str) -> Vec<Value> {
    serde_yaml::Deserializer::from_str(manifest)
        .map(|document| Value::deserialize(document).expect("every chart document is YAML"))
        .collect()
}

fn field<'a>(documents: &'a [Value], kind: &str, name: &str, path: &[&str]) -> &'a Value {
    let document = documents
        .iter()
        .find(|document| {
            document.get("kind").and_then(Value::as_str) == Some(kind)
                && document
                    .get("metadata")
                    .and_then(|metadata| metadata.get("name"))
                    .and_then(Value::as_str)
                    == Some(name)
        })
        .unwrap_or_else(|| panic!("no {kind}/{name} in the exported chart"));
    let mut value = document;
    for key in path {
        value = value
            .get(*key)
            .unwrap_or_else(|| panic!("{kind}/{name} has no {}", path.join(".")));
    }
    value
}

fn replicas(documents: &[Value], name: &str) -> u64 {
    field(documents, "StatefulSet", name, &["spec", "replicas"])
        .as_u64()
        .expect("replicas is a number")
}

#[test]
fn the_exported_chart_follows_the_reading_and_carries_no_secret() {
    let (dir, output) = export("2");
    assert!(
        output.status.success(),
        "the export failed; stderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8(output.stdout).expect("stdout is UTF-8");
    let expected = dir.path().to_string_lossy();
    assert_eq!(
        stdout.trim(),
        expected.as_ref(),
        "stdout must carry only the chart path, not a log line"
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("rendering the delivery stream"),
        "the diagnostics did not reach stderr; stderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let chart = std::fs::read_to_string(dir.path().join("Chart.yaml")).expect("Chart.yaml");
    assert!(chart.contains("apiVersion: v2"));
    assert!(chart.contains("name: cogneva"));

    let manifest = chart_manifest(dir.path());
    assert!(
        !manifest.contains("{{"),
        "the export is data, not a Helm template"
    );
    assert!(
        !manifest.contains("kind: Secret"),
        "the export must not carry a Secret object"
    );

    let two = documents(&manifest);
    assert!(
        two.len() >= 28,
        "the multi profile must carry at least the 28-object baseline; \
         the carrier grows as workloads port"
    );
    assert_eq!(replicas(&two, "nats-cluster"), 2);
    assert_eq!(replicas(&two, "qdrant-cluster"), 2);
    for name in ["nats-cluster", "qdrant-cluster"] {
        assert!(
            field(&two, "StatefulSet", name, &["spec", "volumeClaimTemplates"])
                .as_sequence()
                .is_some_and(|claims| !claims.is_empty()),
            "{name} must carry its volumeClaimTemplates"
        );
    }

    let (dir3, output3) = export("3");
    assert!(
        output3.status.success(),
        "the ready=3 export failed; stderr:\n{}",
        String::from_utf8_lossy(&output3.stderr)
    );
    let three = documents(&chart_manifest(dir3.path()));
    assert_eq!(
        replicas(&three, "nats-cluster"),
        3,
        "the reading must reach NATS"
    );
    assert_eq!(
        replicas(&three, "qdrant-cluster"),
        3,
        "the reading must reach Qdrant"
    );
}

/// One server is a measured cluster, not the same state as a failed reading.
/// The delivery must render one member rather than round the reading up or
/// treat it like zero.
#[test]
fn one_ready_server_renders_a_one_member_chart() {
    let (dir, output) = export("1");
    assert!(
        output.status.success(),
        "the ready=1 export failed; stderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let one = documents(&chart_manifest(dir.path()));
    assert_eq!(replicas(&one, "nats-cluster"), 1);
    assert_eq!(replicas(&one, "qdrant-cluster"), 1);
}

/// The shell count is the only reader of the node list; the binary's number has
/// to be that same value, not a second parse. One JSON in, one count out, and
/// the chart's replicas follow it.
#[test]
fn the_chart_renders_the_number_the_shell_script_read_off_the_nodes() {
    let fixture = tempfile::tempdir().expect("a node-list directory");
    let nodes = fixture.path().join("nodes.json");
    std::fs::write(
        &nodes,
        r#"{"items":[
  {"metadata":{"labels":{"cogneva.site":"server"}},"status":{"conditions":[{"type":"Ready","status":"True"}]}},
  {"metadata":{"labels":{"cogneva.site":"server"}},"status":{"conditions":[{"type":"Ready","status":"True"}]}},
  {"metadata":{"labels":{"cogneva.site":"server"}},"status":{"conditions":[{"type":"Ready","status":"False"}]}},
  {"metadata":{"labels":{"cogneva.site":"worker"}},"status":{"conditions":[{"type":"Ready","status":"True"}]}},
  {"metadata":{"labels":{}},"status":{"conditions":[{"type":"Ready","status":"True"}]}}
]}"#,
    )
    .expect("write the node-list fixture");
    let script = repo_root().join("deploy/scripts/ready-servers.sh");
    let measured = Command::new("bash")
        .arg(&script)
        .arg("--from-file")
        .arg(&nodes)
        .output()
        .expect("run deploy/scripts/ready-servers.sh");
    assert!(
        measured.status.success(),
        "ready-servers.sh failed; stderr:\n{}",
        String::from_utf8_lossy(&measured.stderr)
    );
    let reading = String::from_utf8(measured.stdout)
        .expect("ready-servers.sh stdout is UTF-8")
        .trim()
        .to_string();
    assert_eq!(reading, "2", "two ready servers, one NotReady, one worker");

    let (dir, output) = export(&reading);
    assert!(
        output.status.success(),
        "the export failed; stderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let chart = documents(&chart_manifest(dir.path()));
    assert_eq!(
        replicas(&chart, "nats-cluster"),
        2,
        "the shell reading must reach NATS unchanged"
    );
    assert_eq!(
        replicas(&chart, "qdrant-cluster"),
        2,
        "the shell reading must reach Qdrant unchanged"
    );
}

/// Zero is what a failed measurement looks like; rendering it as replicas: 0
/// would empty the cluster, and rendering it as 1 would invent a server. The
/// delivery holds instead, and the message names the input that could not be
/// measured. `main` prints the error's Debug form, so the name has to be in
/// the error the process returns, not only in the renderer's Display impl.
#[test]
fn a_zero_ready_server_reading_holds_the_delivery_and_names_the_input() {
    let (dir, output) = export("0");
    assert!(
        !output.status.success(),
        "ready 0 must fail closed, not render a chart"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("ready_servers"),
        "the refusal must name ready_servers; stderr:\n{stderr}"
    );
    assert!(
        output.stdout.is_empty(),
        "a refused export must not print a chart path; stdout:\n{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        std::fs::read_dir(dir.path())
            .expect("the out directory exists")
            .next()
            .is_none(),
        "a refused export must not write chart files"
    );
}
