//! The platform webhook cluster entry point.
//!
//! GitHub and Gitee call this NodePort; it forwards to the security gateway's
//! webhook channel. The selector is deliberately narrow: only the gateway
//! listens on that channel, and a broad selector would let kube-proxy pick a
//! Pod with no listener and turn the callback into a 502.

use serde_json::{json, Value};

use super::{labels, Inputs};
use cog_core::topology::COMPONENT_SECURITY_GATEWAY;

/// The Service object is named after the platform callback, not the workload:
/// two external platforms share one entry point.
const WEBHOOK_SERVICE: &str = "cogneva-github-webhook";

// cap: fixed — the gateway's webhook channel; the Deployment's container port,
// the Service target and the NetworkPolicy all name this address.
const WEBHOOK_PORT: u16 = 8082;
// cap: fixed — the external NodePort senders are configured against; an address,
// never a capacity dial.
const WEBHOOK_NODE_PORT: u16 = 30991;

pub fn render(inputs: &Inputs) -> Vec<Value> {
    let selector = json!({
        "app.kubernetes.io/name": "cogneva",
        "app.kubernetes.io/component": COMPONENT_SECURITY_GATEWAY,
    });
    vec![json!({
        "apiVersion": "v1",
        "kind": "Service",
        "metadata": {
            "name": WEBHOOK_SERVICE,
            "namespace": inputs.namespace,
            "labels": labels("cogneva", COMPONENT_SECURITY_GATEWAY),
        },
        "spec": {
            "type": "NodePort",
            "selector": selector,
            "ports": [{
                "name": "webhook",
                "port": WEBHOOK_PORT,
                "targetPort": "webhook",
                "nodePort": WEBHOOK_NODE_PORT,
            }],
        },
    })]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::test_fixtures;

    #[test]
    fn it_renders_the_platform_entry_point() {
        let docs = render(&test_fixtures::a());
        assert_eq!(docs.len(), 1);
        assert_eq!(docs[0]["kind"], "Service");
        assert_eq!(docs[0]["spec"]["type"], "NodePort");
        assert_eq!(docs[0]["spec"]["ports"][0]["port"], WEBHOOK_PORT);
        assert_eq!(docs[0]["spec"]["ports"][0]["targetPort"], "webhook");
        assert_eq!(docs[0]["spec"]["ports"][0]["nodePort"], WEBHOOK_NODE_PORT);
    }

    #[test]
    fn the_selector_is_only_the_gateway_and_not_a_broad_match() {
        let docs = render(&test_fixtures::a());
        let selector = &docs[0]["spec"]["selector"];
        assert_eq!(selector["app.kubernetes.io/name"], "cogneva");
        assert_eq!(
            selector["app.kubernetes.io/component"],
            COMPONENT_SECURITY_GATEWAY
        );
        assert_eq!(selector.as_object().unwrap().len(), 2);
    }

    #[test]
    fn no_static_identity_or_secret_is_carried() {
        let docs = render(&test_fixtures::a());
        let text = serde_json::to_string(&docs).unwrap();
        for forbidden in ["nodeName", "hostPath", "kind: Secret", "cogneva.site"] {
            assert!(!text.contains(forbidden), "found {forbidden}");
        }
        assert_eq!(docs[0]["metadata"]["namespace"], "cogneva");
    }
}
