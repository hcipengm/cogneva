//! 可观察面声明：一件活做完之后，世界里的哪一面会改变、由谁观察、怎样规范化。
//!
//! 流程本身不认识代码树、对象存储或设备；它只知道任务声明了哪些面，按声明的
//! 适配器取前后快照并算内容指纹。声明由 planner 自动产出或由结构化入口映射，
//! 不由属主手填。

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 任务输入里保存可观察面声明的键。
pub const OBSERVABLE_SURFACES_KEY: &str = "observable_surfaces";

/// 一个可观察面：观察什么、怎么读、怎么规范化、期望的字面量。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ObservableSurface {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub kind: String,
    pub selector: String,
    pub adapter: String,
    #[serde(default)]
    pub read_params: Value,
    #[serde(default)]
    pub canonicalization: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_literal: Option<Value>,
}

/// 从 task.input 读出一组可观察面声明；没有就返回空列表。
pub fn surfaces_from_input(input: &Value) -> Vec<ObservableSurface> {
    input
        .get(OBSERVABLE_SURFACES_KEY)
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default()
}

/// 声明了没有可用适配器的面时返回 `unmeasured` 原因；空表示全部可观察。
pub fn unmeasured_reason(surfaces: &[ObservableSurface]) -> Option<String> {
    surfaces.iter().find_map(|surface| {
        let kind = surface.kind.trim();
        let selector = surface.selector.trim();
        let adapter = surface.adapter.trim();
        if kind.is_empty() || selector.is_empty() {
            return Some(format!(
                "unmeasured: 可观察面声明缺少可定位的 kind/selector：kind={kind:?} selector={selector:?}"
            ));
        }
        if kind != "code_tree" || adapter != "git_diff" {
            return Some(format!(
                "unmeasured: 可观察面 {} ({}) 没有可用观察适配器 {}",
                surface.kind, surface.selector, surface.adapter
            ));
        }
        let literal_unmeasurable = match &surface.expected_literal {
            None => false,
            Some(Value::Null) => true,
            Some(Value::String(text)) => text.trim().is_empty(),
            Some(_) => false,
        };
        if literal_unmeasurable {
            return Some(format!(
                "unmeasured: 可观察面 {} ({}) 的 expected_literal 不可测",
                surface.kind, surface.selector
            ));
        }
        None
    })
}

/// 一段 diff 的内容指纹：只含路径与新增/删除行，不含基线 rev、index 行、
/// hunk 头与上下文行。rebase 后内容相同则指纹相同。
pub fn normalized_diff_fingerprint(diff: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut current = String::new();
    let mut by_path: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for line in diff.lines() {
        if let Some(rest) = line.strip_prefix("diff --git a/") {
            if let Some((a, b)) = rest.split_once(" b/") {
                current = if a == b { a.to_string() } else { b.to_string() };
                by_path.entry(current.clone()).or_default();
            }
            continue;
        }
        if current.is_empty() {
            continue;
        }
        if line.starts_with("+++ ") || line.starts_with("--- ") {
            continue;
        }
        if line.starts_with('+') || line.starts_with('-') {
            by_path
                .entry(current.clone())
                .or_default()
                .push(line.to_string());
        }
    }
    let mut canonical = String::new();
    for (path, lines) in by_path {
        canonical.push_str(&path);
        canonical.push('\n');
        for line in lines {
            canonical.push_str(&line);
            canonical.push('\n');
        }
    }
    let digest = Sha256::digest(canonical.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unlocatable_surface_declaration_is_unmeasured() {
        let missing_selector = ObservableSurface {
            id: None,
            kind: "code_tree".into(),
            selector: " ".into(),
            adapter: "git_diff".into(),
            read_params: Value::Null,
            canonicalization: String::new(),
            expected_literal: None,
        };
        assert!(unmeasured_reason(std::slice::from_ref(&missing_selector))
            .expect("no selector must be unmeasured")
            .contains("缺少可定位"));
    }

    #[test]
    fn a_blank_expected_literal_is_unmeasured() {
        let blank = ObservableSurface {
            id: None,
            kind: "code_tree".into(),
            selector: "crates".into(),
            adapter: "git_diff".into(),
            read_params: Value::Null,
            canonicalization: String::new(),
            expected_literal: Some(Value::String("  ".into())),
        };
        assert!(unmeasured_reason(std::slice::from_ref(&blank))
            .expect("blank literal must be unmeasured")
            .contains("expected_literal"));
    }

    #[test]
    fn normalized_diff_ignores_base_and_hunk_headers_but_not_edited_lines() {
        let old = "diff --git a/src/x.rs b/src/x.rs\nindex 1..2\n--- a/src/x.rs\n+++ b/src/x.rs\n@@ -1 +1 @@\n-old\n+new\n";
        let rebased = "diff --git a/src/x.rs b/src/x.rs\nindex 3..4\n--- a/src/x.rs\n+++ b/src/x.rs\n@@ -40 +40 @@\n-old\n+new\n";
        assert_eq!(
            normalized_diff_fingerprint(old),
            normalized_diff_fingerprint(rebased)
        );
        assert_ne!(
            normalized_diff_fingerprint(old),
            normalized_diff_fingerprint(&old.replace("+new", "+changed"))
        );
    }

    #[test]
    fn a_surface_declaration_round_trips() {
        let surface = ObservableSurface {
            id: Some("N1".into()),
            kind: "code_tree".into(),
            selector: "crates/x/src/lib.rs".into(),
            adapter: "git_diff".into(),
            read_params: serde_json::json!({"unified": 0}),
            canonicalization: "paths+lines".into(),
            expected_literal: Some(serde_json::json!("fn ok")),
        };
        let value = serde_json::to_value(&surface).unwrap();
        let back: ObservableSurface = serde_json::from_value(value).unwrap();
        assert_eq!(back, surface);
        let input = serde_json::json!({ OBSERVABLE_SURFACES_KEY: [surface] });
        assert_eq!(surfaces_from_input(&input).len(), 1);
    }

    #[test]
    fn a_surface_without_a_registered_adapter_is_unmeasured() {
        let code = ObservableSurface {
            id: Some("N1".into()),
            kind: "code_tree".into(),
            selector: "crates/x/src/lib.rs".into(),
            adapter: "git_diff".into(),
            read_params: serde_json::json!({}),
            canonicalization: "paths+lines".into(),
            expected_literal: None,
        };
        assert!(unmeasured_reason(std::slice::from_ref(&code)).is_none());
        let other = ObservableSurface {
            kind: "database".into(),
            selector: "users".into(),
            adapter: "sql_query".into(),
            ..code
        };
        assert!(unmeasured_reason(std::slice::from_ref(&other))
            .expect("unmeasured")
            .starts_with("unmeasured:"));
    }
}
