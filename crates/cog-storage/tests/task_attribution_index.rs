//! 按 `task_id` 的单点查找要有一条真能用的索引。
//!
//! 任务定义现在折在 `cogneva_event` 上；额度判定每发一次任务调用都要问「这件活
//! 是谁交的、跑在哪个租户」。没有一条以任务 id 表达式打头的部分索引，这次读就是
//! 每发请求扫一遍整个定义事件段。判据不是索引名，而是索引的第一键表达式与关闭
//! 顺序扫描后的计划。

use sqlx::{PgPool, Row};

use cog_core::{StateBackend, Task, TaskType};
use cog_storage::PostgresStateBackend;
use cog_test_support::{database_url, drop_schema, own_schema, schema_pool_with};

const ATTRIBUTION_LOOKUP: &str = "SELECT NULLIF(submitted_by, '') AS person,
                                         NULLIF(workspace_id, '')   AS workspace_id
                                    FROM task_definition_read
                                   WHERE task_id = $1
                                   ORDER BY rev DESC
                                   LIMIT 1";

#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn a_lookup_by_task_id_can_use_an_index_instead_of_scanning_the_graph() {
    let url = database_url();
    let schema = own_schema(&url, "probe_task_attribution_index").await;
    let pool: PgPool = schema_pool_with(&url, &schema, 1).await;

    sqlx::raw_sql(&cog_storage::postgres::state_backend::ddl())
        .execute(&pool)
        .await
        .expect("apply the startup schema");
    cog_test_support::event_stream(&pool).await;
    let backend = PostgresStateBackend::new(pool.clone());
    let mut task = Task::new("t-1", TaskType::DagNode, serde_json::json!({}));
    task.submitted_by = Some("u-1".into());
    backend
        .dag_set_task("ws-1", "t-1", &task)
        .await
        .expect("write a task");

    let mut conn = pool.acquire().await.expect("take the pool's connection");

    let first_key: Option<String> = sqlx::query(
        "SELECT pg_get_indexdef(i.indexrelid, 1, TRUE) AS key
           FROM pg_index i
           JOIN pg_class c ON c.oid = i.indexrelid
           JOIN pg_namespace n ON n.oid = c.relnamespace
          WHERE n.nspname = $1
            AND c.relname = 'idx_cogneva_event_task_definition_read_latest'",
    )
    .bind(&schema)
    .fetch_optional(&mut *conn)
    .await
    .expect("read the index definition")
    .map(|row| row.get::<String, _>("key"));
    assert!(
        first_key
            .as_deref()
            .is_some_and(|key| key.contains("task_id")),
        "按任务 id 取最新一版定义，索引的第一键必须落在 task_id 上；拿到的是 {first_key:?}"
    );

    sqlx::query("SET enable_seqscan = off")
        .execute(&mut *conn)
        .await
        .expect("turn sequential scans off for this session");
    let plan: String = sqlx::query(&format!("EXPLAIN {ATTRIBUTION_LOOKUP}"))
        .bind("t-1")
        .fetch_all(&mut *conn)
        .await
        .expect("explain the attribution lookup")
        .iter()
        .map(|row| row.get::<String, _>("QUERY PLAN"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !plan.to_lowercase().contains("seq scan"),
        "额度判定每发任务调用都走这条读；计划里出现顺序扫描，就是每发请求都在扫\
         整个事件流\n{plan}"
    );

    drop(conn);
    drop_schema(&url, &schema).await;
}
