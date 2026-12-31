//! N127: Task 存储终态没有物理投影表。
//!
//! 升级路径与全新安装都必须落到同一个终态：六张旧表不存在，只读 VIEW 从
//! `cogneva_event` 折出定义与转移，`payload_task_id` 生成列被回填后删除。
//! 190 只新增新读面（`*_fold` 与 `task_ledger_row`），旧视图留给滚动中的旧镜像；
//! 真正的删除必须等旧镜像退出后再由后续迁移完成，不能在同一滚动窗口里做。

use cog_storage::postgres::state_backend::ddl;

const VIEWS: &str = include_str!("../migrations/postgres/165_task_read_views.up.sql");
const FINAL: &str = include_str!("../migrations/postgres/190_task_read_folds.up.sql");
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

const CANONICAL_VIEWS: [&str; 5] = [
    "task_definition_fold",
    "task_current_fold",
    "task_transition_fold",
    "task_change_identity_fold",
    "task_design_docs_fold",
];

const LEGACY_VIEWS: [&str; 5] = [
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
fn the_final_migration_adds_canonical_views_without_touching_legacy_readers() {
    for view in LEGACY_VIEWS {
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
    for view in CANONICAL_VIEWS {
        assert!(
            FINAL.contains(&format!("CREATE OR REPLACE VIEW \"{view}\" AS")),
            "190 缺少规范读视图 {view}"
        );
    }
    assert!(
        FINAL.contains("CREATE OR REPLACE FUNCTION \"task_ledger_row\"(p_task_id TEXT)"),
        "190 缺少单任务账本折叠函数"
    );
    assert!(
        !FINAL.contains("DROP VIEW")
            && !FINAL.contains("DROP FUNCTION")
            && !FINAL.contains("DROP TABLE"),
        "190 必须是纯新增：删旧对象会在滚动窗口等待旧镜像的读锁，应该留给旧镜像退出后的迁移"
    );
    for legacy in LEGACY_VIEWS {
        assert!(
            !FINAL.contains(legacy),
            "190 仍引用旧读视图 {legacy}，新代码会在滚动完成前继续依赖它"
        );
    }
    for column in ["owner_unit", "bound_by_handover_id", "max_retries"] {
        assert!(
            !FINAL.contains(column),
            "规范 task_definition_fold 不应再含退场列 {column}"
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
