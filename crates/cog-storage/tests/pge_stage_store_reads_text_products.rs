//! PGE 阶段索引：只存 call_id 指针与请求摘要，读回同一行。
//!
//! ```text
//! COGNEVA_TEST_DATABASE_URL=postgres://user:pw@127.0.0.1:5432/throwaway \
//!   cargo test -p cog-storage --test pge_stage_store_reads_text_products -- --ignored
//! ```

mod common;

use cog_core::{PgeStage, PgeStageCall, PgeStageStore};
use cog_storage::PostgresPgeStageStore;
use sqlx::postgres::PgPoolOptions;

#[tokio::test]
#[ignore = "needs COGNEVA_TEST_DATABASE_URL"]
async fn stage_indexes_point_at_the_canonical_call() {
    let url = cog_test_support::database_url();
    common::migrate_once(&url, 97_801).await;
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await
        .unwrap();
    let store = PostgresPgeStageStore::new(pool.clone());
    store.init_schema().await.unwrap();

    let task_id = format!(
        "pge-stage-index-probe-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let record = PgeStageCall {
        task_id: task_id.clone(),
        generation: 1,
        repair_iteration: 2,
        stage: PgeStage::Generated,
        request_sha256: "a".repeat(64),
        change_identity: Some(serde_json::json!({"literal": "fn thing"})),
        call_id: "row:abc".to_string(),
        output_oid: None,
        output_sha256: None,
        output_bytes: None,
    };
    store.record(&record).await.unwrap();

    let rows = store.generation(&task_id, 1).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].call_id, "row:abc");
    assert_eq!(rows[0].change_identity, record.change_identity);
    assert_eq!(rows[0].stage, PgeStage::Generated);
    assert_eq!(rows[0].repair_iteration, 2);

    let output = b"diff --git a/x.rs b/x.rs\n";
    store.record_output(&record, output).await.unwrap();
    let rows = store.generation(&task_id, 1).await.unwrap();
    let oid = rows[0].output_oid.expect("output pointer stored");
    assert_eq!(
        store.output(&rows[0]).await.unwrap().as_deref(),
        Some(output.as_slice())
    );
    cog_storage::postgres::large_object::unlink(&pool, oid)
        .await
        .unwrap();

    sqlx::query("DELETE FROM pge_stage_call WHERE task_id = $1")
        .bind(&task_id)
        .execute(&pool)
        .await
        .unwrap();
}
