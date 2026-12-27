//! PGE 阶段产物存的是 TEXT 列（110 号迁移之后），读回必须按文本解析。
//!
//! 回归：record 写进去的是 JSON 文本，generation 却让 sqlx 按 JSONB 去解 TEXT，
//! 每次读整代都报类型不匹配，archived_attempt 于是永远返回 None——计划、生成、
//! 判词都存了，却每重试一次都重新花 token 买一遍。
//!
//! ```text
//! COGNEVA_TEST_DATABASE_URL=postgres://user:pw@127.0.0.1:5432/throwaway \
//!   cargo test -p cog-storage --test pge_stage_store_reads_text_products -- --ignored
//! ```

mod common;

use cog_core::{PgeStage, PgeStageProduct, PgeStageStore};
use cog_storage::PostgresPgeStageStore;
use sqlx::postgres::PgPoolOptions;

#[tokio::test]
#[ignore = "needs COGNEVA_TEST_DATABASE_URL"]
async fn stage_products_read_back_from_text_columns() {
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
        "pge-stage-text-probe-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let product = serde_json::json!({
        "content": {"report": "the deliverable lives in content alone"},
        "artifacts": [],
    });
    let record = PgeStageProduct {
        task_id: task_id.clone(),
        generation: 1,
        repair_iteration: 2,
        stage: PgeStage::Generated,
        request_sha256: "a".repeat(64),
        change_identity: Some(serde_json::json!({"literal": "fn thing"})),
        product: product.clone(),
    };
    store.record(&record).await.unwrap();

    let rows = store.generation(&task_id, 1).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].product, product);
    assert_eq!(rows[0].change_identity, record.change_identity);
    assert_eq!(rows[0].stage, PgeStage::Generated);
    assert_eq!(rows[0].repair_iteration, 2);

    sqlx::query("DELETE FROM pge_stage_product WHERE task_id = $1")
        .bind(&task_id)
        .execute(&pool)
        .await
        .unwrap();
}
