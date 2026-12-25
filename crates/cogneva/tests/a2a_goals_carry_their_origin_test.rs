//! A2A 入口只翻译与写到达：每条 message 落成 `intent_received`，由唯一的语义
//! 分诊决定 talk / task；入口自己不建 goal、不写接手事实。
//!
//! 归属取的是认证中间件已经验过的那一份 (`Claims`)，不是在这里再读一次请求头。
//! 这条门判的是**接线**：删除 `record_a2a_arrival` 的调用或把它改回直接建任务，
//! 单元用例测的拼装函数照样绿，这里会红。

#[test]
fn both_a2a_entries_record_an_arrival_and_never_create_a_task() {
    let root = crate::common::routes::repo_root();
    let path = root.join("crates/cog-gateway/src/a2a.rs");
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("读不到 {}：{e}", path.display()));
    // 只看生产代码：测试里也构造行，它们不该被这条门要求。
    let production = text.split("mod tests {").next().unwrap_or(&text);

    assert_eq!(
        production
            .matches("let arrival = record_a2a_arrival(")
            .count(),
        2,
        "流与 send 两个入口都必须先落意图到达"
    );
    assert_eq!(
        production.matches("Option<Extension<Claims>>").count(),
        4,
        "两个处理器与它们各自转交的那一层都要取认证主体（`Option<Extension<Claims>>`）"
    );
    assert!(
        production.contains("crate::intent::record(state.intent_events.as_ref(), intent, None)"),
        "record_a2a_arrival 必须经统一写入口 intent::record 落意图行"
    );
    for forbidden in [
        "Task::goal_row(",
        "prepare_triage_with_delivers(",
        "submit_goal_auto(",
        "submit_triaged_task",
        "accept_goal(",
    ] {
        assert!(
            !production.contains(forbidden),
            "A2A 入口不得跳过语义分诊直接建任务：发现 `{forbidden}`"
        );
    }
}
