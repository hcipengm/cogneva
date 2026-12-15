//! principle: feedback_no_hardcoding_config_surface
//! Two addresses in the code name a port the delivery owns, and both must reach
//! the process instead of falling back to a stale literal:
//!
//!   - the container self-report target (`COGNEVA_PROCESS_REPORT_URL`);
//!   - the verified-webhook forward base (`COGNEVA_WEBHOOK_FORWARD_URL`).
//!
//! The judgement reads the rendered delivery trees (the renderer is the single
//! source): each env value's port must agree with the compiled fallback in the
//! process and with the static manifest carrier.

use crate::common;

use common::routes::{read, read_repo, rendered_root, walk};
use common::yaml::docs;

fn rendered_env_values(env: &str) -> Vec<(String, String)> {
    let root = rendered_root();
    let profiles: Vec<String> = std::fs::read_dir(&root)
        .unwrap_or_else(|e| panic!("{}: {e}", root.display()))
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    let mut out = Vec::new();
    for profile in profiles {
        let mut files = Vec::new();
        walk(&root.join(&profile), &["yaml", "yml"], &mut files);
        files.sort();
        for path in files {
            let text = read(&path);
            for doc in docs(&text, &path.display().to_string()) {
                collect_env(&doc, env, &mut |value| {
                    out.push((format!("{}:{}", profile, path.display()), value.to_string()))
                });
            }
        }
    }
    out
}

fn collect_env(value: &serde_yaml::Value, env: &str, emit: &mut impl FnMut(&str)) {
    match value {
        serde_yaml::Value::Mapping(map) => {
            if map.get("name").and_then(|v| v.as_str()) == Some(env) {
                if let Some(v) = map.get("value").and_then(|v| v.as_str()) {
                    emit(v);
                }
            }
            for (_, child) in map {
                collect_env(child, env, emit);
            }
        }
        serde_yaml::Value::Sequence(items) => {
            for item in items {
                collect_env(item, env, emit);
            }
        }
        _ => {}
    }
}

fn url_port(url: &str) -> u64 {
    let authority = url
        .split("://")
        .nth(1)
        .unwrap_or(url)
        .split('/')
        .next()
        .unwrap_or("");
    authority
        .rsplit_once(':')
        .and_then(|(_, port)| port.parse::<u64>().ok())
        .unwrap_or_else(|| panic!("address {url:?} has no numeric port"))
}

fn single_port(env: &str) -> u64 {
    let values = rendered_env_values(env);
    assert!(
        !values.is_empty(),
        "rendered trees never set {env}: the code's fallback is then the only source"
    );
    let ports: Vec<u64> = values.iter().map(|(_, v)| url_port(v)).collect();
    let first = ports[0];
    assert!(
        ports.iter().all(|p| *p == first),
        "{env} disagrees across rendered entries: {:?}",
        values
    );
    first
}

fn env_entry<'a>(text: &'a str, file: &str, env: &str) -> &'a str {
    let needle = format!("- name: {env}");
    let start = text.find(&needle).unwrap_or_else(|| {
        panic!(
            "{file} never sets {env}: the code's fallback is then the only source, and it \
             carries a port no render can move"
        )
    });
    let rest = &text[start + needle.len()..];
    let end = rest.find("- name: ").unwrap_or(rest.len());
    &rest[..end]
}

#[test]
fn the_report_target_follows_the_rendered_delivery_instead_of_its_own_constant() {
    let port = single_port("COGNEVA_PROCESS_REPORT_URL");
    let default = cogneva::process_report::DEFAULT_REPORT_URL;
    assert!(
        default.contains(&format!(":{port}/")),
        "the compiled fallback says `{default}` while the rendered delivery uses port {port}: \
         with the variable unset the reporter would post to a port the Service does not publish"
    );

    let static_manifest = read_repo("deploy/k3s/deployment.yaml");
    let body = env_entry(
        &static_manifest,
        "deploy/k3s/deployment.yaml",
        "COGNEVA_PROCESS_REPORT_URL",
    );
    assert!(
        body.contains(&format!(":{port}/")),
        "deploy/k3s/deployment.yaml carries a different port than the rendered delivery ({port}); \
         the GitOps pull path would hand the process another address. Entry was:\n{body}"
    );
}

#[test]
fn the_webhook_forward_base_follows_the_rendered_delivery_instead_of_its_own_constant() {
    let port = single_port("COGNEVA_WEBHOOK_FORWARD_URL");
    let source = read_repo("crates/cog-gateway/src/security_gateway.rs");
    let default = format!("http://cogneva:{port}");
    assert!(
        source.contains(&default),
        "the compiled fallback in crates/cog-gateway/src/security_gateway.rs is not `{default}` \
         while the rendered delivery uses port {port}: with the variable unset the gateway would \
         forward verified webhooks to a closed port"
    );

    let static_manifest = read_repo("deploy/k3s/gateway-deployment.yaml");
    let body = env_entry(
        &static_manifest,
        "deploy/k3s/gateway-deployment.yaml",
        "COGNEVA_WEBHOOK_FORWARD_URL",
    );
    assert!(
        body.contains(&format!(":{port}")),
        "deploy/k3s/gateway-deployment.yaml carries a different port than the rendered delivery ({port}). \
         Entry was:\n{body}"
    );
}
