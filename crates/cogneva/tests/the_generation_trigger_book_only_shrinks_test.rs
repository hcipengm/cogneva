//! 生成任务的触发点只许减：一处新的锚点就是又一条产生生成的旁路。
//!
//! 2026-12-09 的现场：`change_ledger.rs` 里单独长出一条 `dispatch_pass`，按项目
//! 另建生成任务交给就绪队列——它和主路（意图 → 识别 → 任务行，整批交给生成器）
//! 并行存在，直到被整条删除才消失。树的形状里没有任何东西会红，因为多一条路
//! 也是「能编译、能跑」的。
//!
//! 这一条给它一本只许减的账：数的是创建生成任务的那一行——同一行同时出现
//! `INPUT_EVOLUTION_MODE` 与 `EVOLUTION_MODE_GENERATE_CHANGE`。涨了、或新文件带着
//! 它进来，当场点名；减了要把底账改小，否则底账成了只涨不落的免检牌。
//!
//! 树只能看见**构造点**；「沿用旧构造点、换一条触发链」的旁路要由数据面判：
//! 每条生成任务都必须沿因果链落在一个意图上（见 live 侧的谱系普查）。两道门
//! 各管一半，缺任何一半都有一类旁路看不见。

use crate::common::routes::repo_root;
use crate::common::rust_production::{production_lines_keeping_comments, production_texts};

/// 这一行是不是在创建一份生成任务。
///
/// 两个词缺一不可：只出现模式常量（读它的判断）与只出现键（读某个任务）都不是
/// 一次创建；真正的锚点把键和值写在同一个载荷里。
fn starts_a_generation_task(line: &str) -> bool {
    let trimmed = line.trim_start();
    // 名字的再导出把两个常量写在同一行，却不是一次创建。
    if trimmed.starts_with("use ") || trimmed.starts_with("pub use ") {
        return false;
    }
    // 键后面跟着冒号才是这一行在写载荷；再导出的一行只有逗号分隔的名字。
    let key_written = line.contains("INPUT_EVOLUTION_MODE):")
        || line.contains("INPUT_EVOLUTION_MODE:")
        || line.contains("INPUT_EVOLUTION_MODE]");
    key_written && line.contains("EVOLUTION_MODE_GENERATE_CHANGE")
}

#[test]
fn the_generation_trigger_book_only_shrinks() {
    let root = repo_root();
    let baseline_path =
        root.join("deploy/observability/ops/baselines/generation-triggers.baseline");
    let baseline_text = std::fs::read_to_string(&baseline_path).expect(
        "生成触发点的底账读不到（deploy/observability/ops/baselines/generation-triggers.baseline）",
    );
    let mut baseline: std::collections::BTreeMap<String, usize> = Default::default();
    for line in baseline_text.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let (path, count) = line.split_once('\t').expect("底账是一行两格");
        baseline.insert(
            path.to_string(),
            count.trim().parse().expect("条数是一个数"),
        );
    }

    let mut offenders = Vec::new();
    for (path, text) in production_texts(&root) {
        let relative = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .to_string_lossy()
            .to_string();
        if relative.contains("/tests/") {
            continue;
        }
        let here = production_lines_keeping_comments(&text)
            .into_iter()
            .filter(|line| !line.trim_start().starts_with("//"))
            .filter(|line| starts_a_generation_task(line))
            .count();
        match baseline.get(&relative) {
            Some(allowed) if here > *allowed => offenders.push(format!(
                "{relative}: {here} 处触发点，底账 {allowed} 处——又一条生成旁路"
            )),
            Some(allowed) if here < *allowed => offenders.push(format!(
                "{relative}: 只剩 {here} 处，底账 {allowed} 处——把这一行改小或删掉"
            )),
            Some(_) => {}
            None if here > 0 => offenders.push(format!(
                "{relative}: 新出现 {here} 处触发点，底账里没有这个文件"
            )),
            None => {}
        }
    }
    for path in baseline.keys() {
        if !root.join(path).exists() {
            offenders.push(format!("{path}: 底账点名的文件不在树里（底账过期了）"));
        }
    }
    assert!(
        offenders.is_empty(),
        "生成任务的触发点涨了或有新文件带着它进来（生成只有一条主路）：\n  {}\n\
         删掉新的那条触发路，或先说明它为何不是旁路再改底账。",
        offenders.join("\n  ")
    );
}
