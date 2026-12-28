use common::harness::TestHarness;
use std::time::Duration;

use crate::common;

#[tokio::test]
async fn harness_executes_squad_in_pipeline_mode_and_succeeds() {
    let harness = TestHarness::builder()
        .with_mock_llm()
        .with_mock_state_backend()
        .with_hook_engine()
        .with_squad_executor()
        .build();

    let task_id = "task:hello-world".to_string();
    let task = cog_core::Task::new(
        task_id.clone(),
        cog_core::TaskType::Custom("test".into()),
        serde_json::json!({
            "goal": "test goal: implement hello world",
            "touches": ["docs/readme.md"],
        }),
    )
    .with_cells(
        "the requested hello world change is in place",
        "the workspace still has the old wording",
        "apply the hello world change",
    );
    cog_core::StateBackend::dag_set_task(harness.state.as_ref(), "default", &task_id, &task)
        .await
        .expect("task fact should be recorded for the round batch");
    let config = TestHarness::squad_config_for_goal("test goal: implement hello world");

    let result = harness
        .execute_squad(&task_id, config, Duration::from_secs(10))
        .await
        .expect("squad should complete within timeout");

    assert!(result.success, "squad should succeed");
}
