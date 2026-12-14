//! Namespaced roles for the workloads that act on the cluster.
//!
//! These are fixed authority declarations: the verbs and resources name what
//! each workload is allowed to do, not how much capacity it gets. The only
//! delivery inputs they read are the namespace and the profile (the standard
//! profile enables neither autoscaling, Traefik middlewares nor resource
//! governance, so those grants are not issued there).

use serde_json::{json, Value};

use super::{Inputs, Profile};
use cog_core::topology::{
    COMPONENT_EVOLUTION, COMPONENT_GATEWAY, COMPONENT_SECURITY_GATEWAY, CONFIG_CONFIGMAP,
    EVOLUTION, PROMPTS_CONFIGMAP, SANDBOX_EXECUTOR, SECRET_INTERNAL, SECRET_OOB, SECURITY_GATEWAY,
    WORKLOAD_NAME,
};

/// Render the namespaced Role/RoleBinding pairs.
pub fn render(inputs: &Inputs) -> Vec<Value> {
    vec![
        role(
            inputs,
            EVOLUTION,
            COMPONENT_EVOLUTION,
            evolution_rules(inputs.profile),
        ),
        binding(inputs, EVOLUTION, COMPONENT_EVOLUTION, EVOLUTION),
        role(
            inputs,
            "cogneva-llm-admin",
            COMPONENT_GATEWAY,
            llm_admin_rules(),
        ),
        binding(
            inputs,
            "cogneva-llm-admin",
            COMPONENT_GATEWAY,
            WORKLOAD_NAME,
        ),
        role(
            inputs,
            "cogneva-gitops-puller",
            COMPONENT_GATEWAY,
            gitops_puller_rules(),
        ),
        binding(
            inputs,
            "cogneva-gitops-puller",
            COMPONENT_GATEWAY,
            WORKLOAD_NAME,
        ),
        role(
            inputs,
            SECURITY_GATEWAY,
            COMPONENT_SECURITY_GATEWAY,
            security_gateway_rules(),
        ),
        binding(
            inputs,
            SECURITY_GATEWAY,
            COMPONENT_SECURITY_GATEWAY,
            SECURITY_GATEWAY,
        ),
        role(
            inputs,
            "cogneva-backup-export",
            COMPONENT_GATEWAY,
            backup_export_rules(),
        ),
        binding(
            inputs,
            "cogneva-backup-export",
            COMPONENT_GATEWAY,
            WORKLOAD_NAME,
        ),
    ]
}

fn metadata(inputs: &Inputs, name: &str, component: &str) -> Value {
    json!({
        "name": name,
        "namespace": inputs.namespace,
        "labels": super::labels_with_managed_by(WORKLOAD_NAME, component)
    })
}

fn role(inputs: &Inputs, name: &str, component: &str, rules: Value) -> Value {
    json!({
        "apiVersion": "rbac.authorization.k8s.io/v1",
        "kind": "Role",
        "metadata": metadata(inputs, name, component),
        "rules": rules
    })
}

fn binding(inputs: &Inputs, name: &str, component: &str, account: &str) -> Value {
    json!({
        "apiVersion": "rbac.authorization.k8s.io/v1",
        "kind": "RoleBinding",
        "metadata": metadata(inputs, name, component),
        "subjects": [{
            "kind": "ServiceAccount",
            "name": account,
            "namespace": inputs.namespace
        }],
        "roleRef": {
            "kind": "Role",
            "name": name,
            "apiGroup": "rbac.authorization.k8s.io"
        }
    })
}

fn evolution_rules(profile: Profile) -> Value {
    let mut rules = vec![
        json!({"apiGroups": ["apps"], "resources": ["deployments", "daemonsets", "statefulsets"], "verbs": ["get", "list", "watch", "create", "patch", "update"]}),
    ];
    if profile != Profile::Standard {
        rules.push(json!({"apiGroups": ["autoscaling"], "resources": ["horizontalpodautoscalers"], "verbs": ["get", "list", "create", "patch"]}));
    }
    rules.push(json!({"apiGroups": [""], "resources": ["configmaps", "services", "serviceaccounts", "persistentvolumeclaims"], "verbs": ["get", "list", "watch", "create", "patch", "update"]}));
    rules.push(json!({"apiGroups": [""], "resources": ["configmaps"], "verbs": ["delete"]}));
    rules.push(json!({"apiGroups": ["networking.k8s.io"], "resources": ["networkpolicies", "ingresses"], "verbs": ["get", "list", "watch", "create", "patch", "update"]}));
    if profile != Profile::Standard {
        rules.push(json!({"apiGroups": ["traefik.io"], "resources": ["middlewares"], "verbs": ["get", "list", "watch", "create", "patch", "update"]}));
    }
    rules
        .push(json!({"apiGroups": [""], "resources": ["pods"], "verbs": ["get", "list", "watch"]}));
    if profile != Profile::Standard {
        rules.push(json!({"apiGroups": [""], "resources": ["resourcequotas", "limitranges"], "verbs": ["get", "list", "watch", "create", "patch", "update"]}));
    }
    rules.push(
        json!({"apiGroups": ["apps"], "resources": ["replicasets"], "verbs": ["get", "list"]}),
    );
    rules.push(json!({"apiGroups": [""], "resources": ["events"], "verbs": ["get", "list"]}));
    rules.push(json!({"apiGroups": ["batch"], "resources": ["jobs", "cronjobs"], "verbs": ["create", "get", "list", "watch", "patch", "update", "delete"]}));
    Value::Array(rules)
}

fn llm_admin_rules() -> Value {
    json!([
        {"apiGroups": ["apps"], "resources": ["deployments"], "resourceNames": [SECURITY_GATEWAY], "verbs": ["get", "patch"]},
        {"apiGroups": [""], "resources": ["configmaps"], "resourceNames": [CONFIG_CONFIGMAP], "verbs": ["get", "patch"]},
        {"apiGroups": ["apps"], "resources": ["deployments"], "resourceNames": [WORKLOAD_NAME, EVOLUTION, SECURITY_GATEWAY], "verbs": ["get", "patch"]}
    ])
}

fn gitops_puller_rules() -> Value {
    json!([
        {"apiGroups": [""], "resources": ["configmaps"], "resourceNames": [CONFIG_CONFIGMAP, PROMPTS_CONFIGMAP], "verbs": ["get", "patch", "create"]},
        {"apiGroups": ["apps"], "resources": ["deployments"], "resourceNames": [WORKLOAD_NAME], "verbs": ["get", "list", "watch", "patch"]},
        {"apiGroups": ["apps"], "resources": ["replicasets"], "verbs": ["get", "list"]},
        {"apiGroups": ["apps"], "resources": ["deployments"], "resourceNames": [WORKLOAD_NAME, SECURITY_GATEWAY, EVOLUTION], "verbs": ["get"]},
        {"apiGroups": ["apps"], "resources": ["statefulsets"], "resourceNames": [SANDBOX_EXECUTOR], "verbs": ["get"]},
        {"apiGroups": [""], "resources": ["pods"], "verbs": ["get", "list", "watch"]}
    ])
}

fn security_gateway_rules() -> Value {
    json!([
        {"apiGroups": [""], "resources": ["secrets"], "resourceNames": [SECRET_INTERNAL, SECRET_OOB], "verbs": ["get", "patch"]},
        {"apiGroups": ["apps"], "resources": ["deployments"], "resourceNames": [SECURITY_GATEWAY], "verbs": ["get", "patch"]}
    ])
}

fn backup_export_rules() -> Value {
    json!([
        {"apiGroups": ["batch"], "resources": ["cronjobs"], "resourceNames": ["cogneva-backup"], "verbs": ["get"]},
        {"apiGroups": ["batch"], "resources": ["jobs"], "verbs": ["get", "list", "create"]}
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::Profile;

    fn inputs() -> Inputs {
        Inputs {
            namespace: "delivery-ns".into(),
            profile: Profile::Multi,
            ready_servers: 2,
            image: "localhost:30500/cogneva:rev-42".into(),
            secrets_create: false,
            gateway_max_replicas: 2,
            security_gateway_max_replicas: 2,
            limit_range: crate::render::fixture_limit_range(),
            workload_resources: crate::render::fixture_workload_resources(),
            topology: Default::default(),
            config: crate::render::fixture_config(),
            raw: false,
        }
    }

    #[test]
    fn every_role_has_a_binding_in_the_delivery_namespace() {
        let docs = render(&inputs());
        assert_eq!(docs.len(), 10);
        let roles: Vec<_> = docs.iter().filter(|doc| doc["kind"] == "Role").collect();
        let bindings: Vec<_> = docs
            .iter()
            .filter(|doc| doc["kind"] == "RoleBinding")
            .collect();
        assert_eq!(roles.len(), 5);
        assert_eq!(bindings.len(), 5);
        for doc in &docs {
            assert_eq!(doc["metadata"]["namespace"], "delivery-ns");
        }
        for binding in bindings {
            let name = binding["metadata"]["name"].as_str().expect("name");
            assert_eq!(binding["roleRef"]["name"], name);
            assert_eq!(binding["subjects"][0]["namespace"], "delivery-ns");
        }
    }

    #[test]
    fn the_roles_keep_their_declared_authority() {
        let docs = render(&inputs());
        let find = |name: &str| {
            docs.iter()
                .find(|doc| doc["kind"] == "Role" && doc["metadata"]["name"] == name)
                .unwrap_or_else(|| panic!("no Role/{name}"))
        };
        let text = serde_json::to_string(find("cogneva-evolution")).unwrap();
        for word in ["deployments", "horizontalpodautoscalers", "jobs", "delete"] {
            assert!(text.contains(word), "evolution role misses {word}");
        }
        let llm = serde_json::to_string(find("cogneva-llm-admin")).unwrap();
        assert!(llm.contains("cogneva-security-gateway"));
        let gateway = serde_json::to_string(find("cogneva-security-gateway")).unwrap();
        assert!(gateway.contains("cogneva-secrets-oob"));
        let backup = serde_json::to_string(find("cogneva-backup-export")).unwrap();
        assert!(backup.contains("cogneva-backup"));
    }

    #[test]
    fn the_standard_profile_does_not_grant_absent_features() {
        let mut standard = inputs();
        standard.profile = Profile::Standard;
        let docs = render(&standard);
        let role = docs
            .iter()
            .find(|doc| doc["kind"] == "Role" && doc["metadata"]["name"] == "cogneva-evolution")
            .expect("evolution role");
        let rules = role["rules"].as_array().expect("rules");
        assert_eq!(rules.len(), 8);
        let text = serde_json::to_string(role).unwrap();
        for word in [
            "horizontalpodautoscalers",
            "middlewares",
            "resourcequotas",
            "limitranges",
        ] {
            assert!(
                !text.contains(word),
                "standard evolution role must not grant {word}"
            );
        }
        let multi = render(&inputs());
        let role = multi
            .iter()
            .find(|doc| doc["kind"] == "Role" && doc["metadata"]["name"] == "cogneva-evolution")
            .expect("evolution role");
        assert_eq!(role["rules"].as_array().expect("rules").len(), 11);
    }
}
