//! 反思侧把活打包成一行交给主流程的每一处，那一行都要过派发器的判据。
//!
//! `ready_queue::is_dispatchable_work` 只开工「说了怎样算完」的行（`acceptance` 非空），
//! 而 `Task::new` 写的是空列表。生产者少写一句判据的后果不是报错，是那一行安静地停在
//! `Pending` 上：派发器从不开工，也没有哪一趟会重看它——安全的那半边，同时也是
//! 「这道门从来没跑过」的那半边。2026-11-02 晋升侧 A/B 那一行就是这样停在图上二十小时，
//! 而它的结局读作 `Unavailable`，与「这道门根本没被问过」逐字同形。
//!
//! 这里把每个生产者自己造出来的那一行直接送到派发器前面，不在旁边另写一份「判据非空」：
//! 判据在 `ready_queue` 里，那边改了这些用例才跟着改。每一族都配一条反例（把判据摘掉，
//! 同一行正好是派发器要留住的那一种），否则一个对什么都回答「能派发」的判据也能全绿。

use cog_orchestrator::ready_queue::is_dispatchable_work;
use cog_reflection::baseline_port::port_rework_task;
use cog_reflection::promotion_eval::promotion_eval_task;

#[test]
fn a_port_rework_row_is_work_the_dispatcher_will_start() {
    let (_, task) = port_rework_task(
        "change-ledger-abc",
        "v1.2.3",
        "把 X 做出来",
        "三轮自动移植都编译不过",
    );
    assert!(
        is_dispatchable_work(&task),
        "按现在的样子交出去，这份回流单会因为缺判据被留住：移植最后一条兜底路径不跑，\
         一份移植不过的变更既没有移植、也没有人重新实现。acceptance={:?}",
        task.how_it_ends()
    );
}

/// 回流单的判据点名这条变更与新基线：它答的是「这条变更在新基线上怎样算完」，
/// 不是「这条任务跑完了」。
#[test]
fn the_rework_criterion_names_the_change_and_the_baseline() {
    let (_, task) = port_rework_task("change-ledger-abc", "v1.2.3", "把 X 做出来", "编译不过");
    let written = task.how_it_ends().join(" ");
    assert!(
        written.contains("change-ledger-abc") && written.contains("v1.2.3"),
        "判据没有点名变更与基线：{:?}",
        task.how_it_ends()
    );
}

#[test]
fn a_port_rework_row_without_its_criterion_is_held() {
    let (_, mut task) = port_rework_task("change-ledger-abc", "v1.2.3", "把 X 做出来", "编译不过");
    task.terminal.clear();
    assert!(
        !is_dispatchable_work(&task),
        "没有判据的回流单被判成可派发：那这一棵树里没有任何一行会被留住"
    );
}

/// 晋升侧 A/B 那一行与上面两条走同一条判据。它 2026-11-02 之前正是缺这一句。
#[test]
fn a_promotion_eval_row_is_work_the_dispatcher_will_start() {
    let task = promotion_eval_task(
        "change-ledger-abc",
        "deadbeef",
        std::path::Path::new("/workspace/cogneva"),
        900,
    );
    assert!(
        is_dispatchable_work(&task),
        "晋升 A/B 那一行会缺判据被留住：acceptance={:?}",
        task.how_it_ends()
    );
}
