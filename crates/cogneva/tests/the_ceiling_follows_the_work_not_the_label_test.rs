//! principle: flat-agent-society
//!
//! 轮次上限只由操作者在配置面上明确写下的数决定；没有写就没有天花板。
//!
//! 上限曾经由技能行（按角色名取）或进程/个人已交卷的轮数校准来定：前者让标签
//! 决定谁被砍在半路，后者让零/低迭代的交付样本把所有人的上限压到 1。两条路都
//! 已删掉；判据是技能行里没有这一格、生产代码里没有从标签或交付样本推上限的读点。

use crate::common;

use common::root::repo_root;
use common::rust_production::{production_lines, production_sources, relative_name};

/// 技能行只剩身份与种类：没有任何一格能被读成轮次。
#[test]
fn a_skill_row_has_no_turn_ceiling() {
    // 随仓附带的技能行里没有这个键。
    let dir = repo_root().join("skills");
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
        .expect("skills/ readable")
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("json"))
        .collect();
    files.sort();
    assert!(
        !files.is_empty(),
        "skills/ 里一份 JSON 都没有：这条判据读了个空"
    );
    for path in files {
        let text = std::fs::read_to_string(&path).expect("skill file readable");
        assert!(
            !text.contains("max_iterations"),
            "{} 里还写着轮次：技能行按角色名分发，写上它就是让标签决定谁被砍在半路",
            path.display()
        );
    }

    // 结构里也没有地方写了：写出去的行只有这三个键。
    let row = cog_core::SkillConfig {
        skill_id: "planner".into(),
        name: "Planner".into(),
        role_type: "planner".into(),
    };
    let shaped = serde_json::to_value(&row).expect("技能行写得出去");
    assert!(
        shaped.get("max_iterations").is_none(),
        "`SkillConfig` 又把轮次写出来了：这一格回来，按标签分发天花板也会跟着回来"
    );
}

/// `SkillConfig` 只有三格：身份、名字、种类。
///
/// 逐字段读出来而不是只说「没有 max_iterations」：这一行任何一格回来都可能重新
/// 成为按标签分发行为的入口（工具白名单与人格就是这样回来的两次）。要加一格，
/// 先在这里说清它为什么不是标签的函数。
#[test]
fn the_executor_row_is_identity_and_kind_only() {
    let path = repo_root().join("crates/cog-core/src/types/action_plan.rs");
    let text = std::fs::read_to_string(&path).expect("action_plan.rs readable");
    let start = text
        .find("pub struct SkillConfig {")
        .expect("SkillConfig is declared in action_plan.rs");
    let body = &text[start..];
    let end = body.find("\n}").expect("the struct has an end");
    let fields: Vec<String> = body[..end]
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let rest = line.strip_prefix("pub ")?;
            // 第一行是 `pub struct SkillConfig {` 本身，不是一格。
            if rest.contains('{') {
                return None;
            }
            Some(rest.split(':').next().unwrap_or_default().to_string())
        })
        .collect();
    assert_eq!(
        fields,
        vec![
            "skill_id".to_string(),
            "name".to_string(),
            "role_type".to_string()
        ],
        "执行器行多了或少了一格：\n{fields:?}\n一行只说它是哪种手，不说它是谁、能用什么、能跑几轮"
    );
}

/// 树上没有一处从标签或交付样本推轮次：上限只由明确的配置给出。
#[test]
fn nothing_derives_a_ceiling_from_a_label_or_delivered_samples() {
    let root = repo_root();
    let mut wrong_signature: Vec<String> = Vec::new();
    let mut read_off_the_row: Vec<String> = Vec::new();
    let mut calibrated: Vec<String> = Vec::new();
    let banned = [
        "delivered_iterations",
        "calibrated_ceiling",
        "ninetieth_percentile",
        "iteration_budget_for",
        "iteration_budget_decision_for",
        "BUDGET_SAMPLE_WINDOW",
    ];
    for path in production_sources(&root) {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        for (n, line) in production_lines(&text).into_iter().enumerate() {
            if line.contains("fn iteration_budget_for(") && !line.contains("seed: u32") {
                wrong_signature.push(format!(
                    "{}:{}: {}",
                    relative_name(&root, &path),
                    n + 1,
                    line.trim()
                ));
            }
            if line.contains("skill_config") && line.contains("max_iterations") {
                read_off_the_row.push(format!(
                    "{}:{}: {}",
                    relative_name(&root, &path),
                    n + 1,
                    line.trim()
                ));
            }
            for needle in banned {
                if line.contains(needle) {
                    calibrated.push(format!(
                        "{}:{}: {}",
                        relative_name(&root, &path),
                        n + 1,
                        line.trim()
                    ));
                    break;
                }
            }
        }
    }
    assert!(
        wrong_signature.is_empty(),
        "轮次上限的推导又收下了角色名：{wrong_signature:?}"
    );
    assert!(
        read_off_the_row.is_empty(),
        "又有一处从技能行读轮次：{read_off_the_row:?}。行按角色名分发，读它等于让标签决定谁被砍在半路"
    );
    assert!(
        calibrated.is_empty(),
        "交付样本校准轮次上限的代码又长回来了：{calibrated:?}。低迭代交付把员工上限压到 1，员工不能被这种界改写"
    );
}
