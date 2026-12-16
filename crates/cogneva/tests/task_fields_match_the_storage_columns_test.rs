//! `Task` 的每一格都在存储里有落点，而且三处列清单与 `Task` 对得上。
//!
//! 这道门防的是一种不会自己红的漂移：`Task` 加一个字段，存储布局、定义行的
//! `INSERT`、读用的 `ledger_sql` 任一处没跟上——写进去的行少一格，读回来时那一格
//! 变成默认值，两侧都不报错。这里的判据只有一条：`Task` 的结构体字段集合与下面
//! 这张**登记表**逐项相等；登记为列的那一格必须真的出现在对应的 DDL 与列清单里。
//!
//! 加字段时要动的地方因此只有一处：这里加一行，说明它落在定义、当前态、转移里，
//! 还是由别的列推出来（推出要写理由）。忘了加，这条测试当场红。

use std::collections::BTreeSet;

use cog_core::types::task::Task;

/// 一格落在哪里。
enum Where {
    /// 定义行（`task_defined`）的一列。
    Definition(&'static str),
    /// 当前态（`task_current`）的一列。
    Current(&'static str),
    /// 一条转移事实（`task_transition`）携带、由读面折回来。
    Transition(&'static str),
    /// 由别的列现算，不另存；理由写在这里。
    Derived(&'static str),
    /// 定义行携带的一对多/多值内容，落在同一次写定义行时重写的侧表。
    SideTable(&'static str),
}

use Where::*;

/// `Task` 的 36 格与它们的落点。键是 `Task` 的字段名。
const PLACES: &[(&str, Where)] = &[
    ("id", Definition("task_id")),
    ("task_type", Definition("kind")),
    ("status", Current("state")),
    ("input", Definition("input")),
    ("terminal", Definition("terminal")),
    ("now", Definition("now")),
    ("gap", Definition("gap")),
    ("design_docs", SideTable("task_design_docs")),
    ("result", Transition("task_transition")),
    ("error", Current("error_text")),
    ("error_cause", Current("error_code")),
    ("failure_payer", Transition("task_transition")),
    ("blocked_by", Definition("blocked_by")),
    (
        "blocks",
        Derived("blocked_by 的反向边：别的行挡了我，就是我在解锁它们"),
    ),
    ("priority", Definition("priority")),
    ("created_at", Definition("created_at")),
    ("updated_at", Transition("task_transition")),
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
    ("goal_id", Definition("goal_id")),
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

/// `pub struct Task { … }` 里的字段名。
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

/// 一张 `CREATE TABLE` 的列名。
fn ddl_columns(source: &str, table: &str) -> BTreeSet<String> {
    let marker = format!("CREATE TABLE IF NOT EXISTS {table} (");
    let start = source
        .find(&marker)
        .unwrap_or_else(|| panic!("state_backend.rs 里有 {table} 的 DDL"));
    let body = &source[start + marker.len()..];
    let end = body.find("\n            )").expect("DDL 有结尾");
    let mut out = BTreeSet::new();
    for line in body[..end].lines() {
        let line = line.trim();
        if line.starts_with("--") || line.is_empty() {
            continue;
        }
        let Some(first) = line.split_whitespace().next() else {
            continue;
        };
        if first
            .chars()
            .all(|c| c == '_' || c.is_ascii_lowercase() || c.is_ascii_digit())
        {
            out.insert(first.to_string());
        }
    }
    out
}

fn insert_columns(source: &str) -> BTreeSet<String> {
    let marker = "INSERT INTO task_defined (";
    let start = source.find(marker).expect("insert_definition_row 的列清单");
    let body = &source[start + marker.len()..];
    let end = body.find(')').expect("列清单有结尾");
    body[..end]
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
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

    let storage = repo_file("crates/cog-storage/src/postgres/state_backend.rs");
    let definition = ddl_columns(&storage, "task_defined");
    let current = ddl_columns(&storage, "task_current");
    let inserted = insert_columns(&repo_file("crates/cog-storage/src/postgres/task_ledger.rs"));
    let ledger = repo_file("crates/cog-storage/src/postgres/task_ledger.rs");

    for (field, place) in PLACES {
        match place {
            Definition(column) => {
                assert!(
                    definition.contains(*column),
                    "Task.{field} 登记在 task_defined.{column}，但 DDL 里没有这一列"
                );
                assert!(
                    inserted.contains(*column),
                    "Task.{field} 登记在 task_defined.{column}，但 insert_definition_row 没有写这一列"
                );
                assert!(
                    ledger.contains(&format!("d.{column}")),
                    "Task.{field} 登记在 task_defined.{column}，但 ledger_sql 没有把它读出来"
                );
            }
            Current(column) => {
                assert!(
                    current.contains(*column),
                    "Task.{field} 登记在 task_current.{column}，但 DDL 里没有这一列"
                );
                assert!(
                    ledger.contains(&format!("c.{column}")) || ledger.contains(column),
                    "Task.{field} 登记在 task_current.{column}，但 ledger_sql 没有读它"
                );
            }
            Transition(kind) => {
                assert!(
                    cog_core::KINDS.contains(kind),
                    "Task.{field} 登记在转移事实 {kind} 里，但 KINDS 里没有这个词"
                );
            }
            Derived(why) => {
                assert!(
                    !why.trim().is_empty(),
                    "Task.{field} 由别的列现算，要写清是哪一列、怎么算"
                );
            }
            SideTable(table) => {
                assert!(
                    storage.contains(&format!("CREATE TABLE IF NOT EXISTS {table} (")),
                    "Task.{field} 落在侧表 {table}，但启动 schema 里没有这张表"
                );
                assert!(
                    ledger.contains(&format!("INSERT INTO {table}")),
                    "Task.{field} 落在侧表 {table}，但写定义行时没有重写它"
                );
                assert!(
                    ledger.contains(&format!("FROM {table}")),
                    "Task.{field} 落在侧表 {table}，但 ledger_sql 没有把它读回来"
                );
            }
        }
    }
}

/// 登记表自己的键不许重复：同一格登记两次时，两处会各自漂。
#[test]
fn no_field_is_registered_twice() {
    let mut seen = BTreeSet::new();
    for (field, _) in PLACES {
        assert!(seen.insert(*field), "Task.{field} 在 PLACES 里登记了两次");
    }
    let _ = Task::new("probe", cog_core::TaskType::DagNode, serde_json::json!({}));
}
