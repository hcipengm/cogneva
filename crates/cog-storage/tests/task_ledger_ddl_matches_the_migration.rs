//! N127: Task 存储终态没有物理投影表。
//!
//! 升级路径与全新安装都必须落到同一个终态：六张旧表不存在，五个只读 VIEW 存在，
//! `payload_task_id` 生成列被回填后删除。启动 schema 不再建旧表；迁移先建读视图、
//! 回填流上缺的历史事实，最后把六张表全部 drop。

use cog_storage::postgres::state_backend::ddl;

const VIEWS: &str = include_str!("../migrations/postgres/165_task_read_views.up.sql");
const FINAL: &str =
    include_str!("../migrations/postgres/190_drop_task_lease_attempt_read_views.up.sql");
const BACKFILL: &str = include_str!("../migrations/postgres/166_backfill_task_stream.up.sql");
const DROP: &str = include_str!("../migrations/postgres/167_drop_task_projection_tables.up.sql");
const CLEANUP: &str =
    include_str!("../migrations/postgres/169_drop_legacy_task_projection_residue.up.sql");
const PAYLOAD_TASK_ID: &str =
    include_str!("../migrations/postgres/163_drop_payload_task_id.up.sql");

const OLD_TABLES: [&str; 6] = [
    "task_defined",
    "task_current",
    "task_transition",
    "task_attempt",
    "task_change_identity",
    "task_design_docs",
];

const READ_VIEWS: [&str; 5] = [
    "task_definition_read",
    "task_current_read",
    "task_transition_read",
    "task_change_identity_read",
    "task_design_docs_read",
];

#[test]
fn the_startup_schema_no_longer_creates_task_projection_tables() {
    let startup = ddl();
    for table in OLD_TABLES {
        assert!(
            !startup.contains(&format!("CREATE TABLE IF NOT EXISTS {table} (")),
            "启动 schema 还在建物理投影表 {table}"
        );
    }
}

#[test]
fn the_final_migration_keeps_five_read_views_and_drops_the_retired_ones() {
    for view in READ_VIEWS {
        assert!(
            VIEWS.contains(&format!("CREATE OR REPLACE VIEW {view} AS")),
            "读视图迁移缺少 {view}"
        );
    }
    for table in OLD_TABLES {
        assert!(
            DROP.contains(&format!("DROP TABLE IF EXISTS {table};")),
            "退场迁移没有 drop {table}"
        );
        assert!(
            CLEANUP.contains(&format!("DROP TABLE IF EXISTS {table};")),
            "残留清理迁移没有 drop {table}"
        );
        assert!(
            !VIEWS.contains(&format!("CREATE OR REPLACE VIEW {table} AS")),
            "旧表名 {table} 不许再作为兼容视图保留"
        );
    }
    // 回填必须发生在 drop 之前，否则旧表里未进流的历史会丢。
    assert!(BACKFILL.contains("INSERT INTO cogneva_event"));
    assert!(BACKFILL.contains("legacy-task-table-backfill"));
    for view in READ_VIEWS {
        assert!(
            FINAL.contains(&format!("CREATE VIEW \"{view}\" AS")),
            "终态迁移缺少读视图 {view}"
        );
    }
    for retired in ["task_leases", "task_attempt_read", "task_definition_keys"] {
        assert!(
            FINAL.contains(&format!("DROP VIEW IF EXISTS \"{retired}\";")),
            "终态迁移没有删除退场视图 {retired}"
        );
    }
    for column in ["owner_unit", "bound_by_handover_id", "max_retries"] {
        assert!(
            !FINAL.contains(column),
            "终态 task_definition_read 不应再含退场列 {column}"
        );
    }
}

#[test]
fn payload_task_id_is_backfilled_then_removed() {
    let norm: String = PAYLOAD_TASK_ID
        .lines()
        .filter(|line| !line.trim_start().starts_with("--"))
        .collect::<Vec<_>>()
        .join("\n");
    let update_at = norm
        .find("UPDATE cogneva_event")
        .expect("payload_task_id 迁移必须先回填信封 task_id");
    let drop_at = norm
        .find("DROP COLUMN IF EXISTS payload_task_id")
        .expect("payload_task_id 迁移必须删掉生成列");
    assert!(
        update_at < drop_at,
        "回填必须发生在 DROP COLUMN payload_task_id 之前"
    );
    assert!(norm.contains("SET task_id = payload_task_id"));
    assert!(norm.contains("WHERE task_id IS NULL"));
}
