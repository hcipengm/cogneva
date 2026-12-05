//! 原则声明只有一个落点：签名包装载器验过包之后直接写账（`declare` → 账上的行）。
//! 没有收件台、没有折叠队列——「平台被告知了」与「账上有行」之间不留第二条缝。
//!
//! 这几条钉住那次退役：队列表在代码里不再被读写、迁移把表删掉、trait 上没有
//! 折叠与积压的读数；没有这次改动它们会红。

use std::path::Path;

fn source(root: &Path, relative: &str) -> String {
    std::fs::read_to_string(root.join(relative)).expect(relative)
}

#[test]
fn the_declaration_queue_is_gone_from_the_code_and_the_schema() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root");

    let store = source(
        root,
        "crates/cog-storage/src/postgres/principle_ledger_store.rs",
    );
    assert!(
        !store.contains("principle_ledger_declared"),
        "声明收件台还在被读写：装载器已经直接写账，第二处落点就是第二条真相"
    );
    assert!(
        store.contains("async fn declare") && store.contains("write_reading(&self.pool, reading)"),
        "declare 没有直接写账：声明又被放进了某条队列"
    );

    let shape = source(root, "crates/cog-storage/src/table_shapes.rs");
    assert!(
        !shape.contains("principle_ledger_declared"),
        "表形状普查里还留着收件台的名字：表已经删了，名册还认它"
    );

    let contract = source(root, "crates/cog-core/src/contract/principle_ledger.rs");
    assert!(
        !contract.contains("fn fold_declarations") && !contract.contains("fn pending_declarations"),
        "trait 上还有折叠／积压：读者会以为自己需要等一趟链式折叠"
    );

    let up = source(
        root,
        "crates/cog-storage/migrations/postgres/148_drop_principle_declared_intake.up.sql",
    );
    assert!(
        up.contains("DROP TABLE IF EXISTS principle_ledger_declared"),
        "迁移没有删掉收件台的表"
    );
    let down = source(
        root,
        "crates/cog-storage/migrations/postgres/148_drop_principle_declared_intake.down.sql",
    );
    assert!(
        down.contains("CREATE TABLE IF NOT EXISTS principle_ledger_declared"),
        "回退迁移没有把表建回来：回退一次就丢一条读者能看到的路径"
    );
}

#[test]
fn a_changed_carrier_clears_the_verdict_where_the_declaration_is_written() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root");
    let store = source(
        root,
        "crates/cog-storage/src/postgres/principle_ledger_store.rs",
    );
    // 漂移读数原先由折叠比较两次哈希；折叠没了，清戳必须落在声明这一笔上。
    let record = store
        .split("const RECORD_READING_SQL")
        .nth(1)
        .expect("the account upsert");
    let head: String = record.chars().take(4000).collect();
    assert!(
        head.contains("COALESCE(EXCLUDED.carrier_sha256, principle_ledger.carrier_sha256)")
            && head.contains("THEN NULL ELSE principle_ledger.measured_at END"),
        "承载字节变了没有清掉判词与它的戳：这一行会继续带着对旧正文量出来的结论"
    );
}
