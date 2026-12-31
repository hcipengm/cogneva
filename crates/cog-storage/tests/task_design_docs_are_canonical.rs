//! Design document references live only on `Task.design_docs`.
//!
//! The event stream is the task ledger's source of truth, so old `task.defined`
//! payloads that carried a second copy under `task.input.design_docs` are folded
//! into that one field without dropping a reference, and the copy is removed.
//! New writes cannot recreate it.
//!
//! Ignored by default; needs `COGNEVA_TEST_DATABASE_URL` pointing at a throwaway
//! database.

mod common;

use chrono::Utc;
use cog_core::{DesignDocRef, EventIdFactory, EventPayload, SFError, StateBackend, Task, TaskType};
use cog_storage::{LocalOutbox, PostgresStateBackend};
use cog_test_support::{database_url, drop_schema, own_schema, schema_pool};
use serde_json::json;

fn doc(path: &str, digit: char) -> DesignDocRef {
    DesignDocRef {
        doc_path: path.into(),
        source_rev: "rev-1".into(),
        sha256: digit.to_string().repeat(64),
    }
}

fn doc_paths(value: &serde_json::Value) -> Vec<String> {
    value
        .as_array()
        .expect("design_docs is an array")
        .iter()
        .map(|item| item["doc_path"].as_str().expect("doc_path").to_string())
        .collect()
}

async fn insert_definition(
    pool: &sqlx::PgPool,
    event_id: &str,
    task_id: &str,
    attributes: serde_json::Value,
) {
    sqlx::query(
        "INSERT INTO cogneva_event (event_id, at, kind, step, payload_version, agent_id, \
            task_id, idempotency_key, workspace, writer, attributes) \
         VALUES ($1, NOW(), 'task.defined', 'defined', 1, 'employee:1', $2, $3, 'ws-docs', \
                 'probe', $4)",
    )
    .bind(event_id)
    .bind(task_id)
    .bind(format!("{task_id}:defined:1"))
    .bind(attributes.to_string())
    .execute(pool)
    .await
    .expect("write a task definition event");
}

#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn writes_reject_the_input_copy_and_the_canonical_field_round_trips() {
    let url = database_url();
    let schema = own_schema(&url, "design_docs_write").await;
    let pool = schema_pool(&url, &schema).await;
    cog_test_support::event_stream(&pool).await;
    let backend = PostgresStateBackend::new(pool.clone());
    backend.init_schema().await.expect("task schema");

    let canonical = doc("internal-docs/a.md", 'a');
    let mut bad = Task::new(
        "design-docs-copy",
        TaskType::DagNode,
        json!({ "design_docs": [doc("internal-docs/a.md", 'a')] }),
    );
    bad.design_docs = vec![canonical.clone()];
    let error = backend
        .dag_set_task("ws-docs", "design-docs-copy", &bad)
        .await
        .expect_err("an input copy must not be persisted");
    assert!(matches!(error, SFError::Validation(_)), "{error:?}");

    let mut good = Task::new(
        "design-docs-canonical",
        TaskType::DagNode,
        json!({ "goal": "read the cited document" }),
    );
    good.design_docs = vec![canonical];
    backend
        .dag_set_task("ws-docs", "design-docs-canonical", &good)
        .await
        .expect("write the canonical task");

    let input: String = sqlx::query_scalar(
        "SELECT input FROM task_definition_read \
          WHERE task_id = 'design-docs-canonical' ORDER BY rev DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .expect("read the definition input");
    assert!(!input.contains("design_docs"), "{input}");

    let read: Vec<String> = sqlx::query_scalar(
        "SELECT doc_path FROM task_design_docs_read \
          WHERE task_id = 'design-docs-canonical' ORDER BY ordinal",
    )
    .fetch_all(&pool)
    .await
    .expect("read the design references");
    assert_eq!(read, vec!["internal-docs/a.md"]);

    drop_schema(&url, &schema).await;
}

#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn migration_folds_history_without_losing_a_reference() {
    let url = database_url();
    let schema = own_schema(&url, "design_docs_migration").await;
    let pool = schema_pool(&url, &schema).await;
    cog_test_support::event_stream(&pool).await;

    let shared = doc("internal-docs/shared.md", '5');
    let a = doc("internal-docs/a.md", 'a');
    let b = doc("internal-docs/b.md", 'b');
    let c = doc("internal-docs/c.md", 'c');
    insert_definition(
        &pool,
        "D0000000000000000000000191",
        "migrated-both",
        json!({
            "rev": 1,
            "task": {
                "id": "migrated-both",
                "task_type": {"custom": "probe"},
                "input": {
                    "goal": "old copy",
                    "design_docs": [shared, a]
                },
                "design_docs": [b, shared]
            }
        }),
    )
    .await;
    insert_definition(
        &pool,
        "D0000000000000000000000192",
        "migrated-input-only",
        json!({
            "rev": 1,
            "task": {
                "id": "migrated-input-only",
                "task_type": {"custom": "probe"},
                "input": {
                    "goal": "old input only",
                    "design_docs": [c, c]
                }
            }
        }),
    )
    .await;
    insert_definition(
        &pool,
        "D0000000000000000000000193",
        "migrated-canonical",
        json!({
            "rev": 1,
            "task": {
                "id": "migrated-canonical",
                "task_type": {"custom": "probe"},
                "input": {"goal": "already canonical"},
                "design_docs": [c]
            }
        }),
    )
    .await;

    common::apply_migration_files(&pool, &["191_task_design_docs_canonical.up.sql"]).await;

    let rows: Vec<(String, serde_json::Value)> = sqlx::query_as(
        "SELECT task_id, attributes::jsonb FROM cogneva_event \
          WHERE task_id LIKE 'migrated-%' ORDER BY task_id",
    )
    .fetch_all(&pool)
    .await
    .expect("read the rewritten definitions");
    for (task_id, attributes) in &rows {
        let task = attributes.get("task").expect("task payload");
        assert!(
            task["input"].get("design_docs").is_none(),
            "{task_id} still carries input.design_docs: {task}"
        );
    }
    let by_id = |id: &str| {
        rows.iter()
            .find(|(task_id, _)| task_id == id)
            .map(|(_, attributes)| doc_paths(&attributes["task"]["design_docs"]))
            .expect("the task exists")
    };
    assert_eq!(
        by_id("migrated-both"),
        vec![
            "internal-docs/a.md",
            "internal-docs/b.md",
            "internal-docs/shared.md"
        ]
    );
    assert_eq!(by_id("migrated-input-only"), vec!["internal-docs/c.md"]);
    assert_eq!(by_id("migrated-canonical"), vec!["internal-docs/c.md"]);

    let folded: Vec<String> = sqlx::query_scalar(
        "SELECT doc_path FROM task_design_docs_read \
          WHERE task_id = 'migrated-both' ORDER BY ordinal",
    )
    .fetch_all(&pool)
    .await
    .expect("the read view sees the folded documents");
    assert_eq!(
        folded,
        vec![
            "internal-docs/a.md",
            "internal-docs/b.md",
            "internal-docs/shared.md"
        ]
    );

    // A second application is a no-op: the UPDATE finds no remaining copies.
    let before: Vec<(String, String)> = sqlx::query_as(
        "SELECT event_id, attributes FROM cogneva_event \
          WHERE task_id LIKE 'migrated-%' ORDER BY event_id",
    )
    .fetch_all(&pool)
    .await
    .expect("snapshot the rewritten rows");
    common::apply_migration_files(&pool, &["191_task_design_docs_canonical.up.sql"]).await;
    let after: Vec<(String, String)> = sqlx::query_as(
        "SELECT event_id, attributes FROM cogneva_event \
          WHERE task_id LIKE 'migrated-%' ORDER BY event_id",
    )
    .fetch_all(&pool)
    .await
    .expect("snapshot after replay");
    assert_eq!(before, after, "the migration must be idempotent");

    drop_schema(&url, &schema).await;
}

#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn relay_folds_an_offline_definition_before_appending() {
    let url = database_url();
    let schema = own_schema(&url, "design_docs_relay").await;
    let pool = schema_pool(&url, &schema).await;
    let backend = PostgresStateBackend::new(pool.clone());
    backend.init_schema().await.expect("task schema");
    cog_test_support::event_stream(&pool).await;

    let workspace = "ws-docs-relay";
    let task_id = "relayed-design-docs";
    let mut task = Task::new(
        task_id,
        TaskType::DagNode,
        json!({
            "goal": "relay an old task definition",
            "design_docs": [doc("internal-docs/a.md", 'a')],
        }),
    );
    task.workspace_id = Some(workspace.into());
    task.design_docs = vec![
        doc("internal-docs/b.md", 'b'),
        doc("internal-docs/a.md", 'a'),
    ];

    let outbox_dir = tempfile::tempdir().expect("outbox dir");
    let outbox = LocalOutbox::new(outbox_dir.path());
    let mut ids = EventIdFactory::seeded(191, [0; 10]);
    let event_id = ids.next(1);
    let envelope = EventPayload::TaskDefined(cog_core::types::task::TaskDefinedFact {
        task: Box::new(task),
        rev: 1,
        workspace_id: workspace.into(),
    })
    .envelope(&event_id, "agent-a", Utc::now());
    outbox.append(&envelope).expect("append offline");

    cog_storage::relay_outbox(&pool, &outbox, "site-a")
        .await
        .expect("relay the definition");

    let raw: String = sqlx::query_scalar(
        "SELECT attributes FROM cogneva_event \
          WHERE task_id = $1 AND kind = 'task.defined'",
    )
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("read the relayed event");
    let attributes: serde_json::Value = serde_json::from_str(&raw).expect("attributes json");
    let persisted = &attributes["task"];
    assert!(persisted["input"].get("design_docs").is_none());
    assert_eq!(
        doc_paths(&persisted["design_docs"]),
        vec!["internal-docs/a.md", "internal-docs/b.md"]
    );

    let read: Vec<String> = sqlx::query_scalar(
        "SELECT doc_path FROM task_design_docs_read \
          WHERE task_id = $1 ORDER BY ordinal",
    )
    .bind(task_id)
    .fetch_all(&pool)
    .await
    .expect("read the design references");
    assert_eq!(read, vec!["internal-docs/a.md", "internal-docs/b.md"]);

    drop_schema(&url, &schema).await;
}
