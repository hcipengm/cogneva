//! 场景不自己叫模型，也不自己占一个身份；它把材料直接交给名册并拿回带署名与耗时的回执。
//!
//! 一个场景知道要做什么（这一份材料按什么判据看、答案写给谁），但「谁来干」是名册的
//! 事。这份材料活不进任务图、不建任务行：它是一次直接交接，回执里记着接活的人。
//!
//! 判据读的是生产代码文本，不读注释、不读测试：场景文件里 `.chat(` / `.chat_stream(` /
//! `.with_actor(` 任何一处出现都红；交接面同时被钉住——执行器实现 `WorkItemHandoff`，
//! 并把「谁接的」记到按员工读的计数上。

use std::path::Path;

use crate::common;
use common::routes::repo_root;
use common::rust_production::production_text;

/// 交出判断的那几处场景。
const SCENES: &[&str] = &[
    "crates/cog-memory/src/extractor.rs",
    "crates/cog-wiki/src/distiller.rs",
    "crates/cogneva/src/eval_platform.rs",
    "crates/cog-reflection/src/evolution.rs",
    "crates/cog-github/src/discovery_loop.rs",
];

/// 接活的那一份执行器。
const ROSTER: &str = "crates/cog-collaboration/src/collaboration_executor.rs";

fn production_of(root: &Path, rel: &str) -> String {
    let text =
        std::fs::read_to_string(root.join(rel)).unwrap_or_else(|e| panic!("{rel} unreadable: {e}"));
    production_text(&text)
}

#[test]
fn a_scene_hands_its_judgement_to_the_roster_instead_of_calling_a_model() {
    let root = repo_root();
    for rel in SCENES {
        let production = production_of(&root, rel);
        assert!(
            production.contains("WorkItem") || production.contains("WorkItemHandoff"),
            "{rel} no longer hands a material item to the roster"
        );
        for needle in [".chat(", ".chat_stream(", ".with_actor("] {
            assert!(
                !production.contains(needle),
                "{rel} still calls the model directly (`{needle}`). A scene that calls the \
                 model itself spends under its own name and leaves the employee who did the \
                 work out of the count: hand the material to the roster instead."
            );
        }
    }
}

/// 接活的一侧实现直接交接面，并且记下是谁接的。
#[test]
fn the_roster_routes_the_work_item_and_counts_who_took_it() {
    let root = repo_root();
    let production = production_of(&root, ROSTER);
    assert!(
        production.contains("WorkItemHandoff for CollaborationExecutor"),
        "{ROSTER} no longer implements the direct work-item handoff"
    );
    assert!(
        production.contains("record_work_item_taken"),
        "{ROSTER} takes the work item without recording which employee took it. Every employee \
         then reads the same on the metrics face, and a rotation that truly spreads the work \
         cannot be told apart from a roster where only one name ever answers."
    );
    assert!(
        !production.contains("platform_agent_task"),
        "{ROSTER} still carries the platform_agent_task direct-answer branch instead of the \
         shared handoff/PGE paths"
    );
}
