//! The renderer's stdout is fed straight into `kubectl apply --server-side -f -`.
//! One tracing line there makes the whole delivery stream unparseable, so this
//! gate runs the real binary with debug logging on and judges both halves:
//! stdout carries only YAML objects, diagnostics still reach stderr.

use serde::Deserialize;
use serde_yaml::Value;
use std::process::Command;

#[test]
fn the_delivery_stream_has_only_manifests_and_diagnostics_go_to_stderr() {
    let output = Command::new(env!("CARGO_BIN_EXE_cogneva"))
        .arg("render-manifests")
        .env("COGNEVA_PROFILE", "single")
        .env("COGNEVA_READY_SERVERS", "1")
        .env("COGNEVA_IMAGE", "registry.example.invalid/cogneva:test")
        .env("COGNEVA_DEFAULT_CPU", "1437m")
        .env("COGNEVA_DEFAULT_MEMORY", "2669Mi")
        .env("COGNEVA_MIN_CPU", "10m")
        .env("COGNEVA_MIN_MEMORY", "16Mi")
        .env("COGNEVA_PVC_DEFAULT_STORAGE", "1Gi")
        .env("COGNEVA_PVC_MAX_STORAGE", "935Gi")
        .env("COGNEVA_PVC_MIN_STORAGE", "1Gi")
        .env("COGNEVA_LARGEST_LIMIT_SOURCE", "unmeasured")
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
        .expect("run `cogneva render-manifests`");

    assert!(
        output.status.success(),
        "render-manifests failed; stderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8(output.stdout).expect("stdout is UTF-8");
    assert!(!stdout.trim().is_empty(), "the delivery stream is empty");

    let mut documents = 0;
    for document in serde_yaml::Deserializer::from_str(&stdout) {
        let value = Value::deserialize(document).expect("every stdout document is YAML");
        let mapping = value
            .as_mapping()
            .expect("every stdout document is a manifest object, not a log line");
        assert!(
            mapping.contains_key(Value::String("apiVersion".into()))
                && mapping.contains_key(Value::String("kind".into())),
            "a stdout document is missing apiVersion/kind: {value:?}"
        );
        documents += 1;
    }
    assert!(documents > 1, "expected a multi-document delivery stream");

    assert!(
        !stdout.contains("rendering the delivery stream"),
        "a tracing line landed on stdout:\n{stdout}"
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("rendering the delivery stream"),
        "the diagnostics did not reach stderr; stderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
