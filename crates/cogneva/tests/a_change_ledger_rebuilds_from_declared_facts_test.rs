//! 声明是**文档**，不是发生：一行变更账的 title／assertion／doc 来自 git 规格的
//! 摄入，写进表，不进事件流。旧词 `change_declared` 留在历史行里，只读、不在闭集。
//!
//! 这几条钉住「声明不再被写成事实」：闭集里没有它、载荷清单没有它、写路径不再
//! append 它、重建也不读它；声明列由摄入直接写行。

use cog_core::contract::event_payload::payload_fields_for;

#[test]
fn the_declaration_is_a_retired_word_not_a_writable_kind() {
    assert!(
        !cog_core::KINDS.contains(&"change_declared"),
        "change_declared 还在闭集里：它会继续被写成事实"
    );
    assert!(
        cog_core::LEGACY_KINDS.contains(&"change_declared"),
        "旧词没有登记成只读：历史行按族读不回来"
    );
    assert_eq!(
        cog_core::aggregate_of("change_declared"),
        "change",
        "旧词仍属于 change 这一族"
    );
    assert!(
        payload_fields_for("change_declared", "declared", 1).is_none(),
        "旧词不该再有一份载荷清单：读侧按文档摄入读声明"
    );
}

/// 写与折两头都按新模型：声明不进流，摄入直接写行；重建只折发生过的判词与交付。
#[test]
fn the_writer_no_longer_lands_a_declaration_fact() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root");
    let store = std::fs::read_to_string(
        root.join("crates/cog-storage/src/postgres/change_ledger_store.rs"),
    )
    .expect("change_ledger_store.rs");
    assert!(
        !store.contains("append_declared"),
        "reading 的写路径还在落声明事实"
    );
    assert!(
        !store.contains("kind = 'change_declared'"),
        "重建还在读声明事实：说明声明仍被当成发生"
    );
    assert!(
        store.contains("INSERT INTO change_ledger_sources"),
        "声明行的引用没有写回去：那一行读作「没人说过它该怎么做」"
    );
    assert!(
        store.contains("RECOUNT_SQL") && store.matches("RECOUNT_SQL").count() >= 3,
        "写回引用之后没有重算两列排序值：先档后块取批次的顺序读的是旧值"
    );
}
