//! The wiki/search index backend: one Meilisearch process with its own claim.
//!
//! The chart's `meilisearch.yaml` is a Recreate Deployment, a kept PVC and a
//! ClusterIP Service. The index is rebuildable from the authoritative wiki
//! text, so the claim is an independent discardable singleton (A44's four
//! conditions), not a `volumeClaimTemplates` shape.

use serde_json::{json, Value};

use crate::{stateful, Inputs, SITE_LABEL, SITE_SERVER};

/// The pinned upstream image. A version bump is a code change with a test.
const MEILISEARCH_IMAGE: &str = "getmeili/meilisearch:v1.10.3";

// cap: fixed — the image's HTTP port; the app and the evolution startup check
// both derive the address from it.
const MEILISEARCH_PORT: u16 = 7700;

// cap: bound — the declared index volume; the capacity loop raises it from the
// claim-store peak and a PVC cannot shrink.
const MEILISEARCH_STORAGE: &str = "5Gi";

// cap: bound — the request floor; the workload-resources loop moves it to the
// measured p95 and never below this seed.
const MEILISEARCH_CPU_REQUEST: &str = "100m";
// cap: bound — the memory request floor; see the CPU request.
const MEILISEARCH_MEMORY_REQUEST: &str = "256Mi";
// cap: bound — the limit floor; the loop raises it from the measured peak.
const MEILISEARCH_CPU_LIMIT: &str = "1000m";
// cap: bound — the memory limit floor; see the CPU limit.
const MEILISEARCH_MEMORY_LIMIT: &str = "2Gi";

/// Credentials are referenced, never carried.
const SECRET_NAME: &str = cog_core::topology::SECRET_INTERNAL;
const MEILISEARCH_MASTER_KEY: &str = "meili-master-key";

const MEILISEARCH_CLAIM: &str = "meilisearch-pvc";

pub fn render(inputs: &Inputs) -> Vec<Value> {
    let labels = json!({
        "app.kubernetes.io/name": "meilisearch",
        "app.kubernetes.io/component": "search",
    });
    let probes = stateful::ProbeSet::stateful_http("/health", "http");
    let pvc = json!({
        "apiVersion": "v1",
        "kind": "PersistentVolumeClaim",
        "metadata": {
            "name": MEILISEARCH_CLAIM,
            "namespace": inputs.namespace,
            "labels": labels,
            "annotations": {"helm.sh/resource-policy": "keep"},
        },
        "spec": {
            "accessModes": ["ReadWriteOnce"],
            "resources": {"requests": {"storage": MEILISEARCH_STORAGE}},
        },
    });
    let deployment = json!({
        "apiVersion": "apps/v1",
        "kind": "Deployment",
        "metadata": {
            "name": "meilisearch",
            "namespace": inputs.namespace,
            "labels": labels,
        },
        "spec": {
            "strategy": {"type": "Recreate"},
            "selector": {"matchLabels": labels},
            "template": {
                "metadata": {"labels": labels},
                "spec": {
                    "nodeSelector": {SITE_LABEL: SITE_SERVER},
                    "containers": [{
                        "name": "meilisearch",
                        "image": MEILISEARCH_IMAGE,
                        "imagePullPolicy": "IfNotPresent",
                        "ports": [{
                            "name": "http",
                            "containerPort": MEILISEARCH_PORT,
                            "protocol": "TCP",
                        }],
                        "env": [
                            {"name": "MEILI_ENV", "value": "production"},
                            {"name": "MEILI_HTTP_ADDR",
                             "value": format!("0.0.0.0:{MEILISEARCH_PORT}")},
                            {"name": "MEILI_NO_ANALYTICS", "value": "true"},
                            {"name": "MEILI_MASTER_KEY", "valueFrom": {"secretKeyRef": {
                                "name": SECRET_NAME, "key": MEILISEARCH_MASTER_KEY,
                            }}},
                        ],
                        "startupProbe": stateful::probe_value(&probes.startup),
                        "livenessProbe": stateful::probe_value(&probes.liveness),
                        "readinessProbe": stateful::probe_value(&probes.readiness),
                        "resources": {
                            "requests": {
                                "cpu": MEILISEARCH_CPU_REQUEST,
                                "memory": MEILISEARCH_MEMORY_REQUEST,
                            },
                            "limits": {
                                "cpu": MEILISEARCH_CPU_LIMIT,
                                "memory": MEILISEARCH_MEMORY_LIMIT,
                            },
                        },
                        "volumeMounts": [{"name": "data", "mountPath": "/meili_data"}],
                    }],
                    "volumes": [{"name": "data", "persistentVolumeClaim": {
                        "claimName": MEILISEARCH_CLAIM,
                    }}],
                },
            },
        },
    });
    let service = json!({
        "apiVersion": "v1",
        "kind": "Service",
        "metadata": {
            "name": "meilisearch",
            "namespace": inputs.namespace,
            "labels": labels,
        },
        "spec": {
            "type": "ClusterIP",
            "selector": labels,
            "ports": [{
                "name": "http",
                "port": MEILISEARCH_PORT,
                "targetPort": "http",
                "protocol": "TCP",
            }],
        },
    });
    vec![pvc, deployment, service]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Profile;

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
    fn it_renders_the_claim_deployment_and_service() {
        let docs = render(&inputs());
        assert_eq!(docs.len(), 3);
        assert_eq!(docs[0]["kind"], "PersistentVolumeClaim");
        assert_eq!(
            docs[0]["metadata"]["annotations"]["helm.sh/resource-policy"],
            "keep"
        );
        assert_eq!(docs[1]["kind"], "Deployment");
        assert_eq!(docs[2]["kind"], "Service");
        assert_eq!(docs[2]["spec"]["ports"][0]["port"], MEILISEARCH_PORT);
    }

    #[test]
    fn the_master_key_is_a_reference_not_a_literal() {
        let docs = render(&inputs());
        let env = &docs[1]["spec"]["template"]["spec"]["containers"][0]["env"];
        let key = env
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["name"] == "MEILI_MASTER_KEY")
            .unwrap();
        assert_eq!(key["valueFrom"]["secretKeyRef"]["name"], SECRET_NAME);
        assert_eq!(
            key["valueFrom"]["secretKeyRef"]["key"],
            MEILISEARCH_MASTER_KEY
        );
        let text = serde_json::to_string(&docs).unwrap();
        assert!(!text.contains("master-key-value"));
    }

    #[test]
    fn placement_is_the_server_site_and_no_static_identity() {
        let docs = render(&inputs());
        let pod = &docs[1]["spec"]["template"]["spec"];
        assert_eq!(pod["nodeSelector"][SITE_LABEL], SITE_SERVER);
        let text = serde_json::to_string(&docs).unwrap();
        for forbidden in ["hostPath", "nodeName", "10.126.", "/var/lib/"] {
            assert!(!text.contains(forbidden), "found {forbidden}");
        }
    }
}
