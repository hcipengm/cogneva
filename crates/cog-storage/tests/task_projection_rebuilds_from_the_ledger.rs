//! 任务当前态不再有可丢的物理投影表：`task_current_read` 每次从事件流折叠，
//! 终态任务也留在读视图里。重建命令只是确认读视图可读并回答其中行数。
//!
//! 默认忽略，需要 `COGNEVA_TEST_DATABASE_URL` 指向一个可丢的库。

use cog_core::{StateBackend, Task, TaskStatus, TaskType};
use cog_storage::PostgresStateBackend;
use sqlx::PgPool;

use cog_test_support::database_url;

const WORKSPACE: &str = "ws-projection";

fn task(id: &str, status: TaskStatus) -> Task {
    let mut task = Task::new(id, TaskType::DagNode, serde_json::json!({}));
    task.status = status;
    task
}

#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn the_current_read_model_folds_the_stream_and_keeps_terminal_tasks() {
    let pool = PgPool::connect(&database_url())
        .await
        .expect("connect to the test database");
    let backend = PostgresStateBackend::new(pool.clone());
    backend.init_schema().await.expect("create the task schema");
    cog_test_support::event_stream(&pool).await;
    cog_test_support::clear_task_ledger_for(&pool, WORKSPACE)
        .await
        .expect("clear this test's workspace");

    backend
        .dag_set_task(WORKSPACE, "live-1", &task("live-1", TaskStatus::Running))
        .await
        .expect("write a live task");
    backend
        .dag_set_task(WORKSPACE, "done-1", &task("done-1", TaskStatus::Completed))
        .await
        .expect("write a terminal task");

    let live_count = backend
        .rebuild_task_projection(None)
        .await
        .expect("the read model is readable");
    assert!(live_count >= 2, "读视图要能数出刚写下的两条任务");

    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT task_id, state FROM task_current_read WHERE workspace_id = $1 ORDER BY task_id",
    )
    .bind(WORKSPACE)
    .fetch_all(&pool)
    .await
    .expect("read current rows");
    assert_eq!(
        rows,
        vec![
            ("done-1".to_string(), "completed".to_string()),
            ("live-1".to_string(), "running".to_string()),
        ],
        "终态任务不能从当前态读视图里消失，状态由最后一条转移折出来"
    );

    // 同一份状态再写一次不制造新版本，也不多出第二条转移。
    backend
        .dag_set_task(WORKSPACE, "live-1", &task("live-1", TaskStatus::Running))
        .await
        .expect("rewrite unchanged task");
    let transitions: i64 =
        sqlx::query_scalar("SELECT count(*) FROM task_transition_read WHERE task_id = 'live-1'")
            .fetch_one(&pool)
            .await
            .expect("count transitions");
    assert_eq!(transitions, 1, "未变化的状态不该追加第二条转移");

    cog_test_support::clear_task_ledger_for(&pool, WORKSPACE)
        .await
        .expect("leave the ledger as it was found");
}
