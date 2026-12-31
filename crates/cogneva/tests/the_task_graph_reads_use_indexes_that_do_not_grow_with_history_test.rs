//! 任务图的读模型直接从事件流折叠，索引必须建在 `cogneva_event` 上。
//!
//! 旧的三张物理投影表已按 N127 退场；读视图要按 `(task_id, seq/rev DESC)` 取每条
//! 任务的最新定义与最新转移。没有这些部分索引，每一步读都会退化成全流扫描，
//! 代价随历史增长；而部分索引的谓词必须与写下的 kind 词一致。

use crate::common::routes::repo_root;

const INDEXES: &str = "crates/cog-storage/migrations/postgres/164_task_read_indexes";
const FINAL: &str = "crates/cog-storage/migrations/postgres/190_drop_task_lease_attempt_read_views";

#[test]
fn the_indexes_match_the_events_and_views_the_readings_ask_for() {
    let root = repo_root();
    let up = std::fs::read_to_string(root.join(format!("{INDEXES}.up.sql")))
        .expect("163 的 up 迁移读不到");
    let down = std::fs::read_to_string(root.join(format!("{INDEXES}.down.sql")))
        .expect("163 的 down 迁移读不到");
    let final_views = std::fs::read_to_string(root.join(format!("{FINAL}.up.sql")))
        .expect("190 的终态迁移读不到");

    for needle in [
        "idx_cogneva_event_task_defined_latest",
        "idx_cogneva_event_task_defined_workspace",
        "idx_cogneva_event_task_transition_latest",
        "idx_cogneva_event_task_attempt_latest",
        "idx_cogneva_event_task_lease_latest",
    ] {
        assert!(up.contains(needle), "索引迁移里没有 {needle}");
        assert!(down.contains(needle), "down 迁移没有删掉 {needle}");
    }
    assert!(up.contains("ON cogneva_event"));
    assert!(up.contains("kind IN ('task_defined', 'task.defined')"));
    assert!(up.contains("kind IN ('task_transition', 'task.transitioned')"));
    for retired in [
        "idx_cogneva_event_task_attempt_latest",
        "idx_cogneva_event_task_lease_latest",
    ] {
        assert!(
            final_views.contains(&format!("DROP INDEX IF EXISTS \"{retired}\";")),
            "终态迁移没有删除退场索引 {retired}"
        );
    }
    assert!(final_views.contains("CREATE VIEW \"task_definition_read\" AS"));
    assert!(final_views.contains("ORDER BY task_id, COALESCE(task_rev, 1) DESC, at DESC"));
    assert!(final_views.contains("ORDER BY task_id, seq DESC, at DESC"));
}

#[test]
fn the_readings_still_ask_in_the_order_the_indexes_serve() {
    let backend = std::fs::read_to_string(
        repo_root().join("crates/cog-storage/src/postgres/state_backend.rs"),
    )
    .expect("state_backend.rs 读不到");
    for needle in [
        "WHERE workspace_id = $1\n         ORDER BY task_id, rev DESC",
        "ORDER BY task_id, seq DESC",
    ] {
        assert!(
            backend.contains(needle),
            "查询的排序形状变了（{needle:?} 不在 state_backend.rs 里）：索引得跟着改，\
             否则规划器回到排序，读数又随历史变慢"
        );
    }
}
