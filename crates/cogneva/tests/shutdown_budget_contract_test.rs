//! 关停面的宽限期与排空预算：渲染器只留一份策略常量，交付的每个工作负载都从它取。
//!
//! 预算不是一个独立旋钮：它是 Pod 宽限期减去收尾余量。两处各写一个数，改了一处
//! 另一处不动，进程在 kubelet 的 SIGKILL 之前还没排空完——现象是排空超时、在飞的
//! 回合被硬杀，而两侧各自都「对」：编译通过，清单 apply 成功。
//!
//! 判据读渲染产物与静态清单里的真实字段，策略常量来自
//! `cogneva::render::defaults`：改窗口/余量，渲染出的 env 跟着变（由下面两条
//! 测试守住）。

use crate::common;

use common::routes::{read, rendered_root, repo_root, walk};

/// 进程读到的那份配置。
const JSON: &str = "deploy/assets/files/cogneva.json";
/// 把算出来的预算交给进程的那个环境变量。
const BUDGET_ENV: &str = "COGNEVA_SHUTDOWN_TIMEOUT_MS";
/// 进程读预算的配置路径。
const BUDGET_PATH: &str = "system.shutdown_timeout_ms";
/// 渲染交付树里两个会执行模型回合的工作负载（k3s-single 现场渲染）。
const RENDERED_DEPLOYMENTS: &[(&str, &str)] = &[
    ("cogneva", "k3s-single/41-deployment-cogneva.yaml"),
    (
        "cogneva-evolution",
        "k3s-single/41-deployment-cogneva-evolution.yaml",
    ),
];

fn json_document() -> serde_json::Value {
    let text = read(&repo_root().join(JSON));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{JSON} does not parse: {e}"))
}

/// 一份清单里的一个数字字段。
fn rendered_field(text: &str, field: &str) -> Option<u64> {
    let prefix = format!("{field}:");
    text.lines().find_map(|line| {
        line.trim()
            .strip_prefix(prefix.as_str())
            .and_then(|rest| rest.trim().trim_matches('"').parse::<u64>().ok())
    })
}

/// 一份清单里某个环境变量的值。
fn rendered_env(text: &str, name: &str) -> Option<String> {
    let needle = format!("- name: {name}");
    let lines: Vec<&str> = text.lines().collect();
    for (index, line) in lines.iter().enumerate() {
        if line.trim() != needle {
            continue;
        }
        for follower in lines.iter().skip(index + 1).take(3) {
            if let Some(rest) = follower.trim().strip_prefix("value:") {
                return Some(
                    rest.trim()
                        .trim_matches(|c| c == '"' || c == '\'')
                        .to_string(),
                );
            }
        }
    }
    None
}

#[test]
fn the_shutdown_margin_fits_inside_the_grace_period() {
    use cogneva::render::defaults::{
        SHUTDOWN_BUDGET_MS, SHUTDOWN_GRACE_SECONDS, SHUTDOWN_TEARDOWN_MARGIN_MS,
    };
    let grace_ms = SHUTDOWN_GRACE_SECONDS * 1000;
    assert!(
        SHUTDOWN_TEARDOWN_MARGIN_MS < grace_ms,
        "teardown margin ({SHUTDOWN_TEARDOWN_MARGIN_MS} ms) does not fit inside grace ({grace_ms} ms)"
    );
    assert_eq!(
        SHUTDOWN_BUDGET_MS,
        grace_ms - SHUTDOWN_TEARDOWN_MARGIN_MS,
        "drain budget must be derived from grace minus margin, never an independent number"
    );
}

/// 那个环境变量在交付的配置里有映射，否则注入了也不写任何字段。
#[test]
fn the_budget_environment_variable_is_mapped_to_the_field_the_process_reads() {
    let document = json_document();
    let mapped = document
        .get("env")
        .and_then(|e| e.get(BUDGET_ENV))
        .and_then(|v| v.as_str());
    assert_eq!(
        mapped,
        Some(BUDGET_PATH),
        "{JSON} no longer maps {BUDGET_ENV} to {BUDGET_PATH}: the manifests set the variable, \
         the loader drops it, and the process drains under the file's default"
    );
}

/// 渲染产物里每个 profile 的两个执行模型回合的工作负载都带正确的宽限与预算。
#[test]
fn every_rendered_profile_carries_the_derived_budget() {
    use cogneva::render::defaults::{SHUTDOWN_BUDGET_MS, SHUTDOWN_GRACE_SECONDS};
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
            assert_eq!(
                rendered_env(&text, BUDGET_ENV),
                Some(SHUTDOWN_BUDGET_MS.to_string()),
                "{} ({name}) does not render {BUDGET_ENV} = {SHUTDOWN_BUDGET_MS}",
                path.display()
            );
            checked += 1;
        }
    }
    assert!(checked >= 6, "only checked {checked} workload manifests");
}

/// 渲染产物带着同一个宽限与预算。
#[test]
fn the_rendered_manifests_carry_the_derived_budget() {
    use cogneva::render::defaults::{SHUTDOWN_BUDGET_MS, SHUTDOWN_GRACE_SECONDS};
    let rendered = rendered_root();
    for (name, relative) in RENDERED_DEPLOYMENTS {
        let text = read(&rendered.join(relative));
        assert_eq!(
            rendered_field(&text, "terminationGracePeriodSeconds"),
            Some(SHUTDOWN_GRACE_SECONDS),
            "{relative} ({name}) renders a grace period other than {SHUTDOWN_GRACE_SECONDS}"
        );
        assert_eq!(
            rendered_env(&text, BUDGET_ENV),
            Some(SHUTDOWN_BUDGET_MS.to_string()),
            "{relative} ({name}) does not render {BUDGET_ENV} = {SHUTDOWN_BUDGET_MS}"
        );
    }
}
