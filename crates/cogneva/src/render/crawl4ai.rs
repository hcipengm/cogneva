//! The web-fetch render backend: one Chromium-backed Crawl4AI process.
//!
//! The chart's `crawl4ai.yaml` is a stateless Deployment plus a ClusterIP
//! Service. Every value here is either the platform's image reading, a named
//! protocol/address convention, or a seed the workload-resources loop moves
//! from its own measurement; there is no per-environment leaf and no static
//! node identity.

use serde_json::{json, Value};

use super::{stateful, Inputs, SITE_LABEL, SITE_SERVER};

/// The pinned upstream image. A version bump is a code change with a test.
const CRAWL4AI_IMAGE: &str = "docker.io/unclecode/crawl4ai:0.7.4";

// cap: fixed — the image's HTTP port: an address the Service and probes read,
// not a capacity dial.
const CRAWL4AI_PORT: u16 = 11235;

// cap: fixed — the seed for Chromium's `/dev/shm` working set. The shm-size
// loop raises it from the measured memory peak; the declared value is the
// floor, not a per-environment choice.
const CRAWL4AI_SHM: &str = "1Gi";

// cap: bound — the declared request floor. The workload-resources loop moves
// it to the measured p95 and never below this seed.
const CRAWL4AI_CPU_REQUEST: &str = "200m";
// cap: bound — the declared request floor for memory; see the CPU request.
const CRAWL4AI_MEMORY_REQUEST: &str = "512Mi";
// cap: bound — the declared limit floor; the loop raises it from the measured
// peak and never lowers it below this seed.
const CRAWL4AI_CPU_LIMIT: &str = "2000m";
// cap: bound — the declared limit floor for memory; see the CPU limit.
const CRAWL4AI_MEMORY_LIMIT: &str = "3Gi";

/// Render the web-fetch backend. The egress NetworkPolicy that limits its
/// public outbound reach lives with the network-policy port, not here.
pub fn render(inputs: &Inputs) -> Vec<Value> {
    let labels = json!({
        "app.kubernetes.io/name": "crawl4ai",
        "app.kubernetes.io/component": "fetch",
    });
    let probes = stateful::ProbeSet::stateful_http("/health", "http");
    let deployment = json!({
        "apiVersion": "apps/v1",
        "kind": "Deployment",
        "metadata": {
            "name": "crawl4ai",
            "namespace": inputs.namespace,
            "labels": labels,
        },
        "spec": {
            "replicas": 1,
            "selector": {"matchLabels": labels},
            "template": {
                "metadata": {"labels": labels},
                "spec": {
                    "nodeSelector": {SITE_LABEL: SITE_SERVER},
                    "automountServiceAccountToken": false,
                    "securityContext": {"seccompProfile": {"type": "RuntimeDefault"}},
                    "containers": [{
                        "name": "crawl4ai",
                        "image": CRAWL4AI_IMAGE,
                        "imagePullPolicy": "IfNotPresent",
                        "ports": [{
                            "name": "http",
                            "containerPort": CRAWL4AI_PORT,
                            "protocol": "TCP",
                        }],
                        "volumeMounts": [{"name": "shm", "mountPath": "/dev/shm"}],
                        "securityContext": {
                            "allowPrivilegeEscalation": false,
                            "capabilities": {"drop": ["ALL"]},
                        },
                        "startupProbe": stateful::probe_value(&probes.startup),
                        "livenessProbe": stateful::probe_value(&probes.liveness),
                        "readinessProbe": stateful::probe_value(&probes.readiness),
                        "resources": {
                            "requests": {
                                "cpu": CRAWL4AI_CPU_REQUEST,
                                "memory": CRAWL4AI_MEMORY_REQUEST,
                            },
                            "limits": {
                                "cpu": CRAWL4AI_CPU_LIMIT,
                                "memory": CRAWL4AI_MEMORY_LIMIT,
                            },
                        },
                    }],
                    "volumes": [{
                        "name": "shm",
                        "emptyDir": {"medium": "Memory", "sizeLimit": CRAWL4AI_SHM},
                    }],
                },
            },
        },
    });
    let service = json!({
        "apiVersion": "v1",
        "kind": "Service",
        "metadata": {
            "name": "crawl4ai",
            "namespace": inputs.namespace,
            "labels": labels,
        },
        "spec": {
            "type": "ClusterIP",
            "selector": labels,
            "ports": [{
                "name": "http",
                "port": CRAWL4AI_PORT,
                "targetPort": "http",
                "protocol": "TCP",
            }],
        },
    });
    vec![deployment, service]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::Profile;

    fn inputs() -> Inputs {
        Inputs {
            namespace: "cogneva".into(),
            profile: Profile::Multi,
            ready_servers: 1,
            image: "localhost:30500/cogneva:test".into(),
            secrets_create: false,
            gateway_max_replicas: 1,
            security_gateway_max_replicas: 2,
        }
    }

    #[test]
    fn it_renders_the_deployment_and_its_service() {
        let docs = render(&inputs());
        assert_eq!(docs.len(), 2);
        assert_eq!(docs[0]["kind"], "Deployment");
        assert_eq!(docs[1]["kind"], "Service");
        assert_eq!(docs[1]["spec"]["ports"][0]["port"], CRAWL4AI_PORT);
    }

    #[test]
    fn placement_is_the_server_site_and_no_static_identity() {
        let docs = render(&inputs());
        let pod = &docs[0]["spec"]["template"]["spec"];
        assert_eq!(pod["nodeSelector"][SITE_LABEL], SITE_SERVER);
        let text = serde_json::to_string(&docs).unwrap();
        for forbidden in [
            "hostPath",
            "nodeName",
            "persistentVolume",
            "10.126.",
            "/var/lib/",
        ] {
            assert!(!text.contains(forbidden), "found {forbidden}");
        }
    }

    #[test]
    fn the_shm_volume_and_probe_readings_are_the_named_conventions() {
        let docs = render(&inputs());
        let pod = &docs[0]["spec"]["template"]["spec"];
        let container = &pod["containers"][0];
        assert_eq!(container["volumeMounts"][0]["mountPath"], "/dev/shm");
        assert_eq!(pod["volumes"][0]["emptyDir"]["sizeLimit"], CRAWL4AI_SHM);
        assert_eq!(container["startupProbe"]["httpGet"]["path"], "/health");
        assert_eq!(container["readinessProbe"]["httpGet"]["port"], "http");
    }
}
