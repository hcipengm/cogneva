//! The cluster entry point in front of the request face.
//!
//! Two ingress controllers are possible by profile: a k3s cluster ships
//! Traefik (and the WebSocket/header Middleware it needs), a standard cluster
//! runs ingress-nginx. The host is deliberately absent: the chart's default was
//! the catch-all route, and a cluster reading does not name a DNS name.

use super::labels;
use super::{Inputs, Profile};
use serde_json::{json, Value};

/// The request face's HTTP port. The same address the HPA's target and the
/// gateway Service use, so the ingress cannot route to a port nothing serves.
// cap: fixed — the gateway HTTP port the Service, ingress and HPA target all name.
const GATEWAY_HTTP_PORT: u16 = 8080;
const MIDDLEWARE_NAME: &str = "websocket-headers";

/// The ingress class is a property of the distribution, not a per-cluster
/// choice: k3s profiles carry Traefik, the standard profile carries nginx.
fn traefik(profile: Profile) -> bool {
    matches!(profile, Profile::Single | Profile::Multi)
}

pub fn render(inputs: &Inputs) -> Vec<Value> {
    let use_traefik = traefik(inputs.profile);
    let middleware_ref = format!("{}-{}@kubernetescrd", inputs.namespace, MIDDLEWARE_NAME);
    let annotations = if use_traefik {
        json!({
            "traefik.ingress.kubernetes.io/router.entrypoints": "web",
            "traefik.ingress.kubernetes.io/router.middlewares": middleware_ref
        })
    } else {
        json!({
            "nginx.ingress.kubernetes.io/proxy-read-timeout": "3600",
            "nginx.ingress.kubernetes.io/proxy-send-timeout": "3600",
            "nginx.ingress.kubernetes.io/proxy-body-size": "64m"
        })
    };
    let ingress = json!({
        "apiVersion": "networking.k8s.io/v1",
        "kind": "Ingress",
        "metadata": {
            "name": "cogneva",
            "namespace": inputs.namespace,
            "labels": labels("cogneva", "gateway"),
            "annotations": annotations
        },
        "spec": {
            "ingressClassName": if use_traefik { "traefik" } else { "nginx" },
            "rules": [{
                "http": {
                    "paths": [{
                        "path": "/",
                        "pathType": "Prefix",
                        "backend": {
                            "service": {
                                "name": "cogneva",
                                "port": {"number": GATEWAY_HTTP_PORT}
                            }
                        }
                    }]
                }
            }]
        }
    });
    if !use_traefik {
        return vec![ingress];
    }
    let middleware = json!({
        "apiVersion": "traefik.io/v1alpha1",
        "kind": "Middleware",
        "metadata": {
            "name": MIDDLEWARE_NAME,
            "namespace": inputs.namespace,
            "labels": labels("cogneva", "gateway")
        },
        "spec": {
            "headers": {
                "customResponseHeaders": {
                    "X-Frame-Options": "SAMEORIGIN"
                }
            }
        }
    });
    vec![ingress, middleware]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(profile: Profile) -> Inputs {
        Inputs {
            namespace: "delivery-ns".into(),
            profile,
            ready_servers: 2,
            image: "localhost:30500/cogneva:rev-42".into(),
            secrets_create: false,
            gateway_max_replicas: 2,
            security_gateway_max_replicas: 2,
            limit_range: crate::render::fixture_limit_range(),
            workload_resources: crate::render::fixture_workload_resources(),
            topology: Default::default(),
            config: crate::render::fixture_config(),
        }
    }

    #[test]
    fn the_k3s_profiles_use_traefik_and_carry_the_websocket_middleware() {
        for profile in [Profile::Single, Profile::Multi] {
            let docs = render(&inputs(profile));
            let kinds: Vec<_> = docs.iter().map(|d| d["kind"].as_str().unwrap()).collect();
            assert_eq!(kinds, ["Ingress", "Middleware"]);
            let ingress = &docs[0];
            assert_eq!(ingress["spec"]["ingressClassName"], "traefik");
            assert_eq!(
                ingress["metadata"]["annotations"]
                    ["traefik.ingress.kubernetes.io/router.middlewares"],
                "delivery-ns-websocket-headers@kubernetescrd"
            );
            assert!(ingress["spec"]["rules"][0].get("host").is_none());
            assert_eq!(
                ingress["spec"]["rules"][0]["http"]["paths"][0]["backend"]["service"]["name"],
                "cogneva"
            );
            assert_eq!(
                ingress["spec"]["rules"][0]["http"]["paths"][0]["backend"]["service"]["port"]
                    ["number"],
                GATEWAY_HTTP_PORT
            );
            assert_eq!(docs[1]["metadata"]["name"], MIDDLEWARE_NAME);
            assert_eq!(
                docs[1]["spec"]["headers"]["customResponseHeaders"]["X-Frame-Options"],
                "SAMEORIGIN"
            );
        }
    }

    #[test]
    fn the_standard_profile_uses_nginx_and_emits_no_middleware() {
        let docs = render(&inputs(Profile::Standard));
        assert_eq!(docs.len(), 1);
        let ingress = &docs[0];
        assert_eq!(ingress["spec"]["ingressClassName"], "nginx");
        assert_eq!(
            ingress["metadata"]["annotations"]["nginx.ingress.kubernetes.io/proxy-read-timeout"],
            "3600"
        );
        assert_eq!(
            ingress["metadata"]["annotations"]["nginx.ingress.kubernetes.io/proxy-body-size"],
            "64m"
        );
    }
}
