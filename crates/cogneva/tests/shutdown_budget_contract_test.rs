//! 关停面的宽限期：渲染器只留一份策略常量，交付的每个工作负载都从它取。
//!
//! 排空不再有一个到点让位的固定预算；宽限期只负责不让 kubelet 把排空中的回合
//! 硬杀，因此它取运行时可表示的最大秒数。判据读渲染产物里的真实字段。

use crate::common;

use common::routes::{read, rendered_root, walk};

/// 渲染交付树里两个会执行模型回合的工作负载（k3s-single 现场渲染）。
const RENDERED_DEPLOYMENTS: &[(&str, &str)] = &[
    ("cogneva", "k3s-single/41-deployment-cogneva.yaml"),
    (
        "cogneva-evolution",
        "k3s-single/41-deployment-cogneva-evolution.yaml",
    ),
];

/// 一份清单里的一个数字字段。
fn rendered_field(text: &str, field: &str) -> Option<u64> {
    let prefix = format!("{field}:");
    text.lines().find_map(|line| {
        line.trim()
            .strip_prefix(prefix.as_str())
            .and_then(|rest| rest.trim().trim_matches('"').parse::<u64>().ok())
    })
}

/// 渲染产物里每个 profile 的两个执行模型回合的工作负载都带无停杀宽限。
#[test]
fn every_rendered_profile_carries_the_derived_budget() {
    use cogneva::render::defaults::SHUTDOWN_GRACE_SECONDS;
    let root = rendered_root();
    let mut files = Vec::new();
    walk(&root, &["yaml", "yml"], &mut files);
    files.sort();
    let mut profiles: Vec<String> = files
        .iter()
        .filter_map(|p| {
            p.strip_prefix(&root)
                .ok()?
                .components()
                .next()
                .map(|c| c.as_os_str().to_string_lossy().to_string())
        })
        .collect();
    profiles.sort();
    profiles.dedup();
    assert!(
        profiles.len() >= 3,
        "rendered profiles missing: {profiles:?}"
    );

    let mut checked = 0usize;
    for (name, _) in [("cogneva", ""), ("cogneva-evolution", "")] {
        let needle = if name == "cogneva" {
            "41-deployment-cogneva.yaml"
        } else {
            "41-deployment-cogneva-evolution.yaml"
        };
        for profile in &profiles {
            let path = root.join(profile).join(needle);
            let text = read(&path);
            assert_eq!(
                rendered_field(&text, "terminationGracePeriodSeconds"),
                Some(SHUTDOWN_GRACE_SECONDS),
                "{} ({name}) renders a grace period other than {SHUTDOWN_GRACE_SECONDS}",
                path.display()
            );
            checked += 1;
        }
    }
    assert!(checked >= 6, "only checked {checked} workload manifests");
}

/// 渲染产物带着同一个宽限。
#[test]
fn the_rendered_manifests_carry_the_derived_budget() {
    use cogneva::render::defaults::SHUTDOWN_GRACE_SECONDS;
    let rendered = rendered_root();
    for (name, relative) in RENDERED_DEPLOYMENTS {
        let text = read(&rendered.join(relative));
        assert_eq!(
            rendered_field(&text, "terminationGracePeriodSeconds"),
            Some(SHUTDOWN_GRACE_SECONDS),
            "{relative} ({name}) renders a grace period other than {SHUTDOWN_GRACE_SECONDS}"
        );
    }
}
