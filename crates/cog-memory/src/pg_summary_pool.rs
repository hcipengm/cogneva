//! The pool this crate's own tables live on.
//!
//! The summary and schema layers keep their rows in the platform database, and
//! the pool for them is opened here rather than taken from the crate that
//! publishes the shared backends. Taking that handle would make this crate name
//! that crate in its build for a value whose entire content is a driver type
//! core cannot hold -- and a memory layer that only exists in processes which
//! link a storage crate is a memory layer that cannot be reused anywhere else.
//!
//! The budget is deliberately small. These are two tables read at recall time,
//! not a serving pool: the platform's connection count is already divided
//! between the storage plugin's own pools, and a second reader taking a share
//! the size of one of those would be paid for by every process on the box.

use std::time::Duration;

use sqlx::PgPool;

/// How many connections the summary and schema layers may hold.
///
/// Two, because the two layers are read concurrently and neither holds a
/// connection between calls: one would serialise them, three would be a share
/// taken from the serving pools for no measured gain.
// cap: fixed — 调用之间不共享连接：一条会把它们串起来，三条是从服务的池里白拿一份没有实测收益的份额
// keep: 删掉后从服务池里白拿一份没有实测收益的份额；由「调用之间不共享连接」兜住
pub const SUMMARY_POOL_CONNECTIONS: u32 = 2;

/// How long a caller waits for one of those two connections before being told
/// the database is busy.
// cap: fixed — 调用方等这两条连接这么久还拿不到，就被告知库忙
// keep: 删掉后调用方一直等这两条连接，库忙不被看见；由「等这么久还拿不到就告知库忙」兜住
// wall: 等=池里那两条连接之一 / 等不到=这次调用以「库忙」失败，没有半份摘要被写下去 / 续跑=能，下一次调用重新排队
const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(5);

/// Open the pool for the summary and schema layers.
///
/// `ceiling` is what the component that divided the server's connections gave
/// one pool. The smaller of the two wins: this pool never needs more than
/// [`SUMMARY_POOL_CONNECTIONS`], and it never takes a share larger than the
/// division said it could have, which is the number the rest of the host is
/// counting on.
pub async fn connect(database_url: &str, ceiling: u32) -> Result<PgPool, sqlx::Error> {
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(ceiling.clamp(1, SUMMARY_POOL_CONNECTIONS))
        .min_connections(0)
        .acquire_timeout(ACQUIRE_TIMEOUT)
        .connect(database_url)
        .await
}

/// Open the summary pool at startup, retrying while the process is expected to
/// keep starting. The storage plugin retries its own pools under
/// `strict_persistence`; a single failed attempt here used to fail the whole
/// process whenever the database was busy with another query.
pub async fn connect_retrying<F>(
    database_url: &str,
    ceiling: u32,
    retry_delay: Duration,
    shutdown: Option<&cog_core::ShutdownSignal>,
    mut on_failure: F,
) -> Result<PgPool, String>
where
    F: FnMut(u64, &sqlx::Error),
{
    let mut attempts = 0u64;
    loop {
        attempts += 1;
        match connect(database_url, ceiling).await {
            Ok(pool) => return Ok(pool),
            Err(error) => {
                on_failure(attempts, &error);
                match shutdown {
                    Some(signal) => {
                        tokio::select! {
                            // select-sleep: pace — one retry backoff; shutdown interrupts the wait
                            _ = tokio::time::sleep(retry_delay) => {}
                            _ = signal.wait() => {
                                return Err(format!(
                                    "shutdown requested after {attempts} startup attempts: {error}"
                                ));
                            }
                        }
                    }
                    None => return Err(error.to_string()),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_startup_connection_retries_until_shutdown_interrupts_it() {
        let signal = cog_core::ShutdownSignal::new();
        let trigger = signal.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            trigger.trigger();
        });
        let mut attempts = 0u64;
        let error = connect_retrying(
            "postgres://user:pass@127.0.0.1:1/none",
            1,
            Duration::from_secs(30),
            Some(&signal),
            |attempt, _| attempts = attempt,
        )
        .await
        .expect_err("shutdown must stop the startup retry loop");
        assert!(attempts >= 1);
        assert!(error.contains("shutdown requested after"), "{error}");
    }
}
