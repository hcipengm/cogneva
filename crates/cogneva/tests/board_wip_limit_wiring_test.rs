//! 看板列上限这条通路：代码里读的那个名字，必须能从渲染产物走到 Pod 的 env。
//!
//! 要修的坏法是「开关在代码里、部署面没有它的名字」：进程读
//! `COGNEVA_BOARD_WIP_LIMITS`，而渲染出的 ConfigMap 没有这一行——每个 Pod 读到的
//! 都是「没配」，运维写下的上限一条也拦不住，而且**没有任何读数会说这件事**：
//! 没配与配了没生效在发布侧是同一个行为（照发），在看板读面上是同一个空白
//! （`wip_limit: null`）。
//!
//! 名字从代码里的常量取，不在这里另抄一份；判据读每个 profile 现场渲染出来的
//! `cogneva-config` ConfigMap，并与静态清单那条路径对齐。

use crate::common;

use common::routes::{read, read_repo, rendered_root, walk};
use common::yaml::docs;

const K3S_CONFIGMAP: &str = "deploy/k3s/configmap.yaml";

fn rendered_wip_values() -> Vec<(String, String)> {
    let root = rendered_root();
    let mut found = Vec::new();
    let profiles: Vec<String> = std::fs::read_dir(&root)
        .unwrap_or_else(|e| panic!("{}: {e}", root.display()))
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    for profile in profiles {
        let mut files = Vec::new();
        walk(&root.join(&profile), &["yaml", "yml"], &mut files);
        for path in files {
            let text = read(&path);
            for doc in docs(&text, &path.display().to_string()) {
                if doc.get("kind").and_then(|v| v.as_str()) != Some("ConfigMap") {
                    continue;
                }
                if doc["metadata"]["name"].as_str() != Some(cog_core::topology::ENV_CONFIGMAP) {
                    continue;
                }
                if let Some(value) = doc["data"][cog_core::config::BOARD_WIP_LIMITS_ENV].as_str() {
                    found.push((profile.clone(), value.to_string()));
                }
            }
        }
    }
    found
}

#[test]
fn every_rendered_profile_delivers_the_env_name_with_a_usable_spec() {
    let found = rendered_wip_values();
    assert!(
        found.len() >= 3,
        "渲染产物里只有 {} 个 profile 带 {}：判据没有题目",
        found.len(),
        cog_core::config::BOARD_WIP_LIMITS_ENV
    );
    for (profile, value) in found {
        let (limits, problems) = cog_core::BoardWipLimits::from_spec(&value);
        assert!(
            problems.is_empty(),
            "{profile} 的 {} 发布侧读不动（{problems:?}）：写错的条目会被丢掉且不生效",
            cog_core::config::BOARD_WIP_LIMITS_ENV
        );
        assert!(
            limits.limit_for("scheduled").is_none(),
            "{profile} 配了 scheduled 的列上限：压下去的是派发而不是 token，长任务会把后面的短任务一起堵死"
        );
    }
}

/// 静态清单那条路径也要有这个名字：同一个交付经静态清单投递时这个开关不能缺席。
#[test]
fn the_k3s_static_configmap_carries_the_same_name() {
    let name = cog_core::config::BOARD_WIP_LIMITS_ENV;
    let static_manifest = read_repo(K3S_CONFIGMAP);
    assert!(
        static_manifest
            .lines()
            .any(|line| line.trim_start().starts_with(&format!("{name}:"))),
        "deploy/k3s/configmap.yaml 里没有 {name}：同一个部署经静态清单投递时这个开关不存在"
    );
}
