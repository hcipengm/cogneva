//! principle: feedback_a_nullable_reading_field_bound_straight_into_a_not_null_column_is_rejected
//!
//! The principle ledger's intake, against a live PostgreSQL.
//!
//! A declaration is written straight into the account: the signed bundle is the
//! only source, so there is no queue between "the platform was told" and "the
//! account has a row". What these tests check is what the upsert decides, which a
//! reading of the account cannot show: which re-declarations move a row.
//!
//! Four failure directions, each invisible from the others:
//!
//! - A reading that says something the stored one did not -- a tier declared
//!   where the first reading could not see the column -- has to move the row, or
//!   the account keeps the older reading for good while the pass reports success.
//! - A reading that says nothing new has to write nothing, and a field it
//!   carries nothing for may not clear what is stored: a full-corpus re-declare
//!   is how a failed bundle load is retried.
//! - A reading that declares no tier has to clear the stored tier: the tier's
//!   `NULL` is the account's word for "nothing is declared here", so a merge that
//!   kept the stored tier would make that word unsayable.
//! - A moved carrier hash has to clear the verdict and its stamp: the drift is
//!   read here now that there is no fold to compare the two hashes in, and a
//!   verdict kept across a text change was measured against text the carrier no
//!   longer holds.
//!
//! None can be settled without a server: which branch of an `ON CONFLICT` runs,
//! and whether `rows_affected` counts a row, are facts about the server.
//!
//! Ignored by default; needs `COGNEVA_TEST_DATABASE_URL` pointing at a throwaway
//! database:
//!
//! ```text
//! COGNEVA_TEST_DATABASE_URL=postgres://user:pw@127.0.0.1:5432/throwaway \
//!   cargo test -p cog-storage --test principle_ledger_intake -- --ignored
//! ```
//!
//! The throwaway database starts empty, so the migrations are applied first, and
//! every row carries a per-run marker in its slug and is deleted at the end.

mod common;

use cog_test_support::database_url;
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;

use cog_core::{
    ChangePriority, PrincipleCheckKind, PrincipleLedgerStore, PrincipleMeasurement,
    PrincipleReading, PrincipleState,
};
use cog_storage::PostgresPrincipleLedgerStore;

async fn store() -> (PostgresPrincipleLedgerStore, PgPool, String) {
    let url = database_url();
    common::migrate_once(&url, 97_002).await;
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await
        .expect("connect to the database");
    let store = PostgresPrincipleLedgerStore::new(pool.clone());
    (
        store,
        pool,
        format!("probe-principle-intake:{}", uuid::Uuid::new_v4()),
    )
}

/// The reading one bundle carries. Everything a later case does not change is
/// filled in, so a field left at `None` in a case reads as "this reading says
/// nothing about it" rather than as an omission.
fn reading(slug: &str) -> PrincipleReading {
    PrincipleReading {
        slug: slug.to_string(),
        themes: Vec::new(),
        applies_to_paths: Vec::new(),
        cross_cutting: false,
        source: "build-principles-bundle.py".to_string(),
        lead: Some("a rule the probe names".into()),
        body: None,
        carrier_path: Some("memory/probe-intake.md".into()),
        carrier_sha256: None,
        host_gate: None,
        where_red: None,
        check_kind: None,
        priority: None,
    }
}

/// 声明直接落账：一行读得回来，返回的是「这一行动过」。
#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn a_declaration_writes_the_account_row_directly() {
    let (store, pool, marker) = store().await;
    let slug = format!("{marker}/direct");
    let mut r = reading(&slug);
    r.check_kind = Some(PrincipleCheckKind::Tree);
    r.host_gate = Some("crates/x/tests/g.rs".into());
    assert_eq!(
        store.declare(&[r]).await.unwrap(),
        1,
        "the first write moves the row"
    );
    let row = store
        .get(&slug)
        .await
        .unwrap()
        .expect("the account holds it");
    assert_eq!(row.check_kind, Some(PrincipleCheckKind::Tree));
    assert_eq!(row.host_gate.as_deref(), Some("crates/x/tests/g.rs"));
    assert_eq!(
        row.priority,
        ChangePriority::Unstated,
        "a row with no declared band says so"
    );
    common::cleanup_ledger(&pool, &marker).await;
}

/// 说什么都没变的第二次声明不写行：重放整本包是一条读不出的重试，不是每次都算一次变化。
#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn a_reading_that_says_nothing_new_writes_no_row() {
    let (store, pool, marker) = store().await;
    let slug = format!("{marker}/same");
    assert_eq!(store.declare(&[reading(&slug)]).await.unwrap(), 1);
    assert_eq!(
        store.declare(&[reading(&slug)]).await.unwrap(),
        0,
        "the same reading again is not a change"
    );
    common::cleanup_ledger(&pool, &marker).await;
}

/// 后来的一读说出了第一读没看见的一格：行跟着走。
#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn a_later_reading_that_declares_a_tier_moves_the_row() {
    let (store, pool, marker) = store().await;
    let slug = format!("{marker}/tier");
    assert_eq!(store.declare(&[reading(&slug)]).await.unwrap(), 1);
    assert_eq!(
        store.get(&slug).await.unwrap().expect("the row").check_kind,
        None
    );
    let mut later = reading(&slug);
    later.check_kind = Some(PrincipleCheckKind::Tree);
    assert_eq!(
        store.declare(&[later]).await.unwrap(),
        1,
        "the tier moves the row"
    );
    assert_eq!(
        store.get(&slug).await.unwrap().expect("the row").check_kind,
        Some(PrincipleCheckKind::Tree)
    );
    common::cleanup_ledger(&pool, &marker).await;
}

/// 不再声明档位的那一读把账上的档位收回：`NULL` 在这里是一个词，不是沉默。
#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn a_reading_that_declares_no_tier_takes_back_the_stored_one() {
    let (store, pool, marker) = store().await;
    let slug = format!("{marker}/withdraw");
    let mut first = reading(&slug);
    first.check_kind = Some(PrincipleCheckKind::Tree);
    store.declare(&[first]).await.unwrap();
    assert_eq!(store.declare(&[reading(&slug)]).await.unwrap(), 1);
    assert_eq!(
        store.get(&slug).await.unwrap().expect("the row").check_kind,
        None
    );
    common::cleanup_ledger(&pool, &marker).await;
}

/// 一读对某一格什么都没说：保留账上那一格，也不因此算一次变化。
#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn a_reading_that_carries_nothing_for_a_field_keeps_the_stored_value() {
    let (store, pool, marker) = store().await;
    let slug = format!("{marker}/silent");
    let mut first = reading(&slug);
    first.host_gate = Some("crates/x/tests/g.rs".into());
    store.declare(&[first]).await.unwrap();
    assert_eq!(
        store.declare(&[reading(&slug)]).await.unwrap(),
        0,
        "silence about a field is not a change to it"
    );
    assert_eq!(
        store
            .get(&slug)
            .await
            .unwrap()
            .expect("the row")
            .host_gate
            .as_deref(),
        Some("crates/x/tests/g.rs")
    );
    common::cleanup_ledger(&pool, &marker).await;
}

/// 承载正文的字节变了：旧的判词与它的戳一起清掉，下一趟重新量。
#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn a_moved_carrier_clears_the_verdict_it_was_measured_against() {
    let (store, pool, marker) = store().await;
    let slug = format!("{marker}/drift");
    let mut first = reading(&slug);
    first.carrier_sha256 = Some("a".repeat(64));
    store.declare(&[first]).await.unwrap();
    store
        .apply_principle_measurement(&PrincipleMeasurement {
            slug: slug.clone(),
            state: PrincipleState::Enforced,
            platform_gate: Some("crates/x/tests/g.rs".into()),
            observation: None,
            measured_rev: Some("rev-one".into()),
        })
        .await
        .unwrap();
    let mut moved = reading(&slug);
    moved.carrier_sha256 = Some("b".repeat(64));
    assert_eq!(store.declare(&[moved]).await.unwrap(), 1);
    let row = store.get(&slug).await.unwrap().expect("the row");
    assert_eq!(
        row.state, None,
        "a verdict measured against the old text is no verdict"
    );
    assert_eq!(row.measured_at, None);
    assert_eq!(row.measured_rev, None);
    common::cleanup_ledger(&pool, &marker).await;
}
