//! `cog-migrate --rebuild-task-projection` 现在只确认事件流读模型可读，并报告
//! `task_current_read` 的行数：任务当前态没有物理投影表可重建，终态任务也在视图里。
//!
//! 走真二进制：参数到连接串到输出都是命令的一部分。
//! 默认忽略，需要 `COGNEVA_TEST_DATABASE_URL`。

use cog_core::{StateBackend, Task, TaskStatus, TaskType};
use cog_storage::PostgresStateBackend;
use sqlx::PgPool;

use cog_test_support::database_url;

const WORKSPACE: &str = "ws-rebuild-cli";

fn task(id: &str, status: TaskStatus) -> Task {
    let mut task = Task::new(
        id,
        TaskType::DagNode,
        serde_json::json!({ "goal": "cli probe" }),
    );
    task.status = status;
    task
}

fn run_rebuild(args: &[&str]) -> String {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_cog-migrate"))
        .arg("--database-url")
        .arg(database_url())
        .arg("--migrations-dir")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/migrations"))
        .arg("--dry-run")
        .arg("--rebuild-task-projection")
        .args(args)
        .output()
        .expect("run cog-migrate");
    assert!(
        output.status.success(),
        "the command must succeed: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn the_command_reports_the_current_read_model_size() {
    let pool = PgPool::connect(&database_url())
        .await
        .expect("connect to the test database");
    let backend = PostgresStateBackend::new(pool.clone());
    backend.init_schema().await.expect("create the task schema");
    cog_test_support::event_stream(&pool).await;
    cog_test_support::clear_task_ledger_for(&pool, WORKSPACE)
        .await
        .expect("clear what an earlier round left");

    for (id, status) in [
        ("t-cli-one", TaskStatus::Pending),
        ("t-cli-two", TaskStatus::Running),
        ("t-cli-done", TaskStatus::Completed),
    ] {
        backend
            .dag_set_task(WORKSPACE, id, &task(id, status))
            .await
            .expect("write a task");
    }

    // 旧物理表已经退场：没有可删的投影可制造损坏。
    let exists: bool = sqlx::query_scalar("SELECT to_regclass('task_current') IS NOT NULL")
        .fetch_one(&pool)
        .await
        .expect("look up retired table");
    assert!(!exists, "task_current 物理表不应存在");

    let out = run_rebuild(&["--task-id", "t-cli-one"]);
    assert!(
        out.contains("task_current_read rows after rebuild: 1"),
        "窄范围读一件任务时报告 1 行：{out}"
    );

    let out = run_rebuild(&[]);
    let reported: u64 = out
        .lines()
        .find_map(|line| line.strip_prefix("task_current_read rows after rebuild: "))
        .and_then(|n| n.trim().parse().ok())
        .unwrap_or_else(|| panic!("the printed count must be a number: {out}"));
    let actual: i64 = sqlx::query_scalar("SELECT count(*) FROM task_current_read")
        .fetch_one(&pool)
        .await
        .expect("count the read model");
    assert_eq!(
        reported as i64, actual,
        "命令印出的数必须与读视图一致：{out}"
    );

    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT task_id FROM task_current_read WHERE workspace_id = $1 ORDER BY task_id",
    )
    .bind(WORKSPACE)
    .fetch_all(&pool)
    .await
    .expect("read the view");
    assert_eq!(
        ids,
        vec!["t-cli-done", "t-cli-one", "t-cli-two"],
        "终态任务保留在事件流读视图里"
    );

    cog_test_support::clear_task_ledger_for(&pool, WORKSPACE)
        .await
        .expect("leave the ledger as it was found");
}
