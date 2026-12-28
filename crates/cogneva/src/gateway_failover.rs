//! Route the request-face Service to the worker-site edge replica when the
//! server-site gateway has no ready Pod.
//!
//! The gateway's local-path data volume pins its Pods to one server node. If
//! that node fails, the gateway Deployment cannot schedule a replacement, and
//! the request face has no endpoints. The edge replica is stateless (emptyDir
//! data), runs on the worker site, and already carries the same service
//! account/secrets wiring; this reconciler switches the `cogneva` Service
//! selector to the edge Pods while no primary Pod is ready, and switches it
//! back as soon as one is. The CronJob is scheduled on the worker site so it
//! keeps running when the failed node is a server node.
//!
//! The check reads Pod readiness directly rather than the Service's own
//! Endpoints: after switching the selector, the Service's endpoints are the
//! edge Pods, which would otherwise look healthy and flip the selector back
//! after one tick.

use std::collections::BTreeMap;
use std::env;

use cog_core::topology::{SERVICE_ACCOUNT_DIR, SERVICE_HOST_ENV, SERVICE_PORT_ENV};
use serde_json::{json, Value};

pub const SERVICE_NAME: &str = cog_core::topology::WORKLOAD_NAME;
pub const PRIMARY_COMPONENT: &str = "gateway";
pub const EDGE_COMPONENT: &str = "edge";
const NAME_LABEL: &str = cog_core::topology::LABEL_NAME;
const COMPONENT_LABEL: &str = cog_core::topology::LABEL_COMPONENT;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestRoute {
    Primary,
    Edge,
}

/// Which route can answer right now. `None` means neither side has a ready
/// Pod, so the selector is left alone rather than pointing at nothing.
pub fn desired_route(primary_ready: bool, edge_ready: bool) -> Option<RequestRoute> {
    if primary_ready {
        Some(RequestRoute::Primary)
    } else if edge_ready {
        Some(RequestRoute::Edge)
    } else {
        None
    }
}

/// The Service selector for a route. Both keys are always present, so a merge
/// patch replaces the component value without leaving the previous one behind.
pub fn selector_for(route: RequestRoute) -> BTreeMap<&'static str, &'static str> {
    let component = match route {
        RequestRoute::Primary => PRIMARY_COMPONENT,
        RequestRoute::Edge => EDGE_COMPONENT,
    };
    BTreeMap::from([(NAME_LABEL, SERVICE_NAME), (COMPONENT_LABEL, component)])
}

fn pod_is_ready(pod: &Value) -> bool {
    if pod.pointer("/metadata/deletionTimestamp").is_some() {
        return false;
    }
    pod.pointer("/status/conditions")
        .and_then(Value::as_array)
        .is_some_and(|conditions| {
            conditions.iter().any(|condition| {
                condition.get("type").and_then(Value::as_str) == Some("Ready")
                    && condition.get("status").and_then(Value::as_str) == Some("True")
            })
        })
}

fn node_is_ready(node: &Value) -> bool {
    node.pointer("/status/conditions")
        .and_then(Value::as_array)
        .is_some_and(|conditions| {
            conditions.iter().any(|condition| {
                condition.get("type").and_then(Value::as_str) == Some("Ready")
                    && condition.get("status").and_then(Value::as_str) == Some("True")
            })
        })
}

fn ready_node_names(nodes: &Value) -> std::collections::BTreeSet<String> {
    nodes
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|node| node_is_ready(node))
        .filter_map(|node| {
            node.pointer("/metadata/name")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect()
}

/// Count the ready Pods of one component on Ready nodes in the rendered Pod
/// list. A Pod whose kubelet stopped posting keeps its last Ready=True
/// condition; the node's own Ready condition is what says it is actually gone.
pub fn ready_pods(pods: &Value, nodes: &Value, component: &str) -> usize {
    let ready_nodes = ready_node_names(nodes);
    pods.get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|pod| {
            pod.pointer("/metadata/labels").is_some_and(|labels| {
                labels.get(NAME_LABEL).and_then(Value::as_str) == Some(SERVICE_NAME)
                    && labels.get(COMPONENT_LABEL).and_then(Value::as_str) == Some(component)
            })
        })
        .filter(|pod| {
            pod.pointer("/spec/nodeName")
                .and_then(Value::as_str)
                .is_some_and(|node| ready_nodes.contains(node))
        })
        .filter(|pod| pod_is_ready(pod))
        .count()
}

/// Whether the live Service selector differs from the desired one.
pub fn selector_needs_patch(current: Option<&Value>, desired: &BTreeMap<&str, &str>) -> bool {
    let Some(Value::Object(map)) = current else {
        return true;
    };
    map.len() != desired.len()
        || desired
            .iter()
            .any(|(key, value)| map.get(*key).and_then(Value::as_str) != Some(*value))
}

fn api_base() -> String {
    let host = env::var(SERVICE_HOST_ENV)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "kubernetes.default.svc".into());
    let port = env::var(SERVICE_PORT_ENV)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "443".into());
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host
    };
    format!("https://{host}:{port}")
}

fn namespace() -> String {
    std::fs::read_to_string(cog_core::topology::SERVICE_ACCOUNT_NAMESPACE_FILE)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(cog_core::topology::namespace)
}

pub async fn reconcile_from_env() -> Result<(), String> {
    let ns = namespace();
    let token = std::fs::read_to_string(cog_core::topology::SERVICE_ACCOUNT_TOKEN_FILE)
        .map_err(|e| format!("cannot read service account token: {e}"))?;
    let ca = std::fs::read(format!("{SERVICE_ACCOUNT_DIR}/ca.crt"))
        .map_err(|e| format!("cannot read service account CA: {e}"))?;
    let http_config = cog_net::HttpClientConfig::load().map_err(|e| e.to_string())?;
    let client = cog_net::build_client_with_root_certificate(&http_config, &ca)
        .map_err(|e| e.to_string())?;
    let base = api_base();

    let pods_url =
        format!("{base}/api/v1/namespaces/{ns}/pods?labelSelector={NAME_LABEL}%3D{SERVICE_NAME}");
    let response = client
        .get(&pods_url)
        .bearer_auth(token.trim())
        .send()
        .await
        .map_err(|e| format!("list pods: {e}"))?;
    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.map_err(|e| {
            format!("list pods failed: {status}; could not read response body: {e}")
        })?;
        return Err(format!("list pods failed: {status} {body}"));
    }
    let pods: Value = response
        .json()
        .await
        .map_err(|e| format!("decode pod list: {e}"))?;
    let nodes_url = format!("{base}/api/v1/nodes");
    let response = client
        .get(&nodes_url)
        .bearer_auth(token.trim())
        .send()
        .await
        .map_err(|e| format!("list nodes: {e}"))?;
    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.map_err(|e| {
            format!("list nodes failed: {status}; could not read response body: {e}")
        })?;
        return Err(format!("list nodes failed: {status} {body}"));
    }
    let nodes: Value = response
        .json()
        .await
        .map_err(|e| format!("decode node list: {e}"))?;
    let primary = ready_pods(&pods, &nodes, PRIMARY_COMPONENT);
    let edge = ready_pods(&pods, &nodes, EDGE_COMPONENT);
    let Some(route) = desired_route(primary > 0, edge > 0) else {
        tracing::warn!(
            primary_ready = primary,
            edge_ready = edge,
            "gateway failover: neither the primary gateway nor the edge replica has a ready pod; selector left unchanged"
        );
        return Ok(());
    };
    let desired = selector_for(route);

    let service_url = format!("{base}/api/v1/namespaces/{ns}/services/{SERVICE_NAME}");
    let response = client
        .get(&service_url)
        .bearer_auth(token.trim())
        .send()
        .await
        .map_err(|e| format!("get service: {e}"))?;
    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.map_err(|e| {
            format!("get service failed: {status}; could not read response body: {e}")
        })?;
        return Err(format!("get service failed: {status} {body}"));
    }
    let service: Value = response
        .json()
        .await
        .map_err(|e| format!("decode service: {e}"))?;
    let current = service.pointer("/spec/selector");
    if !selector_needs_patch(current, &desired) {
        return Ok(());
    }
    let selector: serde_json::Map<String, Value> = desired
        .iter()
        .map(|(key, value)| ((*key).to_string(), Value::String((*value).to_string())))
        .collect();
    let response = client
        .patch(&service_url)
        .bearer_auth(token.trim())
        .header("content-type", "application/merge-patch+json")
        .json(&json!({"spec": {"selector": Value::Object(selector)}}))
        .send()
        .await
        .map_err(|e| format!("patch service: {e}"))?;
    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.map_err(|e| {
            format!("patch service failed: {status}; could not read response body: {e}")
        })?;
        return Err(format!("patch service failed: {status} {body}"));
    }
    tracing::info!(
        route = ?route,
        primary_ready = primary,
        edge_ready = edge,
        "gateway failover: switched the request-face Service selector"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pod(component: &str, ready: bool, deleting: bool) -> Value {
        let mut p = json!({
            "metadata": {
                "labels": {
                    NAME_LABEL: SERVICE_NAME,
                    COMPONENT_LABEL: component,
                }
            },
            "spec": {"nodeName": "node1"},
            "status": {
                "conditions": [{"type": "Ready", "status": if ready { "True" } else { "False" }}]
            }
        });
        if deleting {
            p["metadata"]["deletionTimestamp"] = json!("2026-12-28T00:00:00Z");
        }
        p
    }

    #[test]
    fn the_route_prefers_the_primary_and_falls_back_only_when_it_is_unready() {
        assert_eq!(desired_route(true, true), Some(RequestRoute::Primary));
        assert_eq!(desired_route(true, false), Some(RequestRoute::Primary));
        assert_eq!(desired_route(false, true), Some(RequestRoute::Edge));
        assert_eq!(desired_route(false, false), None);
    }

    #[test]
    fn ready_pods_count_only_running_ready_pods_of_the_component() {
        let ready_nodes = json!({"items": [{
            "metadata": {"name": "node1"},
            "status": {"conditions": [{"type": "Ready", "status": "True"}]}
        }]});
        let pods = json!({"items": [
            pod(PRIMARY_COMPONENT, true, false),
            pod(PRIMARY_COMPONENT, false, false),
            pod(PRIMARY_COMPONENT, true, true),
            pod(EDGE_COMPONENT, true, false),
            pod("other", true, false),
        ]});
        assert_eq!(ready_pods(&pods, &ready_nodes, PRIMARY_COMPONENT), 1);
        assert_eq!(ready_pods(&pods, &ready_nodes, EDGE_COMPONENT), 1);
        let dead_node = json!({"items": [{
            "metadata": {"name": "node1"},
            "status": {"conditions": [{"type": "Ready", "status": "Unknown"}]}
        }]});
        assert_eq!(
            ready_pods(&pods, &dead_node, PRIMARY_COMPONENT),
            0,
            "a stale Pod Ready=True on a NotReady node is not a serving endpoint"
        );
    }

    #[test]
    fn selector_needs_patch_compares_the_whole_selector() {
        let primary = selector_for(RequestRoute::Primary);
        let edge = selector_for(RequestRoute::Edge);
        let current = json!({
            NAME_LABEL: SERVICE_NAME,
            COMPONENT_LABEL: PRIMARY_COMPONENT,
        });
        assert!(!selector_needs_patch(Some(&current), &primary));
        assert!(selector_needs_patch(Some(&current), &edge));
        let mut with_extra = current.clone();
        with_extra["extra"] = json!("x");
        assert!(selector_needs_patch(Some(&with_extra), &primary));
        assert!(selector_needs_patch(None, &primary));
    }
}
