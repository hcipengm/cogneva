//! CC37 / A44 / A45：静态 `deploy/k3s` 树不再携带任何手写/派生清单。
//!
//! 应用拓扑与观测栈清单的唯一正本都是 `crates/cogneva/src/render/` 的 typed
//! renderer；读取端现场生成 `deploy/rendered/` 与 `deploy/observability/`。
//! 这个测试防止手写 YAML 又回到静态树里。

use crate::common;

use common::routes::repo_root;

use std::collections::BTreeSet;

#[test]
fn deploy_k3s_holds_no_handwritten_yaml_manifests() {
    let k3s = repo_root().join("deploy/k3s");
    let mut yaml_files = Vec::new();
    if k3s.is_dir() {
        common::routes::walk(&k3s, &["yaml", "yml"], &mut yaml_files);
    }
    let names: BTreeSet<String> = yaml_files
        .iter()
        .map(|path| {
            path.strip_prefix(&k3s)
                .unwrap_or(path)
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert!(
        names.is_empty(),
        "deploy/k3s 下不应再有任何手写 YAML（派生清单与观测栈都迁入 typed renderer）：{names:?}"
    );
    assert!(
        !k3s.join("kustomization.yaml").exists(),
        "deploy/k3s/kustomization.yaml 已退场；静态清单不能再作为交付面"
    );
    assert!(
        !k3s.join("observability").exists(),
        "观测栈清单/values/夹具已迁入渲染器生成的 deploy/observability，deploy/k3s/observability 不再存在"
    );
}
