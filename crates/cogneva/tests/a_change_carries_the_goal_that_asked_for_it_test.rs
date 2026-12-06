//! 一条变更要说得清「哪件活要的它」，否则落地率只能给分段总数。
//!
//! 三处必须同时成立，缺一处这条链就断在中间：
//! - 候选自己的目标写在**信封的 `task_id`** 上（N107：身份与归属不再进载荷字节）；
//! - 写候选事件的那一步把演化结果上的这一格带到信封；
//! - 有一条按它读的查询（`task_id = $3`），而不是按进程级的旧 `scope`
//!   或载荷里那道重复的 `unit_of_work`。
//!
//! 没有这次改动这条会红：信封不带目标、目录又把它当载荷字段。

use cog_core::contract::reflection::{candidate_attributes, ChangeCandidate};

fn candidate(unit: Option<&str>) -> ChangeCandidate {
    ChangeCandidate {
        artifact_id: "change-1".into(),
        kind: "code_change".into(),
        description: "d".into(),
        content: "x".into(),
        created_at: chrono::Utc::now(),
        eval_summary: None,
        tiering: None,
        unit_of_work: unit.map(str::to_string),
        recorded_status: "awaiting_review".into(),
        status: "candidate".into(),
        decision_reason: None,
        event_id: String::new(),
    }
}

#[test]
fn the_candidate_payload_carries_the_goal_and_the_catalog_names_it() {
    use cog_core::contract::event_change::ChangeCandidateFact;
    let fact = |unit: Option<&str>| {
        ChangeCandidateFact::from_candidate(&candidate(unit), "change-pipeline", "change")
    };
    let with_goal = cog_core::EventPayload::ChangeCandidate(fact(Some("goal-9"))).envelope(
        "e-1",
        "probe",
        chrono::Utc::now(),
    );
    assert_eq!(
        with_goal.task_id.as_deref(),
        Some("goal-9"),
        "候选的信封没有带它要回答的那件事"
    );
    let without = cog_core::EventPayload::ChangeCandidate(fact(None)).envelope(
        "e-1",
        "probe",
        chrono::Utc::now(),
    );
    assert!(
        without.task_id.is_none(),
        "没有目标来源时信封是空的，而不是一个空串凑出来的身份"
    );

    let fields =
        cog_core::contract::event_payload::payload_fields_for("change_candidate", "generated", 1)
            .expect("目录里没有 change_candidate");
    assert!(
        !fields.iter().any(|(name, _)| *name == "unit_of_work"),
        "载荷目录里还有 unit_of_work：它会与信封的 task_id 重复，读的人不知道信哪一格"
    );
}

#[test]
fn the_writer_and_the_reader_use_the_same_identity() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root");
    let pipeline =
        std::fs::read_to_string(root.join("crates/cog-reflection/src/change_pipeline.rs"))
            .expect("change_pipeline.rs");
    assert!(
        pipeline.contains("unit_of_work: result.unit_of_work.clone()"),
        "写候选事件的那一步没有把演化结果上的目标带下来"
    );
    let store = std::fs::read_to_string(
        root.join("crates/cog-storage/src/postgres/change_candidate_store.rs"),
    )
    .expect("change_candidate_store.rs");
    assert!(
        store.contains("task_id = $3"),
        "没有一条按目标读的查询（信封的 task_id）：落地率只能给分段总数"
    );
    assert!(
        store.contains("pub async fn unit_candidates"),
        "按目标读的口没有导出成函数"
    );
    // 「目标 → 变更 → 落地没有」要有一条把两半拼起来的读法，而不是让调用方
    // 各自去拼：拼法一多，对落地账的第二次折法就会与第一次漂开。
    assert!(
        store.contains("pub async fn unit_landing_chain")
            && store.contains("landing_states::landing_states(pool)")
            && store.contains("unit_candidates(pool, kinds, unit_of_work)"),
        "没有把候选与落地账拼成一条链的读法"
    );
}
