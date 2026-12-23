//! 可观察面声明：一件活做完之后，世界里的哪一面会改变、由谁观察、怎样规范化。
//!
//! 流程本身不认识代码树、对象存储或设备；它只知道任务声明了哪些面，按声明的
//! 适配器取前后快照并算内容指纹。声明由 planner 自动产出或由结构化入口映射，
//! 不由属主手填。适配器按名字登记：没有登记的适配器就是读不到，记 `unmeasured`。

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 任务输入里保存可观察面声明的键。
pub const OBSERVABLE_SURFACES_KEY: &str = "observable_surfaces";

/// 一个可观察面：观察什么、怎么读、怎样规范化、期望的字面量。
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

/// 一次观察看的世界：交付物、可选的编辑前后快照、工作区根与任务输入。
pub struct SurfaceWorld<'a> {
    /// 执行侧交出的产物三元组：`(name, artifact_type, content)`。
    pub artifacts: &'a [(String, String, String)],
    /// 编辑前快照；适配器按 selector 读取。
    pub before: Option<&'a Value>,
    /// 编辑后快照；适配器按 selector 读取。
    pub after: Option<&'a Value>,
    /// 需要读盘时的工作区根。
    pub root: Option<&'a std::path::Path>,
    /// 任务输入，供适配器读取读取参数或先前读数。
    pub task_input: &'a Value,
}

/// 一个观察适配器对某个面的一次读数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceObservation {
    /// 规范化后的世界读数。
    pub canonical: String,
    /// 规范化读数的内容指纹。
    pub fingerprint: String,
    /// 这一面在编辑后是否发生了变化。
    pub changed: bool,
    /// 变化是否落在声明面之内。
    pub changed_in_scope: bool,
    /// 越界等事实的说明，供完成判写给编辑侧。
    pub detail: Option<String>,
}

/// 按声明观察世界的一面。流程不按场景枚举适配器，只按名字取已登记的实现。
pub trait SurfaceAdapter: Send + Sync + std::fmt::Debug {
    fn name(&self) -> &str;

    fn observe(
        &self,
        surface: &ObservableSurface,
        world: &SurfaceWorld<'_>,
    ) -> Result<SurfaceObservation, String>;
}

/// 已登记的观察适配器集合。
#[derive(Clone, Default)]
pub struct SurfaceAdapterRegistry {
    adapters: BTreeMap<String, Arc<dyn SurfaceAdapter>>,
}

impl std::fmt::Debug for SurfaceAdapterRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SurfaceAdapterRegistry")
            .field("adapters", &self.adapters.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl SurfaceAdapterRegistry {
    /// 没有任何适配器的注册表：一切声明都读不到。
    pub fn empty() -> Self {
        Self {
            adapters: BTreeMap::new(),
        }
    }

    /// 带内置适配器的注册表：diff 产物与通用前后快照。
    pub fn with_builtin() -> Self {
        let mut registry = Self::empty();
        registry.register(Arc::new(GitDiffAdapter));
        registry.register(Arc::new(SnapshotAdapter));
        registry
    }

    pub fn register(&mut self, adapter: Arc<dyn SurfaceAdapter>) {
        let name = adapter.name().trim().to_string();
        if !name.is_empty() {
            self.adapters.insert(name, adapter);
        }
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn SurfaceAdapter>> {
        self.adapters.get(name.trim()).cloned()
    }

    pub fn adapter_names(&self) -> Vec<String> {
        self.adapters.keys().cloned().collect()
    }

    /// 声明本身立不立得住、适配器有没有登记；空表示全部可观察。
    pub fn unmeasured_reason(&self, surfaces: &[ObservableSurface]) -> Option<String> {
        surfaces.iter().find_map(|surface| {
            let kind = surface.kind.trim();
            let selector = surface.selector.trim();
            let adapter = surface.adapter.trim();
            if kind.is_empty() || selector.is_empty() {
                return Some(format!(
                    "unmeasured: 可观察面声明缺少可定位的 kind/selector：kind={kind:?} selector={selector:?}"
                ));
            }
            if adapter.is_empty() || self.get(adapter).is_none() {
                return Some(format!(
                    "unmeasured: 可观察面 {kind} ({selector}) 没有可用观察适配器 {adapter:?}"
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
                    "unmeasured: 可观察面 {kind} ({selector}) 的 expected_literal 不可测"
                ));
            }
            None
        })
    }

    /// 逐面观察；任何一面读不到都整批记 `unmeasured`。
    pub fn observe_all(
        &self,
        surfaces: &[ObservableSurface],
        world: &SurfaceWorld<'_>,
    ) -> Result<Vec<SurfaceObservation>, String> {
        if let Some(reason) = self.unmeasured_reason(surfaces) {
            return Err(reason);
        }
        let mut observations = Vec::with_capacity(surfaces.len());
        for surface in surfaces {
            let adapter = self.get(&surface.adapter).ok_or_else(|| {
                format!(
                    "unmeasured: 可观察面 {} ({}) 没有可用观察适配器 {:?}",
                    surface.kind, surface.selector, surface.adapter
                )
            })?;
            let observation = adapter.observe(surface, world).map_err(|reason| {
                format!(
                    "unmeasured: 可观察面 {} ({}) 读不到：{reason}",
                    surface.kind, surface.selector
                )
            })?;
            observations.push(observation);
        }
        Ok(observations)
    }
}

/// 声明了没有可用适配器的面时返回 `unmeasured` 原因；空表示全部可观察。
pub fn unmeasured_reason(surfaces: &[ObservableSurface]) -> Option<String> {
    SurfaceAdapterRegistry::with_builtin().unmeasured_reason(surfaces)
}

/// 直接把一组观察折成一个合计指纹；顺序与 id 固定，同一内容得到同一指纹。
pub fn combined_fingerprint(observations: &[SurfaceObservation]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    for observation in observations {
        hasher.update(observation.canonical.as_bytes());
        hasher.update([0]);
    }
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// 从一次观察取变更内容指纹；没有登记任何可观察面时返回 `None`。
pub fn observation_fingerprint(
    surfaces: &[ObservableSurface],
    world: &SurfaceWorld<'_>,
    registry: &SurfaceAdapterRegistry,
) -> Result<Option<String>, String> {
    if surfaces.is_empty() {
        return Ok(None);
    }
    let observations = registry.observe_all(surfaces, world)?;
    Ok(Some(combined_fingerprint(&observations)))
}

/// 把一段 diff 规范成「路径 + 新增/删除行」，不含基线 rev、index 行、hunk 头与上下文行。
pub fn normalized_diff_canonical(diff: &str) -> String {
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
        if let Some(rest) = line.strip_prefix("+++ ") {
            if let Some(path) = rest.strip_prefix("b/").or_else(|| rest.strip_prefix("./")) {
                current = path.trim().to_string();
                by_path.entry(current.clone()).or_default();
            }
            continue;
        }
        if line.starts_with("--- ") {
            continue;
        }
        if current.is_empty() {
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
    canonical
}

/// 终态原文的 sha256：验证结论身份 `(task_id, 终态文本哈希, 变更内容指纹)`
/// 的第一格，随判词一起落下，终态改写（`task.terminal_revised`）时旧结论失效。
pub fn terminal_sha256(terminal: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(terminal.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// 一条缓存下来的编辑改完验证结论是不是为这次身份算出的。
///
/// 身份三格缺一不可：任务 id（判词属于哪一条）、终态文本哈希（判的是哪一段话）、
/// 变更内容指纹（判的是哪一份世界读数）。旧判词没有带任务 id 时只比另外两格，
/// 因为它本来就挂在那一行任务上；新判词带了就必须相等。
pub fn cached_completion_review_matches(
    verdict: &Value,
    task_id: &str,
    terminal: &str,
    change_fingerprint: &str,
) -> bool {
    let same_terminal = verdict
        .get("terminal_sha256")
        .and_then(Value::as_str)
        .is_some_and(|stated| stated == terminal_sha256(terminal));
    let same_change = verdict
        .get("change_fingerprint")
        .and_then(Value::as_str)
        .is_some_and(|stated| stated == change_fingerprint);
    let same_task = match verdict.get("task_id").and_then(Value::as_str) {
        Some(stated) if !stated.trim().is_empty() => stated == task_id,
        _ => true,
    };
    same_terminal && same_change && same_task
}

/// 任务声明的可观察路径：范围、触点、点名文件与可观察面的 selector。
fn task_observable_selectors(task: &crate::Task) -> Vec<String> {
    let mut out = Vec::new();
    for key in ["scope", "touches", "named_files"] {
        let Some(value) = task.input.get(key) else {
            continue;
        };
        match value {
            Value::String(text) => out.extend(
                text.split([',', '，'])
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
            ),
            Value::Array(items) => out.extend(
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
            ),
            _ => {}
        }
    }
    for surface in surfaces_from_input(&task.input) {
        let selector = surface.selector.trim();
        if !selector.is_empty() {
            out.push(selector.to_string());
        }
    }
    out
}

/// 基线前进动的路径有没有碰到这条任务的可观察面。
///
/// 交集按任务自己声明的 `scope` / 触点 / 点名文件 / 可观察面 selector 与基线
/// 版本间的变更路径逐条匹配；不相交的基线前进不触发重新验证，相交的只对受影响
/// 任务重新做语义验证。任务没有声明任何可观察路径时返回 `false`（无触点条目本来
/// 就不得进批）。
pub fn baseline_move_affects_task(task: &crate::Task, changed_paths: &[String]) -> bool {
    let selectors = task_observable_selectors(task);
    if selectors.is_empty() {
        return false;
    }
    changed_paths.iter().any(|path| {
        let path = path.trim();
        !path.is_empty()
            && selectors
                .iter()
                .any(|selector| selector_matches(selector, path))
    })
}

/// 一段 diff 的内容指纹：只含路径与新增/删除行，不含基线 rev、index 行、
/// hunk 头与上下文行。rebase 后内容相同则指纹相同。
pub fn normalized_diff_fingerprint(diff: &str) -> String {
    use sha2::{Digest, Sha256};
    let canonical = normalized_diff_canonical(diff);
    let digest = Sha256::digest(canonical.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// 声明里的 selector 是否覆盖一个观察到的地址。
pub fn selector_matches(selector: &str, candidate: &str) -> bool {
    let selector = selector.trim().trim_end_matches('/');
    let candidate = candidate.trim().trim_start_matches("./");
    if selector.is_empty() {
        return false;
    }
    if selector == candidate {
        return true;
    }
    if let Some(prefix) = selector.strip_suffix("/**") {
        return candidate == prefix || candidate.starts_with(&format!("{prefix}/"));
    }
    if let Some(prefix) = selector.strip_suffix("/*") {
        return candidate.starts_with(&format!("{prefix}/"))
            && !candidate[prefix.len() + 1..].contains('/');
    }
    candidate
        .strip_prefix(selector)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// 一组声明里有没有哪一面覆盖这个地址。
pub fn any_selector_matches(surfaces: &[ObservableSurface], candidate: &str) -> bool {
    surfaces
        .iter()
        .any(|surface| selector_matches(&surface.selector, candidate))
}

#[derive(Debug, Default)]
struct GitDiffAdapter;

impl GitDiffAdapter {
    fn is_change_artifact(name: &str, artifact_type: &str) -> bool {
        artifact_type == "change" || name.to_lowercase().ends_with(".diff")
    }
}

impl SurfaceAdapter for GitDiffAdapter {
    fn name(&self) -> &str {
        "git_diff"
    }

    fn observe(
        &self,
        surface: &ObservableSurface,
        world: &SurfaceWorld<'_>,
    ) -> Result<SurfaceObservation, String> {
        let mut diff = String::new();
        for (name, artifact_type, content) in world.artifacts {
            if Self::is_change_artifact(name, artifact_type) {
                diff.push_str(content);
            }
        }
        let canonical = normalized_diff_canonical(&diff);
        let fingerprint = normalized_diff_fingerprint(&diff);
        let targets: Vec<String> = crate::contract::reflection::parse_diff_targets(&diff)
            .into_iter()
            .map(|target| target.path)
            .collect();
        let changed = !targets.is_empty()
            || canonical
                .lines()
                .any(|line| !line.is_empty() && (line.starts_with('+') || line.starts_with('-')));
        let selector = surface.selector.trim().trim_end_matches('/');
        let changed_in_scope = if !changed {
            false
        } else if targets.is_empty() {
            true
        } else {
            targets
                .iter()
                .any(|target| selector_matches(selector, target))
        };
        let detail = if changed && !changed_in_scope {
            Some(format!(
                "the change touches {targets:?}, outside declared surface {selector:?}"
            ))
        } else {
            None
        };
        Ok(SurfaceObservation {
            canonical,
            fingerprint,
            changed,
            changed_in_scope,
            detail,
        })
    }
}

#[derive(Debug, Default)]
struct SnapshotAdapter;

impl SurfaceAdapter for SnapshotAdapter {
    fn name(&self) -> &str {
        "snapshot"
    }

    fn observe(
        &self,
        surface: &ObservableSurface,
        world: &SurfaceWorld<'_>,
    ) -> Result<SurfaceObservation, String> {
        let key = surface.selector.trim();
        let pick = |snapshot: Option<&Value>| -> Result<Option<Value>, String> {
            let Some(snapshot) = snapshot else {
                return Err(format!("no before/after snapshot carrying {key:?}"));
            };
            match snapshot.get(key) {
                Some(value) => Ok(Some(value.clone())),
                None => match snapshot.get("readings").and_then(|r| r.get(key)) {
                    Some(value) => Ok(Some(value.clone())),
                    None => Err(format!("no reading for selector {key:?}")),
                },
            }
        };
        let before = pick(world.before)?;
        let after = pick(world.after)?;
        let canonical = serde_json::to_string(&after).unwrap_or_default();
        let fingerprint = {
            use sha2::{Digest, Sha256};
            let digest = Sha256::digest(canonical.as_bytes());
            digest.iter().map(|b| format!("{b:02x}")).collect()
        };
        let changed = before != after;
        Ok(SurfaceObservation {
            canonical,
            fingerprint,
            changed,
            changed_in_scope: changed,
            detail: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn surface(kind: &str, selector: &str, adapter: &str) -> ObservableSurface {
        ObservableSurface {
            id: None,
            kind: kind.into(),
            selector: selector.into(),
            adapter: adapter.into(),
            read_params: Value::Null,
            canonicalization: String::new(),
            expected_literal: None,
        }
    }

    #[test]
    fn an_unlocatable_surface_declaration_is_unmeasured() {
        let missing_selector = surface("code_tree", " ", "git_diff");
        assert!(unmeasured_reason(std::slice::from_ref(&missing_selector))
            .expect("no selector must be unmeasured")
            .contains("缺少可定位"));
    }

    #[test]
    fn a_blank_expected_literal_is_unmeasured() {
        let mut blank = surface("code_tree", "crates", "git_diff");
        blank.expected_literal = Some(Value::String("  ".into()));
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
        let mut surf = surface("code_tree", "crates/x/src/lib.rs", "git_diff");
        surf.id = Some("N1".into());
        surf.read_params = serde_json::json!({"unified": 0});
        surf.canonicalization = "paths+lines".into();
        surf.expected_literal = Some(serde_json::json!("fn ok"));
        let value = serde_json::to_value(&surf).unwrap();
        let back: ObservableSurface = serde_json::from_value(value).unwrap();
        assert_eq!(back, surf);
        let input = serde_json::json!({ OBSERVABLE_SURFACES_KEY: [surf] });
        assert_eq!(surfaces_from_input(&input).len(), 1);
    }

    #[test]
    fn a_surface_without_a_registered_adapter_is_unmeasured() {
        let code = surface("code_tree", "crates/x/src/lib.rs", "git_diff");
        assert!(unmeasured_reason(std::slice::from_ref(&code)).is_none());
        let other = surface("database", "users", "sql_query");
        assert!(unmeasured_reason(std::slice::from_ref(&other))
            .expect("unmeasured")
            .starts_with("unmeasured:"));
        let mut registry = SurfaceAdapterRegistry::empty();
        assert!(registry
            .unmeasured_reason(std::slice::from_ref(&code))
            .expect("unregistered")
            .contains("git_diff"));
        registry.register(Arc::new(GitDiffAdapter));
        assert!(registry
            .unmeasured_reason(std::slice::from_ref(&code))
            .is_none());
    }

    #[test]
    fn a_registered_snapshot_adapter_measures_any_kind() {
        use std::sync::Arc as StdArc;
        struct Noop;
        impl std::fmt::Debug for Noop {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("Noop")
            }
        }
        impl SurfaceAdapter for Noop {
            fn name(&self) -> &str {
                "noop"
            }
            fn observe(
                &self,
                _surface: &ObservableSurface,
                _world: &SurfaceWorld<'_>,
            ) -> Result<SurfaceObservation, String> {
                Ok(SurfaceObservation {
                    canonical: String::new(),
                    fingerprint: String::new(),
                    changed: false,
                    changed_in_scope: false,
                    detail: None,
                })
            }
        }
        let registry = SurfaceAdapterRegistry::with_builtin();
        let database = surface("database", "orders", "snapshot");
        let world_before = serde_json::json!({"orders": {"rows": 1}});
        let world_after = serde_json::json!({"orders": {"rows": 2}});
        let world = SurfaceWorld {
            artifacts: &[],
            before: Some(&world_before),
            after: Some(&world_after),
            root: None,
            task_input: &serde_json::json!({}),
        };
        let observations = registry
            .observe_all(std::slice::from_ref(&database), &world)
            .expect("registered adapter measures");
        assert!(observations[0].changed);
        let _ = StdArc::new(Noop);
    }

    #[test]
    fn a_baseline_move_only_reverifies_the_tasks_whose_surfaces_it_touched() {
        let task = crate::Task::new(
            "t-scope",
            crate::TaskType::Custom("test".into()),
            serde_json::json!({
                "scope": "crates/cog-core/src",
                "observable_surfaces": [{
                    "kind": "code_tree",
                    "selector": "crates/cog-core/src/contract",
                    "adapter": "git_diff"
                }]
            }),
        );
        assert!(baseline_move_affects_task(
            &task,
            &["crates/cog-core/src/contract/task_cells.rs".to_string()]
        ));
        assert!(baseline_move_affects_task(
            &task,
            &["crates/cog-core/src/types/task.rs".to_string()]
        ));
        assert!(!baseline_move_affects_task(
            &task,
            &["crates/cog-gateway/src/tasks.rs".to_string()]
        ));
        let unscoped = crate::Task::new(
            "t-unscoped",
            crate::TaskType::Custom("test".into()),
            serde_json::json!({"goal": "no surfaces declared"}),
        );
        assert!(!baseline_move_affects_task(
            &unscoped,
            &["crates/cog-core/src/lib.rs".to_string()]
        ));
    }

    #[test]
    fn a_cached_verdict_binds_task_terminal_and_change_fingerprint() {
        let verdict = serde_json::json!({
            "task_id": "t-1",
            "terminal_sha256": terminal_sha256("到终态"),
            "change_fingerprint": "fp-1",
            "ok": true
        });
        assert!(cached_completion_review_matches(
            &verdict,
            "t-1",
            "到终态",
            "fp-1"
        ));
        assert!(!cached_completion_review_matches(
            &verdict,
            "t-2",
            "到终态",
            "fp-1"
        ));
        assert!(!cached_completion_review_matches(
            &verdict,
            "t-1",
            "改了终态",
            "fp-1"
        ));
        assert!(!cached_completion_review_matches(
            &verdict,
            "t-1",
            "到终态",
            "fp-2"
        ));
        // A legacy verdict without task_id still binds the other two cells.
        let legacy = serde_json::json!({
            "terminal_sha256": terminal_sha256("到终态"),
            "change_fingerprint": "fp-1"
        });
        assert!(cached_completion_review_matches(
            &legacy,
            "t-1",
            "到终态",
            "fp-1"
        ));
    }

    #[test]
    fn a_git_diff_outside_the_selector_is_out_of_scope() {
        let registry = SurfaceAdapterRegistry::with_builtin();
        let surf = surface("code_tree", "crates", "git_diff");
        let artifacts = vec![(
            "change.diff".to_string(),
            "change".to_string(),
            "diff --git a/docs/x.md b/docs/x.md\n--- a/docs/x.md\n+++ b/docs/x.md\n@@ -1 +1 @@\n-a\n+b\n".to_string(),
        )];
        let input = serde_json::json!({});
        let world = SurfaceWorld {
            artifacts: &artifacts,
            before: None,
            after: None,
            root: None,
            task_input: &input,
        };
        let observations = registry
            .observe_all(std::slice::from_ref(&surf), &world)
            .expect("adapter observes");
        assert!(observations[0].changed);
        assert!(!observations[0].changed_in_scope);
        assert!(observations[0]
            .detail
            .as_deref()
            .unwrap()
            .contains("docs/x.md"));
    }
}
