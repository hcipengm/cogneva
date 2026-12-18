//! Task counting by state, against a live PostgreSQL.
//!
//! What this checks is what the database decides: that one grouped query over
//! the state ledger returns the buckets the overview reports, across every
//! workspace, and that the ledger refuses a state word this build cannot name.
//!
//! The refusal is half the reading. Before the ledger, a producer with another
//! vocabulary could park a row in a state nothing could dispatch, and the
//! census's only defence was to count it in the total and leave it out of every
//! bucket. The ledger closes that at the write: `task_transition.to_state` has a
//! check against the six states, so such a row cannot exist to be counted. A
//! DB-free test cannot see either -- the grouping and the constraint are both
//! the server's.
//!
//! It is ignored by default and needs `COGNEVA_TEST_DATABASE_URL` pointing at a
//! throwaway database:
//!
//! ```text
//! COGNEVA_TEST_DATABASE_URL=postgres://user:pw@127.0.0.1:5432/throwaway \
//!   cargo test -p cog-storage --test task_status_counts -- --ignored
//! ```
//!
//! Each case clears what it is about to write before and after itself. The
//! cluster-wide census empties the whole ledger first: it counts every
//! workspace, so a row left behind by anyone else would change its answer.

use cog_core::{StateBackend, TaskStatus, TaskStatusCounts, TaskType};
use cog_storage::PostgresStateBackend;
use sqlx::PgPool;

use cog_test_support::database_url;

/// The workspaces the narrow census writes into, named once so the cleanup
/// cannot drift from the rows it is meant to remove.
const NARROW_WORKSPACES: [&str; 2] = ["ws-narrow-1", "ws-narrow-2"];

fn task(id: &str, status: TaskStatus) -> cog_core::Task {
    let mut task = cog_core::Task::new(
        id.to_string(),
        TaskType::Custom("counts".into()),
        serde_json::json!({}),
    );
    task.status = status;
    task
}

#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn the_census_counts_every_workspace_and_leaves_unknown_statuses_in_the_total() {
    let pool = PgPool::connect(&database_url())
        .await
        .expect("connect to the test database");
    let backend = PostgresStateBackend::new(pool.clone());
    backend.init_schema().await.expect("create the task schema");
    cog_test_support::event_stream(&pool).await;
    cog_test_support::clear_task_ledger(&pool)
        .await
        .expect("clear the task ledger");

    for (workspace, id, status) in [
        ("ws-1", "t-1", TaskStatus::Running),
        ("ws-1", "t-2", TaskStatus::Pending),
        ("ws-1", "t-3", TaskStatus::Failed),
        ("ws-1", "t-4", TaskStatus::Completed),
        // A second workspace: the census is a cluster reading, so a count that
        // only saw the first one would be a number for a smaller fleet.
        ("ws-2", "t-5", TaskStatus::Scheduled),
        ("ws-2", "t-6", TaskStatus::Running),
    ] {
        backend
            .dag_set_task(workspace, id, &task(id, status))
            .await
            .expect("write a task");
    }

    let counts = backend
        .task_status_counts()
        .await
        .expect("count")
        .expect("this backend holds an enumerable task inventory");
    assert_eq!(
        counts,
        TaskStatusCounts {
            total: 6,
            active: 2,
            queued: 2,
            failed: 1,
        }
    );

    // A state word this build cannot name is refused at the ledger, so the
    // census can never be handed one. That is the stronger guarantee: a task
    // parked in an undispatchable state is one nothing will ever move, and the
    // only trustworthy count of it is the one that cannot happen.
    let refused = sqlx::query(
        "INSERT INTO cogneva_event \
            (event_id, at, kind, step, payload_version, agent_id, task_id, \
             idempotency_key, writer, attributes) \
         VALUES ('SUSPENDED000000000000000001', NOW(), 'task.transitioned', 'suspended', 1, \
                 'probe', 't-6', 'suspended-1', 'probe', '{\"to\":\"suspended\"}')",
    )
    .execute(&pool)
    .await;
    assert!(
        refused.is_err(),
        "账本必须拒绝它不认识的状态词，否则无人能派发的任务会停在表里"
    );

    cog_test_support::clear_task_ledger(&pool)
        .await
        .expect("leave the ledger as it was found");
}

/// 一个工作区里的两问：按状态数，与只取点名的那些状态的行。
///
/// 这两问是任务图读数每小时上千次的那条路，而它们能被写错的地方都只在 SQL 里：分组
/// 少了 `WHERE workspace_id` 会把别的树的行数进来；`= ANY` 的参数类型推断不对会让
/// 绑定在运行时失败，而不是在编译时。一条不接数据库的测试看不到这两种错。
#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn a_workspace_census_counts_by_state_and_returns_only_the_states_asked_for() {
    let pool = PgPool::connect(&database_url())
        .await
        .expect("connect to the test database");
    let backend = PostgresStateBackend::new(pool.clone());
    backend.init_schema().await.expect("create the task schema");
    cog_test_support::event_stream(&pool).await;
    for workspace in NARROW_WORKSPACES {
        cog_test_support::clear_task_ledger_for(&pool, workspace)
            .await
            .expect("clear this test's workspaces");
    }

    for (workspace, id, status) in [
        (NARROW_WORKSPACES[0], "n-1", TaskStatus::Running),
        (NARROW_WORKSPACES[0], "n-2", TaskStatus::Pending),
        (NARROW_WORKSPACES[0], "n-3", TaskStatus::Completed),
        // 另一棵树里的行：分组少了工作区条件会把它数进 ws-narrow-1。
        (NARROW_WORKSPACES[1], "n-4", TaskStatus::Running),
    ] {
        backend
            .dag_set_task(workspace, id, &task(id, status))
            .await
            .expect("write a task");
    }

    let mut counts = backend
        .dag_task_status_counts("ws-narrow-1")
        .await
        .expect("count");
    counts.sort();
    assert_eq!(
        counts,
        vec![
            ("completed".to_string(), 1),
            ("pending".to_string(), 1),
            ("running".to_string(), 1),
        ],
        "分组只数这一个工作区"
    );

    let mut rows = backend
        .dag_get_tasks_in_states("ws-narrow-1", &[TaskStatus::Pending, TaskStatus::Running])
        .await
        .expect("read the movable states");
    rows.sort_by(|a, b| a.id.cmp(&b.id));
    assert_eq!(
        rows.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec!["n-1", "n-2"],
        "点名的两个状态之外一行都不该回来"
    );

    for workspace in NARROW_WORKSPACES {
        cog_test_support::clear_task_ledger_for(&pool, workspace)
            .await
            .expect("leave the ledger as it was found");
    }
}
