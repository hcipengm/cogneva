//! The Services of the application workloads and the audited LLM endpoint (A45).
//!
//! Shapes match the chart render per profile. The only profile difference is the
//! multi-site `cogneva-edge` Service; the edge has no deployment outside the
//! multi-site profile, so a Service for it would select nothing.
//!
//! Ports are fixed protocol conventions named once here; the object labels carry
//! the crate version from the package metadata rather than a literal copied from
//! a render.

use super::{Inputs, Profile};
use cog_core::topology::{
    COMPONENT_EVOLUTION, COMPONENT_GATEWAY, COMPONENT_SECURITY_GATEWAY, EVOLUTION, LABEL_COMPONENT,
    LABEL_NAME, SECURITY_GATEWAY,
};
use serde_json::{json, Map, Value};

// cap: fixed — the gateway HTTP port the Service, the probes and every HTTP client name.
// keep: 删掉后 Service 端口与 Pod 容器端口各写一份；由「Service 的 targetPort 是容器端口名」兜住
pub(crate) const GATEWAY_HTTP_PORT: u16 = 8080;
// cap: fixed — the gateway webhook port the internal NetworkPolicy and the webhook Service name.
// keep: 删掉后 webhook 入口改名只改一处；由「Service 的 targetPort 是容器端口名」兜住
pub(crate) const GATEWAY_WEBHOOK_PORT: u16 = 9091;
// cap: fixed — the gateway internal face: zero-credential archive reads and writes.
// keep: 删掉后工具归档调用打不到主应用；由「与容器端口名 internal 同名」兜住
pub(crate) const GATEWAY_INTERNAL_PORT: u16 = 8085;
// cap: fixed — the edge HTTP port: same role as the gateway's http port on the worker edge.
// keep: 删掉后边缘 Service 端口与容器端口漂开；由「与容器端口名 http 同名」兜住
pub(crate) const EDGE_HTTP_PORT: u16 = 8080;
// cap: fixed — the evolution HTTP port the worker's own health and API face listens on.
// keep: 删掉后进化 Service 与容器端口漂开；由「与容器端口名 http 同名」兜住
pub(crate) const EVOLUTION_HTTP_PORT: u16 = 8080;
// cap: fixed — the security gateway egress-proxy port every sandboxed caller dials.
// keep: 删掉后安全网关代理口与 Policy 的放行口漂开；由「与容器端口名 egress-proxy 同名」兜住
pub(crate) const SECURITY_EGRESS_PROXY_PORT: u16 = 8080;
// cap: fixed — the security gateway llm-proxy (passthrough) port the deployer and evolution dial.
// keep: 删掉后两腿门的 CI 复问打到不存在的端口；由「与容器端口名 llm-proxy 同名」兜住
pub(crate) const SECURITY_LLM_PROXY_PORT: u16 = 8081;
// cap: fixed — the security gateway metrics port scraped from the monitoring namespace.
// keep: 删掉后监控抓不到安全网关；由「与容器端口名 metrics 同名」兜住
pub(crate) const SECURITY_METRICS_PORT: u16 = 9090;
// cap: fixed — the audited LLM channel port used only by the sandbox executor's document bodies.
// keep: 删掉后审计通道没有可达名字；由「与容器端口名 audited-llm 同名」兜住
pub(crate) const SECURITY_AUDITED_LLM_PORT: u16 = 8083;

const MANAGED_BY: &str = "Helm";
const INSTANCE: &str = "cogneva";

fn labels(component: &str) -> Value {
    let mut m = Map::new();
    m.insert(LABEL_NAME.to_string(), Value::String("cogneva".into()));
    m.insert(
        "app.kubernetes.io/instance".to_string(),
        Value::String(INSTANCE.into()),
    );
    m.insert(
        "app.kubernetes.io/managed-by".to_string(),
        Value::String(MANAGED_BY.into()),
    );
    m.insert(
        "app.kubernetes.io/version".to_string(),
        Value::String(env!("CARGO_PKG_VERSION").into()),
    );
    m.insert(LABEL_COMPONENT.to_string(), Value::String(component.into()));
    Value::Object(m)
}

fn port(name: &str, port: u16) -> Value {
    json!({
        "name": name,
        "port": port,
        "targetPort": name,
        "protocol": "TCP",
    })
}

fn selector_map(name: &str, component: &str) -> Value {
    let mut m = Map::new();
    m.insert(LABEL_NAME.to_string(), Value::String(name.into()));
    m.insert(LABEL_COMPONENT.to_string(), Value::String(component.into()));
    Value::Object(m)
}

fn service(
    namespace: &str,
    name: &str,
    component: &str,
    selector_name: &str,
    selector_component: &str,
    ports: Vec<Value>,
) -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "Service",
        "metadata": {
            "name": name,
            "namespace": namespace,
            "labels": labels(component),
        },
        "spec": {
            "type": "ClusterIP",
            "selector": selector_map(selector_name, selector_component),
            "ports": ports,
        }
    })
}

/// Every Service the delivery owns for the application workloads, in the order
/// the chart emitted them: gateway, edge (multi only), evolution, security
/// gateway and its audited channel.
pub fn render(inputs: &Inputs) -> Vec<Value> {
    let ns = inputs.namespace.as_str();
    let mut out = vec![service(
        ns,
        "cogneva",
        COMPONENT_GATEWAY,
        "cogneva",
        COMPONENT_GATEWAY,
        vec![
            port("http", GATEWAY_HTTP_PORT),
            port("webhook", GATEWAY_WEBHOOK_PORT),
            port("internal", GATEWAY_INTERNAL_PORT),
        ],
    )];
    if inputs.profile == Profile::Multi {
        out.push(service(
            ns,
            "cogneva-edge",
            "edge",
            "cogneva",
            "edge",
            vec![port("http", EDGE_HTTP_PORT)],
        ));
    }
    out.push(service(
        ns,
        EVOLUTION,
        COMPONENT_EVOLUTION,
        EVOLUTION,
        COMPONENT_EVOLUTION,
        vec![port("http", EVOLUTION_HTTP_PORT)],
    ));
    out.push(service(
        ns,
        SECURITY_GATEWAY,
        COMPONENT_SECURITY_GATEWAY,
        "cogneva",
        COMPONENT_SECURITY_GATEWAY,
        vec![
            port("egress-proxy", SECURITY_EGRESS_PROXY_PORT),
            port("llm-proxy", SECURITY_LLM_PROXY_PORT),
            port("metrics", SECURITY_METRICS_PORT),
        ],
    ));
    out.push(service(
        ns,
        "cogneva-security-gateway-audited",
        COMPONENT_SECURITY_GATEWAY,
        "cogneva",
        COMPONENT_SECURITY_GATEWAY,
        vec![port("audited-llm", SECURITY_AUDITED_LLM_PORT)],
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::super::{fixture_limit_range, Inputs, Profile};
    use super::*;

    fn inputs(profile: Profile) -> Inputs {
        Inputs {
            namespace: "delivery-ns".into(),
            profile,
            ready_servers: 2,
            image: "registry.example.invalid/cogneva:main-abc123".into(),
            secrets_create: false,
            gateway_max_replicas: 1,
            security_gateway_max_replicas: 1,
            limit_range: fixture_limit_range(),
            workload_resources: crate::render::fixture_workload_resources(),
            topology: Default::default(),
            config: crate::render::fixture_config(),
        }
    }

    fn by_name<'a>(docs: &'a [Value], name: &str) -> &'a Value {
        docs.iter()
            .find(|d| d["metadata"]["name"] == name)
            .unwrap_or_else(|| panic!("no Service/{name}"))
    }

    #[test]
    fn the_front_services_exist_per_profile_and_only_multi_has_the_edge() {
        for profile in [Profile::Single, Profile::Multi, Profile::Standard] {
            let docs = render(&inputs(profile));
            for name in [
                "cogneva",
                "cogneva-evolution",
                "cogneva-security-gateway",
                "cogneva-security-gateway-audited",
            ] {
                let svc = by_name(&docs, name);
                assert_eq!(svc["metadata"]["namespace"], "delivery-ns");
                assert_eq!(svc["spec"]["type"], "ClusterIP");
            }
            let has_edge = docs.iter().any(|d| d["metadata"]["name"] == "cogneva-edge");
            assert_eq!(
                has_edge,
                profile == Profile::Multi,
                "the edge Service exists exactly in the multi-site profile"
            );
        }
    }

    #[test]
    fn the_gateway_service_carries_its_three_ports_and_selector() {
        let docs = render(&inputs(Profile::Single));
        let svc = by_name(&docs, "cogneva");
        assert_eq!(
            svc["spec"]["selector"],
            json!({"app.kubernetes.io/name": "cogneva", "app.kubernetes.io/component": "gateway"})
        );
        let ports: Vec<(&str, u64)> = svc["spec"]["ports"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (p["name"].as_str().unwrap(), p["port"].as_u64().unwrap()))
            .collect();
        assert_eq!(
            ports,
            vec![("http", 8080), ("webhook", 9091), ("internal", 8085)]
        );
    }

    #[test]
    fn the_security_gateway_services_split_proxy_and_audited_ports() {
        let docs = render(&inputs(Profile::Standard));
        let proxy = by_name(&docs, "cogneva-security-gateway");
        let names: Vec<&str> = proxy["spec"]["ports"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["egress-proxy", "llm-proxy", "metrics"]);
        let audited = by_name(&docs, "cogneva-security-gateway-audited");
        assert_eq!(audited["spec"]["ports"][0]["name"], "audited-llm");
        assert_eq!(audited["spec"]["ports"][0]["port"], 8083);
        assert_eq!(
            audited["spec"]["selector"],
            json!({"app.kubernetes.io/name": "cogneva", "app.kubernetes.io/component": "security-gateway"})
        );
    }
}
