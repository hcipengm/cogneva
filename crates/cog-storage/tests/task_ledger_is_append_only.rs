//! 任务账本现在只以事件流为历史：重复写入同一份定义/状态不追加第二份事实，
//! 终态任务也不会再被管理性删除从读视图里抹掉。
//!
//! 默认忽略，需要 `COGNEVA_TEST_DATABASE_URL` 指向一个可丢的库。

use cog_core::{StateBackend, Task, TaskStatus, TaskType};
use cog_storage::PostgresStateBackend;
use sqlx::PgPool;

use cog_test_support::database_url;

const WORKSPACE: &str = "ws-append-only";

#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn history_is_the_event_stream_and_terminal_tasks_do_not_disappear() {
    let pool = PgPool::connect(&database_url())
        .await
        .expect("connect to the test database");
    let backend = PostgresStateBackend::new(pool.clone());
    backend.init_schema().await.expect("create the task schema");
    cog_test_support::event_stream(&pool).await;
    cog_test_support::clear_task_ledger_for(&pool, WORKSPACE)
        .await
        .expect("clear what an earlier round left");

    let mut task = Task::new(
        "t-history",
        TaskType::DagNode,
        serde_json::json!({ "goal": "记一笔历史" }),
    );
    task.status = TaskStatus::Running;
    backend
        .dag_set_task(WORKSPACE, "t-history", &task)
        .await
        .expect("write a task");

    let before: i64 =
        sqlx::query_scalar("SELECT count(*) FROM cogneva_event WHERE task_id = 't-history'")
            .fetch_one(&pool)
            .await
            .expect("count the task facts");
    assert!(before > 0, "写一件任务至少落下一条事件");

    // 同一份定义、同一个状态再写一遍：不追加第二份历史。
    backend
        .dag_set_task(WORKSPACE, "t-history", &task)
        .await
        .expect("save the unchanged task");
    let after: i64 =
        sqlx::query_scalar("SELECT count(*) FROM cogneva_event WHERE task_id = 't-history'")
            .fetch_one(&pool)
            .await
            .expect("count again");
    assert_eq!(after, before, "重写同一份任务不该让历史变长");

    // 六张旧物理投影表已经退场：历史只活在事件流与只读视图上。
    for table in [
        "task_defined",
        "task_current",
        "task_transition",
        "task_attempt",
        "task_change_identity",
        "task_design_docs",
    ] {
        let exists: bool = sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
            .bind(table)
            .fetch_one(&pool)
            .await
            .expect("look up the relation");
        assert!(!exists, "物理投影表 {table} 不应再存在");
    }

    // 终态任务不因归档或清理投影而从读面消失。
    task.status = TaskStatus::Completed;
    backend
        .dag_set_task(WORKSPACE, "t-history", &task)
        .await
        .expect("complete the task");
    backend
        .dag_remove_task(WORKSPACE, "t-history")
        .await
        .expect("archive is a no-op now");
    assert!(
        backend
            .dag_get_task(WORKSPACE, "t-history")
            .await
            .expect("read the finished task")
            .is_some(),
        "终态任务必须留在事件流读视图里"
    );

    cog_test_support::clear_task_ledger_for(&pool, WORKSPACE)
        .await
        .expect("leave the ledger as it was found");
}
