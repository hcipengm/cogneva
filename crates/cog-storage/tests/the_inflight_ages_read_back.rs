//! The in-flight transaction ages, read against a live PostgreSQL.
//!
//! The reading splits `active` from `idle in transaction` because the two are
//! ended by different settings, and it publishes the age of each. The statement
//! is the whole reading, so a statement Postgres refuses is a reading that has
//! never existed — while the failure itself lands as one WARN line and the
//! scrape side shows the same shape as "no transaction is in flight".
//!
//! This test is the execution the unit test cannot be: the unit test pins the
//! shape (`FILTER` on the aggregate, not on `EXTRACT`), this one proves the
//! database accepts it. It needs no schema of its own — the reading walks
//! `pg_stat_activity` — so it only needs `COGNEVA_TEST_DATABASE_URL`:
//!
//! ```text
//! COGNEVA_TEST_DATABASE_URL=postgres://user:pw@127.0.0.1:5432/probe \
//!   cargo test -p cog-storage --test the_inflight_ages_read_back -- --ignored
//! ```

use cog_storage::db_surface::inflight_ages;
use sqlx::PgPool;

use cog_test_support::database_url;

#[tokio::test]
#[ignore = "needs COGNEVA_TEST_DATABASE_URL"]
async fn the_two_inflight_states_are_read_back() {
    let pool = PgPool::connect(&database_url())
        .await
        .expect("the throwaway database is reachable");

    let ages = inflight_ages(&pool).await.expect(
        "the reading must execute: a statement the server refuses publishes nothing, \
         and nothing looks like no transaction at all",
    );

    assert_eq!(ages.len(), 2, "one cell per state, in the declared order");
    assert_eq!(ages[0].0, "active");
    assert_eq!(ages[1].0, "idle in transaction");
    // The values may be None when no transaction of that state exists, which is
    // exactly the distinction this reading exists to make; what must hold is
    // that a measured age is non-negative.
    for (state, seconds) in &ages {
        if let Some(seconds) = seconds {
            assert!(*seconds >= 0.0, "{state} came back with a negative age");
        }
    }
}
