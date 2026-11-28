//! 每个用量读口都要写清「这个数从哪儿来」：流上、行上、还是写口/窗口读数。
//!
//! 停写用量行之前，读者从行切到流是逐口进行的；没有这张表，切换进度不可数，
//! 而「还差谁没切」只能靠人记。

use std::collections::BTreeSet;

use crate::common::routes::repo_root;
use crate::common::rust_production::production_texts;

use cog_core::contract::usage_ledger::USAGE_READER_SOURCES;

#[test]
fn every_async_reader_in_the_usage_contract_is_in_the_census() {
    let root = repo_root();
    let contract =
        std::fs::read_to_string(root.join("crates/cog-core/src/contract/usage_ledger.rs"))
            .expect("the usage contract is in the tree");
    let mut found = BTreeSet::new();
    for line in contract.lines() {
        let line = line.trim_start();
        let Some(rest) = line.strip_prefix("async fn ") else {
            continue;
        };
        let name = rest
            .split(['(', '<'])
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        if !name.is_empty() {
            found.insert(name);
        }
    }
    let listed: BTreeSet<String> = USAGE_READER_SOURCES
        .iter()
        .map(|(name, _)| (*name).to_string())
        .collect();
    let missing: Vec<&String> = found.difference(&listed).collect();
    assert!(
        missing.is_empty(),
        "这些读口没有写「从哪取数」：{missing:?}"
    );
    let stale: Vec<&String> = listed.difference(&found).collect();
    assert!(stale.is_empty(), "普查表点名了不存在的方法：{stale:?}");
}

/// 一个函数体：从 `fn <name>(` 那一行到它的收括号行（缩进四个空格的 `}`）。
///
/// 只取代码行：注释里点一句 `<name>_from_stream` 不是调用，判据长在符号上时，
/// 一个 `_from_stream` 函数的存在就能替一整族读口说话——2026-11-28 复核：
/// 普查表把十几个读口标成 stream，而它们的公开方法体里查的还是 `gateway_llm_usage`
/// （行），`_from_stream` 只是并排放在旁边没人调。判调用点，不判符号。
fn body_of(text: &str, name: &str) -> Option<String> {
    let start = text.find(&format!("fn {name}("))?;
    let rest = &text[start..];
    let mut out = String::new();
    for line in rest.lines() {
        out.push_str(line);
        out.push('\n');
        if line == "    }" {
            break;
        }
    }
    Some(
        out.lines()
            .filter(|line| {
                let t = line.trim_start();
                !t.starts_with("//")
            })
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

#[test]
fn a_stream_reader_has_its_stream_implementation_and_every_source_is_known() {
    let root = repo_root();
    let observability: String = production_texts(&root)
        .into_iter()
        .filter(|(path, _)| {
            path.to_string_lossy()
                .contains("crates/cog-observability/src/")
        })
        .map(|(_, text)| text)
        .collect::<Vec<_>>()
        .join("\n");
    let mut unswitched = Vec::new();
    for (name, source) in USAGE_READER_SOURCES {
        assert!(
            matches!(*source, "stream" | "ledger" | "write" | "window"),
            "{name}: 未知的来源词 {source}"
        );
        if *source != "stream" {
            continue;
        }
        let twin = format!("{name}_from_stream");
        let Some(twin_body) = body_of(&observability, &twin) else {
            unswitched.push(format!("{name}: 标成从流读，却没有 {twin}"));
            continue;
        };
        // 流那一侧可以查 `cogneva_event`，也可以查由它折出来的投影（`task_defined`
        // 就是）；不许查的是行表本身——那样名字叫 stream，读的还是那份要被停写的行。
        assert!(
            !twin_body.contains("gateway_llm_usage") && !twin_body.contains("LEDGER_TABLE"),
            "{twin} 的正文里在查 gateway_llm_usage：名字像流，读的还是行表"
        );
        let Some(body) = body_of(&observability, name) else {
            // 读口可能只住在 trait 契约里（默认实现），这时没有可判的调用点。
            continue;
        };
        if !body.contains(&twin) {
            unswitched.push(format!(
                "{name}: 标成从流读，方法体里却没有调 {twin}（还在读行）"
            ));
        }
    }
    assert!(
        unswitched.is_empty(),
        "这些读口的来源标签与调用点对不上：\n  {}",
        unswitched.join("\n  ")
    );
}
