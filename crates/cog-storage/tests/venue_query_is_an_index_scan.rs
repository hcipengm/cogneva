//! The venue board's read is a lookup over the event-stream read model.
//!
//! The old physical definition table retired in N127; the view folds definitions
//! from `cogneva_event`, so the partial index has to live on the event stream
//! and match the view's workspace/venue expressions. This test writes a
//! table-sized population of unlabeled definitions around three labeled rows,
//! analyzes the event table, and explains the store's own venue read.

use serde_json::Value;
use sqlx::{Connection, Executor, PgConnection, PgPool};

use cog_core::{StateBackend, Task, TaskStatus, TaskType};
use cog_storage::{venue_tasks_sql, PostgresStateBackend};

use cog_test_support::database_url;

const PROBE_WORKSPACE: &str = "venue-index-probe";
const UNLABELED: i64 = 1_997;

async fn plan_on(conn: &mut PgConnection, sql: &str, workspace: &str) -> Value {
    let prepared = format!("PREPARE probe_venue(text) AS {sql}");
    conn.execute(prepared.as_str()).await.unwrap();
    let explained = format!("EXPLAIN (FORMAT JSON) EXECUTE probe_venue('{workspace}')");
    sqlx::query_scalar::<_, Value>(explained.as_str())
        .fetch_one(conn)
        .await
        .unwrap()
}

async fn plan_of_the_venue_read() -> Value {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    conn.execute("SET enable_seqscan = off").await.unwrap();
    plan_on(&mut conn, &venue_tasks_sql(), PROBE_WORKSPACE).await
}

fn nodes(plan: &Value) -> Vec<&Value> {
    fn walk<'a>(node: &'a Value, out: &mut Vec<&'a Value>) {
        out.push(node);
        if let Some(children) = node.get("Plans").and_then(Value::as_array) {
            for child in children {
                walk(child, out);
            }
        }
    }
    let mut found = Vec::new();
    walk(plan, &mut found);
    found
}

async fn clear_probe(pool: &PgPool) {
    cog_test_support::clear_task_ledger_for(pool, PROBE_WORKSPACE)
        .await
        .expect("clear this probe's workspace");
}

#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn the_venue_read_is_a_lookup_over_the_event_stream_and_returns_the_labeled_rows() {
    let pool = PgPool::connect(&database_url())
        .await
        .expect("connect to the test database");
    let backend = PostgresStateBackend::new(pool.clone());
    backend.init_schema().await.expect("create the task schema");
    cog_test_support::event_stream(&pool).await;
    clear_probe(&pool).await;

    // Bulk unlabeled rows: definitions and transitions written straight into
    // the event stream so the plan is measured over a table the size of a real
    // ledger, not over a handful of store writes.
    sqlx::query(
        "INSERT INTO cogneva_event \
            (event_id, at, kind, step, payload_version, agent_id, task_id, \
             idempotency_key, workspace, writer, attributes) \
         SELECT 'vd-' || g, NOW(), 'task.defined', 'defined', 1, 'probe', 'p' || g, \
                'p' || g || ':defined:1', $1, 'probe', \
                jsonb_build_object('rev', 1, 'workspace_id', $1, \
                    'task', jsonb_build_object('id', 'p' || g, 'task_type', 'dag_node', \
                        'input', jsonb_build_object('pad', repeat('x', 4000)), \
                        'created_at', now()))::text \
           FROM generate_series(1, $2) g",
    )
    .bind(PROBE_WORKSPACE)
    .bind(UNLABELED)
    .execute(&pool)
    .await
    .expect("write the unlabeled definitions");
    sqlx::query(
        "INSERT INTO cogneva_event \
            (event_id, at, kind, step, payload_version, agent_id, task_id, \
             idempotency_key, workspace, writer, attributes) \
         SELECT 'vt-' || g, NOW(), 'task.transitioned', 'pending', 1, 'probe', 'p' || g, \
                'p' || g || ':1', $1, 'probe', \
                jsonb_build_object('from', NULL, 'to', 'pending', 'actor', 'probe', \
                    'cause', 'seed', 'seq', 1)::text \
           FROM generate_series(1, $2) g",
    )
    .bind(PROBE_WORKSPACE)
    .bind(UNLABELED)
    .execute(&pool)
    .await
    .expect("write the unlabeled states");

    for (id, venue, status) in [
        ("vi-done", "memory", TaskStatus::Completed),
        ("vi-running", "memory", TaskStatus::Running),
        ("vi-failed", "wiki", TaskStatus::Failed),
    ] {
        let mut task = Task::new(id, TaskType::DagNode, serde_json::json!({}));
        task.venue = Some(venue.to_string());
        task.status = status;
        backend
            .dag_set_task(PROBE_WORKSPACE, id, &task)
            .await
            .expect("write a labeled row");
    }
    sqlx::query("ANALYZE cogneva_event")
        .execute(&pool)
        .await
        .expect("refresh the statistics the plan is chosen from");

    let plan = plan_of_the_venue_read().await;
    let plan = &plan[0]["Plan"];
    let kinds: Vec<&str> = nodes(plan)
        .iter()
        .filter_map(|n| n.get("Node Type").and_then(Value::as_str))
        .collect();
    assert!(
        kinds
            .iter()
            .any(|k| *k == "Index Scan" || *k == "Bitmap Index Scan"),
        "带标签的行必须靠索引取，不能扫整段定义事件：{kinds:?}"
    );
    let venue_index_exists: bool = sqlx::query_scalar(
        "SELECT to_regclass('idx_cogneva_event_task_definition_read_venue') IS NOT NULL",
    )
    .fetch_one(&pool)
    .await
    .expect("look up the venue index");
    assert!(
        venue_index_exists,
        "事件流上必须有 venue 读模型的表达式索引"
    );

    let mut read: Vec<String> = backend
        .dag_get_venue_tasks(PROBE_WORKSPACE)
        .await
        .expect("read the venue rows")
        .into_iter()
        .map(|task| task.id)
        .collect();
    read.sort();
    assert_eq!(read, vec!["vi-done", "vi-failed", "vi-running"]);

    clear_probe(&pool).await;
}
