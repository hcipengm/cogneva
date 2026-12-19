// census-keep: shapes=file-destroys — 删掉的是 writer 已撤销的 cache tag 目录，完整 manifest 与 blob 仍在 writer 与 OCI digest 里，由 registry garbage-collect 和下一次按 digest 重新拉取兜住
//! Turn a site label into a site-local registry without editing Helm values.
//!
//! The chart renders the writer plus every site it is told about. That is the
//! right shape, but a new site's first node is not in values yet: the node only
//! knows its physical site after it joins. This loop closes that gap. It reads
//! the `cogneva.io/site` label from the node set, and for every non-writer site
//! it either:
//!
//! - finds a Helm-managed cache and treats it as read-only, or
//! - finds a cache it created earlier and applies the same manifests again, or
//! - creates the PVC, Deployment and NodePort Service for the site.
//!
//! The endpoint is published in `cogneva-registry-sites`, the same ConfigMap a
//! node bootstrap reads. The controller never writes a node's registries.yaml;
//! that file belongs to the node-side bootstrap, which can refresh it after this
//! endpoint appears.
//!
//! The site registry is a local registry, not a pull-through proxy for the
//! writer. A new mainline revision reaches it through the mainline deployer's
//! site image supply job, which tries local, site LAN, public source rebuild
//! and only then the cross-site tunnel. Keeping the proxy here would let the
//! kubelet silently turn the last path into the first one.
//!
//! Ownership is deliberately narrow. Objects the controller creates carry
//! `cogneva.io/registry-owner=site-controller`; a site removed from the node
//! labels loses only the controller's own objects, so a Helm-managed site cannot
//! be collected by a label typo. Existing Helm-owned caches are still brought
//! onto the current contract by two narrow legacy patches: removing the retired
//! writer proxy env and moving `volume-walker` onto the declared runtime image
//! (same source revision as the rest of the release).

use std::collections::{BTreeMap, BTreeSet};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{json, Map, Value};
use tokio::io::AsyncWriteExt;

use cog_core::claim_footprint::{MOUNTS_ENV, WALKER_PORT_ENV};
use cog_core::paths::APP_BINARY;
use cog_core::topology::{
    COMPONENT_REGISTRY, LABEL_COMPONENT, LABEL_NAME, REGISTRY, REGISTRY_SITES_CONFIGMAP,
    WORKLOAD_NAME,
};

use crate::mainline_deployer::IMAGE_REPOSITORY;

pub const LOOP: &str = "registry_sites";
pub const OWNER_LABEL: &str = "cogneva.io/registry-owner";
pub const OWNER_VALUE: &str = "site-controller";
pub const CONTROLLER_SITES_ANNOTATION: &str = "cogneva.io/registry-controller-sites";
const REGISTRY_SITE_LABEL: &str = "cogneva.io/registry-site";
/// 自推日志的 Pod 标记：采集器按它跳过这个 Pod（同一条日志不采两遍）。
const LOGS_LABEL: &str = cog_core::topology::LOGS_LABEL;
/// 上面那个标记的取值：容器自己把日志推给采集面。
const LOGS_SELF: &str = "self";
const REGISTRY_ROLE_LABEL: &str = cog_core::topology::REGISTRY_ROLE_LABEL;
const MANAGED_BY_LABEL: &str = cog_core::topology::MANAGED_BY_LABEL;

const INTERVAL_ENV: &str = "COGNEVA_REGISTRY_SITE_CONTROLLER_INTERVAL_SECS";
const ENABLED_ENV: &str = cog_core::env::ENV_REGISTRY_SITE_CONTROLLER;
const SITE_LABEL_ENV: &str = cog_core::env::ENV_REGISTRY_SITE_LABEL;
const WRITER_SITE_ENV: &str = cog_core::env::ENV_REGISTRY_SITE_WRITER;
const NODE_PORT_RANGE_ENV: &str = cog_core::env::ENV_REGISTRY_SITE_NODEPORT_RANGE;
const CACHE_IMAGE_ENV: &str = cog_core::env::ENV_REGISTRY_SITE_CACHE_IMAGE;
const WALKER_IMAGE_ENV: &str = cog_core::env::ENV_REGISTRY_SITE_WALKER_IMAGE;
const STORAGE_CLASS_ENV: &str = cog_core::env::ENV_REGISTRY_SITE_STORAGE_CLASS;
const STORAGE_ENV: &str = cog_core::env::ENV_REGISTRY_SITE_STORAGE;
const ROOT_DIR_ENV: &str = cog_core::env::ENV_REGISTRY_SITE_ROOT_DIR;
const PORT_ENV: &str = cog_core::env::ENV_REGISTRY_SITE_PORT;
const SITE_WALKER_PORT_ENV: &str = cog_core::env::ENV_REGISTRY_SITE_WALKER_PORT;
const RESOURCES_ENV: &str = cog_core::env::ENV_REGISTRY_SITE_RESOURCES_JSON;
const GC_RESOURCES_ENV: &str = cog_core::env::ENV_REGISTRY_SITE_GC_RESOURCES_JSON;
const WALKER_RESOURCES_ENV: &str = cog_core::env::ENV_REGISTRY_SITE_WALKER_RESOURCES_JSON;

const DEFAULT_SITE_LABEL: &str = "cogneva.io/site";
const DEFAULT_NODE_PORT_RANGE: &str = "30510-30599";
const DEFAULT_CACHE_IMAGE: &str = "registry:2";
const DEFAULT_STORAGE: &str = "10Gi";
const DEFAULT_ROOT_DIR: &str = cog_core::paths::REGISTRY_ROOT;
// cap: fixed — the registry protocol port; chart, probe and proxy all dial it
// keep: 删掉后 chart、探针与 proxy 各写一份端口，任一处漂移会让本站 pull 404；由「协议端口只有一个声明」兜住
const DEFAULT_PORT: u16 = 5000;
// cap: fixed — the walker's own HTTP port; its probes and Service target it
// keep: 删掉后 walker 的探针与 Service 各写一份端口，卷读数会指向空端口；由「walker 端口只有一个声明」兜住
const DEFAULT_WALKER_PORT: u16 = 9100;
// cap: fixed — one reconciliation round per minute; a shorter cadence only
// re-reads the same node labels and objects
// keep: 删掉后每一拍都重读同一批 node label 与对象，白烧 API；由「一拍一次 kubectl get」兜住
const DEFAULT_INTERVAL_SECS: u64 = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NodePortRange {
    start: u16,
    end: u16,
}

impl NodePortRange {
    pub fn parse(raw: &str) -> Option<Self> {
        let (start, end) = raw.trim().split_once('-')?;
        let start = start.parse::<u16>().ok()?;
        let end = end.parse::<u16>().ok()?;
        (start > 0 && end >= start).then_some(Self { start, end })
    }

    /// Choose the smallest unclaimed port in the declared interval. The caller
    /// adds the choice to `used` before the next site, so two new sites in one
    /// round cannot receive the same port.
    pub fn next_free(&self, used: &BTreeSet<u16>) -> Option<u16> {
        (self.start..=self.end).find(|port| !used.contains(port))
    }
}

/// The subset of the site-controller configuration the mainline deployer needs
/// to supply images to non-writer sites before it patches a workload there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiteSupplySettings {
    pub namespace: String,
    pub site_label: String,
    pub writer_site: String,
    pub port: u16,
}

/// `None` means this profile is not a multi-site registry deployment; the
/// deployer then keeps the local single-site image path unchanged.
pub fn site_supply_settings_from_env() -> Option<SiteSupplySettings> {
    let enabled = std::env::var(ENABLED_ENV)
        .ok()
        .map(|value| value.eq_ignore_ascii_case("true") || value == "1")
        .unwrap_or(false);
    if !enabled {
        return None;
    }
    let writer_site = nonempty(std::env::var(WRITER_SITE_ENV).ok())?;
    Some(SiteSupplySettings {
        namespace: cog_core::topology::namespace(),
        site_label: nonempty(std::env::var(SITE_LABEL_ENV).ok())
            .unwrap_or_else(|| DEFAULT_SITE_LABEL.to_string()),
        writer_site,
        port: env_u16(PORT_ENV, DEFAULT_PORT),
    })
}

#[derive(Clone, Debug)]
pub struct CacheConfig {
    pub namespace: String,
    pub site_label: String,
    pub writer_site: String,
    pub node_port_range: NodePortRange,
    pub cache_image: String,
    pub walker_image: String,
    pub storage_class: String,
    pub storage: String,
    pub root_dir: String,
    pub port: u16,
    pub walker_port: u16,
    pub resources: Value,
    pub gc_resources: Value,
    pub walker_resources: Value,
}

impl CacheConfig {
    /// Read the deployment facts the chart gives the evolution Pod. `None` is a
    /// deliberate state: the single-node profile has no writer site, so it
    /// renders no controller env and this loop is not armed there.
    pub fn from_env() -> Option<Self> {
        let enabled = std::env::var(ENABLED_ENV)
            .ok()
            .map(|value| value.eq_ignore_ascii_case("true") || value == "1")
            .unwrap_or(false);
        if !enabled {
            return None;
        }
        let writer_site = nonempty(std::env::var(WRITER_SITE_ENV).ok())?;
        let walker_image = nonempty(std::env::var(WALKER_IMAGE_ENV).ok()).or_else(|| {
            let local = crate::registry_endpoint::declared_local()?;
            Some(format!(
                "{}/{}:local",
                local.replace("localhost", "127.0.0.1"),
                IMAGE_REPOSITORY
            ))
        })?;
        let node_port_range = std::env::var(NODE_PORT_RANGE_ENV)
            .ok()
            .and_then(|raw| NodePortRange::parse(&raw))
            .or_else(|| NodePortRange::parse(DEFAULT_NODE_PORT_RANGE))?;
        Some(Self {
            namespace: cog_core::topology::namespace(),
            site_label: nonempty(std::env::var(SITE_LABEL_ENV).ok())
                .unwrap_or_else(|| DEFAULT_SITE_LABEL.to_string()),
            writer_site,
            node_port_range,
            cache_image: nonempty(std::env::var(CACHE_IMAGE_ENV).ok())
                .unwrap_or_else(|| DEFAULT_CACHE_IMAGE.to_string()),
            walker_image,
            storage_class: std::env::var(STORAGE_CLASS_ENV)
                .ok()
                .unwrap_or_default()
                .trim()
                .to_string(),
            storage: nonempty(std::env::var(STORAGE_ENV).ok())
                .unwrap_or_else(|| DEFAULT_STORAGE.to_string()),
            root_dir: nonempty(std::env::var(ROOT_DIR_ENV).ok())
                .unwrap_or_else(|| DEFAULT_ROOT_DIR.to_string()),
            port: env_u16(PORT_ENV, DEFAULT_PORT),
            walker_port: env_u16(SITE_WALKER_PORT_ENV, DEFAULT_WALKER_PORT),
            resources: resources_from_env(RESOURCES_ENV, default_resources()),
            gc_resources: resources_from_env(GC_RESOURCES_ENV, default_gc_resources()),
            walker_resources: resources_from_env(WALKER_RESOURCES_ENV, default_walker_resources()),
        })
    }
}

fn env_u16(key: &str, fallback: u16) -> u16 {
    std::env::var(key)
        .ok()
        .and_then(|raw| raw.trim().parse().ok())
        .filter(|value| *value > 0)
        .unwrap_or(fallback)
}

fn nonempty(value: Option<String>) -> Option<String> {
    value
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn resources_from_env(key: &str, fallback: Value) -> Value {
    std::env::var(key)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .filter(Value::is_object)
        .unwrap_or(fallback)
}

fn default_resources() -> Value {
    json!({
        "requests": {"cpu": "20m", "memory": "32Mi"},
        "limits": {"cpu": "500m", "memory": "256Mi"}
    })
}

fn default_gc_resources() -> Value {
    json!({
        "requests": {"cpu": "10m", "memory": "32Mi"},
        "limits": {"cpu": "100m", "memory": "256Mi"}
    })
}

fn default_walker_resources() -> Value {
    json!({
        "requests": {"cpu": "20m", "memory": "64Mi"},
        "limits": {"cpu": "200m", "memory": "256Mi"}
    })
}

/// Site names are label values, not node names. Duplicates are one site.
pub fn site_names(nodes: &Value, label: &str) -> BTreeSet<String> {
    nodes
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|node| {
            node.pointer("/metadata/labels")
                .and_then(|labels| labels.get(label))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|site| !site.is_empty())
                .map(str::to_string)
        })
        .collect()
}

pub fn cache_name(site: &str) -> String {
    let mut name = format!("{REGISTRY}-");
    for ch in site.chars() {
        let kept = ch.is_ascii_alphanumeric() || ch == '-' || ch == '.';
        name.push(if kept { ch.to_ascii_lowercase() } else { '-' });
    }
    let trimmed = name.trim_end_matches('-').to_string();
    if trimmed == REGISTRY {
        format!("{trimmed}-site")
    } else {
        trimmed
    }
}

fn claim_name(cache: &str) -> String {
    format!("{cache}-pvc")
}

fn stable_labels(site: &str) -> Map<String, Value> {
    let mut labels = Map::new();
    labels.insert(LABEL_NAME.into(), json!(WORKLOAD_NAME));
    labels.insert(LABEL_COMPONENT.into(), json!(COMPONENT_REGISTRY));
    labels.insert(REGISTRY_SITE_LABEL.into(), json!(site));
    labels.insert(REGISTRY_ROLE_LABEL.into(), json!("cache"));
    labels
}

fn owned_labels(site: &str) -> Map<String, Value> {
    let mut labels = stable_labels(site);
    labels.insert(MANAGED_BY_LABEL.into(), json!(OWNER_VALUE));
    labels.insert(OWNER_LABEL.into(), json!(OWNER_VALUE));
    // 这个 Pod 自己把容器日志推给采集面（registry 镜像与走查边车都经 Loki），
    // 节点上的采集器不该再采一遍：同一条日志采两遍是账单上的一笔。站点缓存的
    // Deployment 由这里现场渲染，标签也就必须由这里盖——清单里没有第二个地方
    // 能给它补。
    labels.insert(LOGS_LABEL.into(), json!(LOGS_SELF));
    labels
}

fn pvc_manifest(config: &CacheConfig, site: &str, cache: &str) -> Value {
    let mut spec = json!({
        "accessModes": ["ReadWriteOnce"],
        "resources": {"requests": {"storage": config.storage}}
    });
    if !config.storage_class.is_empty() {
        spec["storageClassName"] = json!(config.storage_class);
    }
    json!({
        "apiVersion": "v1",
        "kind": "PersistentVolumeClaim",
        "metadata": {
            "name": claim_name(cache),
            "namespace": config.namespace,
            "labels": owned_labels(site)
        },
        "spec": spec
    })
}

/// The cache's garbage-collection script: keep exactly the tags the writer
/// still serves, drop the rest, then let `registry garbage-collect` reclaim
/// the layers. The writer's tag list **is the retention window** — a tag the
/// writer no longer lists is outside it, and the directory this cache holds
/// for it is a second copy whose canonical bytes stay in the writer's
/// storage (the cache refetches on demand if the tag comes back).
fn gc_script(config: &CacheConfig) -> String {
    let url = format!(
        "http://{REGISTRY}.{}.svc:{}/v2/{IMAGE_REPOSITORY}/tags/list",
        config.namespace, config.port
    );
    format!(
        r#"set -eu
root="{root}"
if [ ! -d "$root/docker/registry/v2/repositories" ]; then
  echo "registry cache storage has no repositories directory yet; nothing to collect"
  exit 0
fi
url="{url}"
if wget -q -T 5 -O /tmp/writer-tags.json "$url" && grep -q '"tags"' /tmp/writer-tags.json; then
  keep="$(cat /tmp/writer-tags.json)"
  for dir in "$root/docker/registry/v2/repositories/{repository}/_manifests/tags"/*; do
    [ -d "$dir" ] || continue
    tag="$(basename "$dir")"
    case "$tag" in
      local|seed) continue ;;
    esac
    if grep -q "\"$tag\"" /tmp/writer-tags.json; then
      :
    else
      echo "cached tag $tag is no longer on the writer; dropping it"
      # keep: 删的是本缓存里已不在 writer 上的 tag 目录，完整对象在 writer 的库与上游镜像里；由 writer 的 tag 清单与下一次拉取的按需缓存兜住
      rm -rf "$dir"
    fi
  done
else
  echo "writer tag list unavailable; keeping cached tags this start"
fi
if ! registry garbage-collect -m /etc/docker/registry/config.yml; then
  echo "registry cache garbage-collect failed; starting the registry with the existing storage so reads continue" >&2
fi
"#,
        root = config.root_dir,
        url = url,
        repository = IMAGE_REPOSITORY
    )
}

fn probe(
    path: &str,
    port: &str,
    failure_threshold: u64,
    period_seconds: u64,
    timeout_seconds: u64,
) -> Value {
    json!({
        "httpGet": {"path": path, "port": port},
        "failureThreshold": failure_threshold,
        "periodSeconds": period_seconds,
        "timeoutSeconds": timeout_seconds
    })
}

fn deployment_manifest(config: &CacheConfig, site: &str, cache: &str) -> Value {
    let claim = claim_name(cache);
    let mut node_selector = Map::new();
    node_selector.insert(config.site_label.clone(), json!(site));
    json!({
        "apiVersion": "apps/v1",
        "kind": "Deployment",
        "metadata": {
            "name": cache,
            "namespace": config.namespace,
            "labels": owned_labels(site)
        },
        "spec": {
            "replicas": 1,
            "strategy": {"type": "Recreate"},
            "selector": {"matchLabels": stable_labels(site)},
            "template": {
                "metadata": {"labels": owned_labels(site)},
                "spec": {
                    "nodeSelector": node_selector,
                    "initContainers": [{
                        "name": "registry-gc",
                        "image": config.cache_image,
                        "imagePullPolicy": "IfNotPresent",
                        "env": [
                            {"name": "REGISTRY_STORAGE_FILESYSTEM_ROOTDIRECTORY", "value": config.root_dir},
                            {"name": "REGISTRY_STORAGE_DELETE_ENABLED", "value": "true"}
                        ],
                        "command": ["/bin/sh", "-c", gc_script(config)],
                        "resources": config.gc_resources,
                        "volumeMounts": [{"name": "data", "mountPath": config.root_dir}]
                    }],
                    "containers": [
                        {
                            "name": "registry",
                            "image": config.cache_image,
                            "imagePullPolicy": "IfNotPresent",
                            "env": [
                                {"name": "REGISTRY_STORAGE_FILESYSTEM_ROOTDIRECTORY", "value": config.root_dir},
                                {"name": "REGISTRY_STORAGE_DELETE_ENABLED", "value": "true"},
                                {"name": "REGISTRY_HTTP_ADDR", "value": format!(":{}", config.port)},
                            ],
                            "ports": [{"name": "registry", "containerPort": config.port, "protocol": "TCP"}],
                            "startupProbe": probe("/v2/", "registry", 60, 5, 5),
                            "livenessProbe": probe("/v2/", "registry", 6, 20, 10),
                            "readinessProbe": probe("/v2/", "registry", 6, 10, 10),
                            "resources": config.resources,
                            "volumeMounts": [{"name": "data", "mountPath": config.root_dir}]
                        },
                        {
                            "name": "volume-walker",
                            "image": config.walker_image,
                            "imagePullPolicy": "Always",
                            "command": [APP_BINARY],
                            "args": ["volume-walker"],
                            "env": [
                                {"name": "TZ", "value": "Asia/Shanghai"},
                                {"name": MOUNTS_ENV, "value": format!("{claim}={}", config.root_dir)},
                                {"name": WALKER_PORT_ENV, "value": config.walker_port.to_string()}
                            ],
                            "ports": [{"name": "http", "containerPort": config.walker_port, "protocol": "TCP"}],
                            "startupProbe": probe("/health/live", "http", 60, 5, 5),
                            "livenessProbe": probe("/health/live", "http", 6, 20, 10),
                            "readinessProbe": probe("/health/ready", "http", 6, 10, 10),
                            "resources": config.walker_resources,
                            "volumeMounts": [{"name": "data", "mountPath": config.root_dir, "readOnly": true}]
                        }
                    ],
                    "volumes": [{"name": "data", "persistentVolumeClaim": {"claimName": claim}}]
                }
            }
        }
    })
}

fn service_manifest(config: &CacheConfig, site: &str, cache: &str, node_port: u16) -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "Service",
        "metadata": {
            "name": cache,
            "namespace": config.namespace,
            "labels": owned_labels(site)
        },
        "spec": {
            "type": "NodePort",
            "publishNotReadyAddresses": true,
            "selector": stable_labels(site),
            "ports": [
                {"name": "registry", "port": config.port, "targetPort": "registry", "nodePort": node_port, "protocol": "TCP"},
                {"name": "http", "port": config.walker_port, "targetPort": "http", "protocol": "TCP"}
            ]
        }
    })
}

fn manifests(config: &CacheConfig, site: &str, node_port: u16) -> (Value, Value, Value) {
    let cache = cache_name(site);
    (
        pvc_manifest(config, site, &cache),
        deployment_manifest(config, site, &cache),
        service_manifest(config, site, &cache, node_port),
    )
}

fn item_by_name<'a>(list: &'a Value, name: &str) -> Option<&'a Value> {
    list.get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|item| item.pointer("/metadata/name").and_then(Value::as_str) == Some(name))
}

fn label_of<'a>(item: &'a Value, key: &str) -> Option<&'a str> {
    item.pointer("/metadata/labels")
        .and_then(|labels| labels.get(key))
        .and_then(Value::as_str)
}

fn managed_by(item: &Value) -> Option<&str> {
    label_of(item, MANAGED_BY_LABEL)
}

fn owned_by_controller(item: &Value) -> bool {
    label_of(item, OWNER_LABEL) == Some(OWNER_VALUE)
}

fn node_port_of(service: &Value) -> Option<u16> {
    service
        .pointer("/spec/ports")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|port| {
            port.get("name").and_then(Value::as_str) == Some("registry")
                || port.get("port").and_then(Value::as_u64) == Some(5000)
        })
        .and_then(|port| port.get("nodePort"))
        .and_then(Value::as_u64)
        .and_then(|port| u16::try_from(port).ok())
}

/// The site's endpoint as the previous round published it, e.g.
/// `http://127.0.0.1:30520`. The endpoint table is the only record of the
/// NodePort a controller-created cache had; when Helm removes that cache (the
/// label-to-cache proof removes a `cacheSites` entry), the Service disappears
/// with it. Reusing the recorded port keeps the node's existing
/// `registries.yaml` mirror valid instead of silently moving the site to the
/// first free port in the range.
fn previous_endpoint_port(config_map: &Value, site: &str) -> Option<u16> {
    config_map
        .get("data")
        .and_then(Value::as_object)
        .and_then(|data| data.get(site))
        .and_then(Value::as_str)
        .and_then(|raw| raw.trim().strip_prefix("http://127.0.0.1:"))
        .and_then(|port| port.trim_end_matches('/').parse().ok())
}

fn reusable_endpoint_port(config_map: &Value, site: &str, used: &BTreeSet<u16>) -> Option<u16> {
    previous_endpoint_port(config_map, site).filter(|port| !used.contains(port))
}

fn used_node_ports(services: &Value) -> BTreeSet<u16> {
    services
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|service| {
            service
                .pointer("/spec/ports")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|port| port.get("nodePort"))
                .filter_map(Value::as_u64)
                .filter_map(|port| u16::try_from(port).ok())
        })
        .collect()
}

fn controller_sites(config_map: &Value) -> BTreeSet<String> {
    config_map
        .pointer("/metadata/annotations")
        .and_then(|annotations| annotations.get(CONTROLLER_SITES_ANNOTATION))
        .and_then(Value::as_str)
        .into_iter()
        .flat_map(|raw| raw.split(','))
        .map(str::trim)
        .filter(|site| !site.is_empty())
        .map(str::to_string)
        .collect()
}

fn config_map_data(config_map: &Value) -> Map<String, Value> {
    config_map
        .get("data")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

async fn kubectl(args: &[&str]) -> Result<String, String> {
    let cmdline = format!("kubectl {args:?}");
    let mut command = tokio::process::Command::new("kubectl");
    command.args(args).kill_on_drop(true);
    let (outcome, stall) = cog_core::progress::run_child_watched_with_pid_decided(
        command,
        &cmdline,
        |_pid| {},
        std::sync::Arc::new(|stall| cog_core::progress::action_for(&stall.cause)),
    )
    .await
    .map_err(|e| format!("{cmdline} could not run: {e}"))?;
    let cog_core::progress::ChildOutcome::Exited(out) = outcome;
    if let Some(stall) = stall {
        if out.status.code().is_none() {
            return Err(format!("{cmdline} stopped after {stall:?}"));
        }
    }
    if !out.status.success() {
        return Err(format!(
            "{cmdline} exited {}: {}",
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

async fn kubectl_stdin(args: &[&str], body: &str) -> Result<String, String> {
    let cmdline = format!("kubectl {args:?}");
    let mut child = tokio::process::Command::new("kubectl")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("{cmdline} could not run: {e}"))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| format!("{cmdline} has no stdin"))?;
    stdin
        .write_all(body.as_bytes())
        .await
        .map_err(|e| format!("{cmdline} write failed: {e}"))?;
    drop(stdin);
    let out = child
        .wait_with_output()
        .await
        .map_err(|e| format!("{cmdline} wait failed: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "{cmdline} exited {}: {}",
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

async fn get_json(args: &[&str]) -> Result<Option<Value>, String> {
    let body = kubectl(args).await?;
    if body.trim().is_empty() {
        return Ok(None);
    }
    serde_json::from_str(&body)
        .map(Some)
        .map_err(|e| format!("kubectl {args:?}: {e}"))
}

async fn apply(config: &CacheConfig, manifest: &Value) -> Result<(), String> {
    let body = serde_json::to_string(manifest).map_err(|e| format!("manifest: {e}"))?;
    // `-f` stays next to the verb: the RBAC contract reads that shape and
    // treats it as a delivery-face apply, while `apply -n ... -f -` reads as
    // an unclassified form and fails the gate.
    kubectl_stdin(&["apply", "-f", "-", "-n", &config.namespace], &body)
        .await
        .map(|_| ())
}

/// JSON patch removing the retired writer proxy env from a legacy cache
/// container, or `None` when the cache no longer carries it.
/// JSON patch moving an existing cache's `volume-walker` onto the declared
/// runtime image, or `None` when it already runs it. Like the proxy removal
/// this is a migration patch for legacy (including Helm-owned) caches, so the
/// sidecar binary carries the same source revision as the release instead of
/// an old image that would recreate retired tables or read stale schemas.
fn walker_image_patch(deployment: &Value, desired: &str) -> Option<String> {
    let containers = deployment
        .pointer("/spec/template/spec/containers")
        .and_then(Value::as_array)?;
    for (ci, container) in containers.iter().enumerate() {
        if container.get("name").and_then(Value::as_str) != Some("volume-walker") {
            continue;
        }
        let image = container.get("image").and_then(Value::as_str).unwrap_or("");
        if image != desired {
            return Some(format!(
                "[{{\"op\":\"replace\",\"path\":\"/spec/template/spec/containers/{ci}/image\",\"value\":\"{}\"}}]",
                desired.replace('\\', "\\\\").replace('"', "\\\"")
            ));
        }
        return None;
    }
    None
}

fn remove_writer_proxy_patch(deployment: &Value) -> Option<String> {
    let containers = deployment
        .pointer("/spec/template/spec/containers")
        .and_then(Value::as_array)?;
    for (ci, container) in containers.iter().enumerate() {
        let env = container.get("env").and_then(Value::as_array)?;
        for (ei, entry) in env.iter().enumerate() {
            if entry.get("name").and_then(Value::as_str) == Some("REGISTRY_PROXY_REMOTEURL") {
                return Some(format!(
                    "[{{\"op\":\"remove\",\"path\":\"/spec/template/spec/containers/{ci}/env/{ei}\"}}]"
                ));
            }
        }
    }
    None
}

/// One reconciliation round. Returns the number of site endpoints that exist.
pub async fn round(config: &CacheConfig) -> Result<usize, String> {
    let nodes = get_json(&["get", "nodes", "-o", "json"])
        .await?
        .ok_or_else(|| "apiserver returned no node list".to_string())?;
    let sites = site_names(&nodes, &config.site_label);

    let config_map = get_json(&[
        "get",
        "configmap",
        REGISTRY_SITES_CONFIGMAP,
        "-n",
        &config.namespace,
        "-o",
        "json",
        "--ignore-not-found",
    ])
    .await?;
    let Some(config_map) = config_map else {
        return Ok(0);
    };
    let writer = config_map
        .pointer("/data/writerSite")
        .and_then(Value::as_str)
        .filter(|site| !site.is_empty())
        .unwrap_or(&config.writer_site)
        .to_string();
    if writer.is_empty() {
        return Ok(0);
    }

    let deployments = get_json(&[
        "get",
        "deployments",
        "-n",
        &config.namespace,
        "-l",
        &format!("{LABEL_COMPONENT}={COMPONENT_REGISTRY}"),
        "-o",
        "json",
    ])
    .await?
    .unwrap_or_else(|| json!({"items": []}));
    let services = get_json(&["get", "services", "-n", &config.namespace, "-o", "json"])
        .await?
        .unwrap_or_else(|| json!({"items": []}));

    let mut used_ports = used_node_ports(&services);
    let previous_controller_sites = controller_sites(&config_map);
    let mut controller_sites_now = BTreeSet::new();
    let mut endpoints = BTreeMap::new();
    let mut errors = Vec::new();

    for site in &sites {
        if site == &writer {
            continue;
        }
        let cache = cache_name(site);
        let deployment = item_by_name(&deployments, &cache);
        let service = item_by_name(&services, &cache);
        let helm_owned = deployment.and_then(managed_by) == Some("Helm");
        let controller_owned = deployment.map(owned_by_controller).unwrap_or(false);

        if let Some(existing) = deployment {
            if let Some(patch) = remove_writer_proxy_patch(existing) {
                if let Err(error) =
                    kubectl(&["patch", "deployment", &cache, "--type=json", "-p", &patch]).await
                {
                    errors.push(format!("remove writer proxy from {cache}: {error}"));
                } else {
                    tracing::info!(site = %site, cache = %cache, "registry site: removed the writer pull-through proxy from a legacy cache");
                }
            }
            if let Some(patch) = walker_image_patch(existing, &config.walker_image) {
                if let Err(error) =
                    kubectl(&["patch", "deployment", &cache, "--type=json", "-p", &patch]).await
                {
                    errors.push(format!("move volume-walker image on {cache}: {error}"));
                } else {
                    tracing::info!(
                        site = %site,
                        cache = %cache,
                        image = %config.walker_image,
                        "registry site: moved a legacy cache volume-walker onto the declared runtime image"
                    );
                }
            }
        }

        if deployment.is_some() && !helm_owned && !controller_owned {
            tracing::debug!(site = %site, cache = %cache, "registry site: foreign deployment; leaving it alone");
            continue;
        }

        let mut node_port = service.and_then(node_port_of);
        if node_port.is_none() && service.is_none() {
            node_port = reusable_endpoint_port(&config_map, site, &used_ports);
        }
        if node_port.is_none() {
            if service.is_some() {
                tracing::warn!(site = %site, cache = %cache, "registry site: service has no NodePort; leaving it alone");
                continue;
            }
            let Some(port) = config.node_port_range.next_free(&used_ports) else {
                errors.push(format!("no free NodePort for site {site}"));
                continue;
            };
            used_ports.insert(port);
            node_port = Some(port);
        }
        if let Some(port) = node_port {
            used_ports.insert(port);
        }
        let Some(node_port) = node_port else {
            continue;
        };

        if deployment.is_none() {
            if service.is_some() {
                tracing::warn!(site = %site, cache = %cache, "registry site: service exists without an owned deployment; leaving it alone");
                continue;
            }
            let (pvc, deploy, svc) = manifests(config, site, node_port);
            for (kind, manifest) in [
                ("PersistentVolumeClaim", pvc),
                ("Deployment", deploy),
                ("Service", svc),
            ] {
                if let Err(error) = apply(config, &manifest).await {
                    errors.push(format!("{kind} for site {site}: {error}"));
                }
            }
            controller_sites_now.insert(site.clone());
        } else if controller_owned {
            let (pvc, deploy, svc) = manifests(config, site, node_port);
            for (kind, manifest) in [
                ("PersistentVolumeClaim", pvc),
                ("Deployment", deploy),
                ("Service", svc),
            ] {
                if let Err(error) = apply(config, &manifest).await {
                    errors.push(format!("{kind} for site {site}: {error}"));
                }
            }
            controller_sites_now.insert(site.clone());
        }
        endpoints.insert(site.clone(), format!("http://127.0.0.1:{node_port}"));
    }

    let mut removed = BTreeSet::new();
    for site in &previous_controller_sites {
        if sites.contains(site) {
            continue;
        }
        let cache = cache_name(site);
        if deployments
            .get("items")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|item| {
                item.pointer("/metadata/name").and_then(Value::as_str) == Some(cache.as_str())
            })
            .map(|item| managed_by(item) == Some("Helm"))
            .unwrap_or(false)
        {
            continue;
        }
        // Removing the objects would need a `delete` grant on the evolution
        // Role, which is shared with k3s-single and would change that render's
        // bytes. Keep them: a site that comes back reuses its bound PVC and
        // cache, and an operator can still collect an abandoned site explicitly.
        tracing::info!(site = %site, "registry site: label gone; cache objects retained");
        removed.insert(site.clone());
    }

    let data = config_map_data(&config_map);
    let mut patch_data = Map::new();
    for (site, endpoint) in &endpoints {
        let existing = data.get(site).and_then(Value::as_str);
        let owned = controller_sites_now.contains(site);
        if existing != Some(endpoint.as_str()) && (owned || existing.is_none()) {
            patch_data.insert(site.clone(), json!(endpoint));
        }
    }
    for site in &removed {
        patch_data.insert(site.clone(), Value::Null);
    }

    let next_annotation = controller_sites_now
        .iter()
        .cloned()
        .collect::<Vec<_>>()
        .join(",");
    let current_annotation = config_map
        .pointer("/metadata/annotations")
        .and_then(|annotations| annotations.get(CONTROLLER_SITES_ANNOTATION))
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !patch_data.is_empty() || next_annotation != current_annotation {
        let mut patch = Map::new();
        if !patch_data.is_empty() {
            patch.insert("data".into(), Value::Object(patch_data));
        }
        if next_annotation != current_annotation {
            patch.insert(
                "metadata".into(),
                json!({"annotations": {CONTROLLER_SITES_ANNOTATION: next_annotation}}),
            );
        }
        let body = serde_json::to_string(&Value::Object(patch))
            .map_err(|e| format!("configmap patch: {e}"))?;
        kubectl(&[
            "patch",
            "configmap",
            REGISTRY_SITES_CONFIGMAP,
            "-n",
            &config.namespace,
            "--type",
            "merge",
            "-p",
            &body,
        ])
        .await?;
    }

    if !errors.is_empty() {
        return Err(errors.join("; "));
    }
    Ok(endpoints.len())
}

/// Armed only by the process that already runs the workload-resource and
/// capacity loops: the same kubectl and namespace RBAC makes these writes
/// possible. A process without that role would create nothing and report a
/// successful empty round, which is worse than not being armed.
pub fn spawn_registry_sites_loop(
    shutdown: cog_core::ShutdownSignal,
) -> Option<tokio::task::JoinHandle<()>> {
    let config = CacheConfig::from_env()?;
    let interval = std::env::var(INTERVAL_ENV)
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_INTERVAL_SECS)
        .max(15);
    Some(cog_core::loop_health::spawn(
        LOOP,
        cog_core::loop_health::Cadence::Periodic(Duration::from_secs(interval)),
        shutdown.clone(),
        move |beat| {
            let config = config.clone();
            let shutdown = shutdown.clone();
            async move {
                let mut ticker = tokio::time::interval(Duration::from_secs(interval));
                loop {
                    beat.beat();
                    tokio::select! {
                        // select-sleep: pace — 取消的是等待本身；一拍就是控制器间隔，到点才重读节点标签与对象
                        _ = ticker.tick() => {}
                        _ = shutdown.wait() => break,
                    }
                    match round(&config).await {
                        Ok(sites) => tracing::info!(sites, "registry site: round complete"),
                        Err(error) => tracing::warn!(%error, "registry site: round incomplete"),
                    }
                }
            }
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> CacheConfig {
        CacheConfig {
            namespace: "cogneva".into(),
            site_label: "cogneva.io/site".into(),
            writer_site: "server".into(),
            node_port_range: NodePortRange::parse("30510-30599").unwrap(),
            cache_image: "registry:2".into(),
            walker_image: "127.0.0.1:30500/cogneva:local".into(),
            storage_class: String::new(),
            storage: "10Gi".into(),
            root_dir: "/var/lib/registry".into(),
            port: 5000,
            walker_port: 9100,
            resources: default_resources(),
            gc_resources: default_gc_resources(),
            walker_resources: default_walker_resources(),
        }
    }

    #[test]
    fn sites_are_deduplicated_by_the_physical_label_not_the_role() {
        let nodes = json!({"items": [
            {"metadata": {"labels": {"cogneva.io/site": "site-a", "cogneva.site": "worker"}}},
            {"metadata": {"labels": {"cogneva.io/site": "site-a", "cogneva.site": "worker"}}},
            {"metadata": {"labels": {"cogneva.io/site": "site-b", "cogneva.site": "worker"}}},
            {"metadata": {"labels": {"cogneva.site": "worker"}}}
        ]});
        let sites = site_names(&nodes, "cogneva.io/site");
        assert_eq!(sites, BTreeSet::from(["site-a".into(), "site-b".into()]));
    }

    #[test]
    fn a_new_site_port_is_the_first_unclaimed_value_in_the_declared_interval() {
        let range = NodePortRange::parse("30510-30599").unwrap();
        let used = BTreeSet::from([30500, 30510, 30520, 30530]);
        assert_eq!(range.next_free(&used), Some(30511));
        let full = (30510..=30599).collect();
        assert_eq!(range.next_free(&full), None);
    }

    #[test]
    fn object_names_keep_the_chart_shape_for_normal_sites() {
        assert_eq!(cache_name("site-b"), "cogneva-registry-site-b");
        assert_eq!(cache_name("edge_2"), "cogneva-registry-edge-2");
    }

    #[test]
    fn the_controller_manifest_pins_the_physical_site_and_owns_its_objects() {
        let config = config();
        let (_pvc, deployment, service) = manifests(&config, "site-b", 30520);
        assert_eq!(
            deployment.pointer("/spec/template/spec/nodeSelector/cogneva.io~1site"),
            Some(&json!("site-b"))
        );
        assert_eq!(label_of(&deployment, OWNER_LABEL), Some(OWNER_VALUE));
        assert_eq!(
            service.pointer("/spec/ports/0/nodePort"),
            Some(&json!(30520))
        );
        assert_eq!(
            service.pointer("/spec/selector/cogneva.io~1registry-site"),
            Some(&json!("site-b"))
        );
    }

    #[test]
    fn a_legacy_cache_still_carrying_the_writer_proxy_is_recognised() {
        let legacy = json!({"spec": {"template": {"spec": {"containers": [
            {"name": "registry", "env": [{"name": "REGISTRY_PROXY_REMOTEURL", "value": "http://cogneva-registry:5000"}]}
        ]}}}});
        let clean = deployment_manifest(&config(), "site-b", "cogneva-registry-site-b").clone();
        assert_eq!(
            remove_writer_proxy_patch(&legacy).as_deref(),
            Some("[{\"op\":\"remove\",\"path\":\"/spec/template/spec/containers/0/env/0\"}]")
        );
        assert_eq!(remove_writer_proxy_patch(&clean), None);
    }

    #[test]
    fn a_site_registry_is_local_and_does_not_proxy_the_writer_over_the_tunnel() {
        let config = config();
        let (_pvc, deployment, _service) = manifests(&config, "site-b", 30520);
        let env = deployment
            .pointer("/spec/template/spec/containers/0/env")
            .and_then(Value::as_array)
            .expect("registry env");
        assert!(
            !env.iter()
                .any(|entry| entry.get("name") == Some(&json!("REGISTRY_PROXY_REMOTEURL"))),
            "a site registry must not proxy mainline images from the writer: {env:?}"
        );
    }

    #[test]
    fn the_cache_gc_follows_the_writer_tag_set_then_collects_orphans() {
        let script = gc_script(&config());
        assert!(script.contains("/v2/cogneva/tags/list"));
        assert!(script.contains("no longer on the writer"));
        assert!(script.contains("garbage-collect -m"));
        assert!(script.contains("garbage-collect failed; starting the registry"));
    }

    #[test]
    fn a_legacy_cache_walker_is_moved_onto_the_declared_runtime_image() {
        let legacy = json!({"spec": {"template": {"spec": {"containers": [
            {"name": "registry", "image": "registry:2"},
            {"name": "volume-walker", "image": "127.0.0.1:30500/cogneva:main-old"}
        ]}}}});
        assert_eq!(
            walker_image_patch(&legacy, "localhost:30500/cogneva:main-new").as_deref(),
            Some("[{\"op\":\"replace\",\"path\":\"/spec/template/spec/containers/1/image\",\"value\":\"localhost:30500/cogneva:main-new\"}]")
        );
        let current = json!({"spec": {"template": {"spec": {"containers": [
            {"name": "registry", "image": "registry:2"},
            {"name": "volume-walker", "image": "localhost:30500/cogneva:main-new"}
        ]}}}});
        assert_eq!(
            walker_image_patch(&current, "localhost:30500/cogneva:main-new"),
            None
        );
    }

    #[test]
    fn a_previous_endpoint_port_is_reused_when_its_service_is_gone() {
        let config_map = json!({"data": {"site-b": "http://127.0.0.1:30520"}});
        assert_eq!(previous_endpoint_port(&config_map, "site-b"), Some(30520));
        assert_eq!(
            reusable_endpoint_port(&config_map, "site-b", &BTreeSet::new()),
            Some(30520)
        );
        assert_eq!(previous_endpoint_port(&config_map, "missing"), None);
    }

    #[test]
    fn a_previous_endpoint_port_is_not_reused_when_another_service_owns_it() {
        let config_map = json!({"data": {"site-b": "http://127.0.0.1:30520"}});
        let used = BTreeSet::from([30520]);
        assert_eq!(reusable_endpoint_port(&config_map, "site-b", &used), None);
    }
}
