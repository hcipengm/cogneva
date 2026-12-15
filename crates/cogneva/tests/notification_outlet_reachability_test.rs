//! Every notification/alert outlet the code can register is reachable from the
//! rendered delivery, and the SMTP credential only travels through a Secret.
//!
//! The address switches live in the application config document's `env` map and
//! the credentials live in a Secret key referenced by the Pod env; the rendered
//! `cogneva-config` ConfigMap must carry every non-credential switch. A missing
//! key is silent: the process reads the default and the reading looks like "no
//! outlet configured".

use crate::common;

use cog_notification::plugin::OUTLET_ADDRESS_PATHS;
use cog_observability::config::{
    ALERT_CHANNEL_CONFIG_PATHS, ALERT_CHANNEL_CREDENTIAL_PATH, OBS_ENV,
};
use common::routes::{read, read_repo, rendered_root, walk};
use common::yaml::docs;
use std::collections::{BTreeMap, BTreeSet};

const CHART_DOC: &str = "deploy/assets/files/cogneva.json";

/// Resolve an env name in the application config document's `env` mapping.
fn env_map() -> BTreeMap<String, String> {
    let doc: serde_json::Value =
        serde_json::from_str(&read_repo(CHART_DOC)).expect("cogneva.json is valid JSON");
    doc["env"]
        .as_object()
        .expect("cogneva.json carries env mapping")
        .iter()
        .map(|(k, v)| {
            (
                k.clone(),
                v.as_str()
                    .unwrap_or_else(|| panic!("{k} maps to non-string target: {v}"))
                    .to_string(),
            )
        })
        .collect()
}

#[derive(Debug, Clone, Default)]
struct RenderedEnv {
    /// destination file -> value
    values: BTreeMap<String, String>,
    /// destination file -> secret key
    secret_keys: BTreeMap<String, String>,
}

fn rendered_envs() -> BTreeMap<String, RenderedEnv> {
    let root = rendered_root();
    let mut files = Vec::new();
    walk(&root, &["yaml", "yml"], &mut files);
    files.sort();
    assert!(!files.is_empty(), "rendered delivery has no manifests");
    let mut out: BTreeMap<String, RenderedEnv> = BTreeMap::new();
    for path in files {
        let text = read(&path);
        for doc in docs(&text, &path.display().to_string()) {
            collect_env(&doc, &path.display().to_string(), &mut out);
        }
    }
    out
}

fn collect_env(value: &serde_yaml::Value, file: &str, out: &mut BTreeMap<String, RenderedEnv>) {
    match value {
        serde_yaml::Value::Mapping(map) => {
            if let Some(name) = map.get("name").and_then(|v| v.as_str()) {
                if name.starts_with("COGNEVA_") {
                    let entry = out.entry(name.to_string()).or_default();
                    if let Some(v) = map.get("value").and_then(|v| v.as_str()) {
                        entry.values.insert(file.to_string(), v.to_string());
                    }
                    let secret_ref = map
                        .get("secretKeyRef")
                        .or_else(|| map.get("valueFrom").and_then(|v| v.get("secretKeyRef")));
                    if let Some(key) = secret_ref
                        .and_then(|s| s.get("key"))
                        .and_then(|k| k.as_str())
                    {
                        entry.secret_keys.insert(file.to_string(), key.to_string());
                    }
                }
            }
            for (_, child) in map {
                collect_env(child, file, out);
            }
        }
        serde_yaml::Value::Sequence(items) => {
            for item in items {
                collect_env(item, file, out);
            }
        }
        _ => {}
    }
}

/// Rendered `cogneva-config` ConfigMap data across all profiles, plus the count
/// of profiles that carried it.
fn rendered_config_map() -> (BTreeMap<String, String>, usize) {
    let root = rendered_root();
    let mut files = Vec::new();
    walk(&root, &["yaml", "yml"], &mut files);
    files.sort();
    let mut data = BTreeMap::new();
    let mut profiles = BTreeSet::new();
    for path in files {
        let text = read(&path);
        for doc in docs(&text, &path.display().to_string()) {
            if doc["kind"].as_str() == Some("ConfigMap")
                && doc["metadata"]["name"].as_str() == Some(cog_core::topology::ENV_CONFIGMAP)
            {
                if let Some(rel) = path.strip_prefix(&root).ok() {
                    if let Some(profile) = rel.components().next() {
                        profiles.insert(profile.as_os_str().to_string_lossy().to_string());
                    }
                }
                if let Some(map) = doc["data"].as_mapping() {
                    for (k, v) in map {
                        if let (Some(k), Some(v)) = (k.as_str(), v.as_str()) {
                            data.insert(k.to_string(), v.to_string());
                        }
                    }
                }
            }
        }
    }
    (data, profiles.len())
}

fn unique_env_for_path(env: &BTreeMap<String, String>, path: &str, what: &str) -> String {
    let names: Vec<&String> = env
        .iter()
        .filter(|(_, target)| target.as_str() == path)
        .map(|(name, _)| name)
        .collect();
    assert_eq!(
        names.len(),
        1,
        "{what} path {path} appears {} time(s) in cogneva.json env map (expected 1)",
        names.len()
    );
    names[0].clone()
}

fn env_key_for(path: &str) -> Vec<&'static str> {
    OBS_ENV
        .iter()
        .filter(|(_, target)| *target == path)
        .map(|(name, _)| *name)
        .collect()
}

#[test]
fn the_alert_channel_table_is_a_usable_premise() {
    assert!(
        !ALERT_CHANNEL_CONFIG_PATHS.is_empty(),
        "alert channel table is empty"
    );
    let paths: BTreeSet<&str> = ALERT_CHANNEL_CONFIG_PATHS.iter().map(|(_, p)| *p).collect();
    assert_eq!(paths.len(), ALERT_CHANNEL_CONFIG_PATHS.len());
    assert!(!paths.contains(ALERT_CHANNEL_CREDENTIAL_PATH));
    assert_eq!(env_key_for(ALERT_CHANNEL_CREDENTIAL_PATH).len(), 1);
}

#[test]
fn every_alert_channel_switch_reaches_the_rendered_config_or_secret() {
    let (config, profiles) = rendered_config_map();
    assert!(profiles >= 3, "rendered config profiles: {profiles}");
    let envs = rendered_envs();
    for (channel, path) in ALERT_CHANNEL_CONFIG_PATHS {
        let env_name = unique_env_for_path(
            &OBS_ENV
                .iter()
                .map(|(n, p)| (n.to_string(), p.to_string()))
                .collect(),
            path,
            channel,
        );
        if path == ALERT_CHANNEL_CREDENTIAL_PATH {
            assert!(
                !config.contains_key(&env_name),
                "{env_name} must not be in the ConfigMap"
            );
            let e = envs
                .get(&env_name)
                .unwrap_or_else(|| panic!("{env_name} is not injected into any rendered workload"));
            assert!(
                !e.secret_keys.is_empty(),
                "{env_name} credential has no secretKeyRef in rendered pods"
            );
        } else {
            assert!(
                config.contains_key(&env_name),
                "rendered cogneva-config lacks {env_name} for alert channel {channel} ({path})"
            );
        }
    }
}

#[test]
fn the_smtp_credential_arrives_through_a_secret_in_every_pod() {
    let names = env_key_for(ALERT_CHANNEL_CREDENTIAL_PATH);
    let env_name = names[0];
    let (config, _) = rendered_config_map();
    assert!(
        !config.contains_key(env_name),
        "{env_name} must not be in ConfigMap"
    );
    let envs = rendered_envs();
    let e = envs
        .get(env_name)
        .unwrap_or_else(|| panic!("{env_name} not injected into rendered pods"));
    let mut keys: BTreeSet<&String> = e.secret_keys.values().collect();
    assert_eq!(
        keys.len(),
        1,
        "credential pods use different secret keys: {keys:?}"
    );
    let secret_key = keys.pop_first().unwrap().clone();
    assert_eq!(
        secret_key, "smtp-password",
        "unexpected credential secret key {secret_key}"
    );
    for (file, key) in &e.secret_keys {
        assert_eq!(key, &secret_key, "{file} uses another key");
    }
    assert!(
        e.secret_keys.len() >= 2,
        "expected both cogneva and evolution pods to inject the credential: {:?}",
        e.secret_keys
    );
}

#[test]
fn every_alertmanager_env_key_reaches_a_rendered_workload() {
    let (config, _) = rendered_config_map();
    let envs = rendered_envs();
    let mut checked = 0;
    for (env_name, path) in OBS_ENV {
        let Some(_) = path.strip_prefix("alertmanager.") else {
            continue;
        };
        checked += 1;
        if *path == ALERT_CHANNEL_CREDENTIAL_PATH {
            assert!(
                !config.contains_key(*env_name),
                "{env_name} leaked into ConfigMap"
            );
            assert!(
                envs.get(*env_name)
                    .is_some_and(|e| !e.secret_keys.is_empty()),
                "{env_name} credential is not injected through a Secret"
            );
        } else {
            assert!(
                config.contains_key(*env_name),
                "rendered cogneva-config lacks {env_name} ({path})"
            );
        }
    }
    assert!(checked >= 8, "only checked {checked} alertmanager keys");
}

#[test]
fn every_outlet_the_plugin_can_register_is_reachable_from_the_deploy_surface() {
    let env = env_map();
    let (config, _) = rendered_config_map();
    for (outlet, path) in OUTLET_ADDRESS_PATHS {
        let env_name = unique_env_for_path(&env, path, outlet);
        assert!(
            !env_name.is_empty(),
            "outlet {outlet} has an empty env name"
        );
        assert!(
            config.contains_key(&env_name),
            "rendered cogneva-config lacks {env_name} for outlet {outlet}"
        );
    }
}

#[test]
fn every_signable_outlet_is_an_outlet_the_plugin_can_register() {
    let registered: BTreeSet<&str> = OUTLET_ADDRESS_PATHS.iter().map(|(o, _)| *o).collect();
    for outlet in cog_core::contract::platform_sign::PlatformOutlet::ALL {
        assert!(
            registered.contains(outlet.as_str()),
            "signable outlet `{}` is not in the notification outlet table",
            outlet.as_str()
        );
    }
}
