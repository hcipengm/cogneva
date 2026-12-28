//! Automatic discovery for the per-node access agent.
//!
//! The node-access DaemonSet does not stop at publishing a kubeconfig. It also
//! asks the control plane where PostgreSQL/Patroni is and asks the gateway's
//! zero-credential internal face for recent `cogneva_event` facts, then writes
//! the result beside the kubeconfig as `status.json`. Every component carries
//! `measured` and `ok` separately so a failed read ("not measured") cannot be
//! mistaken for an empty stream or a cluster with no database.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, RwLock};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use cog_core::atomic_write::{write_bytes, Durability};
use cog_core::topology::{CLUSTER_DOMAIN, WORKLOAD_NAME};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::node_access::{host_dir, CA_FILE, NAMESPACE_FILE, TOKEN_FILE};

/// Host-visible discovery and self-check result.
pub const STATUS_FILE: &str = "status.json";
/// Port this mode serves `/health/live`, `/health/ready` and `/metrics` on.
// cap: fixed — the per-node node-access health/metrics port, next to the
// per-node readers' 9100; the DaemonSet probes and local readers share it.
pub const HEALTH_PORT: u16 = 9101;
pub const HEALTH_LIVE_PATH: &str = "/health/live";
/// Ready probe path comes from the one probe-route declaration in this crate.
pub(crate) use crate::health_check::PROBE_PATH as HEALTH_READY_PATH;
/// Internal gateway read of recent event-stream facts.
pub use cog_gateway::event_facts::EVENTS_FACTS_PATH;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceFact {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cluster_ip: Option<String>,
    #[serde(default)]
    pub ports: Vec<String>,
    #[serde(default)]
    pub selector: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointFact {
    pub service: String,
    pub source: String,
    pub port: u16,
    #[serde(default)]
    pub ready_addresses: Vec<String>,
    #[serde(default)]
    pub not_ready_addresses: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PodFact {
    pub name: String,
    pub phase: String,
    #[serde(default)]
    pub pod_ip: Option<String>,
    pub ready: bool,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PgEndpoint {
    pub address: String,
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pod: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    pub source: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KubernetesDiscovery {
    pub measured: bool,
    pub ok: bool,
    pub services: usize,
    pub endpoints: usize,
    pub endpoint_slices: usize,
    pub pods: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostgresDiscovery {
    pub measured: bool,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub primary: Vec<PgEndpoint>,
    #[serde(default)]
    pub services: Vec<ServiceFact>,
    #[serde(default)]
    pub endpoints: Vec<EndpointFact>,
    #[serde(default)]
    pub patroni_pods: Vec<PodFact>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskFactsDiscovery {
    pub measured: bool,
    pub ok: bool,
    pub source: String,
    pub endpoint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_seconds: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_event_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_task_event_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub recent_by_kind: BTreeMap<String, u64>,
    #[serde(default)]
    pub recent_task_by_kind: BTreeMap<String, u64>,
    #[serde(default)]
    pub latest_task_events: Vec<cog_core::EventStreamFactRow>,
}

/// The last QoS convergence pass on this node. `measured` is false when the
/// host readings could not be taken, so "could not measure" never reads as
/// "already converged".
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QosDiscovery {
    pub measured: bool,
    pub ok: bool,
    pub changed: bool,
    pub restarted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryReport {
    pub observed_at: DateTime<Utc>,
    pub node: String,
    pub namespace: String,
    pub api_server: String,
    pub kubeconfig: String,
    pub kubeconfig_ok: bool,
    /// Core node access is usable: kubeconfig published and cluster/PG discovery
    /// measured and complete. Self-evolution rollout waits on this, so an old
    /// gateway that predates the event-facts route must not block it.
    pub ready: bool,
    /// Every component including the event-stream facts read succeeded.
    pub complete: bool,
    pub kubernetes: KubernetesDiscovery,
    pub postgres: PostgresDiscovery,
    pub tasks: TaskFactsDiscovery,
    #[serde(default)]
    pub qos: QosDiscovery,
    #[serde(default)]
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HealthSnapshot {
    pub ready: bool,
    pub complete: bool,
    pub kubeconfig_ok: bool,
    pub kubernetes_ok: bool,
    pub postgres_ok: bool,
    pub tasks_ok: bool,
    pub qos_ok: bool,
    pub errors: Vec<String>,
}

impl From<&DiscoveryReport> for HealthSnapshot {
    fn from(report: &DiscoveryReport) -> Self {
        Self {
            ready: report.ready,
            complete: report.complete,
            kubeconfig_ok: report.kubeconfig_ok,
            kubernetes_ok: report.kubernetes.ok,
            postgres_ok: report.postgres.ok,
            tasks_ok: report.tasks.ok,
            qos_ok: report.qos.ok,
            errors: report.errors.clone(),
        }
    }
}

/// Base URL of the gateway's zero-credential internal face.
pub fn task_api_base(namespace: &str) -> String {
    format!(
        "http://{WORKLOAD_NAME}.{namespace}.{CLUSTER_DOMAIN}:{}",
        crate::render::services::GATEWAY_INTERNAL_PORT
    )
}

const LABEL_SPILO_ROLE: &str = "spilo-role";

fn string_map(value: Option<&Value>) -> BTreeMap<String, String> {
    value
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

fn items(value: &Value) -> &[Value] {
    value
        .get("items")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

pub fn parse_services(value: &Value) -> Vec<ServiceFact> {
    items(value)
        .iter()
        .filter_map(|item| {
            let name = item.pointer("/metadata/name")?.as_str()?.to_string();
            let spec = item.get("spec").cloned().unwrap_or(Value::Null);
            let kind = spec
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("ClusterIP")
                .to_string();
            let cluster_ip = spec
                .get("clusterIP")
                .and_then(Value::as_str)
                .map(str::to_string);
            let ports = spec
                .get("ports")
                .and_then(Value::as_array)
                .map(|entries| {
                    entries
                        .iter()
                        .filter_map(|port| {
                            let number = port.get("port").and_then(Value::as_u64)?;
                            let protocol = port
                                .get("protocol")
                                .and_then(Value::as_str)
                                .unwrap_or("TCP");
                            Some(format!("{number}/{protocol}"))
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(ServiceFact {
                name,
                kind,
                cluster_ip,
                ports,
                selector: string_map(spec.get("selector")),
            })
        })
        .collect()
}

fn addresses(list: Option<&Value>) -> Vec<String> {
    list.and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| entry.get("ip").and_then(Value::as_str).map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_endpoints(value: &Value) -> Vec<EndpointFact> {
    let mut out = Vec::new();
    for item in items(value) {
        let Some(service) = item.pointer("/metadata/name").and_then(Value::as_str) else {
            continue;
        };
        for subset in item
            .get("subsets")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let ready = addresses(subset.get("addresses"));
            let not_ready = addresses(subset.get("notReadyAddresses"));
            for port in subset
                .get("ports")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let Some(number) = port.get("port").and_then(Value::as_u64) else {
                    continue;
                };
                out.push(EndpointFact {
                    service: service.to_string(),
                    source: "endpoints".into(),
                    port: number as u16,
                    ready_addresses: ready.clone(),
                    not_ready_addresses: not_ready.clone(),
                });
            }
        }
    }
    out
}

pub fn parse_endpoint_slices(value: &Value) -> Vec<EndpointFact> {
    let mut out = Vec::new();
    for item in items(value) {
        let service = item
            .pointer("/metadata/labels/kubernetes.io~1service-name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if service.is_empty() {
            continue;
        }
        let ports: Vec<u16> = item
            .get("ports")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|port| port.get("port").and_then(Value::as_u64).map(|p| p as u16))
            .collect();
        for endpoint in item
            .get("endpoints")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let ready = endpoint
                .pointer("/conditions/ready")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let addrs: Vec<String> = endpoint
                .get("addresses")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|a| a.as_str().map(str::to_string))
                .collect();
            for port in &ports {
                out.push(EndpointFact {
                    service: service.clone(),
                    source: "endpointslice".into(),
                    port: *port,
                    ready_addresses: if ready { addrs.clone() } else { Vec::new() },
                    not_ready_addresses: if ready { Vec::new() } else { addrs.clone() },
                });
            }
        }
    }
    out
}

pub fn parse_pods(value: &Value) -> Vec<PodFact> {
    items(value)
        .iter()
        .filter_map(|item| {
            let name = item.pointer("/metadata/name")?.as_str()?.to_string();
            let phase = item
                .pointer("/status/phase")
                .and_then(Value::as_str)
                .unwrap_or("Unknown")
                .to_string();
            let pod_ip = item
                .pointer("/status/podIP")
                .and_then(Value::as_str)
                .map(str::to_string);
            let ready = item
                .pointer("/status/conditions")
                .and_then(Value::as_array)
                .map(|conditions| {
                    conditions.iter().any(|condition| {
                        condition.get("type").and_then(Value::as_str) == Some("Ready")
                            && condition.get("status").and_then(Value::as_str) == Some("True")
                    })
                })
                .unwrap_or(false);
            Some(PodFact {
                name,
                phase,
                pod_ip,
                ready,
                labels: string_map(item.pointer("/metadata/labels")),
            })
        })
        .collect()
}

fn is_pg_service(service: &ServiceFact) -> bool {
    let name = service.name.to_ascii_lowercase();
    service.ports.iter().any(|port| port.starts_with("5432/"))
        || name.contains("postgres")
        || name.contains("patroni")
        || name == "pg"
        || name.starts_with("pg-")
}

fn is_patroni_pod(pod: &PodFact) -> bool {
    pod.labels
        .get("application")
        .is_some_and(|value| value == "patroni")
        || pod.name.starts_with("patroni-")
}

fn is_primary_service(service: &ServiceFact) -> bool {
    service
        .selector
        .get("role")
        .is_some_and(|role| role == "primary")
        || service.name == "postgres"
}

/// Fold Kubernetes Service/Endpoint/EndpointSlice/Pod facts into the PG
/// discovery result. Pure so the fixture below proves the shapes without a
/// live cluster.
pub fn summarize_postgres(
    services: &[ServiceFact],
    endpoints: &[EndpointFact],
    pods: &[PodFact],
    measured: bool,
) -> PostgresDiscovery {
    let pg_services: Vec<_> = services
        .iter()
        .filter(|service| is_pg_service(service))
        .cloned()
        .collect();
    let pg_names: std::collections::BTreeSet<_> = pg_services
        .iter()
        .map(|service| service.name.clone())
        .collect();
    let pg_endpoints: Vec<_> = endpoints
        .iter()
        .filter(|endpoint| endpoint.port == 5432 || pg_names.contains(endpoint.service.as_str()))
        .cloned()
        .collect();
    let patroni_pods: Vec<_> = pods
        .iter()
        .filter(|pod| is_patroni_pod(pod))
        .cloned()
        .collect();

    let primary_service_names: std::collections::BTreeSet<_> = pg_services
        .iter()
        .filter(|service| is_primary_service(service))
        .map(|service| service.name.clone())
        .collect();
    let mut primary = Vec::new();
    for endpoint in &pg_endpoints {
        if !primary_service_names.contains(&endpoint.service) || endpoint.port != 5432 {
            continue;
        }
        for address in &endpoint.ready_addresses {
            let pod = patroni_pods
                .iter()
                .find(|pod| pod.pod_ip.as_deref() == Some(address.as_str()))
                .map(|pod| pod.name.clone());
            if !primary
                .iter()
                .any(|entry: &PgEndpoint| entry.address == *address && entry.port == 5432)
            {
                primary.push(PgEndpoint {
                    address: address.clone(),
                    port: 5432,
                    pod,
                    service: Some(endpoint.service.clone()),
                    source: format!("kubernetes-{}", endpoint.source),
                });
            }
        }
    }
    if primary.is_empty() {
        for pod in &patroni_pods {
            let is_primary = pod
                .labels
                .get("role")
                .or_else(|| pod.labels.get(LABEL_SPILO_ROLE))
                .is_some_and(|role| role == "primary" || role == "master");
            if is_primary {
                if let Some(ip) = &pod.pod_ip {
                    primary.push(PgEndpoint {
                        address: ip.clone(),
                        port: 5432,
                        pod: Some(pod.name.clone()),
                        service: None,
                        source: "patroni-pod-label".into(),
                    });
                }
            }
        }
    }
    let (ok, error) = if !measured {
        (false, Some("kubernetes discovery incomplete".to_string()))
    } else if pg_services.is_empty() {
        (false, Some("no PostgreSQL Service discovered".to_string()))
    } else if primary.is_empty() {
        (
            false,
            Some("PostgreSQL Services found but no primary endpoint is ready".to_string()),
        )
    } else {
        (true, None)
    };
    PostgresDiscovery {
        measured,
        ok,
        error,
        primary,
        services: pg_services,
        endpoints: pg_endpoints,
        patroni_pods,
    }
}

fn kube_client(ca: &[u8]) -> std::result::Result<reqwest::Client, String> {
    let config = cog_net::HttpClientConfig::load().unwrap_or_default();
    cog_net::build_client_with_root_certificate(&config, ca)
        .map_err(|e| format!("build discovery HTTP client: {e}"))
}

/// Patroni pods only: listing every pod in the namespace is megabytes of JSON
/// that a remote-site node pulls over the WAN and times out on.
pub fn patroni_pods_path(namespace: &str) -> String {
    format!("namespaces/{namespace}/pods?labelSelector=application%3Dpatroni")
}

async fn fetch_json(
    client: &reqwest::Client,
    url: &str,
    token: Option<&str>,
) -> std::result::Result<Value, String> {
    let mut last = None;
    for _ in 0..2 {
        match fetch_json_once(client, url, token).await {
            Ok(value) => return Ok(value),
            Err(error) => last = Some(error),
        }
    }
    Err(last.unwrap_or_else(|| format!("GET {url}: no attempt ran")))
}

async fn fetch_json_once(
    client: &reqwest::Client,
    url: &str,
    token: Option<&str>,
) -> std::result::Result<Value, String> {
    let mut request = client.get(url);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let response = request
        .send()
        .await
        .map_err(|e| format!("GET {url}: {e}"))?;
    let status = response.status();
    if !status.is_success() {
        let body = match response.text().await {
            Ok(body) => body,
            Err(error) => return Err(format!("GET {url}: HTTP {status}: read body: {error}")),
        };
        let snippet: String = body.chars().take(200).collect();
        return Err(format!("GET {url}: HTTP {status}: {snippet}"));
    }
    response
        .json::<Value>()
        .await
        .map_err(|e| format!("GET {url}: decode JSON: {e}"))
}

fn failed_tasks(endpoint: String, error: String) -> TaskFactsDiscovery {
    TaskFactsDiscovery {
        measured: false,
        ok: false,
        source: "cogneva_event".into(),
        endpoint,
        error: Some(error),
        ..Default::default()
    }
}

/// Perform one discovery pass. Never returns an error for a failed component:
/// the failure is recorded in the report so the status file and health face
/// can show *which* reading is missing.
pub async fn discover_once(
    source_dir: &Path,
    server: &str,
    node: &str,
    kubeconfig_ok: bool,
) -> DiscoveryReport {
    let observed_at = Utc::now();
    let mut errors = Vec::new();
    let namespace = match std::fs::read_to_string(source_dir.join(NAMESPACE_FILE)) {
        Ok(text) if !text.trim().is_empty() => text.trim().to_string(),
        _ => {
            errors.push("discovery: service account namespace is unreadable".to_string());
            String::new()
        }
    };
    let task_base = task_api_base(&namespace);
    let event_facts_url = format!("{task_base}{EVENTS_FACTS_PATH}");
    let token = match std::fs::read_to_string(source_dir.join(TOKEN_FILE)) {
        Ok(text) => text.trim().to_string(),
        Err(error) => {
            errors.push(format!(
                "kubernetes: service account token unreadable: {error}"
            ));
            String::new()
        }
    };
    let ca = match std::fs::read(source_dir.join(CA_FILE)) {
        Ok(bytes) => bytes,
        Err(error) => {
            errors.push(format!(
                "kubernetes: service account CA unreadable: {error}"
            ));
            Vec::new()
        }
    };
    if token.is_empty() && errors.iter().all(|e| !e.contains("token unreadable")) {
        errors.push("kubernetes: service account token is empty".to_string());
    }
    if ca.is_empty() && errors.iter().all(|e| !e.contains("CA unreadable")) {
        errors.push("kubernetes: service account CA is empty".to_string());
    }
    if !token.is_empty() && !ca.is_empty() {
        match kube_client(&ca) {
            Ok(client) => {
                let ns = &namespace;
                let base = server.trim_end_matches('/');
                let services_url = format!("{base}/api/v1/namespaces/{ns}/services");
                let endpoints_url = format!("{base}/api/v1/namespaces/{ns}/endpoints");
                let slices_url =
                    format!("{base}/apis/discovery.k8s.io/v1/namespaces/{ns}/endpointslices");
                let pods_url = format!("{base}/api/v1/{}", patroni_pods_path(ns));
                let (services, endpoints, slices, pods) = tokio::join!(
                    fetch_json(&client, &services_url, Some(&token)),
                    fetch_json(&client, &endpoints_url, Some(&token)),
                    fetch_json(&client, &slices_url, Some(&token)),
                    fetch_json(&client, &pods_url, Some(&token)),
                );
                let mut kube_errors = Vec::new();
                let service_facts =
                    parse_list(services, &mut kube_errors, "services", parse_services);
                let endpoint_facts =
                    parse_list(endpoints, &mut kube_errors, "endpoints", parse_endpoints);
                let slice_facts = parse_list(
                    slices,
                    &mut kube_errors,
                    "endpointslices",
                    parse_endpoint_slices,
                );
                let pod_facts = parse_list(pods, &mut kube_errors, "pods", parse_pods);
                let kubernetes = KubernetesDiscovery {
                    measured: kube_errors.is_empty(),
                    ok: kube_errors.is_empty(),
                    services: service_facts.len(),
                    endpoints: endpoint_facts.len(),
                    endpoint_slices: slice_facts.len(),
                    pods: pod_facts.len(),
                    error: (!kube_errors.is_empty()).then(|| kube_errors.join("; ")),
                };
                errors.extend(kube_errors.iter().map(|e| format!("kubernetes: {e}")));
                let mut all_endpoints = endpoint_facts;
                all_endpoints.extend(slice_facts);
                let postgres = summarize_postgres(
                    &service_facts,
                    &all_endpoints,
                    &pod_facts,
                    kubernetes.measured,
                );
                let tasks = match fetch_json(&client, &event_facts_url, None).await {
                    Ok(value) => {
                        match serde_json::from_value::<cog_core::EventStreamFacts>(value) {
                            Ok(facts) => TaskFactsDiscovery {
                                measured: true,
                                ok: true,
                                source: "cogneva_event".into(),
                                endpoint: event_facts_url.clone(),
                                error: None,
                                generated_at: Some(facts.generated_at),
                                window_seconds: Some(facts.window_seconds),
                                latest_event_at: facts.latest_event_at,
                                latest_task_event_at: facts.latest_task_event_at,
                                recent_by_kind: facts.recent_by_kind,
                                recent_task_by_kind: facts.recent_task_by_kind,
                                latest_task_events: facts.latest_task_events,
                            },
                            Err(error) => failed_tasks(
                                event_facts_url.clone(),
                                format!("decode event facts: {error}"),
                            ),
                        }
                    }
                    Err(error) => failed_tasks(event_facts_url.clone(), error),
                };
                if let Some(error) = &postgres.error {
                    errors.push(format!("postgres: {error}"));
                }
                if let Some(error) = &tasks.error {
                    errors.push(format!("tasks: {error}"));
                }
                let ready = kubeconfig_ok && kubernetes.ok && postgres.ok;
                let complete = ready && tasks.ok;
                return DiscoveryReport {
                    observed_at,
                    node: node.to_string(),
                    namespace,
                    api_server: server.to_string(),
                    kubeconfig: format!("{}/{}", host_dir(), crate::node_access::KUBECONFIG_FILE),
                    kubeconfig_ok,
                    ready,
                    complete,
                    kubernetes,
                    postgres,
                    tasks,
                    qos: QosDiscovery::default(),
                    errors,
                };
            }
            Err(error) => errors.push(format!("kubernetes: {error}")),
        }
    } else {
        errors.push("kubernetes: token/CA unavailable".to_string());
    }

    let kubernetes = KubernetesDiscovery {
        measured: false,
        ok: false,
        ..Default::default()
    };
    let postgres = PostgresDiscovery {
        measured: false,
        ok: false,
        error: Some("kubernetes client unavailable".into()),
        ..Default::default()
    };
    let tasks = failed_tasks(
        event_facts_url,
        "discovery skipped because the in-cluster client is unavailable".into(),
    );
    errors.push("tasks: discovery skipped".to_string());
    DiscoveryReport {
        observed_at,
        node: node.to_string(),
        namespace,
        api_server: server.to_string(),
        kubeconfig: format!("{}/{}", host_dir(), crate::node_access::KUBECONFIG_FILE),
        kubeconfig_ok,
        ready: false,
        complete: false,
        kubernetes,
        postgres,
        tasks,
        qos: QosDiscovery::default(),
        errors,
    }
}

fn parse_list<T>(
    result: std::result::Result<Value, String>,
    errors: &mut Vec<String>,
    name: &str,
    parser: fn(&Value) -> Vec<T>,
) -> Vec<T> {
    match result {
        Ok(value) => parser(&value),
        Err(error) => {
            errors.push(format!("{name}: {error}"));
            Vec::new()
        }
    }
}

/// Publish the report beside the kubeconfig on the host. Written atomically
/// because the host reads it while the daemon rewrites it every cycle.
pub fn write_status(target_dir: &Path, report: &DiscoveryReport) -> Result<()> {
    if !target_dir.is_dir() {
        std::fs::create_dir_all(target_dir)
            .with_context(|| format!("create {}", target_dir.display()))?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(target_dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let body = serde_json::to_vec_pretty(report).context("serialize node-access status")?;
    let path = target_dir.join(STATUS_FILE);
    write_bytes(&path, &body, Durability::SameKernel)
        .map_err(|e| anyhow::anyhow!("write {}: {e}", path.display()))?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    Ok(())
}

/// Series names for the local self-check.
pub const NODE_ACCESS_READY_METRIC: &str = "node_access_ready";
pub const NODE_ACCESS_COMPLETE_METRIC: &str = "node_access_complete";
pub const NODE_ACCESS_COMPONENT_OK_METRIC: &str = "node_access_component_ok";
pub const NODE_ACCESS_ERRORS_METRIC: &str = "node_access_errors";

/// Prometheus text for the local self-check.
pub fn metrics_text(snapshot: &HealthSnapshot) -> String {
    let flag = |value: bool| if value { 1 } else { 0 };
    format!(
        "# HELP {ready} Whether kubeconfig, cluster and PostgreSQL discovery are usable.\n\
         # TYPE {ready} gauge\n\
         {ready} {}\n\
         # HELP {complete} Whether the event-stream task facts read also succeeded.\n\
         # TYPE {complete} gauge\n\
         {complete} {}\n\
         # HELP {ok} Per-component discovery verdict.\n\
         # TYPE {ok} gauge\n\
         {ok}{{component=\"kubeconfig\"}} {}\n\
         {ok}{{component=\"kubernetes\"}} {}\n\
         {ok}{{component=\"postgres\"}} {}\n\
         {ok}{{component=\"tasks\"}} {}\n\
         {ok}{{component=\"qos\"}} {}\n\
         # HELP {errors} Number of errors recorded in the last pass.\n\
         # TYPE {errors} gauge\n\
         {errors} {}\n",
        flag(snapshot.ready),
        flag(snapshot.complete),
        flag(snapshot.kubeconfig_ok),
        flag(snapshot.kubernetes_ok),
        flag(snapshot.postgres_ok),
        flag(snapshot.tasks_ok),
        flag(snapshot.qos_ok),
        snapshot.errors.len(),
        ready = NODE_ACCESS_READY_METRIC,
        complete = NODE_ACCESS_COMPLETE_METRIC,
        ok = NODE_ACCESS_COMPONENT_OK_METRIC,
        errors = NODE_ACCESS_ERRORS_METRIC,
    )
}

pub(crate) async fn health_live() -> &'static str {
    "ok"
}

pub(crate) async fn health_ready(
    axum::extract::State(state): axum::extract::State<Arc<RwLock<HealthSnapshot>>>,
) -> axum::response::Response {
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    let snapshot = state.read().map(|guard| guard.clone()).unwrap_or_default();
    if snapshot.ready {
        (StatusCode::OK, "ok").into_response()
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            format!("not ready: {}", snapshot.errors.join("; ")),
        )
            .into_response()
    }
}

pub(crate) async fn health_metrics(
    axum::extract::State(state): axum::extract::State<Arc<RwLock<HealthSnapshot>>>,
) -> axum::response::Response {
    use axum::http::{header, StatusCode};
    use axum::response::IntoResponse;
    let snapshot = state.read().map(|guard| guard.clone()).unwrap_or_default();
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/plain; version=0.0.4")],
        metrics_text(&snapshot),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn services_fixture() -> Value {
        json!({
            "items": [
                {
                    "metadata": {"name": "postgres"},
                    "spec": {
                        "type": "ClusterIP",
                        "clusterIP": "10.43.0.10",
                        "selector": {"application": "patroni", "role": "primary"},
                        "ports": [{"port": 5432, "protocol": "TCP"}]
                    }
                },
                {
                    "metadata": {"name": "postgres-nodeport"},
                    "spec": {
                        "type": "NodePort",
                        "selector": {"application": "patroni", "role": "primary"},
                        "ports": [{"port": 5432, "protocol": "TCP"}]
                    }
                },
                {
                    "metadata": {"name": "cogneva"},
                    "spec": {
                        "type": "ClusterIP",
                        "clusterIP": "10.43.0.20",
                        "selector": {"app": "cogneva"},
                        "ports": [{"port": 8085, "protocol": "TCP"}]
                    }
                }
            ]
        })
    }

    fn endpoints_fixture() -> Value {
        json!({
            "items": [
                {
                    "metadata": {"name": "postgres"},
                    "subsets": [{
                        "addresses": [{"ip": "10.42.26.15", "targetRef": {"kind": "Pod", "name": "patroni-0"}}],
                        "ports": [{"port": 5432}]
                    }]
                },
                {
                    "metadata": {"name": "cogneva"},
                    "subsets": [{"addresses": [{"ip": "10.42.26.20"}], "ports": [{"port": 8085}]}]
                }
            ]
        })
    }

    fn pods_fixture() -> Value {
        json!({
            "items": [
                {
                    "metadata": {"name": "patroni-0", "labels": {"application": "patroni", "role": "primary"}},
                    "status": {"phase": "Running", "podIP": "10.42.26.15", "conditions": [{"type": "Ready", "status": "True"}]}
                },
                {
                    "metadata": {"name": "patroni-1", "labels": {"application": "patroni", "role": "replica"}},
                    "status": {"phase": "Running", "podIP": "10.42.26.16", "conditions": [{"type": "Ready", "status": "True"}]}
                }
            ]
        })
    }

    #[test]
    fn discovery_finds_the_postgres_primary_from_service_endpoints_and_patroni_pods() {
        let services = parse_services(&services_fixture());
        let endpoints = parse_endpoints(&endpoints_fixture());
        let pods = parse_pods(&pods_fixture());
        let pg = summarize_postgres(&services, &endpoints, &pods, true);
        assert!(pg.measured && pg.ok, "{pg:?}");
        assert_eq!(pg.primary.len(), 1);
        assert_eq!(pg.primary[0].address, "10.42.26.15");
        assert_eq!(pg.primary[0].port, 5432);
        assert_eq!(pg.primary[0].pod.as_deref(), Some("patroni-0"));
        assert_eq!(pg.primary[0].service.as_deref(), Some("postgres"));
        assert_eq!(pg.patroni_pods.len(), 2);
        assert!(pg.services.iter().any(|s| s.name == "postgres-nodeport"));
        assert!(!pg.services.iter().any(|s| s.name == "cogneva"));
    }

    #[test]
    fn discovery_falls_back_to_the_patroni_primary_pod_label_when_endpoints_are_empty() {
        let services = parse_services(&services_fixture());
        let pods = parse_pods(&pods_fixture());
        let pg = summarize_postgres(&services, &[], &pods, true);
        assert!(pg.ok, "{pg:?}");
        assert_eq!(pg.primary[0].source, "patroni-pod-label");
        assert_eq!(pg.primary[0].pod.as_deref(), Some("patroni-0"));
    }

    #[test]
    fn an_unmeasured_or_primaryless_cluster_is_not_ok_and_says_why() {
        let services = parse_services(&services_fixture());
        let missing = summarize_postgres(&services, &[], &[], false);
        assert!(!missing.measured && !missing.ok);
        assert!(missing.error.as_deref().unwrap().contains("incomplete"));
        let no_primary = summarize_postgres(&[], &[], &[], true);
        assert!(no_primary.measured && !no_primary.ok);
        assert!(no_primary
            .error
            .as_deref()
            .unwrap()
            .contains("PostgreSQL Service"));
    }

    #[test]
    fn endpoint_slices_are_read_as_a_second_source_for_the_same_primary() {
        let slices = json!({
            "items": [{
                "metadata": {"name": "postgres-abc", "labels": {"kubernetes.io/service-name": "postgres"}},
                "ports": [{"port": 5432}],
                "endpoints": [{"addresses": ["10.42.26.15"], "conditions": {"ready": true}}]
            }]
        });
        let parsed = parse_endpoint_slices(&slices);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].service, "postgres");
        assert_eq!(parsed[0].ready_addresses, vec!["10.42.26.15"]);
    }

    #[test]
    fn status_file_keeps_unmeasured_and_ready_verdicts_distinct() {
        let scratch = cog_test_support::ScratchDir::new("node-access-status");
        let target = scratch.path().join("node-access");
        let report = DiscoveryReport {
            observed_at: Utc::now(),
            node: "node-a".into(),
            namespace: "cogneva".into(),
            api_server: "https://10.43.0.1:443".into(),
            kubeconfig: "/etc/cogneva/node-access/kubeconfig".into(),
            kubeconfig_ok: true,
            ready: false,
            complete: false,
            kubernetes: KubernetesDiscovery {
                measured: true,
                ok: true,
                services: 3,
                ..Default::default()
            },
            postgres: PostgresDiscovery {
                measured: true,
                ok: false,
                error: Some("no primary".into()),
                ..Default::default()
            },
            tasks: TaskFactsDiscovery {
                measured: false,
                ok: false,
                source: "cogneva_event".into(),
                endpoint: "http://cogneva:8085/api/v1/events/facts".into(),
                error: Some("HTTP 503".into()),
                ..Default::default()
            },
            qos: QosDiscovery {
                measured: true,
                ok: false,
                changed: false,
                restarted: false,
                error: Some("foreign drop-in".into()),
            },
            errors: vec![
                "postgres: no primary".into(),
                "tasks: HTTP 503".into(),
                "qos: foreign drop-in".into(),
            ],
        };
        write_status(&target, &report).unwrap();
        let path = target.join(STATUS_FILE);
        let parsed: DiscoveryReport =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(parsed, report);
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(
                &std::fs::metadata(&path).unwrap().permissions()
            ) & 0o777,
            0o600
        );
        let metrics = metrics_text(&HealthSnapshot::from(&report));
        assert!(metrics.contains("node_access_ready 0"));
        assert!(metrics.contains("node_access_component_ok{component=\"tasks\"} 0"));
        assert!(metrics.contains("node_access_component_ok{component=\"qos\"} 0"));
        assert!(metrics.contains("node_access_errors 3"));
    }

    #[test]
    fn a_ready_report_flags_every_component_in_metrics() {
        let snapshot = HealthSnapshot {
            ready: true,
            complete: true,
            kubeconfig_ok: true,
            kubernetes_ok: true,
            postgres_ok: true,
            tasks_ok: true,
            qos_ok: true,
            errors: Vec::new(),
        };
        let text = metrics_text(&snapshot);
        assert!(text.contains("node_access_ready 1"));
        for component in ["kubeconfig", "kubernetes", "postgres", "tasks", "qos"] {
            assert!(text.contains(&format!(
                "node_access_component_ok{{component=\"{component}\"}} 1"
            )));
        }
    }

    #[test]
    fn the_pods_read_asks_only_for_patroni_pods() {
        let path = patroni_pods_path("delivery-ns");
        assert_eq!(
            path,
            "namespaces/delivery-ns/pods?labelSelector=application%3Dpatroni"
        );
    }

    #[test]
    fn the_task_api_base_is_the_gateway_internal_service_in_this_namespace() {
        let base = task_api_base("delivery-ns");
        assert!(base.starts_with(&format!("http://cogneva.delivery-ns.{CLUSTER_DOMAIN}:")));
        assert!(!base.contains(".svc.svc."));
        assert!(base.ends_with(&format!(
            ":{}",
            crate::render::services::GATEWAY_INTERNAL_PORT
        )));
    }
}
