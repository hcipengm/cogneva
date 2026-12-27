//! 唯一事实源门：LLM 调用事实只落 `cogneva_event` 的 `llm_call`，正文复用既有
//! 正文载体（大对象）并用指针写进载荷；旧留底/用量表、第二张正文表与对话日志
//! 表都不在生产代码里；PGE 阶段位置写在 llm_call 自身的 stage 标记上，多调用采纳
//! 或 harvest 时由 pge_stage 事实记选中 call_id 与正文指针；Generator 只有一个载体。

use crate::common::routes::repo_root;
use crate::common::rust_production::{production_text, production_texts};

#[test]
fn the_only_llm_fact_is_llm_call_on_the_event_stream() {
    let root = repo_root();
    let texts = production_texts(&root);
    let mut event_inserters = Vec::new();
    for (path, full) in &texts {
        let text = production_text(full);
        let name = path.to_string_lossy();
        for table in [
            "gateway_llm_usage",
            "gateway_llm_exchange",
            "llm_call_body",
            "cog_attempt_journal",
        ] {
            for statement in [
                format!("INSERT INTO {table}"),
                format!("FROM {table}"),
                format!("INTO {table}"),
                format!("ALTER TABLE {table}"),
                format!("CREATE TABLE IF NOT EXISTS {table}"),
                format!("DELETE FROM {table}"),
            ] {
                assert!(
                    !text.contains(statement.as_str()),
                    "{name} still contains legacy table SQL `{statement}`"
                );
            }
        }
        assert!(
            !text.contains("LlmCallSink") && !text.contains("LlmCallRecord"),
            "{name} still carries the retired body-table abstractions"
        );
        assert!(
            !text.contains("AttemptJournal") && !text.contains("attempt_journal"),
            "{name} still references the retired attempt journal"
        );
        if text.contains("INSERT INTO cogneva_event") {
            event_inserters.push(name.to_string());
        }
    }
    assert_eq!(
        event_inserters.len(),
        1,
        "cogneva_event must have exactly one production writer, found: {event_inserters:?}"
    );
    assert!(
        event_inserters[0].ends_with("cog-storage/src/postgres/event_log.rs"),
        "unexpected event writer: {}",
        event_inserters[0]
    );

    // PGE 阶段不再有索引表/副本表：阶段位置写在 llm_call 的 stage 标记上，
    // harvest 正文由事件流里的 tool_call 事实指向既有正文载体。
    for (path, full) in &texts {
        let text = production_text(full);
        let name = path.to_string_lossy();
        for table in ["pge_stage_call", "pge_stage_product"] {
            for statement in [
                format!("CREATE TABLE IF NOT EXISTS {table}"),
                format!("INSERT INTO {table}"),
                format!("FROM {table}"),
            ] {
                assert!(
                    !text.contains(statement.as_str()),
                    "{name} still has stage index table SQL `{statement}`"
                );
            }
        }
        assert!(
            !text.contains("PgeStageStore") && !text.contains("PgeStageCall"),
            "{name} still references the deleted PGE stage index"
        );
    }

    // 续跑按 llm_call 的 stage 标记现查现算，不读第二份解析副本；harvest 正文从
    // 事件流里的 tool_call 事实取指针。
    let pipeline =
        std::fs::read_to_string(root.join("crates/cog-collaboration/src/squad/pge/pipeline.rs"))
            .expect("pipeline.rs");
    assert!(pipeline.contains("role_result_from_call"));
    assert!(pipeline.contains("llm_call_for_stage"));
    assert!(pipeline.contains("record_stage_adoption"));
    assert!(pipeline.contains("pge_stage_fact"));
    assert!(pipeline.contains("PgeStageFact"));
    assert!(!pipeline.contains("PGE_HARVEST_TOOL"));
    assert!(!pipeline.contains("row.product"));
    let event_log =
        std::fs::read_to_string(root.join("crates/cog-storage/src/postgres/event_log.rs"))
            .expect("event_log.rs");
    assert!(event_log.contains("llm_call_for_stage"));
    assert!(event_log.contains("pge_stage_fact"));

    // GeneratorOutput 只有一个载体 content。
    let types =
        std::fs::read_to_string(root.join("crates/cog-collaboration/src/squad/pge/types.rs"))
            .expect("pge types.rs");
    let start = types
        .find("pub struct GeneratorOutput")
        .expect("GeneratorOutput exists");
    let end = types[start..].find('}').expect("struct ends") + start;
    let body = &types[start..end];
    assert!(
        body.contains("pub content:"),
        "generator output lost its content carrier"
    );
    assert!(
        !body.contains("artifacts"),
        "GeneratorOutput must keep exactly one output carrier (no artifacts): {body}"
    );

    // 正文不进事件 attributes：载荷的键里没有 request_body / response_body。
    let event_fact =
        std::fs::read_to_string(root.join("crates/cog-core/src/contract/llm_call_event.rs"))
            .expect("llm_call_event.rs");
    let attrs = event_fact
        .split("pub fn attributes")
        .nth(1)
        .and_then(|rest| rest.split("impl LlmCall").next())
        .expect("attributes() body");
    assert!(
        !attrs.contains("\"request_body\"") && !attrs.contains("\"response_body\""),
        "事件 attributes 里又放了正文：窗口聚合会顺带读出整段提示与答复"
    );
    assert!(attrs.contains("\"request_body_oid\""));
    assert!(attrs.contains("\"response_body_oid\""));
}
