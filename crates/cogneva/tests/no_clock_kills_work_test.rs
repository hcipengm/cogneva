//! 部署面不许再把「到点杀工作」的固定钟加回来。
//!
//! 时钟界只在三种形状下允许存在：等待器（到点只让位）、带归因的 stall 杀、
//! 外部硬限。`activeDeadlineSeconds` 是第一种之外的东西：它按钟杀掉整件活，且不区分
//! 「在动」与「空转」。本门判部署清单里没有它（注释除外）。
//!
//! 没有这次改动这条会红：没有它时，把 `activeDeadlineSeconds` 加回一个 CronJob 不会
//! 有任何命令失败。

use crate::common::routes::repo_root;

/// 去掉 CRD 的 OpenAPI schema 段：那里写 `activeDeadlineSeconds` 是在描述 PodSpec
/// 的字段（第三方 operator 的 CRD 自带），不是我们的清单在按钟杀活。按缩进跳过
/// `openAPIV3Schema:` 之下的全部行，缩进回到 schema 行时继续判。
fn without_crd_schemas(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut schema_indent: Option<usize> = None;
    for line in text.lines() {
        let indent = line.len() - line.trim_start().len();
        if let Some(inner) = schema_indent {
            if line.trim().is_empty() || indent > inner {
                continue;
            }
            schema_indent = None;
        }
        if line.trim_start().starts_with("openAPIV3Schema:") {
            schema_indent = Some(indent);
            continue;
        }
        out.push(line.to_string());
    }
    out
}

fn production_lines(text: &str) -> impl Iterator<Item = &str> {
    // 两种注释都在这里退场：YAML 的 `#` 行，以及配置 JSON 里那几段
    // `_comment` 文本（它们会点名被拆掉的键，作为说明而非部署值）。
    text.lines().filter(|line| {
        let text = line.trim_start();
        !text.starts_with('#') && !text.starts_with("\"_comment\"")
    })
}

#[test]
fn no_deployed_job_is_killed_by_a_clock() {
    let root = repo_root();
    let mut offenders = Vec::new();
    for base in ["deploy"] {
        let dir = root.join(base);
        let mut stack = vec![dir];
        while let Some(path) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&path) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                let suffix = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or_default();
                if !matches!(suffix, "yaml" | "yml") {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&path) else {
                    continue;
                };
                for (index, line) in
                    production_lines(&without_crd_schemas(&text).join("\n")).enumerate()
                {
                    if line.contains("activeDeadlineSeconds") {
                        offenders.push(format!(
                            "{}:{}",
                            path.strip_prefix(&root).unwrap_or(&path).display(),
                            index + 1
                        ));
                    }
                }
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "部署清单里出现了到点杀整件活的固定钟：{}",
        offenders.join(", ")
    );
}
