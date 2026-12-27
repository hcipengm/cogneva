//! 代理记账路的属性判据：唯一写入口、答复前同步落盘、写失败不静默。
//!
//! 现在正本只有 `llm_call`（事件 + 正文表），写入口只有网关的 `UsageLanding`
//! 这一条路；旧行表/旧事件回退路径已经删除，这里把「没有第二条写口」钉住。

const SOURCE: &str = include_str!("../src/security_gateway.rs");

fn production() -> &'static str {
    SOURCE
        .split("\n#[cfg(test)]\nmod tests {")
        .next()
        .expect("这个文件没有生产的一半")
}

#[test]
fn nothing_is_lost_silently() {
    let code = production();
    assert!(
        code.contains("LLM_USAGE_LANDING_DROPPED_TOTAL"),
        "写不进去时没有把它记成读数：丢了多少只有日志知道，读的人不知道"
    );
    assert!(
        code.contains("fire_ledger_write_alert("),
        "落账失败没有耐久告警出口"
    );
}

#[test]
fn the_usage_rows_are_neither_deleted_nor_capped() {
    let code = production();
    let upper = code.to_uppercase();
    for forbidden in ["DELETE FROM", "TRUNCATE TABLE"] {
        assert!(
            !upper.contains(forbidden),
            "代理这道门里出现了 `{forbidden}`：调用事实不许被删"
        );
    }
}

#[test]
fn the_only_write_goes_through_the_usage_landing() {
    let code = production();
    assert!(
        code.contains("landing.land(&record)"),
        "网关没有走 UsageLanding 的唯一写入口"
    );
    assert!(
        !code.contains("gateway_llm_usage") && !code.contains("gateway_llm_exchange"),
        "网关代码里又出现了已删除的旧表"
    );
    let sites = code.matches("EventPayload::LlmCall(").count();
    assert_eq!(
        sites, 0,
        "网关不再自己拼 llm_call 事件：正本写入只在 cog-storage 的唯一入口"
    );
}

#[test]
fn the_fact_is_written_before_the_answer_leaves() {
    let code = production();
    let write = code
        .find("landing.land(&record)")
        .expect("这一侧没有记账写入");
    let between = &code[write..write + 1200.min(code.len() - write)];
    assert!(
        between.contains("return Ok(());"),
        "落账成功之后立即返回，答复在这之后才离开"
    );
}
