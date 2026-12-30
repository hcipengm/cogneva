//! Which recorded principles stand a gate on the file I am about to change.
//!
//! The question the generator asks before it writes: this project has thousands
//! of rules, and the only ones it can be told about with a straight face are the
//! ones the account says go red somewhere — `platform_gate` and `where_red` are
//! where a reading records that place. A row with neither recorded answers no
//! question about any path, and this case holds that it is not returned: putting
//! it in front of a writer would claim it governs the file, and for most of the
//! account that claim would be invented.
//!
//! ```text
//! COGNEVA_TEST_DATABASE_URL=postgres://user:pw@127.0.0.1:5432/throwaway \
//!   cargo test -p cog-storage --test principle_gating_paths -- --ignored
//! ```
//!
//! The throwaway database starts empty, so the migrations are applied first, and
//! every row carries a per-run marker in its slug and is deleted at the end.

mod common;

use sqlx::{Connection, PgPool};

use cog_core::{PrincipleCheckKind, PrincipleLedgerStore, PrincipleReading};
use cog_storage::PostgresPrincipleLedgerStore;

use cog_test_support::database_url;

/// Hold one case at a time against the shared account.
///
/// The marker each case owns scopes what a *cleanup* deletes, so the rows
/// themselves cannot collide. What the marker does not scope is the read a case
/// does between its own writes: two cases writing and reading the same table at
/// once make a failure that belongs to one of them read as "no principle names
/// this path" for the other. The seat keeps the cases sequential; closing the
/// connection releases it, including when a case panics. The empty-question case
/// neither declares nor reads, so it takes nothing.
async fn fold_seat() -> sqlx::PgConnection {
    let url = database_url();
    let mut conn = sqlx::PgConnection::connect(&url)
        .await
        .expect("connect to take the fold seat");
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(97_102_i64)
        .execute(&mut conn)
        .await
        .expect("take the fold seat");
    conn
}

/// The cases in this file run side by side against one database, so the marker
/// each of them owns is scoped to the case as well as to the run: a cleanup
/// that matched the whole probe prefix would delete the rows another case had
/// just filed, and the assertion that follows would be about the wipe rather
/// than about the read. The scope also keeps a crashed run's leftovers
/// removable -- the per-run half is random, the per-case half is not.
async fn store(scope: &str) -> (PostgresPrincipleLedgerStore, PgPool, String) {
    let url = database_url();
    common::migrate_once(&url, 97_101).await;
    let pool = PgPool::connect(&url)
        .await
        .expect("connect to the database");
    let store = PostgresPrincipleLedgerStore::new(pool.clone());
    let prefix = format!("probe-gating-paths:{scope}:");
    let marker = format!("{prefix}{}", uuid::Uuid::new_v4());
    for table in ["principle_ledger"] {
        sqlx::query(&format!("DELETE FROM {table} WHERE slug LIKE $1"))
            .bind(format!("{prefix}%"))
            .execute(&pool)
            .await
            .unwrap_or_else(|e| panic!("clear leftover rows in {table}: {e}"));
    }
    (store, pool, marker)
}

/// File one principle whose reading records where it goes red.
async fn file(store: &PostgresPrincipleLedgerStore, slug: &str, where_red: Option<&str>) {
    let reading = PrincipleReading {
        slug: slug.to_string(),
        themes: Vec::new(),
        applies_to_paths: Vec::new(),
        cross_cutting: false,
        source: "host".to_string(),
        lead: Some("一条这次要改的文件上站着门的原则".into()),
        body: None,
        carrier_path: Some("memory/probe-gating-paths.md".into()),
        carrier_sha256: None,
        host_gate: None,
        where_red: where_red.map(str::to_string),
        check_kind: Some(PrincipleCheckKind::Tree),
        priority: None,
    };
    store
        .declare(&[reading])
        .await
        .expect("write the reading into the account");
}

#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn a_principle_whose_gate_names_the_path_is_the_answer() {
    let _seat = fold_seat().await;
    let (store, pool, marker) = store("gate-on-the-path").await;

    // 一条原则记下的门几乎总是 `crates/X/tests/` 里那个契约测试，而任务点名的是
    // `crates/X/src/` 里要改的文件。两级路径逐字不同，唯一的公共前缀是 crate 根，
    // 这一段就是这件事的两半：只拿文件路径去问，问不出这条原则；把 crate 根也问上，
    // 才问得出。两半都断言，是因为只写后一半的话，把匹配换成「凡同 crate 即算」也照样
    // 绿——那样账里任何一条同 crate 的原则都会被说成管着这个文件。
    file(
        &store,
        &format!("{marker}/on-the-path"),
        Some("crates/cog-gateway/tests/progress_tells_a_named_owner_from_a_present_one.rs"),
    )
    .await;
    file(&store, &format!("{marker}/nowhere-in-particular"), None).await;

    let file_only = store
        .gating_paths(&["crates/cog-gateway/src/progress.rs".to_string()], 10)
        .await
        .expect("read the account");
    let file_only: Vec<&str> = file_only.iter().map(|r| r.slug.as_str()).collect();
    assert!(
        !file_only.contains(&format!("{marker}/on-the-path").as_str()),
        "只按文件路径就问出了门记在别的文件上的原则：那已经不是「门里写着这条路径」，\
         而是猜的：{file_only:?}"
    );

    let rows = store
        .gating_paths(
            &[
                "crates/cog-gateway/src/progress.rs".to_string(),
                "crates/cog-gateway".to_string(),
            ],
            10,
        )
        .await
        .expect("read the account");

    let slugs: Vec<&str> = rows.iter().map(|r| r.slug.as_str()).collect();
    assert!(
        slugs.contains(&format!("{marker}/on-the-path").as_str()),
        "这条路上站着门，把 crate 根也问上了，账里那条原则却没被取出来：{slugs:?}"
    );
    assert!(
        !slugs.contains(&format!("{marker}/nowhere-in-particular").as_str()),
        "没有记录门在哪里的原则被当成了这条路径的答案：它管不管这条路，账里没有任何\
         一句话说过"
    );

    for table in ["principle_ledger"] {
        sqlx::query(&format!("DELETE FROM {table} WHERE slug LIKE $1"))
            .bind(format!("{marker}%"))
            .execute(&pool)
            .await
            .expect("clean up");
    }
}

#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn the_answer_is_ordered_and_bounded() {
    let _seat = fold_seat().await;
    let (store, pool, marker) = store("answer-ordered-and-bounded").await;

    // 三条都站在同一个文件上，写进来的顺序与 slug 的顺序相反：取出来若是写入
    // 顺序，两轮同一件任务就会把同一批原则排成两个顺序，缓存前缀每一轮作废。
    for tail in ["c", "a", "b"] {
        file(
            &store,
            &format!("{marker}/{tail}"),
            Some("crates/cog-store/src/lib.rs"),
        )
        .await;
    }

    let rows = store
        .gating_paths(&["crates/cog-store/src/lib.rs".to_string()], 2)
        .await
        .expect("read the account");
    let mine: Vec<&str> = rows
        .iter()
        .map(|r| r.slug.as_str())
        .filter(|s| s.starts_with(&marker))
        .collect();
    assert_eq!(
        mine,
        vec![
            format!("{marker}/a").as_str(),
            format!("{marker}/b").as_str()
        ],
        "取出来的既不是按 slug 排的，也没有守住条数上限"
    );

    for table in ["principle_ledger"] {
        sqlx::query(&format!("DELETE FROM {table} WHERE slug LIKE $1"))
            .bind(format!("{marker}%"))
            .execute(&pool)
            .await
            .expect("clean up");
    }
}

#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn the_gate_on_the_file_outranks_the_gate_on_its_crate() {
    let _seat = fold_seat().await;
    let (store, pool, marker) = store("file-outranks-crate").await;

    // 两条只记在 crate 的契约测试上（crate 根命中一层），一条记在这次真要改的
    // 文件上（文件与 crate 根各命中一层）。上限只留一条时，留下的必须是后者：
    // 调用方问的两种路径里，只有它对这一条是「门就写在这个文件上」。
    // slug 顺序是特意反着设的——按字母排会留下 `a-crate-only`，与它管不管这个
    // 文件毫无关系。
    file(
        &store,
        &format!("{marker}/a-crate-only"),
        Some("crates/cog-gateway/tests/some_contract_test.rs"),
    )
    .await;
    file(
        &store,
        &format!("{marker}/b-crate-only"),
        Some("crates/cog-gateway/tests/another_contract_test.rs"),
    )
    .await;
    file(
        &store,
        &format!("{marker}/c-this-file"),
        Some("crates/cog-gateway/src/progress.rs"),
    )
    .await;

    let rows = store
        .gating_paths(
            &[
                "crates/cog-gateway/src/progress.rs".to_string(),
                "crates/cog-gateway".to_string(),
            ],
            1,
        )
        .await
        .expect("read the account");

    let mine: Vec<&str> = rows
        .iter()
        .map(|r| r.slug.as_str())
        .filter(|s| s.starts_with(&marker))
        .collect();
    assert_eq!(
        mine,
        vec![format!("{marker}/c-this-file").as_str()],
        "只留一条时留下的不是门写在这个文件上的那条：撞上上限被丢掉的，恰好是该被\
         先说出来的那一类"
    );

    for table in ["principle_ledger"] {
        sqlx::query(&format!("DELETE FROM {table} WHERE slug LIKE $1"))
            .bind(format!("{marker}%"))
            .execute(&pool)
            .await
            .expect("clean up");
    }
}

#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn nothing_to_ask_about_is_not_a_reason_to_scan() {
    let (store, _pool, _marker) = store("empty-question").await;
    let rows = store
        .gating_paths(&[], 10)
        .await
        .expect("an empty question is answered without touching the table");
    assert!(rows.is_empty());
}

/// Selection follows the principle's declared fields only: a prose gate path is
/// not a declaration that this task is in scope. The live ledger's old rows
/// carry `platform_gate`/`where_red` prose and empty structured fields; treating
/// those prose paths as selectors injected hundreds of principles into one
/// planner call. `select_principles` must ignore them, while
/// `applies_to_paths`/`themes`/`cross_cutting` still select as declared.
#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn selection_ignores_prose_gate_paths_and_honours_declared_fields() {
    let _seat = fold_seat().await;
    let (store, pool, marker) = store("selection-declared-fields").await;
    let reading = |slug: String,
                   applies: Vec<String>,
                   themes: Vec<String>,
                   cross: bool,
                   gate: Option<&str>| PrincipleReading {
        slug,
        themes,
        applies_to_paths: applies,
        cross_cutting: cross,
        source: "host".to_string(),
        lead: Some("selection probe".into()),
        body: None,
        carrier_path: Some("memory/probe-selection.md".into()),
        carrier_sha256: None,
        host_gate: gate.map(str::to_string),
        where_red: gate.map(str::to_string),
        check_kind: Some(PrincipleCheckKind::Tree),
        priority: None,
    };
    let prose_only = format!("{marker}/prose-only");
    let declared = format!("{marker}/declared");
    let themed = format!("{marker}/themed");
    let cross = format!("{marker}/cross");
    store
        .declare(&[
            reading(
                prose_only.clone(),
                vec![],
                vec![],
                false,
                Some("crates/cog-gateway/tests/a_test.rs"),
            ),
            reading(
                declared.clone(),
                vec!["crates/cog-gateway/src/*.rs".into()],
                vec![],
                false,
                None,
            ),
            reading(themed.clone(), vec![], vec!["flow".into()], false, None),
            reading(cross.clone(), vec![], vec![], true, None),
        ])
        .await
        .expect("write probe principles");

    let selected: Vec<String> = store
        .select_principles(
            &["crates/cog-gateway/src/progress.rs".into()],
            &["flow".into()],
            true,
            50,
        )
        .await
        .expect("select")
        .into_iter()
        .map(|row| row.slug)
        .filter(|slug| slug.starts_with(&marker))
        .collect();
    assert!(selected.contains(&declared), "{selected:?}");
    assert!(selected.contains(&themed), "{selected:?}");
    assert!(selected.contains(&cross), "{selected:?}");
    assert!(
        !selected.contains(&prose_only),
        "a principle whose prose names the path but declares no scope was selected: {selected:?}"
    );

    sqlx::query("DELETE FROM principle_ledger WHERE slug LIKE $1")
        .bind(format!("{marker}%"))
        .execute(&pool)
        .await
        .expect("clean up");
}
