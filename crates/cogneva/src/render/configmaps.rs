//! The ConfigMaps the delivery applies, built by the renderer (A45).
//!
//! Two kinds of content meet here. `cogneva-config` is the renderer's own
//! static contract: the environment keys every workload reads through
//! `envFrom`, with the few values that follow the namespace or profile
//! (multi-site Redis sentinels). The other ConfigMaps carry content assets
//! (the application config JSON, prompts, evolution overrides, the database
//! role bootstrap script, and the multi-site registry endpoints). Those are
//! data, supplied to the renderer through [`ConfigInputs`]; a missing asset
//! for a profile that emits the object is refused, never replaced by an empty
//! ConfigMap.

use super::{Inputs, Profile, RenderError};
use cog_core::config::BOARD_WIP_LIMITS_ENV;
use cog_core::env::{
    LOG_LEVEL, PROMETHEUS_URL as PROMETHEUS_URL_ENV, REDIS_MASTER_NAME, REDIS_SENTINELS,
    WORKSPACE_ID,
};
use cog_core::paths::{APP_DIR_ENV, APP_WEB_DIR, CONFIG_FILE_NAME, DATA_DIR_ENV};
use cog_core::topology::{
    CLUSTER_DOMAIN, COMPONENT_REGISTRY, CONFIG_CONFIGMAP, DB_ROLE_BOOTSTRAP_CONFIGMAP,
    ENV_CONFIGMAP, EVOLUTION_CONFIG_CONFIGMAP, K8S_INSTANCE_LABEL, K8S_VERSION_LABEL,
    LABEL_COMPONENT, LABEL_NAME, MANAGED_BY_LABEL, PROMPTS_CONFIGMAP, REGISTRY,
    REGISTRY_ROLE_LABEL, REGISTRY_SITES_CONFIGMAP, SANDBOX_EXECUTOR, SECURITY_GATEWAY,
};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// Fixed protocol/address conventions the shared environment publishes. Each
/// one is the same address another rendered object or the binary's own
/// contract already names; keeping them under names makes drift visible.
// cap: fixed — the gateway's HTTP listener, shared with the Service and probes.
const GATEWAY_HTTP_PORT: u16 = 8080;
// cap: fixed — the gateway's WebSocket listener, a protocol convention.
const GATEWAY_WS_PORT: u16 = 8081;
// cap: fixed — the metrics listener read by the scraper and probes.
const GATEWAY_METRICS_PORT: u16 = 9090;
// cap: fixed — the security gateway's audited/llm proxy port.
const SECURITY_LLM_PROXY_PORT: u16 = 8081;
// cap: fixed — the Qdrant gRPC protocol port the client addresses.
const QDRANT_GRPC_PORT: u16 = 6334;
// cap: fixed — the in-cluster registry Service port and kubelet NodePort.
const REGISTRY_SERVICE_PORT: u16 = 5000;
// cap: fixed — the registry NodePort every node's containerd names.
pub(crate) const REGISTRY_NODE_PORT: u16 = 30500;
// cap: fixed — the shared session budget denominator stated by the chart's
// process-sharing contract; not a per-environment dial.
const PG_SHARING_PROCESSES: &str = "6";
// cap: fixed — the registry's Redis Sentinel and master names from the
// multi-site topology contract (A31).
const REDIS_SENTINEL_PORT: u16 = 26379;
const REDIS_MASTER: &str = "cogneva-master";
// No board WIP limit is configured: an invented admission cap has no measured
// source and stalled tasks behind a single running row.
const BOARD_WIP_LIMITS: &str = "";
// cap: fixed — SMTP submission's default port, a protocol convention.
const ALERTMANAGER_SMTP_PORT: u16 = 587;
const ALERTMANAGER_FROM: &str = "alerts@cogneva.local";
// cap: fixed — the monitoring stack's Prometheus address named by the
// observability contract.
const PROMETHEUS_ADDRESS: &str = "http://cog-observability-prometheus.monitoring:9090";

/// The multi-site Redis Sentinel environment: the stable Sentinel Service and
/// master name for this namespace. Shared by the ConfigMap and the security
/// gateway so both name the same endpoint.
pub(crate) fn redis_sentinel_env(namespace: &str) -> Vec<(&'static str, String)> {
    vec![
        (
            REDIS_SENTINELS,
            format!("redis-sentinel.{namespace}.{CLUSTER_DOMAIN}:{REDIS_SENTINEL_PORT}"),
        ),
        (REDIS_MASTER_NAME, REDIS_MASTER.to_string()),
    ]
}

/// Content assets supplied to the renderer by the delivery caller.
///
/// The large bodies (the application config JSON, prompt files, bootstrap
/// script) are data owned by their own gates, not knobs; the struct is the
/// closed seam through which they enter the renderer.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct ConfigInputs {
    /// `cogneva.json` text (the application's own config file).
    pub cogneva_json: String,
    /// `cogneva-prompts` data: file name -> contents.
    pub prompts: BTreeMap<String, String>,
    /// `cogneva-evolution-config` data as a JSON object of key -> string value.
    pub evolution_config: String,
    /// `cogneva-db-role-bootstrap` data as a JSON object of key -> string value.
    pub db_role_bootstrap: String,
    /// `cogneva-registry-sites` data as a JSON object of key -> string value.
    pub registry_sites: String,
}

pub(crate) fn helm_labels(component: &str) -> Value {
    let mut labels = Map::new();
    labels.insert(LABEL_NAME.to_string(), Value::String("cogneva".into()));
    labels.insert(
        K8S_INSTANCE_LABEL.to_string(),
        Value::String("cogneva".into()),
    );
    labels.insert(MANAGED_BY_LABEL.to_string(), Value::String("Helm".into()));
    labels.insert(
        K8S_VERSION_LABEL.to_string(),
        Value::String(env!("CARGO_PKG_VERSION").into()),
    );
    labels.insert(
        LABEL_COMPONENT.to_string(),
        Value::String(component.to_string()),
    );
    Value::Object(labels)
}

fn config_map(
    name: &str,
    namespace: &str,
    component: &str,
    data: BTreeMap<String, String>,
) -> Value {
    let mut data_map = Map::new();
    for (key, value) in data {
        data_map.insert(key, Value::String(value));
    }
    json!({
        "apiVersion": "v1",
        "kind": "ConfigMap",
        "metadata": {
            "name": name,
            "namespace": namespace,
            "labels": helm_labels(component),
        },
        "data": Value::Object(data_map),
    })
}

fn parse_kv(field: &str, raw: &str) -> Result<BTreeMap<String, String>, RenderError> {
    if raw.trim().is_empty() {
        return Err(RenderError::Config(format!(
            "{field} 缺席：该 ConfigMap 的内容是数据资产，不能发一份空对象顶替"
        )));
    }
    let parsed: Value = serde_json::from_str(raw)
        .map_err(|e| RenderError::Config(format!("{field} 不是合法 JSON 对象：{e}")))?;
    let object = parsed
        .as_object()
        .ok_or_else(|| RenderError::Config(format!("{field} 必须是 JSON 对象（键 → 字符串）")))?;
    if object.is_empty() {
        return Err(RenderError::Config(format!(
            "{field} 是空对象：该 ConfigMap 需要至少一个键"
        )));
    }
    let mut out = BTreeMap::new();
    for (key, value) in object {
        validate_config_key(field, key)?;
        let text = value
            .as_str()
            .ok_or_else(|| RenderError::Config(format!("{field}.{key} 不是字符串")))?;
        out.insert(key.clone(), text.to_string());
    }
    Ok(out)
}

fn validate_config_key(field: &str, key: &str) -> Result<(), RenderError> {
    let valid = !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if valid {
        Ok(())
    } else {
        Err(RenderError::Config(format!(
            "{field} 的键 {key:?} 不是 ConfigMap 允许的键名（只允许字母数字、-、_、.）"
        )))
    }
}

fn cogneva_json_field<'a>(
    doc: &'a Value,
    pointer: &str,
    label: &str,
) -> Result<&'a str, RenderError> {
    doc.pointer(pointer)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            RenderError::Config(format!(
                "配置文档缺少 {label}（{pointer}）：{ENV_CONFIGMAP} 从这份文件取该值"
            ))
        })
}

/// Transform the raw config document the same way the delivery values did:
/// namespace-bearing service names/literals follow `inputs.namespace`, and the
/// sandbox executor URL points at the headless per-replica Service.
fn transform_cogneva_json(raw: &str, namespace: &str) -> Result<String, RenderError> {
    let mut out = raw.to_string();
    let ns_from = format!("cogneva.{CLUSTER_DOMAIN}");
    let ns_to = format!("{namespace}.{CLUSTER_DOMAIN}");
    if out.contains(&ns_from) {
        out = out.replace(&ns_from, &ns_to);
    }
    let literal_from = "namespace=\\\"cogneva\\\"";
    let literal_to = format!("namespace=\\\"{namespace}\\\"");
    if out.contains(literal_from) {
        out = out.replace(literal_from, &literal_to);
    }
    let sandbox_from = format!("http://{SANDBOX_EXECUTOR}:{GATEWAY_METRICS_PORT}");
    let sandbox_to = format!("dns://{SANDBOX_EXECUTOR}-pods:{GATEWAY_METRICS_PORT}");
    if out.contains(&sandbox_from) {
        out = out.replace(&sandbox_from, &sandbox_to);
    }
    // The chart's `|-` block scalar strips the file's trailing newline; the
    // ConfigMap data must carry the same bytes whoever reads it.
    while out.ends_with('\n') || out.ends_with('\r') {
        out.pop();
    }
    Ok(out)
}

fn insert(data: &mut BTreeMap<String, String>, key: &str, value: impl Into<String>) {
    data.insert(key.to_string(), value.into());
}

fn cogneva_config_data(
    inputs: &Inputs,
    doc: &Value,
) -> Result<BTreeMap<String, String>, RenderError> {
    let mut data = BTreeMap::new();
    let app_name = cogneva_json_field(doc, "/app/name", "app.name")?;
    let log_level = cogneva_json_field(doc, "/app/log_level", "app.log_level")?;
    let data_dir = cogneva_json_field(doc, "/app/data_dir", "app.data_dir")?;
    let app_dir = cogneva_json_field(doc, "/app/app_dir", "app.app_dir")?;
    let db_provider = cogneva_json_field(doc, "/providers/db/provider", "providers.db.provider")?;
    let pg_provider = cogneva_json_field(doc, "/providers/pg/provider", "providers.pg.provider")?;
    let media_provider =
        cogneva_json_field(doc, "/providers/media/provider", "providers.media.provider")?;
    let storage_provider = cogneva_json_field(
        doc,
        "/providers/storage/provider",
        "providers.storage.provider",
    )?;
    let workspace_id = cogneva_json_field(
        doc,
        "/dag_executor/workspace_id",
        "dag_executor.workspace_id",
    )?;
    let consumer_group = cogneva_json_field(
        doc,
        "/dag_executor/consumer_group",
        "dag_executor.consumer_group",
    )?;

    let ns = inputs.namespace.as_str();
    insert(&mut data, cog_core::env::APP_NAME, app_name);
    insert(
        &mut data,
        cog_core::env::APP_VERSION,
        env!("CARGO_PKG_VERSION"),
    );
    insert(&mut data, LOG_LEVEL, log_level);
    insert(&mut data, DATA_DIR_ENV, data_dir);
    insert(&mut data, APP_DIR_ENV, app_dir);
    insert(&mut data, cog_core::env::WEB_DIR, APP_WEB_DIR);
    insert(&mut data, cog_core::env::DB_PROVIDER, db_provider);
    insert(&mut data, cog_core::env::PG_PROVIDER, pg_provider);
    insert(
        &mut data,
        cog_core::env::PG_SHARING_PROCESSES,
        PG_SHARING_PROCESSES,
    );
    insert(
        &mut data,
        "QDRANT_URL",
        format!("http://qdrant.{ns}.{CLUSTER_DOMAIN}:{QDRANT_GRPC_PORT}"),
    );
    insert(&mut data, cog_core::env::MEDIA_PROVIDER, media_provider);
    insert(&mut data, cog_core::env::STORAGE_PROVIDER, storage_provider);
    insert(&mut data, WORKSPACE_ID, workspace_id);
    insert(&mut data, cog_core::env::CONSUMER_GROUP, consumer_group);
    insert(&mut data, BOARD_WIP_LIMITS_ENV, BOARD_WIP_LIMITS);
    insert(
        &mut data,
        cog_core::env::HTTP_PORT,
        GATEWAY_HTTP_PORT.to_string(),
    );
    insert(
        &mut data,
        cog_core::env::WS_PORT,
        GATEWAY_WS_PORT.to_string(),
    );
    insert(
        &mut data,
        cog_core::env::METRICS_PORT,
        GATEWAY_METRICS_PORT.to_string(),
    );
    insert(
        &mut data,
        cog_core::env::SECURITY_GATEWAY_BASE,
        format!("http://{SECURITY_GATEWAY}:{SECURITY_LLM_PROXY_PORT}"),
    );
    insert(&mut data, PROMETHEUS_URL_ENV, PROMETHEUS_ADDRESS);
    insert(&mut data, cog_core::env::GRAFANA_URL, "");
    insert(
        &mut data,
        cog_reflection::registry_endpoint::REGISTRY_ENV,
        format!("{REGISTRY}.{ns}.{CLUSTER_DOMAIN}:{REGISTRY_SERVICE_PORT}"),
    );
    insert(
        &mut data,
        cog_reflection::registry_endpoint::LOCAL_REGISTRY_ENV,
        format!("localhost:{REGISTRY_NODE_PORT}"),
    );
    for key in [
        cog_core::env::NOTIFICATION_WEBHOOK_URL,
        cog_core::env::NOTIFICATION_DINGTALK_URL,
        cog_core::env::NOTIFICATION_FEISHU_URL,
        cog_core::env::NOTIFICATION_WECHAT_WORK_URL,
        cog_core::env::ALERTMANAGER_WEBHOOK_URL,
        cog_core::env::ALERTMANAGER_EMAIL_RECIPIENTS,
        cog_core::env::ALERTMANAGER_EMAIL_SMTP_HOST,
        cog_core::env::ALERTMANAGER_EMAIL_SMTP_USERNAME,
        cog_core::env::ALERTMANAGER_EMAIL_SUBJECT_TEMPLATE,
        cog_core::env::ALERTMANAGER_SLACK_WEBHOOK_URL,
        cog_core::env::ALERTMANAGER_SLACK_CHANNEL,
    ] {
        insert(&mut data, key, "");
    }
    insert(
        &mut data,
        cog_core::env::ALERTMANAGER_EMAIL_SMTP_PORT,
        ALERTMANAGER_SMTP_PORT.to_string(),
    );
    insert(
        &mut data,
        cog_core::env::ALERTMANAGER_EMAIL_FROM,
        ALERTMANAGER_FROM,
    );
    insert(&mut data, cog_core::env::ALERTMANAGER_EMAIL_USE_TLS, "true");
    if inputs.profile == Profile::Multi {
        for (key, value) in redis_sentinel_env(ns) {
            insert(&mut data, key, value);
        }
    }
    Ok(data)
}

/// Render the ConfigMap objects for one delivery.
pub fn render(inputs: &Inputs) -> Result<Vec<Value>, RenderError> {
    let config = &inputs.config;
    if config.cogneva_json.trim().is_empty() {
        return Err(RenderError::Config(format!(
            "config 的配置文档缺席：{ENV_CONFIGMAP} 的内容必须由调用方喂入"
        )));
    }
    let parsed: Value = serde_json::from_str(&config.cogneva_json)
        .map_err(|e| RenderError::Config(format!("config 的配置文档不是合法 JSON：{e}")))?;
    let transformed = transform_cogneva_json(&config.cogneva_json, &inputs.namespace)?;
    let ns = inputs.namespace.as_str();
    let mut out = Vec::new();

    let config_data = cogneva_config_data(inputs, &parsed)?;
    out.push(config_map(ENV_CONFIGMAP, ns, "config", config_data));

    let mut json_data = BTreeMap::new();
    json_data.insert(CONFIG_FILE_NAME.to_string(), transformed);
    out.push(config_map(CONFIG_CONFIGMAP, ns, "config", json_data));

    if config.prompts.is_empty() {
        return Err(RenderError::Config(format!(
            "config.prompts 缺席：{PROMPTS_CONFIGMAP} 的内容必须由调用方喂入"
        )));
    }
    for key in config.prompts.keys() {
        validate_config_key("config.prompts", key)?;
    }
    let prompts: BTreeMap<String, String> = config
        .prompts
        .iter()
        .map(|(k, v)| (k.clone(), v.trim_end_matches(['\r', '\n']).to_string()))
        .collect();
    out.push(config_map(PROMPTS_CONFIGMAP, ns, "config", prompts));

    let evolution = parse_kv("config.evolution_config", &config.evolution_config)?;
    out.push(config_map(
        EVOLUTION_CONFIG_CONFIGMAP,
        ns,
        "evolution",
        evolution,
    ));

    let bootstrap = parse_kv("config.db_role_bootstrap", &config.db_role_bootstrap)?;
    out.push(config_map(
        DB_ROLE_BOOTSTRAP_CONFIGMAP,
        ns,
        "database-bootstrap",
        bootstrap,
    ));

    if inputs.profile == Profile::Multi {
        let sites = parse_kv("config.registry_sites", &config.registry_sites)?;
        let mut doc = config_map(REGISTRY_SITES_CONFIGMAP, ns, COMPONENT_REGISTRY, sites);
        if let Some(labels) = doc
            .pointer_mut("/metadata/labels")
            .and_then(Value::as_object_mut)
        {
            labels.insert(
                REGISTRY_ROLE_LABEL.to_string(),
                Value::String("endpoints".to_string()),
            );
        }
        out.push(doc);
    }
    Ok(out)
}

/// The `checksum/config` fingerprint every workload that reads the shared config
/// set carries. The input is the rendered `cogneva-config` and `cogneva-json`
/// documents; all consumers hash the same bytes so a config change moves every
/// Pod template together (a single algorithm, no per-workload literal).
pub(crate) fn config_checksum(inputs: &Inputs) -> Result<String, RenderError> {
    let docs = render(inputs)?;
    let selected: Vec<&Value> = docs
        .iter()
        .filter(|doc| {
            matches!(
                doc["metadata"]["name"].as_str(),
                Some(ENV_CONFIGMAP) | Some(CONFIG_CONFIGMAP)
            )
        })
        .collect();
    let bytes = serde_json::to_vec(&selected)
        .map_err(|e| RenderError::Config(format!("config checksum input: {e}")))?;
    let digest = Sha256::digest(&bytes);
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::super::fixture_inputs_other as inputs;
    use super::*;
    use crate::render::Profile;

    fn named<'a>(docs: &'a [Value], name: &str) -> Option<&'a Value> {
        docs.iter().find(|d| d["metadata"]["name"] == name)
    }

    #[test]
    fn every_profile_emits_the_shared_configmaps_and_the_profile_specific_ones() {
        let multi = render(&inputs(Profile::Multi)).unwrap();
        let names: Vec<_> = multi
            .iter()
            .map(|d| d["metadata"]["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"cogneva-config"));
        assert!(names.contains(&"cogneva-json"));
        assert!(names.contains(&"cogneva-prompts"));
        assert!(names.contains(&"cogneva-evolution-config"));
        assert!(names.contains(&"cogneva-registry-sites"));
        assert!(names.contains(&"cogneva-db-role-bootstrap"));
        assert_eq!(
            multi
                .iter()
                .find(|d| d["metadata"]["name"] == "cogneva-config")
                .unwrap()["data"][REDIS_SENTINELS],
            "redis-sentinel.other-ns.svc.cluster.local:26379"
        );

        let single = render(&inputs(Profile::Single)).unwrap();
        let names: Vec<_> = single
            .iter()
            .map(|d| d["metadata"]["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"cogneva-db-role-bootstrap"));
        assert!(!names.contains(&"cogneva-registry-sites"));
        assert!(named(&single, "cogneva-config").unwrap()["data"]
            .get(REDIS_SENTINELS)
            .is_none());

        let standard = render(&inputs(Profile::Standard)).unwrap();
        assert!(named(&standard, "cogneva-db-role-bootstrap").is_some());
        assert!(named(&standard, "cogneva-registry-sites").is_none());
    }

    #[test]
    fn config_keys_must_follow_the_configmap_key_contract() {
        assert!(validate_config_key("x", "config.json").is_ok());
        assert!(validate_config_key("x", "a-b_c").is_ok());
        assert!(validate_config_key("x", "").is_err());
        assert!(validate_config_key("x", "bad/key").is_err());
        assert!(validate_config_key("x", "bad key").is_err());
    }

    #[test]
    fn a_required_asset_that_is_absent_is_refused_and_named() {
        let mut missing = inputs(Profile::Single);
        missing.config.db_role_bootstrap.clear();
        let err = render(&missing).unwrap_err().to_string();
        assert!(err.contains("db_role_bootstrap"), "{err}");

        let mut missing = inputs(Profile::Multi);
        missing.config.registry_sites.clear();
        let err = render(&missing).unwrap_err().to_string();
        assert!(err.contains("registry_sites"), "{err}");

        let mut missing = inputs(Profile::Single);
        missing.config.cogneva_json.clear();
        let err = render(&missing).unwrap_err().to_string();
        assert!(err.contains("配置文档"), "{err}");
    }

    #[test]
    fn the_config_json_follows_the_namespace_and_sandbox_endpoint() {
        let docs = render(&inputs(Profile::Single)).unwrap();
        let body = named(&docs, "cogneva-json").unwrap()["data"]["cogneva.json"]
            .as_str()
            .unwrap();
        assert!(body.contains("other-ns.svc.cluster.local"), "{body}");
        assert!(
            body.contains("dns://cogneva-sandbox-executor-pods:9090"),
            "{body}"
        );
        assert!(!body.contains("http://cogneva-sandbox-executor:9090"));
    }

    #[test]
    fn the_config_data_has_the_chart_keys_and_no_extra() {
        let docs = render(&inputs(Profile::Single)).unwrap();
        let cfg = named(&docs, "cogneva-config").unwrap();
        assert_eq!(cfg["data"].as_object().unwrap().len(), 37);
        assert!(cfg["data"].get(cog_core::env::LOKI_ENDPOINT_ENV).is_none());
        assert_eq!(
            cfg["data"][cog_core::env::SECURITY_GATEWAY_BASE],
            "http://cogneva-security-gateway:8081"
        );
        let multi = render(&inputs(Profile::Multi)).unwrap();
        let cfg = named(&multi, "cogneva-config").unwrap();
        assert_eq!(cfg["data"].as_object().unwrap().len(), 39);
        assert_eq!(cfg["data"][REDIS_MASTER_NAME], "cogneva-master");
    }

    #[test]
    fn metadata_labels_follow_the_chart_shape() {
        let docs = render(&inputs(Profile::Multi)).unwrap();
        let cfg = named(&docs, "cogneva-config").unwrap();
        assert_eq!(
            cfg["metadata"]["labels"]["app.kubernetes.io/managed-by"],
            "Helm"
        );
        assert_eq!(
            cfg["metadata"]["labels"]["app.kubernetes.io/component"],
            "config"
        );
        let sites = named(&docs, "cogneva-registry-sites").unwrap();
        assert_eq!(
            sites["metadata"]["labels"]["cogneva.io/registry-role"],
            "endpoints"
        );
    }
    #[test]
    fn changing_a_config_input_moves_every_checksum() {
        let base = inputs(Profile::Single);
        let before = config_checksum(&base).unwrap();
        assert_eq!(before.len(), 64);
        assert!(before
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        let mut changed = base.clone();
        changed.config.cogneva_json = changed
            .config
            .cogneva_json
            .replace("\"log_level\":\"info\"", "\"log_level\":\"debug\"");
        assert_ne!(changed.config.cogneva_json, base.config.cogneva_json);
        let after = config_checksum(&changed).unwrap();
        assert_ne!(before, after, "config input change must move the checksum");
    }
}
