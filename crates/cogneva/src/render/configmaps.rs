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
use cog_core::paths::{APP_DIR_ENV, CONFIG_FILE_NAME, DATA_DIR_ENV};
use cog_core::topology::{
    COMPONENT_REGISTRY, CONFIG_CONFIGMAP, DB_ROLE_BOOTSTRAP_CONFIGMAP, ENV_CONFIGMAP,
    EVOLUTION_CONFIG_CONFIGMAP, LABEL_COMPONENT, LABEL_NAME, PROMPTS_CONFIGMAP,
    REGISTRY_SITES_CONFIGMAP,
};
use serde_json::{json, Map, Value};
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
const REGISTRY_NODE_PORT: u16 = 30500;
// cap: fixed — the shared session budget denominator stated by the chart's
// process-sharing contract; not a per-environment dial.
const PG_SHARING_PROCESSES: &str = "6";
// cap: fixed — the registry's Redis Sentinel and master names from the
// multi-site topology contract (A31).
const REDIS_SENTINEL_PORT: u16 = 26379;
const REDIS_MASTER: &str = "cogneva-master";
// cap: fixed — the chart's default board WIP limit; a declared policy value.
const BOARD_WIP_LIMITS: &str = "running=1";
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
            format!("redis-sentinel.{namespace}.svc.cluster.local:{REDIS_SENTINEL_PORT}"),
        ),
        (REDIS_MASTER_NAME, REDIS_MASTER.to_string()),
    ]
}

/// Content assets supplied to the renderer by the delivery caller.
///
/// The large bodies (the application config JSON, prompt files, bootstrap
/// script) are data owned by their own gates, not knobs; the struct is the
/// closed seam through which they enter the renderer.
#[derive(Debug, Clone, Default)]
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
        "app.kubernetes.io/instance".to_string(),
        Value::String("cogneva".into()),
    );
    labels.insert(
        "app.kubernetes.io/managed-by".to_string(),
        Value::String("Helm".into()),
    );
    labels.insert(
        "app.kubernetes.io/version".to_string(),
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
        let text = value
            .as_str()
            .ok_or_else(|| RenderError::Config(format!("{field}.{key} 不是字符串")))?;
        out.insert(key.clone(), text.to_string());
    }
    Ok(out)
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
                "cogneva_json 缺少 {label}（{pointer}）：cogneva-config 从这份文件取该值"
            ))
        })
}

/// Transform the raw config document the same way the delivery values did:
/// namespace-bearing service names/literals follow `inputs.namespace`, and the
/// sandbox executor URL points at the headless per-replica Service.
fn transform_cogneva_json(raw: &str, namespace: &str) -> Result<String, RenderError> {
    let mut out = raw.to_string();
    let ns_from = "cogneva.svc.cluster.local";
    let ns_to = format!("{namespace}.svc.cluster.local");
    if out.contains(ns_from) {
        out = out.replace(ns_from, &ns_to);
    }
    let literal_from = "namespace=\\\"cogneva\\\"";
    let literal_to = format!("namespace=\\\"{namespace}\\\"");
    if out.contains(literal_from) {
        out = out.replace(literal_from, &literal_to);
    }
    let sandbox_from = format!("http://cogneva-sandbox-executor:{GATEWAY_METRICS_PORT}");
    let sandbox_to = format!("dns://cogneva-sandbox-executor-pods:{GATEWAY_METRICS_PORT}");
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
    insert(&mut data, "COGNEVA_APP_NAME", app_name);
    insert(&mut data, "COGNEVA_APP_VERSION", env!("CARGO_PKG_VERSION"));
    insert(&mut data, LOG_LEVEL, log_level);
    insert(&mut data, DATA_DIR_ENV, data_dir);
    insert(&mut data, APP_DIR_ENV, app_dir);
    insert(&mut data, "COGNEVA_WEB_DIR", "/opt/cogneva/web");
    insert(&mut data, "COGNEVA_DB_PROVIDER", db_provider);
    insert(&mut data, "COGNEVA_PG_PROVIDER", pg_provider);
    insert(
        &mut data,
        "COGNEVA_PG_SHARING_PROCESSES",
        PG_SHARING_PROCESSES,
    );
    insert(
        &mut data,
        "QDRANT_URL",
        format!("http://qdrant.{ns}.svc.cluster.local:{QDRANT_GRPC_PORT}"),
    );
    insert(&mut data, "COGNEVA_MEDIA_PROVIDER", media_provider);
    insert(&mut data, "COGNEVA_STORAGE_PROVIDER", storage_provider);
    insert(&mut data, WORKSPACE_ID, workspace_id);
    insert(&mut data, "COGNEVA_CONSUMER_GROUP", consumer_group);
    insert(&mut data, BOARD_WIP_LIMITS_ENV, BOARD_WIP_LIMITS);
    insert(
        &mut data,
        "COGNEVA_HTTP_PORT",
        GATEWAY_HTTP_PORT.to_string(),
    );
    insert(&mut data, "COGNEVA_WS_PORT", GATEWAY_WS_PORT.to_string());
    insert(
        &mut data,
        "COGNEVA_METRICS_PORT",
        GATEWAY_METRICS_PORT.to_string(),
    );
    insert(
        &mut data,
        "COGNEVA_SECURITY_GATEWAY_BASE",
        format!("http://cogneva-security-gateway:{SECURITY_LLM_PROXY_PORT}"),
    );
    insert(&mut data, PROMETHEUS_URL_ENV, PROMETHEUS_ADDRESS);
    insert(&mut data, "COGNEVA_GRAFANA_URL", "");
    insert(
        &mut data,
        "COGNEVA_MAINLINE_DEPLOYER_REGISTRY",
        format!("cogneva-registry.{ns}.svc.cluster.local:{REGISTRY_SERVICE_PORT}"),
    );
    insert(
        &mut data,
        "COGNEVA_MAINLINE_DEPLOYER_LOCAL_REGISTRY",
        format!("localhost:{REGISTRY_NODE_PORT}"),
    );
    for key in [
        "COGNEVA_NOTIFICATION_WEBHOOK_URL",
        "COGNEVA_NOTIFICATION_DINGTALK_URL",
        "COGNEVA_NOTIFICATION_FEISHU_URL",
        "COGNEVA_NOTIFICATION_WECHAT_WORK_URL",
        "COGNEVA_ALERTMANAGER_WEBHOOK_URL",
        "COGNEVA_ALERTMANAGER_EMAIL_RECIPIENTS",
        "COGNEVA_ALERTMANAGER_EMAIL_SMTP_HOST",
        "COGNEVA_ALERTMANAGER_EMAIL_SMTP_USERNAME",
        "COGNEVA_ALERTMANAGER_EMAIL_SUBJECT_TEMPLATE",
        "COGNEVA_ALERTMANAGER_SLACK_WEBHOOK_URL",
        "COGNEVA_ALERTMANAGER_SLACK_CHANNEL",
    ] {
        insert(&mut data, key, "");
    }
    insert(
        &mut data,
        "COGNEVA_ALERTMANAGER_EMAIL_SMTP_PORT",
        ALERTMANAGER_SMTP_PORT.to_string(),
    );
    insert(
        &mut data,
        "COGNEVA_ALERTMANAGER_EMAIL_FROM",
        ALERTMANAGER_FROM,
    );
    insert(&mut data, "COGNEVA_ALERTMANAGER_EMAIL_USE_TLS", "true");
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
        return Err(RenderError::Config(
            "config.cogneva_json 缺席：cogneva-json 的内容必须由调用方喂入".into(),
        ));
    }
    let parsed: Value = serde_json::from_str(&config.cogneva_json)
        .map_err(|e| RenderError::Config(format!("config.cogneva_json 不是合法 JSON：{e}")))?;
    let transformed = transform_cogneva_json(&config.cogneva_json, &inputs.namespace)?;
    let ns = inputs.namespace.as_str();
    let mut out = Vec::new();

    let config_data = cogneva_config_data(inputs, &parsed)?;
    out.push(config_map(ENV_CONFIGMAP, ns, "config", config_data));

    let mut json_data = BTreeMap::new();
    json_data.insert(CONFIG_FILE_NAME.to_string(), transformed);
    out.push(config_map(CONFIG_CONFIGMAP, ns, "config", json_data));

    if config.prompts.is_empty() {
        return Err(RenderError::Config(
            "config.prompts 缺席：cogneva-prompts 的内容必须由调用方喂入".into(),
        ));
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

    if inputs.profile != Profile::Multi {
        let bootstrap = parse_kv("config.db_role_bootstrap", &config.db_role_bootstrap)?;
        out.push(config_map(
            DB_ROLE_BOOTSTRAP_CONFIGMAP,
            ns,
            "database-bootstrap",
            bootstrap,
        ));
    }

    if inputs.profile == Profile::Multi {
        let sites = parse_kv("config.registry_sites", &config.registry_sites)?;
        let mut doc = config_map(REGISTRY_SITES_CONFIGMAP, ns, COMPONENT_REGISTRY, sites);
        if let Some(labels) = doc
            .pointer_mut("/metadata/labels")
            .and_then(Value::as_object_mut)
        {
            labels.insert(
                "cogneva.io/registry-role".to_string(),
                Value::String("endpoints".to_string()),
            );
        }
        out.push(doc);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{fixture_config, fixture_limit_range, fixture_workload_resources, Profile};

    fn inputs(profile: Profile) -> Inputs {
        Inputs {
            namespace: "other-ns".into(),
            profile,
            ready_servers: 2,
            image: "registry.example.invalid/cogneva:main-abc123".into(),
            secrets_create: false,
            gateway_max_replicas: 2,
            security_gateway_max_replicas: 2,
            limit_range: fixture_limit_range(),
            workload_resources: fixture_workload_resources(),
            topology: Default::default(),
            config: fixture_config(),
        }
    }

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
        assert!(!names.contains(&"cogneva-db-role-bootstrap"));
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
        assert!(err.contains("cogneva_json"), "{err}");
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
        assert!(cfg["data"].get("COGNEVA_LOKI_ENDPOINT").is_none());
        assert_eq!(
            cfg["data"]["COGNEVA_SECURITY_GATEWAY_BASE"],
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
}
