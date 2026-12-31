//! 验过的包写进账，账能把它逐条读回来；包里有一条没落账，那一端点名它。
//!
//! 投放流程把签名包放进对象存储，平台启动时验签、解包、把每一条写成声明行，再读
//! 回一次。前两步各自成功不等于第三件事成立：`declare` 返回移动了几行，那是一个
//! 计数；「包里点名的每一条都能在账上按 slug 读到」是另一问，缺的那几条只有读回
//! 才说得出来。
//!
//! 这里的用例走装载器的同一条路：`readings_from_bundle`（包 → 声明行）→
//! `declare`（写账）→ `slugs`（读回）→ `missing_from_bundle`（点名缺的）。
//!
//! 默认忽略，需要 `COGNEVA_TEST_DATABASE_URL` 指向一次性的库。

use cog_core::PrincipleLedgerStore;
use cogneva::principle_bundle::{BundledPrinciple, PrincipleBundle};
use cogneva::principle_corpus::{missing_from_bundle, readings_from_bundle};

use cog_test_support::{database_url, drop_schema, own_schema, schema_pool};

/// 装载器写的那本账是哪几条迁移建出来的：031 建表，032/048/073 补上写入语句读的三列，
/// 171 补上包携带的主题列。
///
/// 不把整套产品迁移打进来：装载这一步只碰 `principle_ledger` 与 `principle_refusals`，
/// 而整套有一百多条、几十张与账无关的表。本地一次实跑证明过这个代价：整套在空 schema
/// 上走了十几分钟才到第 25 条，整份用例的失败面反而变成了「今天的 IO 有多慢」。
/// 这里选「装载器读写的闭包」，并在 `declare` 真的长出新表时由这条用例以
/// `relation ... does not exist` 红——那正是需要更新这一行的时候。
async fn apply_ledger_migrations(pool: &sqlx::PgPool) {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../cog-storage/migrations/postgres");
    for file in [
        "031_principle_ledger.up.sql",
        "032_principle_check_kind.up.sql",
        "048_principle_where_red.up.sql",
        "073_principle_priority.up.sql",
        "171_principles_themes.up.sql",
        "173_principles_scope_fields.up.sql",
    ] {
        let path = dir.join(file);
        let sql =
            std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        sqlx::raw_sql(&sql)
            .execute(pool)
            .await
            .unwrap_or_else(|e| panic!("apply {file}: {e}"));
    }
}

fn principle(slug: &str) -> BundledPrinciple {
    BundledPrinciple {
        slug: slug.to_string(),
        source: "list-principles.sh".to_string(),
        lead: "l".to_string(),
        carrier_path: format!("memory/{slug}.md"),
        carrier_sha256: "0".repeat(64),
        host_gate: None,
        where_red: Some("crates/cogneva/tests/x_test.rs".to_string()),
        check_kind: Some("tree".to_string()),
        priority: None,
        themes: vec![],
        applies_to_paths: Vec::new(),
        cross_cutting: false,
        body: "b".to_string(),
    }
}

fn make_bundle(slugs: &[&str]) -> PrincipleBundle {
    PrincipleBundle {
        version: 1,
        built_at: "2026-12-08T00:00:00Z".to_string(),
        principles: slugs.iter().map(|slug| principle(slug)).collect(),
    }
}

#[tokio::test]
#[ignore = "needs COGNEVA_TEST_DATABASE_URL"]
async fn every_principle_in_the_bundle_is_readable_from_the_account() {
    let url = database_url();
    let schema = own_schema(&url, "bundle_declare").await;
    let pool = schema_pool(&url, &schema).await;
    apply_ledger_migrations(&pool).await;

    let run = format!(
        "{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
    );
    let first = format!("bundle-declare-a-{run}");
    let second = format!("bundle-declare-b-{run}");
    let bundle = make_bundle(&[&first, &second]);
    let readings = readings_from_bundle(&bundle);
    assert_eq!(readings.len(), 2);

    let store = cog_storage::PostgresPrincipleLedgerStore::new(pool.clone());
    store
        .declare(&readings)
        .await
        .expect("the declarations land");

    let present = store.slugs().await.expect("the account reads back");
    let missing = missing_from_bundle(&bundle, &present);
    assert!(missing.is_empty(), "missing after declare: {missing:?}");

    // 一条没落账的包：读回必须点名那一条，且只点它。没有这一格，「读回」与
    // 「把包原样再说一遍」在断言上同形。
    let absent = format!("bundle-declare-absent-{run}");
    let bigger = make_bundle(&[&first, &second, &absent]);
    let missing = missing_from_bundle(&bigger, &present);
    assert_eq!(missing, vec![absent]);

    // 这一跑自己的 schema 不留：库是共享的，「跑完留下一个 bundle_declare_*」没有
    // 任何读者，只会在下一次普查里被当成别人的东西。
    drop_schema(&url, &schema).await;
}
