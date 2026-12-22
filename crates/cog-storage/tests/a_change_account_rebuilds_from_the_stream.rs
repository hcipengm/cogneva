//! 变更账是 `change_judged` 的投影：删掉表，从流上折回每行最后量成的样子。
//! 默认忽略，需要测试库。

mod common;

use cog_test_support::{database_url, own_schema, schema_pool};
use serde_json::json;

#[tokio::test]
#[ignore = "needs COGNEVA_TEST_DATABASE_URL"]
async fn the_change_account_rebuilds_from_its_judgements() {
    let url = database_url();
    let schema = own_schema(&url, "change_rebuild").await;
    // 这份用例要整套重放迁移：001 的 `uuid_generate_v4()` 来自 `public` 里的扩展，
    // 所以这一个池的 `search_path` 把 `public` 也带上（测试库的 public 只有扩展，
    // 没有真表——CI 上它是一只空库）。
    let pool = schema_pool(&url, &schema).await;
    common::apply_migration_files(
        &pool,
        &[
            "117_event_stream.up.sql",
            "119_event_payload_is_json.up.sql",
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
    // 账本两张表按真表的列写（2026-11-29 从现网 `information_schema` 抄的清单）：
    // 旧夹具漏了 `title` / `delivered_rev` 等列，红在「column does not exist」。整套重放
    // 迁移要 `uuid-ossp` 扩展与 `schema_migrations` 的属主，而这一套用例的 schema 里
    // 两样都没有——所以列清单在这里显式写全，并与真表逐列对齐。
    sqlx::raw_sql(
        "CREATE TABLE change_ledger (
            kind VARCHAR NOT NULL,
            scope VARCHAR NOT NULL,
            literal VARCHAR NOT NULL,
            state VARCHAR NOT NULL,
            title TEXT,
            assertion TEXT,
            first_seen_at TIMESTAMPTZ NOT NULL,
            measured_at TIMESTAMPTZ,
            landed_at TIMESTAMPTZ,
            measured_rev VARCHAR,
            retire_reason VARCHAR,
            retired_at TIMESTAMPTZ,
            unsettled_reason VARCHAR,
            first_seen_rev VARCHAR,
            delivered_rev VARCHAR,
            parent_observation TEXT,
            blocked_reason VARCHAR,
            unblock_condition TEXT,
            blocked_since TIMESTAMPTZ,
            priority_rank SMALLINT,
            block TEXT,
            as_of_seq BIGINT,
            task_id VARCHAR(191),
            PRIMARY KEY (kind, scope, literal)
        );
        CREATE UNIQUE INDEX idx_change_ledger_task_id
            ON change_ledger(task_id)
            WHERE task_id IS NOT NULL;
        CREATE TABLE change_ledger_sources (
            kind VARCHAR NOT NULL,
            scope VARCHAR NOT NULL,
            literal VARCHAR NOT NULL,
            doc VARCHAR NOT NULL,
            verdict TEXT,
            priority VARCHAR,
            block VARCHAR,
            PRIMARY KEY (kind, scope, literal, doc)
        );",
    )
    .execute(&pool)
    .await
    .expect("the account tables exist");
    // 重建的重数那一步用迁移里的 SQL 函数（069 起一条链，后一条 REPLACE 前一条）：
    // 夹具按同一批迁移建它们，只取函数定义之后的那一段。
    for file in [
        "069_change_ledger_priority_rank.up.sql",
        "070_change_ledger_block.up.sql",
        "077_change_ledger_block_faces.up.sql",
        "078_change_ledger_eval_block.up.sql",
        "087_open_change_ledger_block.up.sql",
    ] {
        let text = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("migrations/postgres")
                .join(file),
        )
        .unwrap_or_else(|e| panic!("读 {file}: {e}"));
        // 只取函数定义那一段（`CREATE OR REPLACE FUNCTION … $$;`）：文件里后面的
        // `ALTER TABLE` 会碰到夹具没有的侧表（`change_ledger_declared` 等）。
        let fstart = text
            .find("CREATE OR REPLACE FUNCTION")
            .unwrap_or_else(|| panic!("{file} 里没有函数"));
        let fend = text[fstart..]
            .find("$$;")
            .map(|at| fstart + at + 3)
            .unwrap_or_else(|| panic!("{file} 的函数没有收尾"));
        sqlx::raw_sql(&text[fstart..fend])
            .execute(&pool)
            .await
            .unwrap_or_else(|e| panic!("apply {file} 的函数: {e}"));
    }

    let write = |i: i32, state: &'static str, at: &'static str| {
        let pool = pool.clone();
        async move {
            let attributes = json!({
                "kind": "source", "change_scope": "crates/x", "literal": "a rule",
                "state": state, "measured_rev": "rev-1",
                "retire_reason": null, "unsettled_reason": null,
                "parent_observation": null,
            })
            .to_string();
            sqlx::query(
                "INSERT INTO cogneva_event (event_id, at, kind, step, payload_version, agent_id, \
                    idempotency_key, writer, attributes) \
                 VALUES ($1, $5::timestamptz, 'change_judged', 'judged', 1, \
                         'change-ledger', $3, 'probe', $4)",
            )
            .bind(format!("J{i:0>25}"))
            .bind("source|crates/x|a rule")
            .bind(format!("judged-{i}"))
            .bind(attributes)
            .bind(at)
            .execute(&pool)
            .await
            .expect("the judgement is written");
        }
    };

    write(0, "pending", "2026-11-24T01:00:00Z").await;
    write(1, "landed", "2026-11-24T02:00:00Z").await;
    let written = cog_storage::rebuild_change_ledger(&pool)
        .await
        .expect("the stream rebuilds the account");
    assert_eq!(written, 1, "一个身份一行");
    let state: (String,) = sqlx::query_as(
        "SELECT state FROM change_ledger WHERE kind = 'source' AND scope = 'crates/x' AND literal = 'a rule'",
    )
    .fetch_one(&pool)
    .await
    .expect("the row reads back");
    assert_eq!(state.0, "landed", "取的是最后一条判词");
}
