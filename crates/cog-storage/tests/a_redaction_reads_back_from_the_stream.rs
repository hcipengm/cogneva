//! 擦除记录读得回来：谁、何时、因为什么、哪一段。默认忽略，需要测试库。

mod common;

use cog_test_support::{database_url, own_schema, schema_pool};

#[tokio::test]
#[ignore = "needs COGNEVA_TEST_DATABASE_URL"]
async fn a_redaction_reads_back_by_its_body_hash() {
    let url = database_url();
    let schema = own_schema(&url, "redaction_read").await;
    let pool = schema_pool(&url, &schema).await;
    // 流按共享夹具建到终态：手抄的清单会慢一步（150 删的列、151 搬走的身份表）。
    cog_test_support::event_stream(&pool).await;
    common::apply_migration_files(
        &pool,
        &[
            // 143 把按 key 读的属性升成生成列（`redacted_sha256`、`task_rev` 等）；
            // 读这些列的用例要把它带上，否则夹具建出的表比真表少列。
        ],
    )
    .await;

    let stream: std::sync::Arc<dyn cog_core::EventStore> = std::sync::Arc::new(
        cog_storage::postgres::event_log::EventLogStore::new(pool.clone(), "probe"),
    );
    let mut event = cog_core::FactEvent::new(cog_core::EventPayload::Redacted(
        cog_core::contract::event_redaction::RedactedFact {
            artifact: None,
            oid: Some(7),
            sha256: "abc".into(),
            bytes: 10,
            reason: "owner asked".into(),
            actor: "owner".into(),
        },
    ));
    event.event_id = Some("R0000000000000000000000001".into());
    stream
        .append(event)
        .await
        .expect("the redaction is written");

    let found = cog_storage::redactions_for(&pool, "abc")
        .await
        .expect("the redaction reads back");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].actor, "owner");
    assert_eq!(found[0].body_oid, 7);
    assert_eq!(found[0].reason, "owner asked");
    assert!(cog_storage::redactions_for(&pool, "nope")
        .await
        .unwrap()
        .is_empty());
}
