//! 转移事实只留一条事件，且重放同一件转移写不出第二条；读视图按事件折出
//! `from`/`to` 与转移的序号。旧物理 `task_transition` 表已经退场。
//!
//! 默认忽略，需要 `COGNEVA_TEST_DATABASE_URL`。

use chrono::Utc;
use cog_core::EventLog;
use cog_storage::postgres::event_log::EventLogStore;

#[tokio::test]
#[ignore = "needs COGNEVA_TEST_DATABASE_URL"]
async fn a_task_transition_leaves_one_event() {
    let url = cog_test_support::database_url();
    let schema = cog_test_support::own_schema(&url, "task_transition_event").await;
    let pool = cog_test_support::schema_pool(&url, &schema).await;
    cog_test_support::event_stream(&pool).await;

    let task = "probe-task-transition";
    let store = EventLogStore::new(pool.clone(), "storage");
    let payload =
        cog_core::EventPayload::TaskTransition(cog_core::types::task::TaskTransitionFact {
            task_id: task.to_string(),
            from: None,
            to: "running".into(),
            actor: "probe".into(),
            cause: "start".into(),
            seq: 1,
            detail: Some("first move".into()),
            result: None,
            error_cause: None,
            failure_payer: None,
        });
    let fields = payload.envelope("TT000000000000000000000001", "storage", Utc::now());
    store
        .append(fields.clone())
        .await
        .expect("the transition event");
    store
        .append(fields)
        .await
        .expect("a replay is not an error");

    let rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM cogneva_event WHERE task_id = $1 AND kind = 'task.transitioned'",
    )
    .bind(task)
    .fetch_one(&pool)
    .await
    .expect("count the events");
    assert_eq!(rows, 1, "一次转移留下了 {rows} 条事件，重放没有幂等");

    let read: (Option<String>, String, Option<String>) = sqlx::query_as(
        "SELECT from_state, to_state, detail FROM task_transition_read \
          WHERE task_id = $1 AND seq = 1",
    )
    .bind(task)
    .fetch_one(&pool)
    .await
    .expect("the view folds the event");
    assert_eq!(read, (None, "running".into(), Some("first move".into())));

    pool.close().await;
    cog_test_support::drop_schema(&url, &schema).await;
}
