//! P2 acceptance: one offline definition, one replay, one canonical row each.
//!
//! The offline half is a real local JSONL append (no database connection is
//! opened until the relay starts). The recovery half runs the relay twice:
//! the first pass writes one `task.defined` event, the second pass advances nothing because the cursor already
//! points at the record.
//!
//! Ignored by default; needs a throwaway database:
//!
//! ```text
//! COGNEVA_TEST_DATABASE_URL=postgres://user:pw@127.0.0.1:5432/probe \
//!   cargo test -p cog-storage --test outbox_relay_is_idempotent -- --ignored
//! ```

use chrono::Utc;
use cog_core::{EventIdFactory, EventPayload, Task, TaskType};
use cog_storage::{LocalOutbox, PostgresStateBackend};
use cog_test_support::{database_url, drop_schema, own_schema, schema_pool};

#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn a_relayed_definition_lands_once_and_the_cursor_tracks_it() {
    let url = database_url();
    let schema = own_schema(&url, "outbox_relay").await;
    let pool = schema_pool(&url, &schema).await;
    let backend = PostgresStateBackend::new(pool.clone());
    backend.init_schema().await.expect("task schema");
    cog_test_support::event_stream(&pool).await;

    let workspace = "p2-outbox";
    let task_id = "p2-relay-task";
    let outbox_dir = tempfile::tempdir().expect("outbox dir");
    let outbox = LocalOutbox::new(outbox_dir.path());

    let mut task = Task::new(
        task_id,
        TaskType::DagNode,
        serde_json::json!({ "goal": "relay this once" }),
    );
    task.owner_unit = Some("agent-a".into());
    task.submitted_by = Some("agent-a".into());
    task.workspace_id = Some(workspace.into());
    task.terminal = "one task_defined row and one event".into();

    let at = Utc::now();
    let mut ids = EventIdFactory::seeded(1, [0; 10]);
    let event_id = ids.next(1);
    let envelope = EventPayload::TaskDefined(cog_core::types::task::TaskDefinedFact {
        task: Box::new(task),
        rev: 1,
        workspace_id: workspace.into(),
    })
    .envelope(&event_id, "agent-a", at);
    outbox.append(&envelope).expect("offline append");

    // The local status is unread before the relay has acknowledged anything.
    let before = outbox.status().expect("status");
    assert_eq!(before.state, cog_storage::OutboxState::Unread);
    assert_eq!(before.depth, 1);
    assert_eq!(before.last_replayed_seq, None);

    let first = cog_storage::relay_outbox(&pool, &outbox, "site-a")
        .await
        .expect("first relay pass");
    assert_eq!(first.replayed, 1);
    assert_eq!(first.last_replayed_seq, Some(1));
    assert_eq!(first.lag, 0);

    let events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM cogneva_event WHERE kind = 'task.defined' AND task_id = $1",
    )
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count events");
    let definitions: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM task_definition_read WHERE task_id = $1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("count definitions");
    assert_eq!(events, 1, "the relay wrote one event");
    assert_eq!(
        definitions, 1,
        "the relay wrote one definition fact readable from the view"
    );

    let second = cog_storage::relay_outbox(&pool, &outbox, "site-a")
        .await
        .expect("second relay pass");
    assert_eq!(second.replayed, 0, "the cursor stopped the second pass");
    assert_eq!(second.last_replayed_seq, Some(1));
    assert_eq!(second.lag, 0);

    // The crash window is between the canonical commit and the cursor rename.
    // Remove the cursor and replay the same envelope: the event identity slot
    // and the definition presence check must make this a no-op in the database,
    // not merely a cursor skip.
    std::fs::remove_file(outbox_dir.path().join("cursor")).expect("drop the cursor");
    let after_crash = cog_storage::relay_outbox(&pool, &outbox, "site-a")
        .await
        .expect("replay after the crash window");
    assert_eq!(after_crash.replayed, 1, "the same record is offered again");
    assert_eq!(after_crash.last_replayed_seq, Some(1));
    assert_eq!(after_crash.lag, 0);

    let events_after: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM cogneva_event WHERE kind = 'task.defined' AND task_id = $1",
    )
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count events after replay");
    assert_eq!(events_after, 1, "replay did not append a second event");

    drop_schema(&url, &schema).await;
}
