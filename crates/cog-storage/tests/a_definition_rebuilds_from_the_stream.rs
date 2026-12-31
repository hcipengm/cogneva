//! 定义账是事件流上的只读视图：`task.defined`（与旧 `task_defined`）事件直接折出
//! `task_definition_fold`，不再落一张需要重建的物理投影表。
//!
//! 判三件事：一版定义一条事件；定义视图带回关键格；设计文档与交接身份由同一读模型
//! 从载荷里的 `Task` 摊开。默认忽略，需要 `COGNEVA_TEST_DATABASE_URL`。

mod common;

use cog_test_support::{database_url, own_schema, schema_pool};
use serde_json::json;

#[tokio::test]
#[ignore = "needs COGNEVA_TEST_DATABASE_URL"]
async fn a_task_definition_reads_from_the_event_stream() {
    let url = database_url();
    let schema = own_schema(&url, "definition_rebuild").await;
    let pool = schema_pool(&url, &schema).await;
    cog_test_support::event_stream(&pool).await;

    let mut task = cog_core::Task::new(
        "probe-def-1",
        cog_core::TaskType::Custom("probe".into()),
        json!({
            "task": "把那一处改掉",
            "change_identities": [
                {"kind": "criterion", "scope": "a.rs", "literal": "L1"},
                {"kind": "capability", "scope": "b.rs", "literal": "L2"}
            ]
        }),
    );
    task.terminal = "那一处不再出现".into();
    task.event_id = Some("goal-1".into());
    task.submitted_by = Some("employee:1".into());
    task.agent_id = Some("employee:7".into());
    let sha = "a".repeat(64);
    task.design_docs = vec![cog_core::DesignDocRef {
        doc_path: "internal-docs/design.md".into(),
        source_rev: "abc123".into(),
        sha256: sha.clone(),
    }];
    let attributes = json!({ "rev": 1, "workspace_id": "ws-1", "task": task }).to_string();

    sqlx::query(
        "INSERT INTO cogneva_event (event_id, at, kind, step, payload_version, agent_id, \
            task_id, idempotency_key, workspace, writer, attributes) \
         VALUES ($1, NOW(), 'task.defined', 'defined', 1, 'employee:1', $2, $3, 'ws-1', \
                 'probe', $4)",
    )
    .bind("D0000000000000000000000001")
    .bind("probe-def-1")
    .bind("probe-def-1:defined:1")
    .bind(&attributes)
    .execute(&pool)
    .await
    .expect("the definition event is written");

    let written = cog_storage::rebuild_task_definitions(&pool, None)
        .await
        .expect("the stream reads definitions");
    assert_eq!(written, 1, "一版定义应当从事件流读出一行");

    let row: (String, i64, String, String, String, String, Option<String>) = sqlx::query_as(
        "SELECT task_id, rev, workspace_id, kind, input, terminal, event_id \
           FROM task_definition_fold",
    )
    .fetch_one(&pool)
    .await
    .expect("the definition row reads from the view");
    assert_eq!(row.0, "probe-def-1");
    assert_eq!(row.1, 1);
    assert_eq!(row.2, "ws-1");
    assert_eq!(row.3, "probe", "种类由任务的那一版原样带回");
    assert!(
        row.4.contains("把那一处改掉"),
        "输入没有逐字回来：{}",
        row.4
    );
    assert_eq!(row.5, "那一处不再出现");
    assert_eq!(row.6.as_deref(), Some("goal-1"));

    let docs: (String, String, String) = sqlx::query_as(
        "SELECT doc_path, source_rev, sha256 FROM task_design_docs_fold \
          WHERE task_id = 'probe-def-1' AND rev = 1",
    )
    .fetch_one(&pool)
    .await
    .expect("the design reference is folded into its read view");
    assert_eq!(
        docs,
        (
            "internal-docs/design.md".to_string(),
            "abc123".to_string(),
            sha
        )
    );

    let identities: Vec<(i32, String, String, String)> = sqlx::query_as(
        "SELECT ordinal, kind, scope, literal FROM task_change_identity_fold \
          WHERE task_id = 'probe-def-1' AND rev = 1 ORDER BY ordinal",
    )
    .fetch_all(&pool)
    .await
    .expect("change identities fold from the definition input");
    assert_eq!(
        identities,
        vec![
            (0, "criterion".into(), "a.rs".into(), "L1".into()),
            (1, "capability".into(), "b.rs".into(), "L2".into()),
        ]
    );

    // 旧 kind 的字节不改写，读视图仍认它。
    let legacy_attributes = json!({
        "rev": 1,
        "workspace_id": "ws-1",
        "task": {"id": "legacy-def", "task_type": {"custom": "legacy_kind"}, "input": {}}
    })
    .to_string();
    sqlx::query(
        "INSERT INTO cogneva_event (event_id, at, kind, step, payload_version, agent_id, \
            task_id, idempotency_key, workspace, writer, attributes) \
         VALUES ('D0000000000000000000000002', NOW(), 'task_defined', 'defined', 1, \
                 'employee:1', 'legacy-def', 'legacy-def:defined:1', 'ws-1', 'probe', $1)",
    )
    .bind(legacy_attributes)
    .execute(&pool)
    .await
    .expect("the legacy definition event is written");
    let legacy_kind: String = sqlx::query_scalar(
        "SELECT kind FROM task_definition_fold WHERE task_id = 'legacy-def' AND rev = 1",
    )
    .fetch_one(&pool)
    .await
    .expect("legacy kind reads through the view");
    assert_eq!(legacy_kind, "legacy_kind");
}
