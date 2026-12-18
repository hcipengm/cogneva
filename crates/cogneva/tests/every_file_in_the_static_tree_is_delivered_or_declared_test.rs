//! CC37 / A44 / A45: the static `deploy/k3s` tree no longer carries renderer-derived
//! manifests. The typed renderer is the only source; this test keeps the static tree
//! from quietly growing a second topology back.

use crate::common;

use common::routes::repo_root;

use std::collections::BTreeSet;

/// Handwritten files allowed at the top of deploy/k3s besides README/scripts.
const ALLOWED_TOP_YAML: &[&str] = &["ingress-nginx-values.yaml"];

#[test]
fn deploy_k3s_holds_only_handwritten_inputs_not_renderer_derived_manifests() {
    let k3s = repo_root().join("deploy/k3s");
    let mut top_yaml = BTreeSet::new();
    for entry in std::fs::read_dir(&k3s).unwrap_or_else(|e| panic!("{}: {e}", k3s.display())) {
        let path = entry.expect("dir entry").path();
        if path.extension().and_then(|e| e.to_str()) == Some("yaml") {
            top_yaml.insert(path.file_name().unwrap().to_string_lossy().into_owned());
        }
    }
    let allowed: BTreeSet<String> = ALLOWED_TOP_YAML.iter().map(|s| s.to_string()).collect();
    assert_eq!(
        top_yaml, allowed,
        "deploy/k3s 顶层只允许手写输入 {allowed:?}；渲染派生静态清单已退场"
    );
    assert!(
        !k3s.join("kustomization.yaml").exists(),
        "deploy/k3s/kustomization.yaml 已退场；静态清单不能再作为交付面"
    );
    let examples = k3s.join("examples/secret.yaml");
    assert!(
        examples.is_file(),
        "examples/secret.yaml 是手写例子，应保留"
    );
    let observability = k3s.join("observability/manifests");
    assert!(
        observability.is_dir(),
        "observability/manifests 是手写监控输入，应保留"
    );
    // No static PV/PVC anywhere in the retained handwritten surface.
    let mut yaml_files = Vec::new();
    common::routes::walk(&k3s, &["yaml", "yml"], &mut yaml_files);
    for path in yaml_files {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            !text.contains("kind: PersistentVolumeClaim")
                && !text.contains("kind: PersistentVolume"),
            "{}: 静态 PV/PVC 不可保留（唯一来源是渲染器动态/卷模板）",
            path.display()
        );
    }
}
