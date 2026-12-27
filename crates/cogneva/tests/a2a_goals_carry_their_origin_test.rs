//! A2A 入口把每条 message 落成真实可执行任务：先写 `intent_received` 到达，
//! 再以同一到达事件为该任务的 `event_id`，经统一分诊写口送进任务图。
//!
//! 归属取的是认证中间件已经验过的那一份 (`Claims`)，不是在这里再读一次请求头。
//! 这条门判的是**接线**：删除 `accept_a2a_message` 的调用或把它改回只写到达，
//! 单元用例测的拼装函数照样绿，这里会红。

#[test]
fn both_a2a_entries_record_an_arrival_and_file_a_real_task() {
    let root = crate::common::routes::repo_root();
    let path = root.join("crates/cog-gateway/src/a2a.rs");
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("读不到 {}：{e}", path.display()));
    // 只看生产代码：测试里也构造行，它们不该被这条门要求。
    let production = text.split("mod tests {").next().unwrap_or(&text);

    assert!(
        production.contains("let arrival = record_a2a_arrival("),
        "A2A 必须先把意图落成到达事实"
    );
    assert!(
        production.contains("cog_core::submit_triaged_task("),
        "A2A 必须把真实任务经统一分诊写口送进任务图"
    );
    assert_eq!(
        production.matches("accept_a2a_message(").count(),
        3,
        "两个入口（send / stream）都经 accept_a2a_message 建任务"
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
        "is_executable",
        "is_goal_row",
        "submit_goal_auto(",
    ] {
        assert!(
            !production.contains(forbidden),
            "A2A 入口不得再造占位行或绕过任务入口：发现 `{forbidden}`"
        );
    }
}
