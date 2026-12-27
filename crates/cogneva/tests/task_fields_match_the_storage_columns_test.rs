//! `Task` 的每一格都在事件流读模型里有落点。
//!
//! 存储终态里任务不再有物理投影表：定义、状态、尝试、设计文档分别从
//! `cogneva_event` 上的 `*_read` 视图折出来。这道门防的是 `Task` 加一格、
//! 读视图或 `ledger_sql` 没跟上：写进事件载荷的那一格读回来变成默认值，两侧都不报错。
//!
//! 判据读迁移里的两个视图定义与 `task_ledger.rs` 的读 SQL，不读已经不存在的表 DDL。

use std::collections::BTreeSet;

use cog_core::types::task::Task;

enum Where {
    /// 定义视图 `task_definition_read` 的一列。
    Definition(&'static str),
    /// 当前态视图 `task_current_read` 的一列。
    Current(&'static str),
    /// 一条转移事实（`task.transitioned`）携带、由读面折回来。
    Transition(&'static str),
    /// 尝试视图 `task_attempt_read` 的一列。
    Attempt(&'static str),
    /// 由别的列现算，不另存；理由写在这里。
    Derived(&'static str),
}

use Where::*;

/// `Task` 的 36 格与它们在事件流读模型里的落点。键是 `Task` 的字段名。
const PLACES: &[(&str, Where)] = &[
    ("id", Definition("task_id")),
    ("task_type", Definition("kind")),
    ("status", Current("state")),
    ("input", Definition("input")),
    ("terminal", Definition("terminal")),
    ("now", Definition("now")),
    ("gap", Definition("gap")),
    ("design_docs", Definition("design_docs")),
    ("result", Attempt("result")),
    ("error", Current("error_text")),
    ("error_cause", Current("error_code")),
    ("failure_payer", Transition("task.transitioned")),
    ("blocked_by", Definition("blocked_by")),
    (
        "blocks",
        Derived("blocked_by 的反向边：别的行挡了我，就是我在解锁它们"),
    ),
    ("priority", Definition("priority")),
    ("created_at", Definition("created_at")),
    ("updated_at", Transition("task.transitioned")),
    ("agent_id", Definition("agent_id")),
    ("workspace_id", Definition("workspace_id")),
    ("retry_count", Current("retry_count")),
    ("max_retries", Definition("max_retries")),
    ("retry_not_before", Current("retry_not_before")),
    ("started_at", Current("started_at")),
    (
        "declared_duration_seconds",
        Definition("declared_duration_seconds"),
    ),
    ("lease_owner", Current("lease_owner")),
    ("lease_expires_at", Current("lease_expires_at")),
    ("action_planner_meta", Definition("planner_verified")),
    ("event_id", Definition("event_id")),
    ("parent_task_id", Definition("parent_task_id")),
    ("sink_task_id", Definition("sink_task_id")),
    ("is_executable", Definition("is_executable")),
    ("face_id", Definition("face_id")),
    ("venue", Definition("venue")),
    ("owner_unit", Definition("owner_unit")),
    ("bound_by_handover_id", Definition("bound_by_handover_id")),
    ("submitted_by", Definition("submitted_by")),
];

fn repo_file(path: &str) -> String {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .expect("cogneva sits under crates/");
    std::fs::read_to_string(root.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn task_fields() -> BTreeSet<String> {
    let source = repo_file("crates/cog-core/src/types/task.rs");
    let start = source
        .find("pub struct Task {")
        .expect("Task 的结构体声明在 task.rs");
    let body = &source[start..];
    let mut depth = 0usize;
    let mut out = BTreeSet::new();
    for line in body.lines() {
        depth += line.matches('{').count();
        depth -= line.matches('}').count();
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("pub ") {
            if let Some((name, _)) = rest.split_once(':') {
                let name = name.trim();
                if name.chars().all(|c| c == '_' || c.is_ascii_alphanumeric()) {
                    out.insert(name.to_string());
                }
            }
        }
        if depth == 0 && line != body.lines().next().unwrap_or_default() {
            break;
        }
    }
    out
}

#[test]
fn every_task_field_has_a_storage_place_and_every_place_exists() {
    let fields = task_fields();
    assert_eq!(
        fields.len(),
        36,
        "Task 的字段数变了：加一格就要在 PLACES 里登记它落在哪里"
    );
    let registered: BTreeSet<String> = PLACES.iter().map(|(name, _)| name.to_string()).collect();
    assert_eq!(
        fields, registered,
        "Task 的字段与登记表不等：新增的字段没登记，或登记了一个已经不存在的字段"
    );

    let views = repo_file("crates/cog-storage/migrations/postgres/165_task_read_views.up.sql");
    let cache = repo_file("crates/cog-storage/migrations/postgres/168_task_ledger_cache.up.sql");
    let ledger = repo_file("crates/cog-storage/src/postgres/task_ledger.rs");
    assert!(
        ledger.contains("task_ledger_cache"),
        "ledger_sql must answer from the rebuildable cache"
    );
    let definition_view = views
        .split("CREATE OR REPLACE VIEW task_current_read")
        .next()
        .expect("定义视图段");
    let current_view = views
        .split("CREATE OR REPLACE VIEW task_current_read")
        .nth(1)
        .and_then(|rest| {
            rest.split("CREATE OR REPLACE VIEW task_change_identity_read")
                .next()
        })
        .expect("当前态视图段");
    let attempt_view = views
        .split("CREATE OR REPLACE VIEW task_attempt_read")
        .nth(1)
        .and_then(|rest| {
            rest.split("CREATE OR REPLACE VIEW task_current_read")
                .next()
        })
        .expect("尝试视图段");

    for (field, place) in PLACES {
        match place {
            Definition(column) => {
                assert!(
                    definition_view.contains(&format!("AS {column}"))
                        || definition_view.contains(&format!("AS\n    {column}")),
                    "Task.{field} 登记在 task_definition_read.{column}，但视图里没有这一列"
                );
                assert!(
                    cache.contains(&format!("\"{column}\"")),
                    "Task.{field} 登记在 task_definition_read.{column}，但缓存没有这一列"
                );
                assert!(
                    ledger.contains(&format!("t.{column}")),
                    "Task.{field} 登记在 task_definition_read.{column}，但 ledger_sql 没有把它读出来"
                );
            }
            Current(column) => {
                assert!(
                    current_view.contains(&format!("AS {column}")),
                    "Task.{field} 登记在 task_current_read.{column}，但视图里没有这一列"
                );
                let cache_column = match *column {
                    "state" => "to_state",
                    "retry_not_before" => "not_before",
                    other => other,
                };
                assert!(
                    cache.contains(&format!("\"{cache_column}\"")),
                    "Task.{field} 登记在 task_current_read.{column}，但缓存没有 {cache_column} 这一列"
                );
                assert!(
                    ledger.contains(&format!("t.{cache_column}")),
                    "Task.{field} 登记在 task_current_read.{column}，但 ledger_sql 没有读它"
                );
            }
            Transition(kind) => {
                assert!(
                    cog_core::KINDS.contains(kind),
                    "Task.{field} 登记在转移事实 {kind} 里，但 KINDS 里没有这个词"
                );
                if *field == "failure_payer" {
                    assert!(cache.contains("\"failure_payer\""));
                    assert!(ledger.contains("t.failure_payer"));
                }
            }
            Attempt(column) => {
                assert!(
                    attempt_view.contains(&format!("AS {column}")) || attempt_view.contains(column),
                    "Task.{field} 登记在 task_attempt_read.{column}，但视图里没有这一列"
                );
                let cache_column = match *column {
                    "result" => "attempt_result",
                    "agent_id" => "attempt_agent",
                    other => other,
                };
                assert!(
                    cache.contains(&format!("\"{cache_column}\"")),
                    "Task.{field} 登记在 task_attempt_read.{column}，但缓存没有 {cache_column} 这一列"
                );
                assert!(
                    ledger.contains(&format!("t.{cache_column}")),
                    "Task.{field} 登记在 task_attempt_read.{column}，但 ledger_sql 没有读它"
                );
            }
            Derived(why) => {
                assert!(
                    !why.trim().is_empty(),
                    "Task.{field} 由别的列现算，要写清是哪一列、怎么算"
                );
            }
        }
    }
}

#[test]
fn no_field_is_registered_twice() {
    let mut seen = BTreeSet::new();
    for (field, _) in PLACES {
        assert!(seen.insert(*field), "Task.{field} 在 PLACES 里登记了两次");
    }
    let _ = Task::new("probe", cog_core::TaskType::DagNode, serde_json::json!({}));
}
