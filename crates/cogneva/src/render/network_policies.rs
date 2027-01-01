//! The sandbox network isolation policies (A45), ported from the chart render.
//!
//! The policies decide which egress and ingress the sandboxes may use; their
//! ports are the protocol conventions of the services they name, declared once
//! as fixed constants so the census can read every one of them. One rule is
//! profile-conditional: the evolution's egress to the claim-store walker exists
//! only where the claim-store is delivered (single and multi-site; the standard
//! profile disables it, and a rule selecting a daemonset that is not there
//! would allow nothing while reading like an open door).

use super::seaweedfs::S3_PORT;
use super::services::{
    GATEWAY_HTTP_PORT, GATEWAY_INTERNAL_PORT, GATEWAY_WEBHOOK_PORT, SECURITY_AUDITED_LLM_PORT,
    SECURITY_EGRESS_PROXY_PORT, SECURITY_LLM_PROXY_PORT, SECURITY_METRICS_PORT,
};
use super::{Inputs, Profile};
use cog_core::topology::{
    COMPONENT_EVOLUTION, COMPONENT_GATEWAY, COMPONENT_SANDBOX_EXECUTOR, COMPONENT_SECURITY_GATEWAY,
    EVOLUTION_DENY_EGRESS_POLICY, K8S_INSTANCE_LABEL, K8S_VERSION_LABEL, LABEL_COMPONENT,
    LABEL_NAME, MANAGED_BY_LABEL, SANDBOX_EGRESS_POLICY, SECURITY_GATEWAY, WORKLOAD_NAME,
};
use serde_json::{json, Map, Value};

// cap: fixed — the security gateway webhook port the NodePort callback lands on.
// keep: 删掉后集群外回调打不到网关；由「与容器端口名 webhook 同名」兜住
const SECURITY_WEBHOOK_PORT: u16 = 8082;
// cap: fixed — the PostgreSQL service port the data plane serves on.
// keep: 删掉后进化 Pod 的迁移连不上库；由「数据库服务端口」兜住
pub(crate) const POSTGRES_PORT: u16 = 5432;
// cap: fixed — MySQL protocol port the data plane policy has always allowed.
// keep: 删掉后旧数据面客户端被策略静默丢弃；由「数据面放行块」兜住
const MYSQL_PORT: u16 = 3306;
// cap: fixed — Redis protocol port the streams use.
// keep: 删掉后 Redis 流连接被丢弃；由「Redis 协议端口」兜住
const REDIS_PORT: u16 = 6379;
// cap: fixed — NATS client protocol port the message bus uses.
// keep: 删掉后总线连接被丢弃；由「NATS 客户端端口」兜住
pub(crate) const NATS_PORT: u16 = 4222;
// cap: fixed — Qdrant HTTP port the vector store serves on.
// keep: 删掉后向量库连接被丢弃；由「Qdrant HTTP 端口」兜住
pub(crate) const QDRANT_HTTP_PORT: u16 = 6333;
// cap: fixed — Qdrant gRPC port the evolution process's vector client dials.
// keep: 删掉后进化进程的 QdrantVectorBackend 起不来；由「与 QDRANT_URL 同一端口」兜住
pub(crate) const QDRANT_GRPC_PORT: u16 = 6334;
// cap: fixed — Meilisearch HTTP port the wiki search backend serves on.
// keep: 删掉后进化 Pod 的健康检查连不上；由「Meilisearch HTTP 端口」兜住
const MEILISEARCH_PORT: u16 = 7700;
// cap: fixed — the sandbox executor metrics/API port evolution dials.
// keep: 删掉后零凭证工具执行面连不上；由「沙箱执行器端口」兜住
const SANDBOX_EXECUTOR_PORT: u16 = 9090;
// cap: fixed — the in-cluster registry port publisher pushes overlays to.
// keep: 删掉后主线镜像推不上去；由「集群内 registry 端口」兜住
const CLUSTER_REGISTRY_PORT: u16 = 5000;
// cap: fixed — the registry volume-walker metrics sidecar port the capacity loop reads.
// keep: 删掉后卷走查读数永远量不到；由「走查边车端口」兜住
const CLUSTER_REGISTRY_WALKER_PORT: u16 = 9100;
// cap: fixed — the claim-store walker port the volume accounting reads.
// keep: 删掉后卷占用每拍读成 unmeasured；由「claim-store 走查端口」兜住
const CLAIM_STORE_PORT: u16 = 9100;
// cap: fixed — the SearXNG web-search backend port.
// keep: 删掉后 web_search 连不上检索后端；由「SearXNG HTTP 端口」兜住
pub(crate) const WEB_SEARCH_PORT: u16 = 8080;
// cap: fixed — the Crawl4AI render backend port web_fetch hands pages to.
// keep: 删掉后 web_fetch 拿不到渲染结果；由「Crawl4AI HTTP 端口」兜住
pub(crate) const WEB_FETCH_PORT: u16 = 11235;
// cap: fixed — Prometheus HTTP port in the monitoring namespace.
// keep: 删掉后 infra_watch 的 PromQL 查询超时；由「Prometheus HTTP 端口」兜住
const PROMETHEUS_PORT: u16 = 9090;
// cap: fixed — node-exporter hostNetwork metrics port read by the capacity loop
// for ephemeral-storage and network-counter readings.
// keep: 删掉后容量向量的节点文件系统与网络计数在进化进程里量不到；由「node-exporter 端口」兜住
const NODE_EXPORTER_PORT: u16 = 9100;
// cap: fixed — kubelet's secure port used by the capacity vector's cross-site
// TCP RTT probe; taken from the probe's own protocol convention so the policy
// and the probe cannot drift apart.
const NETWORK_PROBE_PORT: u16 = cog_reflection::capacity_vector::DEFAULT_NETWORK_PROBE_PORT;
// cap: fixed — Loki push port the in-process log shipper delivers to.
// keep: 删掉后日志推送被静默丢弃；由「Loki push 端口」兜住
pub(crate) const LOKI_PUSH_PORT: u16 = 3100;
// cap: fixed — HTTPS port: apiserver Service ClusterIP and external fetches.
// keep: 删掉后 apiserver 与上游拉取都被丢弃；由「HTTPS 协议端口」兜住
const HTTPS_PORT: u16 = 443;
// cap: fixed — kube-apiserver hostNetwork port behind the Service DNAT.
// keep: 删掉后部署器构建侧 kubectl 连不到 apiserver；由「apiserver 节点端口」兜住
const KUBE_APISERVER_PORT: u16 = 6443;
// cap: fixed — DNS port for both UDP and TCP cluster name resolution.
// keep: 删掉后 Pod 解析不了任何集群内名字；由「DNS 协议端口」兜住
const DNS_PORT: u16 = 53;
// cap: fixed — HTTP port for external fetches from the crawl backend.
// keep: 删掉后抓取外网 HTTP 页被丢弃；由「HTTP 协议端口」兜住
const HTTP_PORT: u16 = 80;

// cap: fixed — the cluster Service CIDR the k3s apiserver Service ClusterIP lives in (k3s default).
// keep: 删掉后 DNAT 前按 Service CIDR 匹配的 CNI 丢弃 apiserver 连接；由「两条 ipBlock 缺一不可」兜住
const SERVICE_CIDR: &str = "10.43.0.0/16";
const ANY_IPV4: &str = "0.0.0.0/0";
const ANY_IPV6: &str = "::/0";
const KUBE_SYSTEM: &str = "kube-system";
const MONITORING: &str = "monitoring";
const DNS_POD_SELECTOR_KEY: &str = "k8s-app";
const DNS_POD_SELECTOR_VALUE: &str = "kube-dns";
const NAMESPACE_NAME_KEY: &str = "kubernetes.io/metadata.name";

fn tcp(port: u16) -> Value {
    json!({"protocol": "TCP", "port": port})
}

fn udp(port: u16) -> Value {
    json!({"protocol": "UDP", "port": port})
}

fn pod_selector(labels: Value) -> Value {
    json!({"podSelector": {"matchLabels": labels}})
}

fn component(component: &str) -> Value {
    let mut m = Map::new();
    m.insert(LABEL_COMPONENT.to_string(), Value::String(component.into()));
    Value::Object(m)
}

fn name_is(name: &str) -> Value {
    let mut m = Map::new();
    m.insert(LABEL_NAME.to_string(), Value::String(name.into()));
    Value::Object(m)
}

fn name_component(name: &str, component: &str) -> Value {
    let mut m = Map::new();
    m.insert(LABEL_NAME.to_string(), Value::String(name.into()));
    m.insert(LABEL_COMPONENT.to_string(), Value::String(component.into()));
    Value::Object(m)
}

fn namespace_selector(ns: &str) -> Value {
    json!({"namespaceSelector": {"matchLabels": {NAMESPACE_NAME_KEY: ns}}})
}

fn dns_rule() -> Value {
    json!({
        "to": [{
            "namespaceSelector": {"matchLabels": {NAMESPACE_NAME_KEY: KUBE_SYSTEM}},
            "podSelector": {"matchLabels": {DNS_POD_SELECTOR_KEY: DNS_POD_SELECTOR_VALUE}},
        }],
        "ports": [udp(DNS_PORT), tcp(DNS_PORT)],
    })
}

fn apiserver_rule() -> Value {
    json!({
        "to": [
            {"ipBlock": {"cidr": SERVICE_CIDR}},
            {"ipBlock": {"cidr": ANY_IPV4}},
        ],
        "ports": [tcp(HTTPS_PORT), tcp(KUBE_APISERVER_PORT)],
    })
}

fn labels(component: &str) -> Value {
    let mut m = Map::new();
    m.insert(LABEL_NAME.to_string(), Value::String("cogneva".into()));
    m.insert(
        K8S_INSTANCE_LABEL.to_string(),
        Value::String("cogneva".into()),
    );
    m.insert(MANAGED_BY_LABEL.to_string(), Value::String("Helm".into()));
    m.insert(
        K8S_VERSION_LABEL.to_string(),
        Value::String(env!("CARGO_PKG_VERSION").into()),
    );
    m.insert(LABEL_COMPONENT.to_string(), Value::String(component.into()));
    Value::Object(m)
}

fn policy(
    namespace: &str,
    name: &str,
    component_name: &str,
    pod_selector: Value,
    policy_types: Vec<&str>,
    ingress: Option<Vec<Value>>,
    egress: Option<Vec<Value>>,
) -> Value {
    let mut spec = serde_json::Map::new();
    spec.insert("podSelector".into(), pod_selector);
    spec.insert("policyTypes".into(), json!(policy_types));
    if let Some(rules) = ingress {
        spec.insert("ingress".into(), json!(rules));
    }
    if let Some(rules) = egress {
        spec.insert("egress".into(), json!(rules));
    }
    json!({
        "apiVersion": "networking.k8s.io/v1",
        "kind": "NetworkPolicy",
        "metadata": {
            "name": name,
            "namespace": namespace,
            "labels": labels(component_name),
        },
        "spec": Value::Object(spec),
    })
}

fn evolution_deny_egress(namespace: &str, profile: Profile) -> Value {
    let mut egress = vec![
        json!({
            // The gateway is a Pod-network service; include the Service CIDR
            // because the hostNetwork evolution pod's egress can be matched
            // before the Service DNAT turns it into the gateway's pod address.
            "to": [
                pod_selector(component(COMPONENT_SECURITY_GATEWAY)),
                {"ipBlock": {"cidr": SERVICE_CIDR}},
            ],
            "ports": [tcp(SECURITY_EGRESS_PROXY_PORT), tcp(SECURITY_LLM_PROXY_PORT)],
        }),
        json!({
            "to": [{"podSelector": {}}],
            "ports": [
                tcp(POSTGRES_PORT), tcp(MYSQL_PORT), tcp(REDIS_PORT), tcp(NATS_PORT),
                tcp(QDRANT_HTTP_PORT), tcp(QDRANT_GRPC_PORT), tcp(MEILISEARCH_PORT),
                tcp(SANDBOX_EXECUTOR_PORT), tcp(GATEWAY_INTERNAL_PORT), tcp(CLUSTER_REGISTRY_PORT),
                tcp(CLUSTER_REGISTRY_WALKER_PORT), tcp(S3_PORT),
            ],
        }),
    ];
    if profile != Profile::Standard {
        egress.push(json!({
            "to": [pod_selector(component("claim-store"))],
            "ports": [tcp(CLAIM_STORE_PORT)],
        }));
    }
    egress.push(json!({
        "to": [pod_selector(name_is("searxng"))],
        "ports": [tcp(WEB_SEARCH_PORT)],
    }));
    egress.push(json!({
        "to": [pod_selector(name_is("crawl4ai"))],
        "ports": [tcp(WEB_FETCH_PORT)],
    }));
    egress.push(json!({
        "to": [namespace_selector(MONITORING)],
        "ports": [tcp(PROMETHEUS_PORT), tcp(LOKI_PUSH_PORT), tcp(NODE_EXPORTER_PORT)],
    }));
    egress.push(json!({
        "to": [{"ipBlock": {"cidr": ANY_IPV4}}],
        "ports": [tcp(NETWORK_PROBE_PORT)],
    }));
    egress.push(apiserver_rule());
    egress.push(dns_rule());
    policy(
        namespace,
        EVOLUTION_DENY_EGRESS_POLICY,
        "evolution",
        json!({"matchLabels": component(COMPONENT_EVOLUTION)}),
        vec!["Egress"],
        None,
        Some(egress),
    )
}

/// The seven sandbox isolation policies of the delivery.
pub fn render(inputs: &Inputs) -> Vec<Value> {
    let ns = inputs.namespace.as_str();
    vec![
        evolution_deny_egress(ns, inputs.profile),
        policy(
            ns,
            "cogneva-internal-ingress",
            "gateway",
            json!({"matchLabels": name_component(WORKLOAD_NAME, COMPONENT_GATEWAY)}),
            vec!["Ingress"],
            Some(vec![
                json!({"ports": [tcp(GATEWAY_HTTP_PORT), tcp(GATEWAY_WEBHOOK_PORT)]}),
                json!({
                    "from": [
                        pod_selector(component("evolution")),
                        pod_selector(name_is("cogneva")),
                    ],
                    "ports": [tcp(GATEWAY_INTERNAL_PORT)],
                }),
            ]),
            None,
        ),
        policy(
            ns,
            "cogneva-mainline-rollout-egress",
            "mainline-rollout",
            json!({"matchLabels": component("mainline-rollout")}),
            vec!["Egress"],
            None,
            Some(vec![
                apiserver_rule(),
                // The security gateway is a hostNetwork pod in this deployment,
                // so its Service DNAT target is a node address rather than a pod
                // CIDR address; the podSelector-only rule below was refused by
                // the policy before the first CI question reached the gateway.
                json!({
                    "to": [{"ipBlock": {"cidr": "0.0.0.0/0"}}],
                    "ports": [tcp(SECURITY_LLM_PROXY_PORT)],
                }),
                json!({
                    "to": [pod_selector(component(COMPONENT_SECURITY_GATEWAY))],
                    "ports": [tcp(SECURITY_LLM_PROXY_PORT)],
                }),
                dns_rule(),
            ]),
        ),
        policy(
            ns,
            SANDBOX_EGRESS_POLICY,
            COMPONENT_SANDBOX_EXECUTOR,
            json!({"matchLabels": component(COMPONENT_SANDBOX_EXECUTOR)}),
            vec!["Egress"],
            None,
            Some(vec![
                json!({
                    "to": [pod_selector(component(COMPONENT_SECURITY_GATEWAY))],
                    "ports": [tcp(SECURITY_AUDITED_LLM_PORT)],
                }),
                dns_rule(),
                json!({
                    "to": [{"ipBlock": {"cidr": ANY_IPV4}}],
                    "ports": [tcp(HTTPS_PORT)],
                }),
                json!({
                    "to": [namespace_selector(MONITORING)],
                    "ports": [tcp(LOKI_PUSH_PORT)],
                }),
            ]),
        ),
        policy(
            ns,
            SECURITY_GATEWAY,
            COMPONENT_SECURITY_GATEWAY,
            json!({"matchLabels": component(COMPONENT_SECURITY_GATEWAY)}),
            vec!["Ingress", "Egress"],
            Some(vec![
                json!({
                    // The evolution pod runs with hostNetwork, so its requests
                    // arrive from a node address that podSelector cannot name;
                    // allow the address range on the proxy ports as well.
                    "from": [
                        {"podSelector": {}},
                        {"ipBlock": {"cidr": ANY_IPV4}},
                    ],
                    "ports": [tcp(SECURITY_EGRESS_PROXY_PORT), tcp(SECURITY_LLM_PROXY_PORT)],
                }),
                json!({
                    "from": [pod_selector(component(COMPONENT_SANDBOX_EXECUTOR))],
                    "ports": [tcp(SECURITY_AUDITED_LLM_PORT)],
                }),
                json!({"ports": [tcp(SECURITY_WEBHOOK_PORT)]}),
                json!({
                    "from": [{
                        "namespaceSelector": {
                            "matchExpressions": [{
                                "key": NAMESPACE_NAME_KEY,
                                "operator": "In",
                                "values": [MONITORING],
                            }]
                        }
                    }],
                    "ports": [tcp(SECURITY_METRICS_PORT)],
                }),
            ]),
            Some(vec![json!({})]),
        ),
        policy(
            ns,
            "crawl4ai-egress",
            "fetch",
            json!({"matchLabels": name_component("crawl4ai", "fetch")}),
            vec!["Egress"],
            None,
            Some(vec![
                dns_rule(),
                json!({
                    "to": [
                        {"ipBlock": {
                            "cidr": ANY_IPV4,
                            "except": [
                                "10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16",
                                "127.0.0.0/8", "169.254.0.0/16", "100.64.0.0/10"
                            ]
                        }},
                        {"ipBlock": {
                            "cidr": ANY_IPV6,
                            "except": ["::1/128", "fc00::/7", "fe80::/10"]
                        }},
                    ],
                    "ports": [tcp(HTTP_PORT), tcp(HTTPS_PORT)],
                }),
            ]),
        ),
        policy(
            ns,
            "crawl4ai-ingress",
            "fetch",
            json!({"matchLabels": name_component("crawl4ai", "fetch")}),
            vec!["Ingress"],
            Some(vec![json!({
                "from": [
                    pod_selector(name_component(WORKLOAD_NAME, COMPONENT_GATEWAY)),
                    pod_selector(component("evolution")),
                    pod_selector(name_component(
                        cog_core::contract::eval_case_job::EVAL_CASE_WORKLOAD_NAME,
                        cog_core::contract::eval_case_job::EVAL_CASE_COMPONENT,
                    )),
                ],
                "ports": [tcp(WEB_FETCH_PORT)],
            })]),
            None,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::super::fixture_inputs_delivery as inputs;
    use super::super::Profile;
    use super::*;

    fn find<'a>(docs: &'a [Value], name: &str) -> &'a Value {
        docs.iter()
            .find(|d| d["metadata"]["name"] == name)
            .unwrap_or_else(|| panic!("no NetworkPolicy/{name}"))
    }

    #[test]
    fn the_seven_policies_exist_in_every_profile() {
        for profile in [Profile::Single, Profile::Multi, Profile::Standard] {
            let docs = render(&inputs(profile));
            assert_eq!(docs.len(), 7);
            for name in [
                EVOLUTION_DENY_EGRESS_POLICY,
                "cogneva-internal-ingress",
                "cogneva-mainline-rollout-egress",
                SANDBOX_EGRESS_POLICY,
                "cogneva-security-gateway",
                "crawl4ai-egress",
                "crawl4ai-ingress",
            ] {
                let p = find(&docs, name);
                assert_eq!(p["metadata"]["namespace"], "delivery-ns");
            }
        }
    }

    #[test]
    fn the_evolution_egress_reaches_the_capacity_rtt_probe_port() {
        for profile in [Profile::Single, Profile::Multi, Profile::Standard] {
            let inputs = super::super::fixture_inputs_delivery(profile);
            let policies = render(&inputs);
            let evolution = policies
                .iter()
                .find(|doc| doc["metadata"]["name"] == EVOLUTION_DENY_EGRESS_POLICY)
                .expect("evolution egress policy");
            let allowed = evolution["spec"]["egress"]
                .as_array()
                .unwrap()
                .iter()
                .any(|rule| {
                    rule["ports"].as_array().is_some_and(|ports| {
                        ports.iter().any(|port| port["port"] == NETWORK_PROBE_PORT)
                    }) && rule["to"]
                        .as_array()
                        .is_some_and(|to| to.iter().any(|peer| peer["ipBlock"]["cidr"] == ANY_IPV4))
                });
            assert!(
                allowed,
                "{profile:?}: evolution egress cannot reach the cross-site RTT probe port {NETWORK_PROBE_PORT}"
            );
        }
    }

    #[test]
    fn the_evolution_egress_reaches_node_exporter_metrics() {
        assert_eq!(NODE_EXPORTER_PORT, 9100);
        for profile in [Profile::Single, Profile::Multi, Profile::Standard] {
            let docs = render(&inputs(profile));
            assert_eq!(docs.len(), 7);
            let egress = find(&docs, "cogneva-evolution-deny-egress")["spec"]["egress"]
                .as_array()
                .unwrap();
            let reaches_exporter = egress.iter().any(|rule| {
                let to_monitoring = rule["to"].as_array().is_some_and(|to| {
                    to.iter().any(|t| {
                        t["namespaceSelector"]["matchLabels"]["kubernetes.io/metadata.name"]
                            == "monitoring"
                    })
                });
                let has_port = rule["ports"]
                    .as_array()
                    .is_some_and(|ports| ports.iter().any(|port| port["port"] == 9100));
                to_monitoring && has_port
            });
            assert!(
                reaches_exporter,
                "{profile:?}: capacity vector in evolution needs node-exporter :9100 for storage and network readings"
            );
        }
    }

    #[test]
    fn the_evolution_egress_reaches_the_object_store_s3_gateway() {
        for profile in [Profile::Single, Profile::Multi, Profile::Standard] {
            let docs = render(&inputs(profile));
            let egress = find(&docs, EVOLUTION_DENY_EGRESS_POLICY)["spec"]["egress"]
                .as_array()
                .unwrap();
            let reaches_s3 = egress.iter().any(|rule| {
                rule["ports"]
                    .as_array()
                    .is_some_and(|ports| ports.iter().any(|port| port["port"] == S3_PORT))
                    && rule["to"]
                        .as_array()
                        .is_some_and(|to| to.iter().any(|peer| peer["podSelector"] == json!({})))
            });
            assert!(
                reaches_s3,
                "{profile:?}: evolution must reach SeaweedFS S3 on port {S3_PORT}"
            );
        }
    }

    #[test]
    fn the_evolution_egress_reaches_qdrant_on_the_port_its_configmap_names() {
        for profile in [Profile::Single, Profile::Multi, Profile::Standard] {
            let docs = render(&inputs(profile));
            let egress = find(&docs, EVOLUTION_DENY_EGRESS_POLICY)["spec"]["egress"]
                .as_array()
                .unwrap();
            let reaches_qdrant = egress.iter().any(|rule| {
                rule["ports"]
                    .as_array()
                    .is_some_and(|ports| ports.iter().any(|port| port["port"] == QDRANT_GRPC_PORT))
                    && rule["to"]
                        .as_array()
                        .is_some_and(|to| to.iter().any(|peer| peer["podSelector"] == json!({})))
            });
            assert!(
                reaches_qdrant,
                "{profile:?}: evolution's vector client dials Qdrant gRPC on :{QDRANT_GRPC_PORT}"
            );
        }
    }

    #[test]
    fn the_claim_store_egress_rule_is_present_except_in_the_standard_profile() {
        for (profile, want) in [
            (Profile::Single, true),
            (Profile::Multi, true),
            (Profile::Standard, false),
        ] {
            let docs = render(&inputs(profile));
            let egress = find(&docs, "cogneva-evolution-deny-egress")["spec"]["egress"]
                .as_array()
                .unwrap();
            let has_claim_store = egress.iter().any(|rule| {
                rule["to"].as_array().is_some_and(|to| {
                    to.iter().any(|t| {
                        t["podSelector"]["matchLabels"]["app.kubernetes.io/component"]
                            == "claim-store"
                    })
                })
            });
            assert_eq!(
                has_claim_store, want,
                "claim-store egress rule presence must follow the profile"
            );
        }
    }

    #[test]
    fn the_host_network_evolution_reaches_and_enters_the_gateway_proxy_ports() {
        for profile in [Profile::Single, Profile::Multi, Profile::Standard] {
            let docs = render(&inputs(profile));
            let egress = find(&docs, EVOLUTION_DENY_EGRESS_POLICY)["spec"]["egress"]
                .as_array()
                .unwrap();
            let proxy_egress = egress
                .iter()
                .find(|rule| {
                    let ports = rule["ports"].as_array().unwrap();
                    ports
                        .iter()
                        .any(|p| p["port"] == SECURITY_EGRESS_PROXY_PORT)
                        && ports.iter().any(|p| p["port"] == SECURITY_LLM_PROXY_PORT)
                })
                .expect("evolution gateway egress rule");
            assert!(
                proxy_egress["to"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|peer| { peer["ipBlock"]["cidr"] == SERVICE_CIDR }),
                "{profile:?}: evolution egress rule must cover the gateway Service address"
            );
            let ingress = find(&docs, SECURITY_GATEWAY)["spec"]["ingress"]
                .as_array()
                .unwrap();
            let proxy_ingress = ingress
                .iter()
                .find(|rule| {
                    let ports = rule["ports"].as_array().unwrap();
                    ports
                        .iter()
                        .any(|p| p["port"] == SECURITY_EGRESS_PROXY_PORT)
                        && ports.iter().any(|p| p["port"] == SECURITY_LLM_PROXY_PORT)
                })
                .expect("gateway proxy ingress rule");
            assert!(
                proxy_ingress["from"].as_array().unwrap().iter().any(|peer| {
                    peer["ipBlock"]["cidr"] == ANY_IPV4
                }),
                "{profile:?}: hostNetwork evolution traffic arrives from a node address, which podSelector cannot select"
            );
        }
    }

    #[test]
    fn the_security_gateway_policy_pins_the_audited_channel_to_the_executor() {
        let docs = render(&inputs(Profile::Multi));
        let ingress = find(&docs, "cogneva-security-gateway")["spec"]["ingress"]
            .as_array()
            .unwrap();
        let audited = ingress
            .iter()
            .find(|r| r["ports"][0]["port"] == 8083)
            .expect("audited rule");
        assert_eq!(
            audited["from"][0]["podSelector"]["matchLabels"]["app.kubernetes.io/component"],
            "sandbox-executor"
        );
    }
}
