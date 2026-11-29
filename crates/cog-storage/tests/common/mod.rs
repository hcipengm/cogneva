// 每个集成测试文件各自编一次这份夹具，只用得到其中几个的文件不该为此报警。
#![allow(dead_code)]

//! What more than one of this crate's suites needs before it can ask its own
//! question: the migrations applied once, a raw Redis connection, and the two
//! statements a scratch-table case uses to count and drop its table.
//!
//! Each of these was written out verbatim in two or more suites here. None of
//! them is that suite's subject -- they are how the suite gets to its subject
//! -- so a change to one (the lock that makes the migration race-free, the
//! Redis client the probes share) reached only the copy somebody happened to
//! be editing, and every copy stayed green.

use sqlx::PgPool;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Raise `stop` after `after`, so a held reader can be given a lifespan.
///
/// Both suites that hold a lock open need the same end: a reader that never
/// lets go turns a case that should fail into one that never returns, and a
/// case that never returns reports nothing. The two copies this replaces
/// differed by a doc comment, which is exactly the shape the shared-steps gate
/// is for -- the day one of them learned to hold across a statement boundary,
/// the other would still have been testing the old rule.
pub fn release_after(stop: Arc<AtomicBool>, after: Duration) {
    tokio::spawn(async move {
        tokio::time::sleep(after).await;
        stop.store(true, Ordering::SeqCst);
    });
}

/// Apply this crate's migrations to `url`, one caller at a time.
///
/// `CREATE TABLE IF NOT EXISTS` statements race on a fresh database -- the
/// loser hits `pg_type_typname_nsp_index`. The advisory lock makes the DDL
/// mutually exclusive: the second caller waits for the first and then finds
/// every version already applied. It is held on a connection separate from the
/// migrator's own pool, so it stays held while the migrator runs.
///
/// `lock` is the caller's: a suite that already holds one number must not take
/// a second one, or two lock identities could be used as if they were one.
pub async fn migrate_once(url: &str, lock: i64) {
    let pool = PgPool::connect(url)
        .await
        .expect("connect to take the lock");
    let mut conn = pool.acquire().await.expect("acquire the schema lock");
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(lock)
        .execute(&mut *conn)
        .await
        .expect("take the schema lock");
    cog_storage::migrate::Migrator::new(concat!(env!("CARGO_MANIFEST_DIR"), "/migrations"))
        .run(url)
        .await
        .expect("apply the migrations to the throwaway database");
    sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(lock)
        .execute(&mut *conn)
        .await
        .expect("release the schema lock");
}

/// A Redis connection the caller did not configure: the one this machine's
/// throwaway instance is at, through the same client the product uses.
pub async fn raw_conn() -> redis::aio::ConnectionManager {
    let client = redis::Client::open(cog_test_support::redis_url()).expect("redis url");
    cog_storage::redis::connect(&client)
        .await
        .expect("connection")
}

/// How many rows `table` holds.
pub async fn count(pool: &PgPool, table: &str) -> i64 {
    sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Drop a scratch table the case created, whether or not the case got to the
/// end of its own assertions.
pub async fn drop_probe(pool: &PgPool, table: &str) {
    sqlx::query(&format!("DROP TABLE IF EXISTS {table}"))
        .execute(pool)
        .await
        .unwrap();
}

/// How many transactions this database has committed since it started.
///
/// Two suites ask the same question for opposite reasons — one to show a burst
/// costs a handful of commits, one to show a full queue does not turn every
/// surplus event into its own connection and its own commit. The number is the
/// only place that difference is visible: statement time is the same either
/// way. The copy this replaces was already verbatim in both.
pub async fn commits_on_this_database(pool: &PgPool) -> i64 {
    sqlx::query_scalar::<_, i64>(
        "SELECT xact_commit FROM pg_stat_database WHERE datname = current_database()",
    )
    .fetch_one(pool)
    .await
    .expect("read xact_commit")
}

/// The task ids the live-task projection holds for `workspace`, sorted.
///
/// Read straight from the table rather than through a backend method: the
/// projection is exactly its rows, and the two suites that use this one ask
/// what is in it after losing it -- a reader that reconstructs the answer from
/// the ledger would report the projection healthy while it was empty.
pub async fn task_projection_ids(pool: &PgPool, workspace: &str) -> Vec<String> {
    let mut ids: Vec<String> =
        sqlx::query_scalar("SELECT task_id FROM task_current WHERE workspace_id = $1")
            .bind(workspace)
            .fetch_all(pool)
            .await
            .expect("read the projection");
    ids.sort();
    ids
}

/// Delete the ledger rows a case filed under `marker`.
///
/// The marker is a slug prefix, so a case's own rows are named by the case and
/// a case clearing up after itself cannot reach a row it did not write.
pub async fn cleanup_ledger(pool: &PgPool, marker: &str) {
    for table in ["principle_ledger", "principle_ledger_declared"] {
        sqlx::query(&format!("DELETE FROM {table} WHERE slug LIKE $1"))
            .bind(format!("{marker}/%"))
            .execute(pool)
            .await
            .unwrap_or_else(|e| panic!("clean up {table}: {e}"));
    }
}

/// 按名字应用这一 crate 的迁移文件，走调用方自己的池。
///
/// 与 [`migrate_once`] 的分工：那一条把整本迁移跑到**库**上；这一条按文件跑，落点
/// 是池子 search_path 指向的那个 schema——每个用例自己建一个 schema 时用它，否则
/// 两个用例的表会撞在 `public` 上。
///
/// 两个套件原本各抄了一份逐字相同的函数体，共享步骤门按体判出了它们（2026-11-24）。
pub async fn apply_migration_files(pool: &PgPool, files: &[&str]) {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations/postgres");
    for file in files {
        let sql =
            std::fs::read_to_string(dir.join(file)).unwrap_or_else(|e| panic!("read {file}: {e}"));
        sqlx::raw_sql(&sql)
            .execute(pool)
            .await
            .unwrap_or_else(|e| panic!("apply {file}: {e}"));
    }
}

/// 把**全部**迁移按序号应用一遍：这是真库的形状，夹具不再手抄一份列清单。
///
/// 手抄的那一份只会与真表越走越远（2026-11-29 的 `change_ledger` 夹具缺 `title` /
/// `delivered_rev`，测试红在「column does not exist」）。全套迁移在空库上必须跑得
/// 通——那是 `migrations_replay_on_an_empty_database_test` 已经判过的性质。
pub async fn apply_all_migrations(pool: &PgPool) {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations/postgres");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "sql"))
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().ends_with(".up.sql"))
        })
        .collect();
    files.sort();
    for path in files {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let sql = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {name}: {e}"));
        sqlx::raw_sql(&sql)
            .execute(pool)
            .await
            .unwrap_or_else(|e| panic!("apply {name}: {e}"));
    }
}
