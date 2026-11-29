// `select!` 里带 sleep/tick 的等待点，每一个都在**它自己那一行**回答过「取消的是什么」。
//!
//! 这一层是 `tokio::time::timeout(` 那道门的另一半。`timeout` 的取消由构造保证，
//! 所以判据可以落在调用行的判词上；`select!` 里的一支 sleep 只有在读懂**另一支**才
//! 知道它是节拍还是墙——节拍那一支取消的是等待本身（读、tick，重来即可），墙那一支
//! 取消的是一段做了一半的活。静态判不出来，于是判断写在**这一处自己的上一行**：
//!
//! ```text
//! // select-sleep: pace — 一拍一次：那一支取消的是等待本身（读或 tick，重来即可）
//! _ = ticker.tick() => { … }
//! ```
//!
//! 判据只看树：每一处都有一行判词、类别只有 pace 与 wall、墙要答 `等=… / 等不到=… /
//! 续跑=…`、节拍要说清取消的是等待本身；一条判词不挨着任何等待点的也红（判词离开了
//! 它判的那一处，读的人会把它当成一条还在生效的判断）。
//!
//! 2026-11-29 之前这份判词写在一张中央表 `deploy/scripts/select-sleep-sites.tsv` 里：
//! 表与树靠门对齐，但仍是一张手工账，且它按「select! 里被选中的那一支」计数——两个
//! `select!` 共用同一支时同一行会被记两次，而那一行只有一个。判词就地化之后这两个
//! 毛病一起消失：一个物理等待点一行判词。

use crate::common::routes::repo_root;
use crate::common::rust_production::{
    production_numbered_lines_keeping_comments, production_texts,
};

/// 从 `select!` 开始往下看多少行去找 sleep/tick 那一支。
const WINDOW: usize = 22;
/// 判词那一行的前缀。
const MARK: &str = "// select-sleep:";

fn is_sleep_branch(line: &str) -> bool {
    let trimmed = line.trim_start();
    if trimmed.starts_with("//") {
        return false;
    }
    (line.contains("sleep(") || line.contains(".tick()") || line.contains("tick()"))
        && line.contains("=>")
}

/// 树里每一处 `select!` 选中的那一支：`(路径, 行号, 分支行)`。
///
/// 按**行**去重：同一支被两个 `select!` 选中时，它是同一个物理等待点，只该有一行判词。
fn sites(root: &std::path::Path) -> Vec<(String, usize, String)> {
    let mut out = Vec::new();
    for (path, text) in production_texts(root) {
        let relative = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .to_string();
        let numbered = production_numbered_lines_keeping_comments(&text);
        let mut chosen: std::collections::BTreeSet<usize> = std::collections::BTreeSet::new();
        for (index, (_, line)) in numbered.iter().enumerate() {
            if !line.contains("select!") || line.trim_start().starts_with("//") {
                continue;
            }
            let end = (index + WINDOW).min(numbered.len());
            if let Some(branch) = numbered[index..end]
                .iter()
                .find(|(_, candidate)| is_sleep_branch(candidate))
            {
                chosen.insert(branch.0);
            }
        }
        for number in chosen {
            if let Some((_, line)) = numbered.iter().find(|(n, _)| *n == number) {
                out.push((relative.clone(), number, line.trim().to_string()));
            }
        }
    }
    out
}

/// 一条判词：类别与理由。
fn annotation(line: &str) -> Option<(&str, &str)> {
    let rest = line.trim().strip_prefix(MARK)?.trim();
    let (kind, reason) = rest.split_once('—')?;
    Some((kind.trim(), reason.trim()))
}

/// 判据自己先证明会响：sleep 分支认得出来、`{}` 空体的节拍也认得出来、别的不会。
#[test]
fn the_predicate_finds_the_sleep_branch_and_only_it() {
    assert!(is_sleep_branch("_ = tokio::time::sleep(bound) => {"));
    assert!(is_sleep_branch("_ = ticker.tick() => {}"));
    assert!(!is_sleep_branch("item = rx.recv() => work(item),"));
    assert!(!is_sleep_branch("// _ = tokio::time::sleep(x) => {}"));
    assert_eq!(
        annotation("// select-sleep: wall — 等=一次动作做完 / 等不到=过点记一句 / 续跑=能"),
        Some(("wall", "等=一次动作做完 / 等不到=过点记一句 / 续跑=能"))
    );
    assert_eq!(annotation("// 一拍一次"), None);
}

/// 树里每一处 select-sleep 都在它上一行分过类；每一条判词也都挨着它判的那一处。
#[test]
fn every_select_sleep_is_classified_at_its_own_line() {
    let root = repo_root();
    let mut problems = Vec::new();
    let found = sites(&root);
    assert!(
        !found.is_empty(),
        "一处 select-sleep 都没扫到：扫描坏了，不是「都分过类」"
    );

    let site_lines: std::collections::HashSet<(String, usize)> =
        found.iter().map(|(p, n, _)| (p.clone(), *n)).collect();

    for (path, number, branch) in &found {
        let text = std::fs::read_to_string(root.join(path))
            .unwrap_or_else(|e| panic!("读不到 {path}: {e}"));
        let lines: Vec<&str> = text.lines().collect();
        let above = number.saturating_sub(2).min(lines.len().saturating_sub(1));
        let Some((kind, reason)) = lines.get(above).and_then(|line| annotation(line)) else {
            problems.push(format!(
                "{path}:{number}: 一处 select-sleep 没有分类：{branch}。在它上面一行写\n\
                 `// select-sleep: pace — 取消的是等待本身，一拍做的是…` 或\n\
                 `// select-sleep: wall — 等=… / 等不到=… / 续跑=…`"
            ));
            continue;
        };
        match kind {
            "pace" => {
                if !reason.contains("取消的是等待本身") {
                    problems.push(format!(
                        "{path}:{number}: pace 的判词要说清它取消的是等待本身，而不是一段活：{reason}"
                    ));
                }
            }
            "wall" => {
                for field in ["等=", "等不到=", "续跑="] {
                    if !reason.contains(field) {
                        problems.push(format!("{path}:{number}: 墙的判词缺 `{field}`：{reason}"));
                    }
                }
            }
            other => problems.push(format!(
                "{path}:{number}: 类别是 `{other}`：只有 pace 与 wall 两种"
            )),
        }
    }

    // 反方向：判词不挨着任何等待点的，也红——它离开了自己判的那一处。
    for (path, text) in production_texts(&root) {
        let relative = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .to_string_lossy()
            .to_string();
        let numbered = production_numbered_lines_keeping_comments(&text);
        for (index, (_, line)) in numbered.iter().enumerate() {
            if annotation(line).is_none() {
                continue;
            }
            let next = numbered.get(index + 1).map(|(n, _)| *n);
            let anchored = next
                .map(|n| site_lines.contains(&(relative.clone(), n)))
                .unwrap_or(false);
            if !anchored {
                problems.push(format!(
                    "{relative}:{}: 一条 select-sleep 判词下面不是它判的等待点（判词要写在那一处的上一行）",
                    index + 1
                ));
            }
        }
    }

    assert!(
        problems.is_empty(),
        "select-sleep 的判词与树对不上：\n  {}",
        problems.join("\n  ")
    );
}
