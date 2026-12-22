//! 五格只从任务图读：没有第二本文件台账可回落，读不到就是读不到。
//!
//! 没有这次改动这几条会红：ledger.rs 重新长出一条文件分支，或绕回另一本账。

#[test]
fn the_ledger_reads_the_task_graph_and_no_second_book() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root");
    let ledger =
        std::fs::read_to_string(root.join("crates/cog-collaboration/src/actors/ledger.rs"))
            .expect("ledger.rs");
    assert!(
        ledger.contains("pub fn declared_task_graph"),
        "任务图工作区解析点不见了"
    );
    assert!(
        ledger.contains("pub async fn load_view"),
        "任务图读面不见了"
    );
    for gone in [
        "resolve_ledger_path",
        "LedgerView::from_text",
        "COGNEVA_TODO_SOURCE",
        "COGNEVA_TODO_LEDGER",
        "parse_md",
    ] {
        assert!(
            !ledger.contains(gone),
            "ledger.rs 仍带第二本文件账的分支 `{gone}`"
        );
    }
    assert!(
        !ledger.contains("FROM change_ledger"),
        "任务五格读面查起了变更账：两边的待办会互相顶替"
    );
    let cells = std::fs::read_to_string(root.join("crates/cog-core/src/contract/task_cells.rs"))
        .expect("task_cells.rs");
    assert!(
        !cells.contains("read_to_string"),
        "批的选择读起了文件：它应当只对传进来的条目做判断"
    );
    let change = std::fs::read_to_string(
        root.join("crates/cog-storage/src/postgres/change_ledger_store.rs"),
    )
    .expect("change_ledger_store.rs");
    assert!(
        !change.contains("COGNEVA_TODO_LEDGER") && !change.contains("todo-ledger"),
        "平台那一侧去读带外台账了：它读的应当是库里的变更账"
    );
}
