//! 三条身份事实在真库里各自落下、并读得回来：加入、更名、退场。
//!
//! 默认忽略：要一个真 PG（事件流）。
//!
//! ```text
//! COGNEVA_TEST_DATABASE_URL=postgres://… \
//!   cargo test -p cog-storage --test identity_history_lands_join_rename_retire -- --ignored
//! ```

mod common;

use cog_core::{EventPayload, EventStore, FactEvent};
use cog_storage::postgres::employee_events::{read_identity_history, EmployeeIdentityEvent};
use cog_test_support::{database_url, own_schema, schema_pool};

#[tokio::test]
#[ignore = "needs COGNEVA_TEST_DATABASE_URL"]
async fn join_rename_and_retirement_land_in_the_real_stream() {
    let url = database_url();
    let schema = own_schema(&url, "identity_history").await;
    let pool = schema_pool(&url, &schema).await;
    common::apply_migration_files(
        &pool,
        &[
            "117_event_stream.up.sql",
            "119_event_payload_is_json.up.sql",
            "123_projection_snapshots.up.sql",
            "124_event_payload_query_columns.up.sql",
            "128_event_round_batch_is_text.up.sql",
            "129_event_envelope_position.up.sql",
            "130_event_session_id.up.sql",
            "143_event_attribute_columns.up.sql",
            "150_envelope_terminal_shape.up.sql",
            "151_event_stream_partitioned.up.sql",
        ],
    )
    .await;

    let store =
        cog_storage::postgres::event_log::EventLogStore::new(pool.clone(), "probe-identity");
    let now = chrono::Utc::now();

    let mut joined = FactEvent::new(EventPayload::EmployeeRegistered(
        cog_core::contract::event_employee::EmployeeRegisteredFact {
            agent_id: "employee:7".into(),
            role: "worker".into(),
            workspace_id: "default".into(),
            hostname: "pod-a".into(),
            number: Some(7),
        },
    ));
    joined.at = Some(now - chrono::Duration::seconds(3));
    store.append(joined).await.expect("the join lands");

    let mut renamed = FactEvent::new(EventPayload::EmployeeRenamed(
        cog_core::contract::employee_events::EmployeeRenamedFact {
            at: now - chrono::Duration::seconds(2),
            agent_id: "employee:7".into(),
            previous_name: "pod-a".into(),
            next_name: "pod-b".into(),
        },
    ));
    renamed.at = Some(now - chrono::Duration::seconds(2));
    store.append(renamed).await.expect("the rename lands");

    let mut retired = FactEvent::new(EventPayload::EmployeeRetired(
        cog_core::contract::event_employee::EmployeeRetiredFact {
            at: now - chrono::Duration::seconds(1),
            agent_id: "employee:7".into(),
        },
    ));
    retired.at = Some(now - chrono::Duration::seconds(1));
    store.append(retired).await.expect("the retirement lands");

    let history = read_identity_history(&pool).await.expect("read the stream");
    assert_eq!(history.events.len(), 3, "three facts, not two");
    assert!(matches!(
        history.events[0],
        EmployeeIdentityEvent::Joined { .. }
    ));
    assert!(matches!(
        history.events[1],
        EmployeeIdentityEvent::Renamed { .. }
    ));
    assert!(matches!(
        history.events[2],
        EmployeeIdentityEvent::Retired { .. }
    ));
    assert_eq!(history.current["employee:7"].name.as_deref(), Some("pod-b"));
    assert!(history.names.contains("pod-a"), "the old name stays");
    assert!(history.is_consistent(), "{:?}", history.problems);
}
