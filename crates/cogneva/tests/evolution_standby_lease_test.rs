//! The evolution standby reconciler against a live PostgreSQL.
//!
//! The pure decision matrix is in the module's unit tests; this suite holds
//! the database faces it depends on: an absent row seeds a grace term instead
//! of handing over immediately, a live published term keeps the standby at
//! zero, and only an expired term with both session locks free scales it up.
//!
//! ```text
//! COGNEVA_TEST_DATABASE_URL=postgres://user:pw@127.0.0.1:5432/throwaway \
//!   cargo test -p cogneva --test evolution_standby_lease_test -- --ignored
//! ```

use cog_core::topology::{EVOLUTION, EVOLUTION_STANDBY};
use cog_test_support::{database_url, drop_schema, own_schema, schema_pool};
use cogneva::evolution_standby::desired_replicas;
use sqlx::{PgConnection, Row};

async fn try_lock(conn: &mut PgConnection, key: &str) -> bool {
    sqlx::query_scalar("SELECT pg_try_advisory_lock(hashtextextended($1, 0))")
        .bind(key)
        .fetch_one(&mut *conn)
        .await
        .expect("try advisory lock")
}

async fn unlock(conn: &mut PgConnection, key: &str) {
    sqlx::query("SELECT pg_advisory_unlock(hashtextextended($1, 0))")
        .bind(key)
        .execute(&mut *conn)
        .await
        .expect("unlock advisory lock");
}

#[tokio::test]
#[ignore = "needs COGNEVA_TEST_DATABASE_URL"]
async fn desired_replicas_waits_for_the_primary_term_before_handover() {
    let url = database_url();
    let schema = own_schema(&url, "evolution_standby_lease").await;
    let pool = schema_pool(&url, &schema).await;
    cog_storage::schema_ddl::apply(&pool, cog_storage::owner_lease::DDL)
        .await
        .expect("owner lease table");

    let mut observer = pool.acquire().await.expect("observer connection");

    // No row and no lock: the first observation starts a grace term instead of
    // scaling the standby immediately.
    assert_eq!(desired_replicas(&mut observer).await.unwrap(), 0);
    let row = sqlx::query(
        "SELECT extract(epoch from (expires_at - now()))::bigint AS seconds_left \
         FROM cogneva_owner_leases WHERE role = $1",
    )
    .bind(EVOLUTION)
    .fetch_one(&mut *observer)
    .await
    .expect("the grace row is seeded");
    let seeded_seconds: i64 = row.get("seconds_left");
    assert!(seeded_seconds > 0, "the seeded grace term must be live");

    // Still inside the grace term: keep the standby at zero.
    assert_eq!(desired_replicas(&mut observer).await.unwrap(), 0);

    // The term runs out with no session lock: hand over.
    sqlx::query(
        "UPDATE cogneva_owner_leases SET expires_at = now() - interval '1 second' WHERE role = $1",
    )
    .bind(EVOLUTION)
    .execute(&mut *observer)
    .await
    .unwrap();
    assert_eq!(desired_replicas(&mut observer).await.unwrap(), 1);

    // A live primary lock wins over an expired term.
    let mut primary = pool.acquire().await.expect("primary connection");
    assert!(try_lock(&mut primary, EVOLUTION).await);
    assert_eq!(desired_replicas(&mut observer).await.unwrap(), 0);
    unlock(&mut primary, EVOLUTION).await;

    // The active standby marker keeps the standby at one.
    let mut standby = pool.acquire().await.expect("standby connection");
    assert!(try_lock(&mut standby, EVOLUTION_STANDBY).await);
    assert_eq!(desired_replicas(&mut observer).await.unwrap(), 1);
    unlock(&mut standby, EVOLUTION_STANDBY).await;

    drop(observer);
    drop(primary);
    drop(standby);
    pool.close().await;
    drop_schema(&url, &schema).await;
}
