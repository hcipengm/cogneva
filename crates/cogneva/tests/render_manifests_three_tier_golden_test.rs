//! `cogneva render-manifests` stdout is a fixed proof: three readings, three
//! byte-for-byte goldens.
//!
//! The stream is what `kubectl apply --server-side -f -` consumes. A field that
//! changes shape with no test noticing is how a delivery stalls in the cluster;
//! the golden makes every change to the stream a reviewed diff instead of a
//! surprise. The zero reading has no stream at all: its golden is the empty
//! file, and its proof is the non-zero exit that names the input.

use crate::common::root::repo_root;
use std::process::Command;

const IMAGE: &str = "registry.example.invalid/cogneva:render-golden";

fn render(ready_servers: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_cogneva"))
        .arg("render-manifests")
        .env("COGNEVA_PROFILE", "multi")
        .env("COGNEVA_READY_SERVERS", ready_servers)
        .env("COGNEVA_IMAGE", IMAGE)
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
        .env("COGNEVA_LOG_LEVEL", "error")
        .env_remove("COGNEVA_LOKI_ENDPOINT")
        .env_remove("RUST_LOG")
        .output()
        .expect("run `cogneva render-manifests`")
}

fn golden(ready_servers: &str) -> String {
    let path = repo_root()
        .join("crates/cogneva/tests/golden")
        .join(format!("render-manifests-ready-{ready_servers}.yaml"));
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
}

fn first_difference(actual: &str, expected: &str) -> String {
    for (index, (a, e)) in actual.lines().zip(expected.lines()).enumerate() {
        if a != e {
            return format!("line {}:\n  actual:   {a}\n  expected: {e}", index + 1);
        }
    }
    format!(
        "actual has {} lines, expected {}",
        actual.lines().count(),
        expected.lines().count()
    )
}

#[test]
fn the_stream_is_byte_for_byte_the_reviewed_golden_at_one_and_three_servers() {
    for ready in ["1", "3"] {
        let output = render(ready);
        assert!(
            output.status.success(),
            "ready={ready} failed; stderr:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let actual = String::from_utf8(output.stdout).expect("stdout is UTF-8");
        let expected = golden(ready);
        assert_eq!(
            actual,
            expected,
            "ready={ready} differs from the golden at {}",
            first_difference(&actual, &expected)
        );
    }
}

#[test]
fn the_zero_reading_prints_no_stream_and_names_the_input() {
    let output = render("0");
    assert!(!output.status.success(), "ready=0 must fail closed");
    assert_eq!(
        output.stdout,
        golden("0").into_bytes(),
        "ready=0 must print an empty stream"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("ready_servers"),
        "the refusal must name the input; stderr:\n{stderr}"
    );
}
