//! Workspace serialisation is a transaction-scoped advisory lock keyed by the
//! workspace, not a row lock on the retired `task_current` projection.
//!
//! Two writers of one workspace must queue on the same key; releasing the first
//! transaction lets the second proceed. This is what the old ordered row lock
//! protected, without a physical row set whose order depended on the plan.

use sqlx::{Connection as _, PgConnection, PgPool};

use cog_storage::postgres::state_backend::DAG_LOCK_WORKSPACE_SQL;
use cog_test_support::database_url;

const WORKSPACE: &str = "ws-lock-order";

#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn the_workspace_lock_serialises_writers_and_releases_on_commit() {
    let url = database_url();
    let pool = PgPool::connect(&url)
        .await
        .expect("connect to the test database");
    let mut first = PgConnection::connect(&url).await.expect("first writer");
    let mut second = PgConnection::connect(&url).await.expect("second writer");

    sqlx::query("BEGIN").execute(&mut first).await.unwrap();
    sqlx::query(DAG_LOCK_WORKSPACE_SQL)
        .bind(WORKSPACE)
        .fetch_one(&mut first)
        .await
        .expect("first writer takes the workspace lock");

    sqlx::query("SET statement_timeout = '2s'")
        .execute(&mut second)
        .await
        .unwrap();
    sqlx::query("BEGIN").execute(&mut second).await.unwrap();
    let blocked = sqlx::query(DAG_LOCK_WORKSPACE_SQL)
        .bind(WORKSPACE)
        .fetch_one(&mut second)
        .await;
    assert!(
        blocked.is_err(),
        "the second writer must wait while the first holds the workspace lock"
    );
    sqlx::query("ROLLBACK").execute(&mut second).await.unwrap();

    sqlx::query("COMMIT").execute(&mut first).await.unwrap();
    sqlx::query("SET statement_timeout = '2s'")
        .execute(&mut second)
        .await
        .unwrap();
    sqlx::query("BEGIN").execute(&mut second).await.unwrap();
    sqlx::query(DAG_LOCK_WORKSPACE_SQL)
        .bind(WORKSPACE)
        .fetch_one(&mut second)
        .await
        .expect("after the first commits the second writer acquires the lock");
    sqlx::query("ROLLBACK").execute(&mut second).await.unwrap();
    let _ = pool;
}
