//! The two migrations that make the change account readable off the stream, against
//! a live PostgreSQL.
//!
//! - The identity's middle cell was spelled `scope` in facts written before the
//!   rename, and the generated column only read `change_scope`: those facts folded
//!   under an empty middle cell, and a re-fold would have written thousands of
//!   phantom rows beside the real ones. The migration teaches the one decoding
//!   point the old spelling; the fact bytes stay as they were (the stream is
//!   append-only and archives are byte copies).
//! - The account held readings the stream could not reproduce (a lazily filled
//!   parent observation, a delivery recorded before its fact kind was wired): a
//!   re-fold would erase them. The import writes them as facts, keyed so a second
//!   run writes nothing.
//!
//! Ignored by default; needs `COGNEVA_TEST_DATABASE_URL`. The case owns a schema of
//! its own and drops it, so the shared stream is never touched.

mod common;

use sqlx::PgPool;

/// A schema carrying the event stream and the account's columns, dropped when the
/// case ends.
struct Scratch {
    pool: PgPool,
    schema: String,
}

const EVENT_STREAM: &[&str] = &[
    "117_event_stream.up.sql",
    "119_event_payload_is_json.up.sql",
    "124_event_payload_query_columns.up.sql",
    "128_event_round_batch_is_text.up.sql",
    "129_event_envelope_position.up.sql",
    "130_event_session_id.up.sql",
    "143_event_attribute_columns.up.sql",
    "150_envelope_terminal_shape.up.sql",
    "151_event_stream_partitioned.up.sql",
    "153_event_batch_id_column.up.sql",
    "154_change_scope_reads_its_old_spelling.up.sql",
];

/// The account's columns these two migrations read and write. Every file here is a
/// real migration, not a hand-built table: a fixture that invents the shape proves
/// only that the test agrees with itself.
const ACCOUNT: &[&str] = &[
    "028_change_ledger.up.sql",
    "029_change_ledger_declared.up.sql",
    "030_change_ledger_measured_rev.up.sql",
    "038_change_ledger_retired.up.sql",
    "039_change_ledger_unsettled_reason.up.sql",
    "040_change_ledger_first_seen_rev.up.sql",
    "058_change_ledger_delivered_rev.up.sql",
    "069_change_ledger_priority_rank.up.sql",
    "070_change_ledger_block.up.sql",
    "075_change_parent_observation.up.sql",
    "114_change_ledger_sources.up.sql",
    "136_change_ledger_as_of_seq.up.sql",
];

impl Scratch {
    async fn new(case: &str) -> Self {
        let url = cog_test_support::database_url();
        let schema =
            cog_test_support::own_schema(&url, &format!("probe_account_stream_{case}")).await;
        let pool = cog_test_support::schema_pool_with(&url, &schema, 2).await;
        let mut files: Vec<&str> = ACCOUNT.to_vec();
        files.extend(EVENT_STREAM.iter().copied());
        common::apply_migration_files(&pool, &files).await;
        Self { pool, schema }
    }

    async fn done(self) {
        cog_test_support::drop_schema(&cog_test_support::database_url(), &self.schema).await;
    }

    async fn seed_event(&self, attributes: &str) {
        sqlx::query(
            "INSERT INTO cogneva_event (event_id, at, kind, step, payload_version, agent_id, \
                idempotency_key, writer, attributes) \
             VALUES ($1, now() - interval '7 day', 'change_judged', 'judged', 1, 'probe', $1, \
                     'probe-writer', $2)",
        )
        .bind(format!("EV{}", uuid::Uuid::new_v4().simple()))
        .bind(attributes)
        .execute(&self.pool)
        .await
        .expect("seed a judged fact");
    }
}

fn old_spelling(observation: Option<&str>) -> String {
    format!(
        "{{\"kind\":\"grep\",\"scope\":\"crates/probe\",\"literal\":\"fn probe\",\
          \"state\":\"landed\",\"measured_rev\":\"rev-1\",\"retire_reason\":null,\
          \"unsettled_reason\":null,\"parent_observation\":{}}}",
        observation
            .map(|value| format!("\"{value}\""))
            .unwrap_or_else(|| "null".into())
    )
}

/// A fact written before the rename folds under the identity the account uses, not
/// under one with an empty middle cell.
#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn a_fact_written_with_the_old_spelling_folds_under_its_real_identity() {
    let scratch = Scratch::new("decode").await;
    scratch.seed_event(&old_spelling(None)).await;

    let scope: Option<String> = sqlx::query_scalar(
        "SELECT change_scope_text FROM cogneva_event WHERE kind='change_judged'",
    )
    .fetch_one(&scratch.pool)
    .await
    .expect("read the generated column");
    assert_eq!(
        scope.as_deref(),
        Some("crates/probe"),
        "旧拼写 `scope` 没有被读成身份的第二格：这一条会折成一条与账面谁也配不上的幽灵行"
    );

    let account = cog_storage::fold_change_account(&scratch.pool)
        .await
        .expect("fold");
    assert_eq!(
        account.keys().collect::<Vec<_>>(),
        vec!["grep|crates/probe|fn probe"],
        "折出来的身份不是账上那一条"
    );
    scratch.done().await;
}

/// A reading the account holds and the stream never carried is written into the
/// stream once, and a second run writes nothing.
#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn the_import_writes_the_missing_reading_once_and_the_fold_reads_it_back() {
    let scratch = Scratch::new("import").await;
    // 账上是 `landed` 并带着现场，流里最后一条判决没有现场——回填只改表、没落事实的形状。
    sqlx::query(
        "INSERT INTO change_ledger \
            (kind, scope, literal, state, measured_at, measured_rev, parent_observation) \
         VALUES ('grep', 'crates/probe', 'fn probe', 'landed', now() - interval '7 day', \
                 'rev-1', 'satisfied')",
    )
    .execute(&scratch.pool)
    .await
    .expect("seed the account row");
    scratch.seed_event(&old_spelling(None)).await;
    // 投递是另一类事实：它的 `rev` 是提交 sha，而 `task_rev` 曾把任何载荷里的 `rev`
    // 直接 cast 成 BIGINT——这一类事实因此一条也写不进去。这一行同时判那格守卫与补写。
    sqlx::query(
        "INSERT INTO change_ledger (kind, scope, literal, state, measured_rev, delivered_rev) \
         VALUES ('grep', 'crates/probe-delivered', 'fn delivered', 'landed', 'rev-1', \
                 'sha-abc123')",
    )
    .execute(&scratch.pool)
    .await
    .expect("seed the delivered row");

    let import = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("migrations/postgres/155_change_account_facts_are_imported.up.sql");
    let sql = std::fs::read_to_string(&import).expect("read the import migration");
    sqlx::raw_sql(&sql)
        .execute(&scratch.pool)
        .await
        .expect("run the import");

    let account = cog_storage::fold_change_account(&scratch.pool)
        .await
        .expect("fold");
    let row = account
        .get("grep|crates/probe|fn probe")
        .expect("the identity is in the fold");
    assert_eq!(
        row.parent_observation.as_deref(),
        Some("satisfied"),
        "账上的现场没有补进流：重折会把它抹成 NULL"
    );
    let delivered = account
        .get("grep|crates/probe-delivered|fn delivered")
        .expect("the delivered identity is in the fold");
    assert_eq!(
        delivered.delivered_rev.as_deref(),
        Some("sha-abc123"),
        "投递事实没有补进流，或折的时候没有读这一类"
    );

    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM cogneva_event")
        .fetch_one(&scratch.pool)
        .await
        .expect("count the facts");
    sqlx::raw_sql(&sql)
        .execute(&scratch.pool)
        .await
        .expect("run the import again");
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM cogneva_event")
        .fetch_one(&scratch.pool)
        .await
        .expect("count the facts again");
    assert_eq!(after, before, "第二遍补出了新事实：补写不是幂等的");

    scratch.done().await;
}

/// 读表时水位要一起读回来：读成 0 的话「增量重折」每一轮都把整本账重折一遍，
/// 而它要带进折叠的种子（水位之前那些格子）也一律当作没有。
#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn the_table_reader_carries_the_watermark_it_read_to() {
    let scratch = Scratch::new("watermark").await;
    sqlx::query(
        "INSERT INTO change_ledger (kind, scope, literal, state, measured_rev, as_of_seq) \
         VALUES ('grep', 'crates/probe', 'fn probe', 'landed', 'rev-1', 41)",
    )
    .execute(&scratch.pool)
    .await
    .expect("seed the account row");

    let table = cog_storage::read_table_account(&scratch.pool)
        .await
        .expect("read the table");
    assert_eq!(
        table["grep|crates/probe|fn probe"].as_of_seq, 41,
        "水位没有随行读回来：增量重折把每一行都当成「还没折过」"
    );
    scratch.done().await;
}
