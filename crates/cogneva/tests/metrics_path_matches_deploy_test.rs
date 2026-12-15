//! 部署侧拼 `/metrics` 的 URL 与 Rust 常量必须指向同一个值。
//!
//! 生产源里路径只声明一次（`cog-core::contract::observability::METRICS_PATH`），
//! 渲染器把它写进交付清单的抓取 URL。两边各写一份时，改路径不会报错：Rust 在
//! 旧路径上答、抓取端在新路径上拿 404，读数看起来只是「这个 Pod 很安静」。所以
//! 这里把每个 profile 现场渲染出来的清单里的抓取 URL 与 Rust 常量逐字比对。
//!
//! `42-statefulset-postgres.yaml` 里 Postgres exporter 自己的 `path: /metrics`
//! 属于它的面，不走这些 env，不在此列；`/metrics` 只出现在注释或这个 exporter
//! 抓取面时不算第二份路径。

use crate::common;

use common::routes::{read, rendered_root, walk};
use common::yaml::docs;

fn profiles_in(root: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(root)
        .unwrap_or_else(|e| panic!("{}: {e}", root.display()))
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    assert!(
        !names.is_empty(),
        "{} 下一个 profile 渲染目录都没有：判据没有题目",
        root.display()
    );
    names
}

fn env_values(doc: &serde_yaml::Value, name: &str, out: &mut Vec<String>) {
    match doc {
        serde_yaml::Value::Mapping(map) => {
            if map.get("name").and_then(|v| v.as_str()) == Some(name) {
                if let Some(value) = map.get("value").and_then(|v| v.as_str()) {
                    out.push(value.to_string());
                }
            }
            for (_, child) in map {
                env_values(child, name, out);
            }
        }
        serde_yaml::Value::Sequence(items) => {
            for item in items {
                env_values(item, name, out);
            }
        }
        _ => {}
    }
}

#[test]
fn every_rendered_scrape_url_ends_at_the_rust_metrics_path() {
    let root = rendered_root();
    let expected = cog_core::contract::observability::METRICS_PATH;
    let mut seen = 0usize;
    for profile in profiles_in(&root) {
        let mut files = Vec::new();
        walk(&root.join(&profile), &["yaml", "yml"], &mut files);
        files.sort();
        for path in files {
            let text = read(&path);
            for doc in docs(&text, &path.display().to_string()) {
                for env_name in [
                    "COGNEVA_CLAIM_STORE_METRICS_URL",
                    "COGNEVA_GITOPS_METRICS_URL",
                ] {
                    let mut values = Vec::new();
                    env_values(&doc, env_name, &mut values);
                    for value in values {
                        let url = value.trim_end_matches('/');
                        assert!(
                            url.ends_with(&format!("/{}", expected.trim_start_matches('/'))),
                            "{} 的 {env_name} 是 {value:?}，没有落在 Rust 常量 {expected:?} 上：\
                             部署侧会去抓旧路径，而进程在另一个路径上答",
                            path.display()
                        );
                        seen += 1;
                    }
                }
            }
        }
    }
    assert!(
        seen >= 2,
        "只找到 {seen} 处抓取 URL（至少要覆盖 claim-store 与 gitops 两处）：判据没有题目"
    );
}

#[test]
fn rendered_containers_do_not_compose_a_second_metrics_path() {
    let root = rendered_root();
    let expected = cog_core::contract::observability::METRICS_PATH.trim_start_matches('/');
    let mut offenders = Vec::new();
    let mut seen = 0usize;
    for profile in profiles_in(&root) {
        let mut files = Vec::new();
        walk(&root.join(&profile), &["yaml", "yml"], &mut files);
        files.sort();
        for path in files {
            let text = read(&path);
            for doc in docs(&text, &path.display().to_string()) {
                let mut envs = Vec::new();
                collect_metrics_envs(&doc, &mut envs);
                for (name, value) in envs {
                    if !value.contains("://") {
                        continue;
                    }
                    seen += 1;
                    if !value
                        .trim_end_matches('/')
                        .ends_with(&format!("/{expected}"))
                    {
                        offenders.push(format!("{} {name}={value}", path.display()));
                    }
                }
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "渲染产物里出现了指向别的 metrics 路径的抓取地址：\n{}",
        offenders.join("\n")
    );
    assert!(
        seen >= 2,
        "只找到 {seen} 处 METRICS 类 URL env（至少要覆盖 claim-store 与 gitops）：判据没有题目"
    );
}

fn collect_metrics_envs(doc: &serde_yaml::Value, out: &mut Vec<(String, String)>) {
    match doc {
        serde_yaml::Value::Mapping(map) => {
            if let (Some(name), Some(value)) = (
                map.get("name").and_then(|v| v.as_str()),
                map.get("value").and_then(|v| v.as_str()),
            ) {
                if name.ends_with("METRICS_URL") || name.contains("METRICS_URL") {
                    out.push((name.to_string(), value.to_string()));
                }
            }
            for (_, child) in map {
                collect_metrics_envs(child, out);
            }
        }
        serde_yaml::Value::Sequence(items) => {
            for item in items {
                collect_metrics_envs(item, out);
            }
        }
        _ => {}
    }
}
