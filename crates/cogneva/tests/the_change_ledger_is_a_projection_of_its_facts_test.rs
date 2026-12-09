//! 「变更账是它的事实的一份投影」这句话的判据：把账上由事实决定的那一半从流折一遍，
//! 与表逐格比，一份分歧都不该有。
//!
//! 账是两半拼起来的：**声明**（title／assertion／first_seen_rev 与每条引用，正本是
//! git 规格的摄入）与**事实**（状态、测量 rev、三个原因、交付）。折叠只产得出事实
//! 那一半，所以判据也只问那一半——把声明格拿来比，是在问流一个它从来不做答的问题
//! （实测 2026-12-09：29,989 格分歧里约 16,500 格是这一类）。
//!
//! 折与比各只有一处实现：读库的那一半把表读成同一个形状，比较的那一半是纯函数。
//! 分歧必须逐格点名（哪条身份、哪一格、表里什么、流上什么），并且分开「那一侧没有
//! 这一格」与「那一侧说的是空」。

use std::collections::BTreeMap;

use cog_storage::{diff_change_accounts, FoldedChangeAccount, FoldedCitation};

/// 流折出来的那一半：只有事实格，声明格一律没有。
fn fact(state: &str) -> FoldedChangeAccount {
    FoldedChangeAccount {
        state: state.into(),
        measured_rev: Some("rev-2".into()),
        parent_observation: Some("satisfied".into()),
        delivered_rev: Some("rev-3".into()),
        ..Default::default()
    }
}

/// 账本上的一行：事实格加上声明格（声明来自 git 规格的摄入，不在流上）。
fn ledger_row(state: &str) -> FoldedChangeAccount {
    let mut row = fact(state);
    row.title = Some("一条规则".into());
    row.assertion = Some("函数 f 不再返回 None".into());
    row.first_seen_rev = Some("rev-1".into());
    row.sources.insert(
        "specs/a.md".to_string(),
        FoldedCitation {
            verdict: Some("must".into()),
            priority: "P1".into(),
            block: "none".into(),
        },
    );
    row
}

fn identity() -> String {
    "source|crates/x|a rule".to_string()
}

#[test]
fn an_account_folded_twice_shows_no_divergence() {
    let identity = identity();
    let table = BTreeMap::from([(identity.clone(), ledger_row("landed"))]);
    let stream = BTreeMap::from([(identity, fact("landed"))]);
    assert!(diff_change_accounts(&table, &stream).is_empty());
}

#[test]
fn a_divergence_names_the_cell_and_both_sides() {
    let identity = identity();
    let table = BTreeMap::from([(identity.clone(), ledger_row("pending"))]);
    let stream = BTreeMap::from([(identity.clone(), fact("landed"))]);
    let divergences = diff_change_accounts(&table, &stream);
    assert_eq!(divergences.len(), 1, "{divergences:?}");
    let divergence = &divergences[0];
    assert_eq!(divergence.identity, identity);
    assert_eq!(divergence.column, "state");
    assert_eq!(divergence.table.as_deref(), Some("pending"));
    assert_eq!(divergence.stream.as_deref(), Some("landed"));
}

/// 声明格只存在于表那一侧；它们不是流能回答的问题，差多少格都不算分歧。
#[test]
fn a_declaration_is_not_a_fact_the_stream_owes() {
    let identity = identity();
    let mut table_row = ledger_row("landed");
    table_row.title = Some("换了一个标题".into());
    table_row.assertion = None;
    table_row.first_seen_rev = Some("rev-0".into());
    table_row.sources.clear();
    let table = BTreeMap::from([(identity.clone(), table_row)]);
    let stream = BTreeMap::from([(identity, fact("landed"))]);
    assert!(
        diff_change_accounts(&table, &stream).is_empty(),
        "把声明格当成分歧：判的是流从来没有的那一半"
    );
}

/// 声明先到、测量后到：一条还没有测量的 intake 行在流里本来就没有事实，不是分歧；
/// 但一条自称 `landed` 的行必须有事实，缺了是投影丢了事实。
#[test]
fn an_intake_row_is_not_a_divergence_but_a_landed_row_without_a_fact_is() {
    let identity = identity();
    let mut intake = FoldedChangeAccount {
        state: "pending".into(),
        ..Default::default()
    };
    intake.title = Some("一条刚声明的规则".into());
    let table = BTreeMap::from([(identity.clone(), intake.clone())]);
    assert!(
        diff_change_accounts(&table, &BTreeMap::new()).is_empty(),
        "还没有测量过的声明被当成分歧"
    );

    let landed = BTreeMap::from([(identity.clone(), ledger_row("landed"))]);
    let divergences = diff_change_accounts(&landed, &BTreeMap::new());
    assert_eq!(divergences.len(), 1, "{divergences:?}");
    assert_eq!(divergences[0].column, "<row>");
    assert_eq!(divergences[0].table.as_deref(), Some("present"));
    assert_eq!(
        divergences[0].stream, None,
        "「流上没有这一行」不是「流上说它是空的」"
    );
}

#[test]
fn a_row_missing_on_the_table_side_says_which_side_it_is_missing_from() {
    let identity = identity();
    let table = BTreeMap::new();
    let stream = BTreeMap::from([(identity, fact("landed"))]);
    let divergences = diff_change_accounts(&table, &stream);
    assert_eq!(divergences.len(), 1, "{divergences:?}");
    assert_eq!(divergences[0].column, "<row>");
    assert_eq!(divergences[0].stream.as_deref(), Some("present"));
}

/// 读数面确实存在，两条路径都经过同一处比对。
#[test]
fn the_parity_reading_is_reachable_and_shares_one_comparison() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root");
    let cli = std::fs::read_to_string(root.join("crates/cogneva/src/cli.rs")).expect("cli.rs");
    assert!(
        cli.contains("change-ledger-parity"),
        "没有这个子命令：逐格比对的读数没有人读得到"
    );
    let store = std::fs::read_to_string(
        root.join("crates/cog-storage/src/postgres/change_ledger_store.rs"),
    )
    .expect("change_ledger_store.rs");
    assert!(
        store.contains("pub fn diff_change_accounts"),
        "比较不是一处纯函数：判据离不开库"
    );
    assert!(
        store.contains("fold_change_account(pool).await?"),
        "比对没有用那一份唯一的折叠：两份口径相等的时机只有它们刚好都没改过"
    );
}
