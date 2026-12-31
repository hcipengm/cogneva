//! 任务读模型可以卸载再装回来：五个 `*_read` 视图和折叠函数退场后读不到任务，
//! 重新套上终态迁移后同一批事件立刻又能读回。
//!
//! 默认忽略，需要 `COGNEVA_TEST_DATABASE_URL`。

use cog_core::{StateBackend, Task, TaskStatus, TaskType};
use cog_storage::PostgresStateBackend;
use sqlx::PgPool;

use cog_test_support::{database_url, drop_schema, own_schema, schema_pool};

const VIEWS: [&str; 5] = [
    "task_definition_read",
    "task_current_read",
    "task_transition_read",
    "task_change_identity_read",
    "task_design_docs_read",
];

const UNINSTALL: &str = r#"
DROP VIEW IF EXISTS task_current_read CASCADE;
DROP VIEW IF EXISTS task_change_identity_read CASCADE;
DROP VIEW IF EXISTS task_design_docs_read CASCADE;
DROP VIEW IF EXISTS task_transition_latest CASCADE;
DROP VIEW IF EXISTS task_transition_read CASCADE;
DROP VIEW IF EXISTS task_definition_read CASCADE;
DROP FUNCTION IF EXISTS task_ledger_fold_row(TEXT);
"#;

async fn exists(pool: &PgPool, name: &str) -> bool {
    sqlx::query_scalar::<_, bool>("SELECT to_regclass($1) IS NOT NULL")
        .bind(name)
        .fetch_one(pool)
        .await
        .expect("ask the catalog")
}

#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn uninstalling_and_reinstalling_the_read_views_round_trips_a_task() {
    let url = database_url();
    let schema = own_schema(&url, "reinstall").await;
    let pool = schema_pool(&url, &schema).await;
    let backend = PostgresStateBackend::new(pool.clone());
    backend.init_schema().await.expect("create the task schema");
    cog_test_support::event_stream(&pool).await;

    let mut task = Task::new(
        "t-survives-uninstall",
        TaskType::DagNode,
        serde_json::json!({ "goal": "活着穿过一次卸载" }),
    );
    task.status = TaskStatus::Running;
    backend
        .dag_set_task("ws-reinstall", "t-survives-uninstall", &task)
        .await
        .expect("write a task");
    for view in VIEWS {
        assert!(
            exists(&pool, view).await,
            "{view} should exist before uninstall"
        );
    }
    for table in [
        "task_defined",
        "task_current",
        "task_transition",
        "task_attempt",
        "task_change_identity",
        "task_design_docs",
    ] {
        assert!(!exists(&pool, table).await, "{table} is retired");
    }

    sqlx::raw_sql(UNINSTALL)
        .execute(&pool)
        .await
        .expect("uninstall the read views");
    for view in VIEWS {
        assert!(
            !exists(&pool, view).await,
            "{view} should be gone after uninstall"
        );
    }

    sqlx::raw_sql(include_str!(
        "../migrations/postgres/190_drop_task_lease_attempt_read_views.up.sql"
    ))
    .execute(&pool)
    .await
    .expect("reinstall the read views");
    for retired in ["task_leases", "task_attempt_read", "task_definition_keys"] {
        assert!(!exists(&pool, retired).await, "{retired} must stay retired");
    }
    let read_back = backend
        .dag_get_task("ws-reinstall", "t-survives-uninstall")
        .await
        .expect("read the reinstalled task")
        .expect("the task must survive the round trip");
    assert_eq!(read_back.status, TaskStatus::Running);

    drop_schema(&url, &schema).await;
}
