//! The persistent claims the application workloads and the backup keep (A45).
//!
//! The chart still ships these claims; the renderer now emits them from the
//! same per-profile shapes. Names, labels, keep-policy annotations and the
//! starting sizes follow the chart's per-profile render. A claim with no
//! declared starting size omits `resources.requests.storage` on purpose: the
//! admission layer (LimitRange's PersistentVolumeClaim defaults) supplies it.

use super::{Inputs, Profile};
use cog_core::topology::{COMPONENT_SECURITY_GATEWAY, LABEL_COMPONENT, LABEL_NAME};
use serde_json::{json, Map, Value};

const BACKUP_CLAIM: &str = "cogneva-backup-pvc";
const EVOLUTION_CLAIM: &str = "cogneva-evolution-pvc";
const EVOLUTION_SOURCE_CLAIM: &str = "cogneva-evolution-source-pvc";
const EVOLUTION_DATA_CLAIM: &str = "cogneva-evolution-data-pvc";
const GIT_MIRROR_CLAIM: &str = "cogneva-git-mirror-pvc";
const GIT_REMOTE_CLAIM: &str = "cogneva-git-remote-pvc";
const APP_DATA_CLAIM_SINGLE: &str = "cogneva-data-pvc";
const APP_DATA_CLAIM_MULTI: &str = "app-data-new";
const APP_GIT_REMOTE_MULTI: &str = "app-git-remote-new";

// cap: fixed — the live claim's declared starting size; the volume loop raises
// the live claim from measured usage and a bound claim cannot shrink.
const APP_DATA_STORAGE: &str = "24Gi";
// cap: fixed — the live bare-repo / git-mirror claim's declared starting size;
// see APP_DATA_STORAGE for why it is a starting declaration, not a dial.
const GIT_STORAGE: &str = "5Gi";

const LOCAL_PATH_CLASS: &str = "local-path";
const RETAIN_CLASS: &str = "cogneva-local-retain";
const MANAGED_BY: &str = "Helm";
const INSTANCE: &str = "cogneva";

fn helm_labels(component: &str) -> Value {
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
    storage: Option<&str>,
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
    if let Some(size) = storage {
        spec.insert("resources".into(), json!({"requests": {"storage": size}}));
    }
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
        None,
    ));

    let evolution_class = (inputs.profile != Profile::Standard).then_some(LOCAL_PATH_CLASS);
    out.push(claim(
        ns,
        EVOLUTION_CLAIM,
        helm_labels("evolution"),
        true,
        evolution_class,
        None,
    ));
    out.push(claim(
        ns,
        EVOLUTION_SOURCE_CLAIM,
        helm_labels("evolution-source"),
        true,
        evolution_class,
        None,
    ));
    out.push(claim(
        ns,
        EVOLUTION_DATA_CLAIM,
        helm_labels("evolution-data"),
        true,
        None,
        None,
    ));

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
        Some(APP_DATA_STORAGE),
    ));

    out.push(claim(
        ns,
        GIT_MIRROR_CLAIM,
        helm_labels(COMPONENT_SECURITY_GATEWAY),
        false,
        None,
        Some(GIT_STORAGE),
    ));

    // k3s-single mounts the host bare repo directly; the pvc mode exists on the
    // multi-site and standard profiles only.
    if inputs.profile != Profile::Single {
        let remote_class = match inputs.profile {
            Profile::Multi => Some(RETAIN_CLASS),
            Profile::Standard => None,
            Profile::Single => unreachable!(),
        };
        out.push(claim(
            ns,
            GIT_REMOTE_CLAIM,
            name_component("evolution"),
            true,
            remote_class,
            Some(GIT_STORAGE),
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
            Some(GIT_STORAGE),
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
        assert!(names.contains(&"cogneva-git-remote-pvc"));
        assert!(!names.contains(&"cogneva-data-pvc"));
        assert_eq!(names.len(), 8);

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
            named(&single, "cogneva-data-pvc")["spec"]["resources"]["requests"]["storage"],
            "24Gi"
        );

        let multi = pvcs(Profile::Multi);
        assert_eq!(
            named(&multi, "cogneva-git-remote-pvc")["spec"]["storageClassName"],
            "cogneva-local-retain"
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
            "cogneva-evolution-pvc",
            "app-data-new",
            "cogneva-git-remote-pvc",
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
