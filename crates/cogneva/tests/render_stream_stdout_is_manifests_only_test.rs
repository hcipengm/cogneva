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
        .env("COGNEVA_IMAGE", "registry.example.invalid/cogneva:test")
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
