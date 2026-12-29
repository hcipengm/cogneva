//! The persistent claims the application workloads and the backup keep (A45).
//!
//! The chart still ships these claims; the renderer now emits them from the
//! same per-profile shapes. Names, labels, keep-policy annotations and the
//! starting sizes follow the chart's per-profile render. A claim always names
//! its starting storage: Kubernetes rejects a PersistentVolumeClaim without a
//! request, and the renderer no longer installs an admission default.

use super::{Inputs, Profile};
use cog_core::topology::{
    COMPONENT_SECURITY_GATEWAY, EVOLUTION_CLAIM, EVOLUTION_DATA_CLAIM, EVOLUTION_SOURCE_CLAIM,
    EVOLUTION_V2_DATA_CLAIM, EVOLUTION_V2_SANDBOX_CLAIM, GIT_REMOTE_V2_CLAIM, K8S_INSTANCE_LABEL,
    K8S_VERSION_LABEL, LABEL_COMPONENT, LABEL_NAME, MANAGED_BY_LABEL,
};
use serde_json::{json, Map, Value};

const BACKUP_CLAIM: &str = "cogneva-backup-pvc";
const GIT_MIRROR_CLAIM: &str = "cogneva-git-mirror-pvc";
const GIT_REMOTE_CLAIM: &str = "cogneva-git-remote-pvc";
pub(crate) const APP_DATA_CLAIM_SINGLE: &str = "cogneva-data-pvc";
pub(crate) const APP_DATA_CLAIM_MULTI: &str = "app-data-new";
const APP_GIT_REMOTE_MULTI: &str = "app-git-remote-new";

// cap: fixed — the backup claim's declared starting size; the volume loop raises
// the live claim from measured usage.
const BACKUP_STORAGE: &str = "14Gi";
// cap: fixed — the live claim's declared starting size; the volume loop raises
// the live claim from measured usage and a bound claim cannot shrink.
const APP_DATA_STORAGE: &str = "24Gi";
// cap: fixed — the live bare-repo / git-mirror claim's declared starting size;
// see APP_DATA_STORAGE for why it is a starting declaration, not a dial.
const GIT_STORAGE: &str = "5Gi";
// cap: fixed — the multi-site evolution claims' declared starting sizes; the
// claims were rebuilt from measured usage, and a bound local-path
// claim cannot shrink, so these stay their starting declaration.
const EVOLUTION_SANDBOX_STORAGE: &str = "30Gi";
const EVOLUTION_DATA_STORAGE: &str = "10Gi";
const EVOLUTION_STORAGE: &str = "30Gi";
const EVOLUTION_SOURCE_STORAGE: &str = "192Gi";
const EVOLUTION_CLAIM_DATA_STORAGE: &str = "64Gi";

const LOCAL_PATH_CLASS: &str = "local-path";
const MANAGED_BY: &str = "Helm";
const INSTANCE: &str = "cogneva";

fn helm_labels(component: &str) -> Value {
    let mut m = Map::new();
    m.insert(LABEL_NAME.to_string(), Value::String("cogneva".into()));
    m.insert(
        K8S_INSTANCE_LABEL.to_string(),
        Value::String(INSTANCE.into()),
    );
    m.insert(
        MANAGED_BY_LABEL.to_string(),
        Value::String(MANAGED_BY.into()),
    );
    m.insert(
        K8S_VERSION_LABEL.to_string(),
        Value::String(env!("CARGO_PKG_VERSION").into()),
    );
    m.insert(LABEL_COMPONENT.to_string(), Value::String(component.into()));
    Value::Object(m)
}

fn name_component(component: &str) -> Value {
    let mut m = Map::new();
    m.insert(LABEL_NAME.to_string(), Value::String("cogneva".into()));
    m.insert(LABEL_COMPONENT.to_string(), Value::String(component.into()));
    Value::Object(m)
}

fn claim(
    namespace: &str,
    name: &str,
    labels: Value,
    keep: bool,
    storage_class: Option<&str>,
    storage: &str,
) -> Value {
    let mut metadata = serde_json::Map::new();
    metadata.insert("name".into(), json!(name));
    metadata.insert("namespace".into(), json!(namespace));
    metadata.insert("labels".into(), labels);
    if keep {
        metadata.insert(
            "annotations".into(),
            json!({"helm.sh/resource-policy": "keep"}),
        );
    }
    let mut spec = serde_json::Map::new();
    spec.insert("accessModes".into(), json!(["ReadWriteOnce"]));
    if let Some(class) = storage_class {
        spec.insert("storageClassName".into(), json!(class));
    }
    spec.insert(
        "resources".into(),
        json!({"requests": {"storage": storage}}),
    );
    json!({
        "apiVersion": "v1",
        "kind": "PersistentVolumeClaim",
        "metadata": Value::Object(metadata),
        "spec": Value::Object(spec),
    })
}

/// Render the per-profile claims the chart still creates.
pub fn render(inputs: &Inputs) -> Vec<Value> {
    let ns = inputs.namespace.as_str();
    let mut out = Vec::new();

    out.push(claim(
        ns,
        BACKUP_CLAIM,
        name_component("backup"),
        true,
        None,
        BACKUP_STORAGE,
    ));

    let evolution_class = (inputs.profile != Profile::Standard).then_some(LOCAL_PATH_CLASS);
    if inputs.profile == Profile::Multi {
        out.push(claim(
            ns,
            EVOLUTION_V2_SANDBOX_CLAIM,
            helm_labels("evolution"),
            true,
            Some(LOCAL_PATH_CLASS),
            EVOLUTION_SANDBOX_STORAGE,
        ));
        out.push(claim(
            ns,
            EVOLUTION_V2_DATA_CLAIM,
            helm_labels("evolution-data"),
            true,
            Some(LOCAL_PATH_CLASS),
            EVOLUTION_DATA_STORAGE,
        ));
    } else {
        out.push(claim(
            ns,
            EVOLUTION_CLAIM,
            helm_labels("evolution"),
            true,
            evolution_class,
            EVOLUTION_STORAGE,
        ));
        out.push(claim(
            ns,
            EVOLUTION_SOURCE_CLAIM,
            helm_labels("evolution-source"),
            true,
            evolution_class,
            EVOLUTION_SOURCE_STORAGE,
        ));
        out.push(claim(
            ns,
            EVOLUTION_DATA_CLAIM,
            helm_labels("evolution-data"),
            true,
            None,
            EVOLUTION_CLAIM_DATA_STORAGE,
        ));
    }

    let app_data = match inputs.profile {
        Profile::Multi => APP_DATA_CLAIM_MULTI,
        Profile::Single | Profile::Standard => APP_DATA_CLAIM_SINGLE,
    };
    out.push(claim(
        ns,
        app_data,
        helm_labels("gateway-data"),
        true,
        None,
        APP_DATA_STORAGE,
    ));

    out.push(claim(
        ns,
        GIT_MIRROR_CLAIM,
        helm_labels(COMPONENT_SECURITY_GATEWAY),
        false,
        None,
        GIT_STORAGE,
    ));

    // k3s-single mounts the host bare repo directly; the pvc mode exists on the
    // multi-site and standard profiles only.
    if inputs.profile != Profile::Single {
        let remote_class = match inputs.profile {
            Profile::Multi => Some(super::support::LOCAL_RETAIN_CLASS),
            Profile::Standard => None,
            Profile::Single => unreachable!(),
        };
        let remote_claim = if inputs.profile == Profile::Multi {
            GIT_REMOTE_V2_CLAIM
        } else {
            GIT_REMOTE_CLAIM
        };
        out.push(claim(
            ns,
            remote_claim,
            name_component("evolution"),
            true,
            remote_class,
            GIT_STORAGE,
        ));
    }

    // The app-side bare repo is a separate claim only where the app and
    // evolution sit on different sites (multi-site).
    if inputs.profile == Profile::Multi {
        out.push(claim(
            ns,
            APP_GIT_REMOTE_MULTI,
            helm_labels("gateway-git-remote"),
            true,
            Some(LOCAL_PATH_CLASS),
            GIT_STORAGE,
        ));
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::test_fixtures;

    fn pvcs(profile: Profile) -> Vec<Value> {
        let mut inputs = test_fixtures::a();
        inputs.profile = profile;
        render(&inputs)
    }

    fn named<'a>(docs: &'a [Value], name: &str) -> &'a Value {
        docs.iter()
            .find(|d| d["kind"] == "PersistentVolumeClaim" && d["metadata"]["name"] == name)
            .unwrap_or_else(|| panic!("missing PVC {name}"))
    }

    #[test]
    fn each_profile_emits_the_claims_the_chart_renders() {
        let single = pvcs(Profile::Single);
        let names: Vec<_> = single
            .iter()
            .map(|d| d["metadata"]["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"cogneva-backup-pvc"));
        assert!(names.contains(&"cogneva-data-pvc"));
        assert!(names.contains(&"cogneva-evolution-pvc"));
        assert!(names.contains(&"cogneva-evolution-source-pvc"));
        assert!(names.contains(&"cogneva-evolution-data-pvc"));
        assert!(names.contains(&"cogneva-git-mirror-pvc"));
        assert!(!names.contains(&"cogneva-git-remote-pvc"));
        assert_eq!(names.len(), 6);

        let multi = pvcs(Profile::Multi);
        let names: Vec<_> = multi
            .iter()
            .map(|d| d["metadata"]["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"app-data-new"));
        assert!(names.contains(&"app-git-remote-new"));
        assert!(names.contains(&"cogneva-evolution-v2-sandbox"));
        assert!(names.contains(&"cogneva-evolution-v2-data"));
        assert!(names.contains(&"cogneva-git-remote-v2"));
        assert!(!names.contains(&"cogneva-evolution-pvc"));
        assert!(!names.contains(&"cogneva-evolution-source-pvc"));
        assert!(!names.contains(&"cogneva-evolution-data-pvc"));
        assert!(!names.contains(&"cogneva-git-remote-pvc"));
        assert!(!names.contains(&"cogneva-data-pvc"));
        assert_eq!(names.len(), 7);

        let standard = pvcs(Profile::Standard);
        let names: Vec<_> = standard
            .iter()
            .map(|d| d["metadata"]["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"cogneva-data-pvc"));
        assert!(names.contains(&"cogneva-git-remote-pvc"));
        assert!(!names.contains(&"app-git-remote-new"));
        assert_eq!(names.len(), 7);
    }

    #[test]
    fn the_storage_classes_follow_the_profile() {
        let single = pvcs(Profile::Single);
        assert_eq!(
            named(&single, "cogneva-evolution-pvc")["spec"]["storageClassName"],
            "local-path"
        );
        assert!(named(&single, "cogneva-evolution-data-pvc")["spec"]
            .get("storageClassName")
            .is_none());
        assert_eq!(
            named(&single, "cogneva-backup-pvc")["spec"]["resources"]["requests"]["storage"],
            "14Gi"
        );
        assert_eq!(
            named(&single, "cogneva-evolution-pvc")["spec"]["resources"]["requests"]["storage"],
            "30Gi"
        );
        assert_eq!(
            named(&single, "cogneva-evolution-source-pvc")["spec"]["resources"]["requests"]
                ["storage"],
            "192Gi"
        );
        assert_eq!(
            named(&single, "cogneva-evolution-data-pvc")["spec"]["resources"]["requests"]
                ["storage"],
            "64Gi"
        );
        assert_eq!(
            named(&single, "cogneva-data-pvc")["spec"]["resources"]["requests"]["storage"],
            "24Gi"
        );

        let multi = pvcs(Profile::Multi);
        assert_eq!(
            named(&multi, "cogneva-git-remote-v2")["spec"]["storageClassName"],
            "cogneva-local-retain"
        );
        assert_eq!(
            named(&multi, "cogneva-evolution-v2-sandbox")["spec"]["storageClassName"],
            "local-path"
        );
        assert_eq!(
            named(&multi, "cogneva-evolution-v2-sandbox")["spec"]["resources"]["requests"]
                ["storage"],
            "30Gi"
        );
        assert_eq!(
            named(&multi, "cogneva-evolution-v2-data")["spec"]["storageClassName"],
            "local-path"
        );
        assert_eq!(
            named(&multi, "cogneva-evolution-v2-data")["spec"]["resources"]["requests"]["storage"],
            "10Gi"
        );
        assert_eq!(
            named(&multi, "cogneva-git-remote-v2")["spec"]["resources"]["requests"]["storage"],
            "5Gi"
        );
        assert_eq!(
            named(&multi, "app-git-remote-new")["spec"]["storageClassName"],
            "local-path"
        );

        let standard = pvcs(Profile::Standard);
        assert!(named(&standard, "cogneva-evolution-pvc")["spec"]
            .get("storageClassName")
            .is_none());
        assert!(named(&standard, "cogneva-git-remote-pvc")["spec"]
            .get("storageClassName")
            .is_none());
    }

    #[test]
    fn the_keep_policy_and_git_mirror_exception_match_the_chart() {
        let docs = pvcs(Profile::Multi);
        for name in [
            "cogneva-backup-pvc",
            "cogneva-evolution-v2-sandbox",
            "cogneva-evolution-v2-data",
            "app-data-new",
            "cogneva-git-remote-v2",
            "app-git-remote-new",
        ] {
            assert_eq!(
                named(&docs, name)["metadata"]["annotations"]["helm.sh/resource-policy"],
                "keep",
                "{name} must survive uninstall"
            );
        }
        assert!(
            named(&docs, "cogneva-git-mirror-pvc")["metadata"]
                .get("annotations")
                .is_none(),
            "the rebuildable git mirror must not carry the keep policy"
        );
        assert_eq!(
            named(&docs, "cogneva-git-mirror-pvc")["spec"]["resources"]["requests"]["storage"],
            "5Gi"
        );
    }
}
