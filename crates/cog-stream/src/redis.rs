//! Redis Streams-backed [`MessageBackend`] implementation.
//!
//! Refusals the read loops count are classified by the server's own error code,
//! because the same code answers both a group that does not exist yet and one
//! that is gone for good, and a counter that pools them admits no threshold.
//! The live tests below take both causes from the server rather than from a
//! fixture, since a fixture only proves the counter files what it is told.
//!
//! principle: feedback_two_opposite_causes_pooled_into_one_counter_admit_no_threshold

use crate::redis_endpoint::Endpoint;
use async_trait::async_trait;
use redis::aio::ConnectionManager;
use redis::{AsyncCommands, RedisError};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::read_health::{ReadHealth, ReadRefusal};
use cog_core::config::RedisConnectBudget;
use cog_core::{MessageBackend, MessageStream, SFError, SFResult};

/// Upper bound on how many over-threshold entries one measurement lists. The
/// total pending count is exact either way; the over-threshold pair below
/// saturates at this page, and a saturated page is itself the finding — it
/// means the reclaim path has stopped taking anything back, which the
/// reported age says just as plainly.
// cap: fixed — 一页列出的超阈值条目上限；满页本身就是「回收路径不干活」的读数
// keep: 删掉后一页列出全部超阈值条目，读数本身被撑爆；由「满页即回收路径不干活」兜住
const PENDING_STATS_PAGE: usize = 1024;

/// How long past its own block period a stream read may wait for a reply before
/// the connection takes it as lost.
///
/// The block period is the server's promise to answer even when there is
/// nothing to deliver, so anything beyond it means the answer is gone. The
/// margin covers a busy server and a restart of the peer, and is deliberately
/// not tight: a read wrongly declared lost is retried, re-delivered from the
/// pending list and counted, which is noise, while a read left to the kernel is
/// a process that stops consuming for minutes.
// cap: fixed — 服务器承诺有答案的宽限；误判丢失的代价是重投一次的噪声
// keep: 删掉后服务器还没答就判丢失，重投变成噪声；由「服务器承诺的宽限」兜住
const READ_RESPONSE_GRACE_MS: u64 = 15_000;

/// Redis Streams-backed [`MessageBackend`].
///
/// Hidden from the docs because the backend is chosen by the deployment's
/// configuration, never by a caller naming the type: consumers hold a
/// [`MessageBackend`], so the concrete type is an implementation detail rather
/// than part of the API this crate promises to keep stable.
#[doc(hidden)]
pub struct RedisMessageBackend {
    /// Source of clients for this backend's connections. URL mode opens what
    /// it names; sentinel mode asks the sentinels on every reopen, so a
    /// failover moves the read loops with the master.
    endpoint: Arc<Endpoint>,
    /// 发布侧的连接。换主后由 [`Self::replace_connection`] 换掉，读循环各用
    /// 自己的连接、不经过这里。
    connection: tokio::sync::RwLock<ConnectionManager>,
    /// Read health of every consumer this backend handed a stream to.
    health: Arc<ReadHealth>,
    /// Block periods the read loops issue with, from the deployment's config.
    /// Held as `usize` because that is what the read command takes; the config
    /// itself stays in milliseconds.
    read_block_ms: usize,
    resume_block_ms: usize,
    /// Where a caller says "stop reading" to the loop `subscribe` opened, keyed
    /// by stream and group.
    ///
    /// The loop reads this between requests, never while one is on the wire: a
    /// cancelled `XREADGROUP` can have been answered, and the message the
    /// server already put in the pending list would then be lost without an ack.
    stops: Mutex<HashMap<(String, String), Arc<AtomicBool>>>,
}

impl RedisMessageBackend {
    /// Backend reading at the configured block periods' defaults.
    pub async fn new(redis_url: &str) -> SFResult<Self> {
        Self::with_block_periods(
            redis_url,
            cog_core::config::DEFAULT_REDIS_READ_BLOCK_MS,
            cog_core::config::DEFAULT_REDIS_READ_RESUME_BLOCK_MS,
            Arc::new(ReadHealth::new(
                cog_core::config::DEFAULT_REDIS_READ_BLOCK_MS,
            )),
        )
        .await
    }

    /// Backend whose consumers read with the given block periods and report
    /// their health into `health`.
    ///
    /// The periods are the consumer's quiet period: a stream with nothing to
    /// deliver still answers every block, so a consumer that goes silent for
    /// several blocks is failing rather than idle. Passing them in keeps the
    /// value in the deployment's configuration and lets the same value be
    /// published as the bound the staleness rule compares against.
    ///
    /// `health` is owned by the caller rather than by the backend so the same
    /// record is both written by the read loops and published as readings: a
    /// record created here and published from elsewhere would be two objects,
    /// and the published one would always be empty.
    pub async fn with_block_periods(
        redis_url: &str,
        read_block_ms: u64,
        resume_block_ms: u64,
        health: Arc<ReadHealth>,
    ) -> SFResult<Self> {
        let endpoint = Arc::new(Endpoint::from_env(redis_url));
        let client = endpoint
            .client()
            .await
            .map_err(|e| SFError::Redis(e.to_string()))?;
        let connection = connect(&client).await?;
        Ok(Self {
            endpoint,
            connection: tokio::sync::RwLock::new(connection),
            health,
            read_block_ms: read_block_ms as usize,
            resume_block_ms: resume_block_ms as usize,
            stops: Mutex::new(HashMap::new()),
        })
    }

    /// Register a fresh stop flag for a read loop and return it.
    ///
    /// Replacing the entry rather than reusing it matters when a name is
    /// subscribed again after its previous consumer was retired: the old loop
    /// holds its own clone and the new one must start unsignalled.
    fn register_stop(&self, subject: &str, group: &str) -> Arc<AtomicBool> {
        let fresh = Arc::new(AtomicBool::new(false));
        let mut stops = self.stops.lock().unwrap_or_else(|e| e.into_inner());
        stops.insert((subject.to_string(), group.to_string()), fresh.clone());
        fresh
    }

    /// The read health of this process's consumers, for publishing.
    pub fn read_health(&self) -> Arc<ReadHealth> {
        Arc::clone(&self.health)
    }

    /// Open a dedicated connection for one long-lived subscription.
    /// Blocking XREADGROUP commands serialize on a multiplexed connection:
    /// sharing one connection across N consumers makes every consumer poll at
    /// most once per N x block-time (observed: dozens of system + agent
    /// consumers slowed backlog drain to ~1 message/minute).
    /// Its own manager means its own socket and its own reconnect as well: one
    /// consumer's dead connection cannot stall the rest.
    /// Replace the shared publish connection with one opened from the current
    /// endpoint. Called when a command fails at the socket level: the sentinel
    /// answer may have moved, and retrying on the old manager would retry the
    /// demoted host.
    async fn replace_connection(&self) -> SFResult<ConnectionManager> {
        let client = self
            .endpoint
            .client()
            .await
            .map_err(|e| SFError::Redis(e.to_string()))?;
        let fresh = connect(&client).await?;
        *self.connection.write().await = fresh.clone();
        Ok(fresh)
    }

    async fn subscribe_connection(&self) -> SFResult<ConnectionManager> {
        let client = self
            .endpoint
            .client()
            .await
            .map_err(|e| SFError::Redis(e.to_string()))?;
        open_read_connection(&client, self.read_block_ms, self.resume_block_ms).await
    }
}

/// Open one read loop's own connection.
///
/// A read loop's command is the one command here that legitimately holds the
/// wire open, so its reply deadline has to clear the block period the loop asked
/// for — otherwise every idle read would read as a refusal. Clear it by a wide
/// margin: the margin costs nothing when the peer is healthy, and when it is
/// not, it is the difference between a loop that counts a lost read and one that
/// waits out the kernel's TCP timeout (measured on 2026-10-22: ten minutes of
/// silence, zero refusals counted, every group of the process stalled at once).
///
/// Free rather than a method because the read loop has to open a replacement
/// from inside its own body, where `self` is no longer reachable: the body is a
/// `'static` stream, so it holds a cloned client rather than the backend.
async fn open_read_connection(
    client: &redis::Client,
    read_block_ms: usize,
    resume_block_ms: usize,
) -> SFResult<ConnectionManager> {
    let block_ms = read_block_ms.max(resume_block_ms) as u64;
    let budget = RedisConnectBudget::from_env()
        .with_response_timeout_ms(block_ms.saturating_add(READ_RESPONSE_GRACE_MS));
    connect_with(client, budget).await
}

/// How long one read may hold the loop before it counts as unanswered.
///
/// The block period plus the same grace the connection's own reply deadline
/// carries: a read that is merely blocked is answered by the server when its
/// block expires, so anything past that margin is a socket that will not answer
/// rather than a stream that has nothing to say.
fn read_deadline(block_ms: usize) -> std::time::Duration {
    std::time::Duration::from_millis((block_ms as u64).saturating_add(READ_RESPONSE_GRACE_MS))
}

/// The connection the next read should use after one failed or went unanswered.
///
/// Opens a replacement rather than handing the same socket back. A failed read
/// leaves a request-reply connection with a reply nobody collected, and every
/// later command on it waits behind that one — retrying on it is what turned a
/// single lost reply into a consumer that never read again. When the replacement
/// cannot be opened the old one is returned: a loop that keeps trying on a
/// possibly-bad socket is better than one that stops, and the next failed read
/// asks again.
async fn reopen_after_failed_read(
    endpoint: &Endpoint,
    read_block_ms: usize,
    resume_block_ms: usize,
    current: ConnectionManager,
    subject: &str,
) -> ConnectionManager {
    let opened = match endpoint.client().await {
        Ok(client) => open_read_connection(&client, read_block_ms, resume_block_ms).await,
        Err(e) => Err(SFError::Redis(e.to_string())),
    };
    match opened {
        Ok(fresh) => fresh,
        Err(e) => {
            tracing::warn!(
                stream = %subject,
                "could not reopen a read connection; keeping the one that failed: {e}"
            );
            current
        }
    }
}

/// A connection that replaces its own socket when the socket dies, built within
/// a budget.
///
/// A bare multiplexed connection does not replace its socket: once the peer
/// closes it, every later command is issued on the same dead socket and fails
/// with the same I/O error, forever (observed in the cluster: a pod repeating
/// "broken pipe" for hours until it was restarted by hand, its consumers frozen
/// on a message stream nobody was reading). The manager swaps the socket in on
/// an I/O error and hands that one error back to the caller, so the next command
/// goes out on a fresh connection — retries that already exist therefore
/// recover, and a command is never issued twice, so a failed publish is never
/// silently duplicated.
///
/// The other half — that this connection is not worth waiting minutes for — is
/// the budget's: the driver's own default configuration retries an unreachable
/// address for minutes (measured at 473 s, recorded as an ignored test on
/// `cog_storage::redis::connect`), and every call site here reads "redis is not
/// reachable" as a reason to degrade rather than a reason to stall. The
/// arithmetic is [`cog_core::config::RedisConnectBudget`]'s, shared with the
/// other crates that open redis connections; only the driver call is repeated,
/// because the manager type cannot cross a contract.
/// One pipeline of XADDs. Returns the raw redis error so the caller can tell an
/// I/O failure (reconnect and retry) from a refusal (report it).
async fn run_batch(
    conn: &mut ConnectionManager,
    subject: &str,
    payloads: &[Vec<u8>],
) -> redis::RedisResult<()> {
    let mut pipe = redis::pipe();
    for payload in payloads {
        pipe.cmd("XADD")
            .arg(subject)
            .arg("*")
            .arg("payload")
            .arg(payload.as_slice());
    }
    let _: Vec<String> = pipe.query_async(conn).await?;
    Ok(())
}

pub(crate) async fn connect_with(
    client: &redis::Client,
    budget: RedisConnectBudget,
) -> SFResult<ConnectionManager> {
    let config = redis::aio::ConnectionManagerConfig::new()
        .set_number_of_retries(budget.retries)
        .set_max_delay(budget.max_delay_ms())
        .set_connection_timeout(budget.attempt_timeout())
        .set_response_timeout(budget.response_timeout());
    ConnectionManager::new_with_config(client.clone(), config)
        .await
        .map_err(|e| SFError::Redis(e.to_string()))
}

/// The budget from the environment: this backend's ordinary connection is not a
/// blocking one, so it takes the defaults as read.
pub(crate) async fn connect(client: &redis::Client) -> SFResult<ConnectionManager> {
    connect_with(client, RedisConnectBudget::from_env()).await
}

/// Create a stream's consumer group, tolerating the group already being there.
///
/// `0` rather than `$`, and the difference is a silent loss rather than a
/// preference. A group created at `$` is positioned at the stream's tip, so
/// every entry already in the stream is skipped: it is never handed to this
/// group and never will be, and the group reports itself caught up while it
/// happens. Measured on a live Redis 7.4 with three entries in a group-less
/// stream: creating at `$` answered `OK`, delivered nothing, and reported
/// `lag 0`; creating the same group at `0` reported `lag 3` and handed all
/// three out. The two states are indistinguishable from the readings an
/// operator has — `pending 0`, `length 0` after the next ack, and `entries-read`
/// back-filled to `entries-added` the moment the group catches up.
///
/// The comment this replaces argued the opposite: that a stream still holding
/// entries is one this process already consumed from, and replaying it would
/// deliver work already handled. That holds only for a stream that outlives its
/// own group's handling of it, and these queues are not that. A group is
/// recreated here whenever it disappears — the server restarts without the key,
/// the key is dropped, [`recover_refused_read`] puts it back after a `NOGROUP`
/// — and it is created for the first time whenever a producer has already been
/// writing to a queue whose only reader had not started yet. In both cases the
/// entries in the stream are work **nobody** has been handed, not work already
/// handled. The ready queue makes the second case routine rather than rare: the
/// publisher of a deployment that does not read the process-local ready stream
/// writes to it anyway, so that stream can hold a backlog before any reader
/// exists.
///
/// Replay is the cheap half of the trade the trait already made. Delivery is
/// at-least-once and every consumer of this trait answers a message whose work
/// is no longer current by acking it without re-running it, so handing out an
/// entry twice costs one refusal; skipping one costs the work, permanently, and
/// with no reading that says so — `lag` reports zero for exactly the state
/// where a batch was skipped. The replay is bounded rather than historical:
/// [`trim_handled_prefix`] removes an entry as soon as every group has acked
/// it, so what a new group replays from `0` is what is still outstanding, not
/// the stream's lifetime traffic.
///
/// `BUSYGROUP` is what keeps this idempotent: an existing group keeps its own
/// position, so `0` only ever decides where a group that is being created now
/// starts.
async fn ensure_stream_group(
    conn: &mut ConnectionManager,
    stream: &str,
    group: &str,
) -> SFResult<()> {
    let result: Result<(), RedisError> = redis::cmd("XGROUP")
        .arg("CREATE")
        .arg(stream)
        .arg(group)
        .arg("0")
        .arg("MKSTREAM")
        .query_async(conn)
        .await;
    match result {
        Ok(()) => Ok(()),
        Err(e) if e.code() == Some("BUSYGROUP") => {
            // Group already exists from a previous pod/session; treat as
            // idempotent success so consumers can resume from the last
            // acknowledged ID instead of exiting.
            Ok(())
        }
        Err(e) => Err(SFError::Redis(e.to_string())),
    }
}

/// Put the group back when a read says it is gone, and answer what the read was.
///
/// A group can disappear under a live consumer — the server restarted without
/// the stream key, or someone deleted it — and `XREADGROUP` then answers
/// `NOGROUP` to every attempt for as long as the process runs: nothing else
/// recreates a group, and the read loop's backoff only spaces the failures out.
/// Creating it again is the same idempotent call `subscribe` makes before the
/// first read, so the loop makes it itself and resumes.
///
/// Nothing else about a refused read changes. The caller still counts it — the
/// recovery says the next read will not be refused for this reason, not that
/// this one was not — and every other refusal is left alone, because a
/// transport or server error is the connection's problem and recreating a group
/// over it would be a guess at somebody else's state.
async fn recover_refused_read<F, Fut>(refusal: ReadRefusal, recreate: F) -> ReadRefusal
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = SFResult<()>>,
{
    if refusal == ReadRefusal::NoGroup {
        if let Err(e) = recreate().await {
            tracing::warn!(
                error = %e,
                "could not create the consumer group after a NOGROUP read; the next read will be refused again"
            );
        }
    }
    refusal
}

/// A server error that means this socket points at a demoted replica after a
/// Sentinel failover; the command must be retried on a freshly resolved master.
fn is_failover_error(error: &RedisError) -> bool {
    error.code() == Some("READONLY") || error.to_string().contains("READONLY")
}

fn is_reconnectable(error: &RedisError) -> bool {
    error.is_io_error() || error.is_connection_dropped() || is_failover_error(error)
}

#[async_trait]
impl MessageBackend for RedisMessageBackend {
    async fn payload_limit(&self, _subject: &str) -> SFResult<Option<usize>> {
        // Redis Streams 不按「一条消息多少字节」拒绝：它服从 maxmemory 策略，
        // 那是整实例的容量面而不是单条载荷的界。所以这里没有界可报，而不是报 0。
        Ok(None)
    }

    async fn publish(&self, subject: &str, payload: &[u8]) -> SFResult<()> {
        let mut conn = self.connection.read().await.clone();
        match conn.xadd(subject, "*", &[("payload", payload)]).await {
            Ok::<String, RedisError>(_) => Ok(()),
            Err(e) if is_reconnectable(&e) => {
                let mut fresh = self.replace_connection().await?;
                let _: String = fresh
                    .xadd(subject, "*", &[("payload", payload)])
                    .await
                    .map_err(|e: RedisError| SFError::Redis(e.to_string()))?;
                Ok(())
            }
            Err(e) => Err(SFError::Redis(e.to_string())),
        }
    }

    async fn publish_batch(&self, subject: &str, payloads: &[Vec<u8>]) -> SFResult<()> {
        if payloads.is_empty() {
            return Ok(());
        }
        let mut conn = self.connection.read().await.clone();
        match run_batch(&mut conn, subject, payloads).await {
            Ok(()) => Ok(()),
            Err(e) if is_reconnectable(&e) => {
                let mut fresh = self.replace_connection().await?;
                run_batch(&mut fresh, subject, payloads)
                    .await
                    .map_err(|e: RedisError| SFError::Redis(e.to_string()))
            }
            Err(e) => Err(SFError::Redis(e.to_string())),
        }
    }

    async fn subscribe(&self, subject: &str, group: &str) -> SFResult<MessageStream> {
        let conn = self.subscribe_connection().await?;
        let subject = subject.to_string();
        let group = group.to_string();

        // XREADGROUP fails with NOGROUP when the group does not exist yet
        // (fresh stream or first consumer after a restart). Group creation is
        // idempotent (BUSYGROUP tolerated), so always ensure it up front.
        if let Err(e) = self.create_consumer_group(&subject, &group).await {
            tracing::warn!(
                "create consumer group failed, trying XREADGROUP anyway: {}",
                e
            );
        }

        // The read loop retries inside the stream instead of yielding Err:
        // try_unfold terminates permanently on Err, and consumer loops treat
        // the following None as a clean exit — one transient Redis error then
        // stalls the consumer group silently until the pod restarts (observed:
        // groups frozen for days while lag piled up).
        //
        // Retrying in place is only half of it: a loop that never recovers
        // looks exactly like an idle one from outside. The guard and the health
        // record are the other half — they are what says, in the observation
        // surface, that this consumer has not been answered for a while. Every
        // write goes through this loop's own guard, which is what keeps two
        // loops on one stream from writing into each other's row.
        let health = self.read_health();
        let guard = ReadHealth::track(&health, &subject, &group);
        let block_ms = self.read_block_ms;
        let stop = self.register_stop(&subject, &group);
        // What a replacement connection is opened from. The body below is a
        // `'static` stream, so the backend is out of reach by then and these
        // three are the whole of what `subscribe_connection` needs.
        let reopen_endpoint = self.endpoint.clone();
        let reopen_read_block_ms = self.read_block_ms;
        let reopen_resume_block_ms = self.resume_block_ms;
        let read_deadline = read_deadline(block_ms);
        let stream = futures::stream::try_unfold(
            (conn, 0u64, guard, stop),
            move |(mut conn, mut backoff, guard, stop)| {
                let subject = subject.clone();
                let group = group.clone();
                let reopen_endpoint = reopen_endpoint.clone();
                async move {
                    loop {
                        // Asked between reads, not raced against one: the read
                        // below has already been answered when it returns, so a
                        // stop seen here costs at most one block period and
                        // leaves nothing delivered-but-unacked.
                        if stop.load(Ordering::Relaxed) {
                            tracing::debug!(
                                stream = %subject,
                                group = %group,
                                "read loop stopped by request"
                            );
                            return Ok(None);
                        }
                        // roundtrip: 一次阻塞读（服务端读指针不动）
                        let read = tokio::time::timeout(
                            read_deadline,
                            group_read(&mut conn, &subject, &group, ">", block_ms),
                        )
                        .await;
                        // A read that outlives its own block period was not
                        // answered, and a request-reply socket that stopped
                        // answering does not start again: every later command
                        // queues behind the one still on the wire, so retrying on
                        // this connection turns one lost reply into a consumer
                        // that is silent for as long as the process lives. It
                        // shows as nothing at all — no error to count, no lag
                        // moving — which is why this is a deadline here and not
                        // only the driver's own timeout (measured 2026-11-06:
                        // the process-local ready stream delivered nothing for
                        // nineteen hours with 1,369 entries queued behind it,
                        // while a group created on the same key read the head of
                        // the stream immediately).
                        //
                        // A read dropped at the deadline may have been answered
                        // after all, and its entry would then be pending and
                        // unacked rather than lost: the claim path that already
                        // re-runs idle pending entries is what recovers it. That
                        // is the cheaper of the two mistakes — the other one is
                        // a consumer that never reads again.
                        match read {
                            Ok(Ok(Some(item))) => {
                                guard.note_ok();
                                return Ok(Some((item, (conn, 0, guard, stop))));
                            }
                            Ok(Ok(None)) => {
                                guard.note_ok();
                                backoff = 0;
                            }
                            Ok(Err(e)) => {
                                let refusal = read_refusal(&e);
                                guard.note_failure(refusal);
                                tracing::warn!(
                                    stream = %subject,
                                    "XREADGROUP failed, reopening the read connection: {e}"
                                );
                                // Replaced first, repaired second: the repair
                                // is another command on this socket, and a
                                // socket that just failed is the one least
                                // likely to answer it. Doing it in this order
                                // also means the group is created through the
                                // connection the retry will actually use.
                                conn = reopen_after_failed_read(
                                    &reopen_endpoint,
                                    reopen_read_block_ms,
                                    reopen_resume_block_ms,
                                    conn,
                                    &subject,
                                )
                                .await;
                                recover_refused_read(refusal, || {
                                    ensure_stream_group(&mut conn, &subject, &group)
                                })
                                .await;
                                backoff = sleep_backoff(backoff).await;
                            }
                            Err(_elapsed) => {
                                guard.note_failure(ReadRefusal::Other);
                                tracing::warn!(
                                    stream = %subject,
                                    block_ms,
                                    "XREADGROUP was not answered within its block period, \
                                     reopening the read connection"
                                );
                                conn = reopen_after_failed_read(
                                    &reopen_endpoint,
                                    reopen_read_block_ms,
                                    reopen_resume_block_ms,
                                    conn,
                                    &subject,
                                )
                                .await;
                                backoff = sleep_backoff(backoff).await;
                            }
                        }
                    }
                }
            },
        );

        Ok(Box::pin(stream))
    }

    async fn stop_stream(&self, subject: &str, group: &str) {
        let flag = {
            let stops = self.stops.lock().unwrap_or_else(|e| e.into_inner());
            stops
                .get(&(subject.to_string(), group.to_string()))
                .map(Arc::clone)
        };
        match flag {
            Some(flag) => flag.store(true, Ordering::Relaxed),
            // No loop is reading this pair in this process. Nothing to stop,
            // and nothing to report: a caller retiring an agent whose consumer
            // already ended is the normal case when the loop failed on start.
            None => tracing::debug!(
                stream = %subject,
                group = %group,
                "stop requested for a stream this process is not reading"
            ),
        }
    }

    async fn delete_stream(&self, subject: &str) -> SFResult<()> {
        // DEL rather than one XDEL per id: deleting the key is also what drops
        // the consumer groups it carries, and a stream left with no entries but
        // with groups still attached is a set of pending ids pointing at
        // nothing. The entries are discarded on purpose -- the caller owns this
        // stream and is its only reader, so there is no position to steal.
        let removed: u64 = redis::cmd("DEL")
            .arg(subject)
            .query_async(&mut self.connection.read().await.clone())
            .await
            .map_err(|e: RedisError| SFError::Redis(e.to_string()))?;
        tracing::debug!(subject = %subject, removed, "deleted a stream this process owns");
        Ok(())
    }

    async fn subscribe_from(
        &self,
        subject: &str,
        group: &str,
        start_id: &str,
    ) -> SFResult<MessageStream> {
        let conn = self.subscribe_connection().await?;
        let subject = subject.to_string();
        let group = group.to_string();
        let start_id = start_id.to_string();

        // State carries the one-shot start id; the blocking tail reads ">".
        // Errors retry in place for the same reason as `subscribe` above, and
        // the health record is shared with it for the same reason too.
        let health = self.read_health();
        let guard = ReadHealth::track(&health, &subject, &group);
        let read_block_ms = self.read_block_ms;
        let resume_block_ms = self.resume_block_ms;
        let reopen_endpoint = self.endpoint.clone();
        let stream = futures::stream::try_unfold(
            (conn, Some(start_id), 0u64, guard),
            move |(mut conn, mut first_id, mut backoff, guard)| {
                let subject = subject.clone();
                let group = group.clone();
                let reopen_endpoint = reopen_endpoint.clone();
                async move {
                    loop {
                        let id = first_id.clone().unwrap_or_else(|| ">".to_string());
                        let block_ms = if first_id.is_some() {
                            resume_block_ms
                        } else {
                            read_block_ms
                        };
                        // Same deadline as `subscribe`: a read that outlives its
                        // own block period is a socket that will not answer, not
                        // a stream with nothing to say, and retrying on that
                        // socket is what makes the silence permanent.
                        // roundtrip: 一次阻塞读（服务端读指针不动）
                        let read = tokio::time::timeout(
                            read_deadline(block_ms),
                            group_read(&mut conn, &subject, &group, &id, block_ms),
                        )
                        .await;
                        match read {
                            Ok(Ok(Some(item))) => {
                                guard.note_ok();
                                return Ok(Some((item, (conn, None, 0, guard))));
                            }
                            Ok(Ok(None)) => {
                                guard.note_ok();
                                first_id = None;
                                backoff = 0;
                            }
                            Ok(Err(e)) => {
                                let refusal = read_refusal(&e);
                                guard.note_failure(refusal);
                                tracing::warn!(
                                    stream = %subject,
                                    "XREADGROUP failed, reopening the read connection: {e}"
                                );
                                conn = reopen_after_failed_read(
                                    &reopen_endpoint,
                                    read_block_ms,
                                    resume_block_ms,
                                    conn,
                                    &subject,
                                )
                                .await;
                                recover_refused_read(refusal, || {
                                    ensure_stream_group(&mut conn, &subject, &group)
                                })
                                .await;
                                backoff = sleep_backoff(backoff).await;
                            }
                            Err(_elapsed) => {
                                guard.note_failure(ReadRefusal::Other);
                                tracing::warn!(
                                    stream = %subject,
                                    block_ms,
                                    "XREADGROUP was not answered within its block period, \
                                     reopening the read connection"
                                );
                                conn = reopen_after_failed_read(
                                    &reopen_endpoint,
                                    read_block_ms,
                                    resume_block_ms,
                                    conn,
                                    &subject,
                                )
                                .await;
                                backoff = sleep_backoff(backoff).await;
                            }
                        }
                    }
                }
            },
        );

        Ok(Box::pin(stream))
    }

    async fn create_consumer_group(&self, stream: &str, group: &str) -> SFResult<()> {
        let mut conn = self.connection.read().await.clone();
        ensure_stream_group(&mut conn, stream, group).await
    }

    async fn ack(&self, stream: &str, group: &str, ids: &[String]) -> SFResult<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let mut conn = self.connection.read().await.clone();
        let ack: redis::RedisResult<i64> = conn.xack(stream, group, ids).await;
        let _: i64 = match ack {
            Ok(value) => value,
            Err(e) if is_reconnectable(&e) => {
                let mut fresh = self.replace_connection().await?;
                fresh
                    .xack(stream, group, ids)
                    .await
                    .map_err(|e: RedisError| SFError::Redis(e.to_string()))?
            }
            Err(e) => return Err(SFError::Redis(e.to_string())),
        };
        // An ack is the moment an entry stops being anybody's work, so it is
        // also the moment the stream may stop paying for it. Letting the entry
        // stay makes the stream's length a lifetime traffic counter instead of
        // a queue depth, and the retention is the server's whole memory: one
        // live deployment carried 77 116 entries on a ready stream whose group
        // had acked every one of them.
        //
        // Failing here must not fail the ack: the message is done, and a read
        // loop that sees an error would redeliver work that already finished.
        // What is lost is only the trimming, so the warning names the stream —
        // the same symptom (entries nobody can read) then shows up again on the
        // next ack instead of disappearing into a failed call.
        if let Err(e) = trim_handled_prefix(&mut conn, stream).await {
            tracing::warn!(
                stream = %stream,
                "trim after ack failed; acked entries stay in the stream: {e}"
            );
        }
        Ok(())
    }

    async fn claim_pending(
        &self,
        stream: &str,
        group: &str,
        min_idle_ms: u64,
        count: usize,
    ) -> SFResult<Option<Vec<(String, Vec<u8>)>>> {
        // 认领对象固定为 subscribe 同款 "consumer-1"，保证认领回来的消息
        // 后续 ack（同组同消费者语义）能对上。
        let opts = redis::streams::StreamAutoClaimOptions::default().count(count);
        let reply: redis::streams::StreamAutoClaimReply = self
            .connection
            .read()
            .await
            .clone()
            .xautoclaim_options(
                stream,
                group,
                "consumer-1",
                min_idle_ms as usize,
                "0-0",
                opts,
            )
            .await
            .map_err(|e: RedisError| SFError::Redis(e.to_string()))?;
        let mut messages = Vec::new();
        for item in reply.claimed {
            if let Some(redis::Value::BulkString(b)) = item.map.get("payload") {
                messages.push((item.id, b.clone()));
            }
        }
        Ok(Some(messages))
    }

    async fn pending_stats(
        &self,
        stream: &str,
        group: &str,
        idle_threshold_ms: u64,
    ) -> SFResult<Option<cog_core::PendingStats>> {
        let mut conn = self.connection.read().await.clone();

        // Summary form: total pending. Read first so the two commands that
        // follow — which list entries — are only issued against a non-empty
        // PEL, and so a total that exceeds what one page can list is still
        // reported truthfully.
        //
        // XPENDING against a consumer group that does not exist yet answers
        // NOGROUP. That is a benign state, not a backend fault: nothing has
        // been delivered to the group, so nothing can be pending for it.
        // Answering it as Err made the pending observer count a measurement
        // failure every time this read raced ahead of group creation — the
        // false positive behind stream_pending_measure_failing. subscribe()
        // and spawn_pending_observer both create the group idempotently; this
        // arm keeps the read honest regardless of which of them ran first.
        let summary: redis::Value = match redis::cmd("XPENDING")
            .arg(stream)
            .arg(group)
            .query_async(&mut conn)
            .await
        {
            Ok(value) => value,
            Err(e) if e.code() == Some("NOGROUP") => return Ok(None),
            Err(e) => return Err(SFError::Redis(e.to_string())),
        };
        let count = match &summary {
            redis::Value::Array(items) => match items.first() {
                Some(redis::Value::Int(n)) => (*n).max(0) as u64,
                other => {
                    // An unrecognised shape must not be read as an empty PEL:
                    // "could not tell" and "nothing stranded" are the two
                    // answers this report exists to keep apart.
                    return Err(SFError::Redis(format!(
                        "XPENDING summary had unexpected shape: {other:?}"
                    )));
                }
            },
            other => {
                return Err(SFError::Redis(format!(
                    "XPENDING summary had unexpected shape: {other:?}"
                )))
            }
        };

        let mut stats = cog_core::PendingStats {
            count,
            ..Default::default()
        };
        if count == 0 {
            return Ok(Some(stats));
        }

        // Only entries already past the threshold: the reclaim pass takes back
        // exactly these on its next tick, so anything still listed here at the
        // next measurement is one it failed to take back.
        let entries: redis::Value = redis::cmd("XPENDING")
            .arg(stream)
            .arg(group)
            .arg("IDLE")
            .arg(idle_threshold_ms)
            .arg("-")
            .arg("+")
            .arg(PENDING_STATS_PAGE)
            .query_async(&mut conn)
            .await
            .map_err(|e: RedisError| SFError::Redis(e.to_string()))?;
        let entries = match entries {
            redis::Value::Array(items) => items,
            other => {
                return Err(SFError::Redis(format!(
                    "XPENDING page had unexpected shape: {other:?}"
                )))
            }
        };
        for entry in entries {
            let idle = match entry {
                redis::Value::Array(fields) => fields.get(2).and_then(|v| match v {
                    redis::Value::Int(n) => Some((*n).max(0) as u64),
                    _ => None,
                }),
                _ => None,
            };
            let Some(idle) = idle else {
                return Err(SFError::Redis(
                    "XPENDING entry had unexpected shape".to_string(),
                ));
            };
            stats.unreclaimed_count += 1;
            stats.unreclaimed_oldest_idle_ms = stats.unreclaimed_oldest_idle_ms.max(idle);
        }
        Ok(Some(stats))
    }

    async fn stream_lag(&self, stream: &str, group: &str) -> SFResult<Option<u64>> {
        let mut conn = self.connection.read().await.clone();
        // `xinfo_groups` carries the server's own `lag` (Redis >= 7), which is
        // exactly "entries still waiting to be delivered to this group".
        // NOGROUP is the same benign race `pending_stats` answers with `None`:
        // nothing has been delivered, so nothing can be waiting behind us.
        let reply: redis::streams::StreamInfoGroupsReply = match redis::cmd("XINFO")
            .arg("GROUPS")
            .arg(stream)
            .query_async(&mut conn)
            .await
        {
            Ok(reply) => reply,
            Err(e) if e.code() == Some("NOGROUP") => return Ok(None),
            Err(e) if e.code() == Some("ERR") && e.to_string().contains("no such key") => {
                return Ok(None)
            }
            Err(e) => return Err(SFError::Redis(e.to_string())),
        };
        Ok(reply
            .groups
            .iter()
            .find(|g| g.name == group)
            .and_then(|g| g.lag)
            .map(|lag| lag as u64))
    }

    async fn dlq(&self, stream: &str, msg_id: &str, payload: &[u8], reason: &str) -> SFResult<()> {
        // Redis Streams gets the record appended with XADD rather than
        // published, which is why this is an override and not the default: the
        // entry has to land in a stream the reclaim and read paths already
        // understand. The record itself comes from the shared builder so the
        // two surfaces cannot drift on its fields.
        let record = cog_core::dead_letter_record(msg_id, payload, reason)?;
        let dlq_stream = format!("{}:dlq", stream);
        let _: String = self
            .connection
            .read()
            .await
            .clone()
            .xadd(&dlq_stream, "*", &[("payload", &record as &[u8])])
            .await
            .map_err(|e: RedisError| SFError::Redis(e.to_string()))?;
        Ok(())
    }
}

/// Delete the prefix of `stream` that no consumer group can be handed again.
///
/// `XACK` takes an id out of one group's pending list and nothing else: the
/// entry itself stays in the stream for the life of the key. A stream that has
/// done its job is therefore shaped exactly like a stream with a backlog — one
/// live deployment held 77 116 entries on a ready stream with `lag` 0 and
/// `pending` 0, memory nothing could ever read again on a server with no
/// `maxmemory` to stop it. Length could only mean "work still in the queue" if
/// something removed what left the queue.
///
/// What is safe to remove is decided per group and then the smallest answer
/// wins. A group's floor is the oldest entry still in its pending list, or —
/// when that list is empty — one past the last id it was delivered. Entries
/// below the floor either were acked by that group or were never going to be
/// handed to it at all: an explicit-id `XREADGROUP` reads only the caller's
/// pending list, and a `>` read only starts after the last delivered id, so a
/// group cannot reach below its own floor. Taking the minimum over groups keeps
/// one group's progress from deleting what a slower group still owes.
///
/// The floor also closes the race between the two reads here: an entry handed
/// out after `XINFO`/`XPENDING` answered carries an id above any id they
/// reported, so the trim below it cannot touch a delivery in flight.
async fn trim_handled_prefix(conn: &mut ConnectionManager, stream: &str) -> SFResult<()> {
    let reply: redis::streams::StreamInfoGroupsReply = match redis::cmd("XINFO")
        .arg("GROUPS")
        .arg(stream)
        .query_async(conn)
        .await
    {
        Ok(reply) => reply,
        // No key, or a stream without a group: nothing was ever handed to
        // anybody, so nothing in it is history yet.
        Err(e) if e.code() == Some("NOGROUP") => return Ok(()),
        Err(e) if e.code() == Some("ERR") && e.to_string().contains("no such key") => return Ok(()),
        Err(e) => return Err(SFError::Redis(e.to_string())),
    };

    let mut floor: Option<(u64, u64)> = None;
    for group in &reply.groups {
        let group_floor = if group.pending == 0 {
            next_stream_id(&group.last_delivered_id)
        } else {
            // The oldest id this group was handed and has not acked. One row
            // is enough and the server lists them in id order.
            let rows: Vec<(String, String, u64, u64)> = redis::cmd("XPENDING")
                .arg(stream)
                .arg(&group.name)
                .arg("-")
                .arg("+")
                .arg(1)
                .query_async(conn)
                .await
                .map_err(|e| SFError::Redis(e.to_string()))?;
            match rows.first().and_then(|(id, _, _, _)| parse_stream_id(id)) {
                Some(id) => id,
                // The group says it holds an unacked entry and the listing
                // does not produce one, so the two reads disagree and this
                // function cannot say what is safe. Deleting nothing is the
                // only answer that cannot lose work.
                None => return Ok(()),
            }
        };
        floor = Some(match floor {
            Some(current) => current.min(group_floor),
            None => group_floor,
        });
    }

    let Some(floor) = floor else {
        return Ok(());
    };
    // `MINID` is exclusive: everything strictly below the floor is handled.
    // A floor of 0-1 means no group has been handed anything yet.
    if floor == (0, 1) {
        return Ok(());
    }
    let minid = format!("{}-{}", floor.0, floor.1);
    let _: u64 = redis::cmd("XTRIM")
        .arg(stream)
        .arg("MINID")
        .arg(&minid)
        .query_async(conn)
        .await
        .map_err(|e| SFError::Redis(e.to_string()))?;
    Ok(())
}

/// `ms-seq` of a stream id, or `None` for anything else.
fn parse_stream_id(id: &str) -> Option<(u64, u64)> {
    let (ms, seq) = id.split_once('-')?;
    Some((ms.parse().ok()?, seq.parse().ok()?))
}

/// The first id after `id`.
fn next_stream_id(id: &str) -> (u64, u64) {
    match parse_stream_id(id) {
        Some((ms, seq)) => match seq.checked_add(1) {
            Some(seq) => (ms, seq),
            None => (ms.saturating_add(1), 0),
        },
        // A group that has been handed nothing reports `0-0`; the caller only
        // formats this back, so any id that deletes nothing will do.
        None => (0, 1),
    }
}

async fn group_read(
    conn: &mut ConnectionManager,
    subject: &str,
    group: &str,
    id: &str,
    block_ms: usize,
) -> redis::RedisResult<Option<(String, Vec<u8>)>> {
    let opts = redis::streams::StreamReadOptions::default()
        .group(group, "consumer-1")
        .count(1)
        .block(block_ms);
    let reply = conn.xread_options(&[subject], &[id], &opts).await?;
    Ok(extract_messages(reply).into_iter().next())
}

/// Which of the two `NOGROUP` cases this refusal is, as far as the error says.
///
/// The same code is answered by a group that does not exist yet — the one read
/// that races `create_consumer_group` at startup, which the next attempt wins —
/// and by a group that is gone for good, which the consumer retries against
/// until the pod is replaced. The error cannot tell them apart and this function
/// does not pretend to: it only stops the two from being the same number, so the
/// rate can be read beside how long the consumer has gone unanswered.
///
/// `code()` is the server's own error name and the same test `pending_stats`
/// uses, so one spelling decides this question everywhere in the crate.
fn read_refusal(error: &RedisError) -> ReadRefusal {
    if error.code() == Some("NOGROUP") {
        ReadRefusal::NoGroup
    } else {
        ReadRefusal::Other
    }
}

/// Sleep an exponential backoff (1s→30s cap) and return the next delay.
async fn sleep_backoff(backoff_secs: u64) -> u64 {
    let delay = if backoff_secs == 0 { 1 } else { backoff_secs };
    tokio::time::sleep(std::time::Duration::from_secs(delay)).await;
    delay.saturating_mul(2).min(30)
}

fn extract_messages(reply: redis::streams::StreamReadReply) -> Vec<(String, Vec<u8>)> {
    let mut messages = Vec::new();
    for stream_key in reply.keys {
        for item in stream_key.ids {
            if let Some(payload) = item.map.get("payload") {
                let bytes = match payload {
                    redis::Value::BulkString(b) => b.clone(),
                    redis::Value::SimpleString(s) => s.as_bytes().to_vec(),
                    _ => continue,
                };
                messages.push((item.id.to_string(), bytes));
            }
        }
    }
    messages
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;
    // The tests stand in for an outside client of the server, so they keep
    // using the bare connection the backend no longer does.
    use redis::aio::MultiplexedConnection;
    use std::sync::Arc;

    async fn pending_count(raw: &mut MultiplexedConnection, stream: &str, group: &str) -> i64 {
        let v: redis::Value = redis::cmd("XPENDING")
            .arg(stream)
            .arg(group)
            .query_async(raw)
            .await
            .expect("XPENDING");
        match v {
            redis::Value::Array(a) => match a.first() {
                Some(redis::Value::Int(n)) => *n,
                _ => 0,
            },
            _ => 0,
        }
    }

    #[tokio::test]
    async fn test_redis_publish_and_subscribe() {
        let redis_url = cog_test_support::redis_url();
        let backend = match RedisMessageBackend::new(&redis_url).await {
            Ok(b) => b,
            Err(_) => {
                eprintln!("SKIP: Redis not available");
                return;
            }
        };

        if backend
            .create_consumer_group("cog-test:pubsub", "test-group")
            .await
            .is_err()
        {
            eprintln!("SKIP: Redis XGROUP CREATE failed");
            return;
        }

        backend.publish("cog-test:pubsub", b"hello").await.unwrap();
        let mut stream = backend
            .subscribe("cog-test:pubsub", "test-group")
            .await
            .unwrap();

        let result = tokio::time::timeout(std::time::Duration::from_secs(5), stream.next()).await;

        // A read that stops answering is the failure this test is about: the
        // connection above already ruled out "no Redis here".
        match result {
            Ok(Some(Ok((_, bytes)))) => assert_eq!(bytes, b"hello"),
            other => panic!("expected the published message, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn test_ack_through_dyn_trait_clears_pending() {
        // Regression: ack was an inherent method while the trait supplied a
        // no-op default, so calls through `dyn MessageBackend` compiled fine
        // but never issued XACK — pending messages were redelivered forever.
        let redis_url = cog_test_support::redis_url();
        let raw_client = redis::Client::open(redis_url.as_str()).expect("redis client");
        let mut raw = match raw_client.get_multiplexed_async_connection().await {
            Ok(c) => c,
            Err(_) => {
                eprintln!("SKIP: Redis not available");
                return;
            }
        };
        let stream = "cog-test:dyn-ack";
        let group = "dyn-ack-group";
        let _: i64 = redis::cmd("DEL")
            .arg(stream)
            .query_async(&mut raw)
            .await
            .expect("del");

        let backend: Arc<dyn MessageBackend> =
            Arc::new(RedisMessageBackend::new(&redis_url).await.unwrap());

        backend.publish(stream, b"one").await.unwrap();
        backend.create_consumer_group(stream, group).await.unwrap();
        let mut sub = backend.subscribe(stream, group).await.unwrap();
        let (id, bytes) =
            match tokio::time::timeout(std::time::Duration::from_secs(5), sub.next()).await {
                Ok(Some(Ok(msg))) => msg,
                // The message was published before the group existed, which is
                // the ordering this test can no longer afford to excuse: a read
                // that times out here is the entry having been skipped, not a
                // missing server.
                other => panic!("expected the entry published before the group, got {other:?}"),
            };
        assert_eq!(bytes, b"one");
        assert_eq!(pending_count(&mut raw, stream, group).await, 1);

        backend.ack(stream, group, &[id]).await.unwrap();
        assert_eq!(pending_count(&mut raw, stream, group).await, 0);

        let _: i64 = redis::cmd("DEL")
            .arg(stream)
            .query_async(&mut raw)
            .await
            .expect("del");
    }

    async fn xlen(raw: &mut MultiplexedConnection, stream: &str) -> i64 {
        redis::cmd("XLEN")
            .arg(stream)
            .query_async(raw)
            .await
            .expect("XLEN")
    }

    /// Read `count` messages in order, panicking if they do not arrive.
    ///
    /// It used to answer `None` and every caller turned that into a skip, which
    /// made the one outcome these tests exist to catch — work that was
    /// published and never delivered — indistinguishable from a machine without
    /// Redis. Availability is already settled by the connection the caller
    /// opened above, so a read that stops answering here is the defect.
    async fn read_n(
        backend: &Arc<dyn MessageBackend>,
        stream: &str,
        group: &str,
        count: usize,
    ) -> Vec<(String, Vec<u8>)> {
        let mut sub = backend.subscribe(stream, group).await.expect("subscribe");
        let mut out = Vec::new();
        for _ in 0..count {
            match tokio::time::timeout(std::time::Duration::from_secs(5), sub.next()).await {
                Ok(Some(Ok(msg))) => out.push(msg),
                other => panic!(
                    "{stream}/{group}: expected {count} messages, got {} before {other:?}",
                    out.len()
                ),
            }
        }
        out
    }

    /// 一条流「做完了」不能和「积压着」长得一样。XACK 只把 id 从 PEL 里摘掉，
    /// 条目本身留在流里，于是 XLEN 变成了「历史上发过多少条」：现场一条 ready 流
    /// 上 77116 条全部已 ack、lag 0、pending 0，没有一条还能被递给任何组，而服务器
    /// 没有 maxmemory 来兜底。队列长度要表示「还没做完的活」，就得有人把做完的删掉。
    #[tokio::test]
    async fn acked_entries_leave_the_stream() {
        let redis_url = cog_test_support::redis_url();
        let raw_client = redis::Client::open(redis_url.as_str()).expect("redis client");
        let mut raw = match raw_client.get_multiplexed_async_connection().await {
            Ok(c) => c,
            Err(_) => {
                eprintln!("SKIP: Redis not available");
                return;
            }
        };
        let stream = "cog-test:trim-acked";
        let group = "trim-acked-group";
        let _: i64 = redis::cmd("DEL")
            .arg(stream)
            .query_async(&mut raw)
            .await
            .expect("del");

        let backend: Arc<dyn MessageBackend> =
            Arc::new(RedisMessageBackend::new(&redis_url).await.unwrap());
        backend.create_consumer_group(stream, group).await.unwrap();
        for payload in [b"one".as_slice(), b"two", b"three"] {
            backend.publish(stream, payload).await.unwrap();
        }
        let messages = read_n(&backend, stream, group, 3).await;
        assert_eq!(xlen(&mut raw, stream).await, 3, "三条都在流里，等着被 ack");

        let ids: Vec<String> = messages.into_iter().map(|(id, _)| id).collect();
        backend.ack(stream, group, &ids).await.unwrap();
        assert_eq!(
            xlen(&mut raw, stream).await,
            0,
            "已 ack 的条目仍留在流里：长度变成历史流量而不是排队深度，在没有 maxmemory 的服务器上就是无界增长"
        );

        let _: i64 = redis::cmd("DEL")
            .arg(stream)
            .query_async(&mut raw)
            .await
            .expect("del");
    }

    /// 比最老未 ack 更新的条目即使已 ack 也不许删：裁剪点取各组「最老未 ack」，
    /// 不是「最大已 ack」。取错的话，被删的那条还在 PEL 里等着重投，重投时已经
    /// 没有内容可读了。
    #[tokio::test]
    async fn an_unacked_entry_keeps_the_newer_acked_ones() {
        let redis_url = cog_test_support::redis_url();
        let raw_client = redis::Client::open(redis_url.as_str()).expect("redis client");
        let mut raw = match raw_client.get_multiplexed_async_connection().await {
            Ok(c) => c,
            Err(_) => {
                eprintln!("SKIP: Redis not available");
                return;
            }
        };
        let stream = "cog-test:trim-pending";
        let group = "trim-pending-group";
        let _: i64 = redis::cmd("DEL")
            .arg(stream)
            .query_async(&mut raw)
            .await
            .expect("del");

        let backend: Arc<dyn MessageBackend> =
            Arc::new(RedisMessageBackend::new(&redis_url).await.unwrap());
        backend.create_consumer_group(stream, group).await.unwrap();
        for payload in [b"one".as_slice(), b"two", b"three"] {
            backend.publish(stream, payload).await.unwrap();
        }
        let messages = read_n(&backend, stream, group, 3).await;
        let ids: Vec<String> = messages.into_iter().map(|(id, _)| id).collect();

        // 第一条与第三条 ack，中间那条留着——它才是裁剪点。
        backend
            .ack(stream, group, &[ids[0].clone(), ids[2].clone()])
            .await
            .unwrap();
        assert_eq!(
            pending_count(&mut raw, stream, group).await,
            1,
            "中间那条仍在 PEL 里等重投"
        );
        assert_eq!(
            xlen(&mut raw, stream).await,
            2,
            "只剩它下面那条被删：裁剪点是最老未 ack 的那条，不是最大已 ack 的那条"
        );

        let _: i64 = redis::cmd("DEL")
            .arg(stream)
            .query_async(&mut raw)
            .await
            .expect("del");
    }

    /// 一个组读完了，不代表它对另一个组也是历史。裁剪点取各组下界的最小值：
    /// 只问本组，就会把另一个组还没收到的消息删掉，而那个组永远收不到它们
    /// （`>` 只投递最后投递号之后的条目）。
    #[tokio::test]
    async fn a_group_that_has_not_read_keeps_the_history_alive() {
        let redis_url = cog_test_support::redis_url();
        let raw_client = redis::Client::open(redis_url.as_str()).expect("redis client");
        let mut raw = match raw_client.get_multiplexed_async_connection().await {
            Ok(c) => c,
            Err(_) => {
                eprintln!("SKIP: Redis not available");
                return;
            }
        };
        let stream = "cog-test:trim-two-groups";
        let fast = "trim-two-groups-fast";
        let slow = "trim-two-groups-slow";
        let _: i64 = redis::cmd("DEL")
            .arg(stream)
            .query_async(&mut raw)
            .await
            .expect("del");

        let backend: Arc<dyn MessageBackend> =
            Arc::new(RedisMessageBackend::new(&redis_url).await.unwrap());
        backend.create_consumer_group(stream, fast).await.unwrap();
        for payload in [b"one".as_slice(), b"two", b"three"] {
            backend.publish(stream, payload).await.unwrap();
        }
        // 第二个组从 0 开始建：它欠这三条，而第一个组已经要读完了。
        let _: String = redis::cmd("XGROUP")
            .arg("CREATE")
            .arg(stream)
            .arg(slow)
            .arg("0")
            .query_async(&mut raw)
            .await
            .expect("XGROUP CREATE");

        let messages = read_n(&backend, stream, fast, 3).await;
        let ids: Vec<String> = messages.into_iter().map(|(id, _)| id).collect();
        backend.ack(stream, fast, &ids).await.unwrap();
        assert_eq!(
            xlen(&mut raw, stream).await,
            3,
            "第二个组一条都没收到，这三条对它是待办不是历史"
        );

        // 第二个组补上之后，三条才成为两个组共同的过去。
        let second = read_n(&backend, stream, slow, 3).await;
        let ids: Vec<String> = second.into_iter().map(|(id, _)| id).collect();
        backend.ack(stream, slow, &ids).await.unwrap();
        assert_eq!(
            xlen(&mut raw, stream).await,
            0,
            "两个组都 ack 过之后，条目才是可以删的"
        );

        let _: i64 = redis::cmd("DEL")
            .arg(stream)
            .query_async(&mut raw)
            .await
            .expect("del");
    }

    #[tokio::test]
    async fn test_pending_stats_separates_in_flight_from_abandoned() {
        // The count alone cannot tell a message being processed from one a dead
        // consumer left behind; only the idle threshold can, so the reading is
        // asserted against two thresholds over the same PEL.
        let redis_url = cog_test_support::redis_url();
        let raw_client = redis::Client::open(redis_url.as_str()).expect("redis client");
        let mut raw = match raw_client.get_multiplexed_async_connection().await {
            Ok(c) => c,
            Err(_) => {
                eprintln!("SKIP: Redis not available");
                return;
            }
        };
        let stream = "cog-test:pending-stats";
        let group = "pending-stats-group";
        let _: i64 = redis::cmd("DEL")
            .arg(stream)
            .query_async(&mut raw)
            .await
            .expect("del");

        let backend: Arc<dyn MessageBackend> =
            Arc::new(RedisMessageBackend::new(&redis_url).await.unwrap());
        backend.create_consumer_group(stream, group).await.unwrap();

        // Nothing has been delivered, so the PEL is empty and both figures are
        // zero rather than absent: this backend does hold pending state.
        let empty = backend
            .pending_stats(stream, group, 0)
            .await
            .expect("pending_stats on empty PEL")
            .expect("streams backend reports pending state");
        assert_eq!(empty.count, 0);
        assert_eq!(empty.unreclaimed_count, 0);
        assert_eq!(empty.unreclaimed_oldest_idle_ms, 0);

        backend.publish(stream, b"one").await.unwrap();
        let mut sub = backend.subscribe(stream, group).await.unwrap();
        let (id, bytes) =
            match tokio::time::timeout(std::time::Duration::from_secs(5), sub.next()).await {
                Ok(Some(Ok(msg))) => msg,
                // The group was created first here, so this entry is owed to it.
                other => panic!("expected the entry published after the group, got {other:?}"),
            };
        assert_eq!(bytes, b"one");

        // Delivered and not yet acked: pending, but nothing a reclaim pass
        // running on its current threshold would take back from a live
        // consumer — which is what a generous threshold must report.
        let in_flight = backend
            .pending_stats(stream, group, 600_000)
            .await
            .expect("pending_stats with a generous threshold")
            .expect("streams backend reports pending state");
        assert_eq!(in_flight.count, 1);
        assert_eq!(
            in_flight.unreclaimed_count, 0,
            "an entry still inside the threshold is in flight, not abandoned"
        );

        // The same entry against a threshold of zero is past it, so it is
        // exactly the work a reclaim pass would take back.
        let abandoned = backend
            .pending_stats(stream, group, 0)
            .await
            .expect("pending_stats with a zero threshold")
            .expect("streams backend reports pending state");
        assert_eq!(abandoned.count, 1);
        assert_eq!(abandoned.unreclaimed_count, 1);

        backend.ack(stream, group, &[id]).await.unwrap();
        let acked = backend
            .pending_stats(stream, group, 0)
            .await
            .expect("pending_stats after ack")
            .expect("streams backend reports pending state");
        assert_eq!(acked.count, 0);
        assert_eq!(acked.unreclaimed_count, 0);

        let _: i64 = redis::cmd("DEL")
            .arg(stream)
            .query_async(&mut raw)
            .await
            .expect("del");
    }

    #[tokio::test]
    async fn test_blocked_subscription_does_not_head_of_line_block_others() {
        // Regression: subscriptions shared one multiplexed connection, and a
        // blocked XREADGROUP on an empty stream stalled every other consumer
        // on the same connection until its block expired.
        let redis_url = cog_test_support::redis_url();
        let raw_client = redis::Client::open(redis_url.as_str()).expect("redis client");
        let mut raw = match raw_client.get_multiplexed_async_connection().await {
            Ok(c) => c,
            Err(_) => {
                eprintln!("SKIP: Redis not available");
                return;
            }
        };
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let idle_stream = format!("cog-test:hol-idle-{suffix}");
        let busy_stream = format!("cog-test:hol-busy-{suffix}");
        let idle_group = format!("hol-idle-{suffix}");
        let busy_group = format!("hol-busy-{suffix}");
        for k in [&idle_stream, &busy_stream] {
            let _: i64 = redis::cmd("DEL")
                .arg(k)
                .query_async(&mut raw)
                .await
                .unwrap();
        }

        let backend: Arc<dyn MessageBackend> =
            Arc::new(RedisMessageBackend::new(&redis_url).await.unwrap());
        backend
            .create_consumer_group(&idle_stream, &idle_group)
            .await
            .unwrap();
        backend
            .create_consumer_group(&busy_stream, &busy_group)
            .await
            .unwrap();

        // Long-lived blocked read on the empty stream.
        let idle_backend = backend.clone();
        let idle_stream_task = idle_stream.clone();
        let idle_group_task = idle_group.clone();
        let idle_handle = tokio::spawn(async move {
            let mut sub = idle_backend
                .subscribe(&idle_stream_task, &idle_group_task)
                .await
                .unwrap();
            cog_core::ignore_lost!(
                tokio::time::timeout(std::time::Duration::from_secs(8), sub.next()).await
            );
        });
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;

        // A message on the other stream must arrive immediately, not wait for
        // the idle reader's 5s block to expire.
        backend.publish(&busy_stream, b"b").await.unwrap();
        let mut busy_sub = backend.subscribe(&busy_stream, &busy_group).await.unwrap();
        match tokio::time::timeout(std::time::Duration::from_secs(3), busy_sub.next()).await {
            Ok(Some(Ok((_, bytes)))) => assert_eq!(bytes, b"b"),
            other => panic!("blocked subscription head-of-line blocked peer: {other:?}"),
        }

        idle_handle.abort();
        for k in [&idle_stream, &busy_stream] {
            let _: i64 = redis::cmd("DEL")
                .arg(k)
                .query_async(&mut raw)
                .await
                .unwrap();
        }
    }

    /// The two causes are told apart by the server's own error name, so the
    /// inputs have to come from the server.
    ///
    /// A fixture that hands `note_failure` a cause it picked itself would only
    /// prove the counter files what it is given, and the question is which
    /// cause a real refusal is given. Both halves are read off live replies:
    /// `XREADGROUP` against a stream whose group was never created answers
    /// `NOGROUP`, and the same command with an id the server will not parse
    /// answers `ERR` — neither `Test` nor a malformed string, the two errors
    /// this crate sees in the field.
    #[tokio::test]
    async fn a_live_refusal_is_filed_by_the_servers_own_error_code() {
        let redis_url = cog_test_support::redis_url();
        let raw_client = redis::Client::open(redis_url.as_str()).expect("redis client");
        let mut raw = match raw_client.get_multiplexed_async_connection().await {
            Ok(c) => c,
            Err(_) => {
                eprintln!("SKIP: Redis not available");
                return;
            }
        };
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let stream = format!("cog-test:refusal-{suffix}");
        let group = format!("refusal-{suffix}");
        let _: i64 = redis::cmd("DEL")
            .arg(stream.as_str())
            .query_async(&mut raw)
            .await
            .expect("del");

        let backend = RedisMessageBackend::new(&redis_url).await.unwrap();
        let mut conn = backend.connection.read().await.clone();

        // The stream exists, the group does not: the read that races group
        // creation, which is the benign case the label has to separate.
        backend.publish(&stream, b"one").await.unwrap();
        let e = group_read(&mut conn, &stream, &group, ">", 0)
            .await
            .expect_err("reading a group that does not exist is refused");
        assert_eq!(
            e.code(),
            Some("NOGROUP"),
            "the server's own code, not this test's idea of it: {e}"
        );
        assert_eq!(
            read_refusal(&e),
            ReadRefusal::NoGroup,
            "a group that does not exist yet has to be counted apart from the \
             refusals that never clear: {e}"
        );

        // Now the group exists and the refusal is of another kind entirely.
        backend
            .create_consumer_group(&stream, &group)
            .await
            .unwrap();
        let e = group_read(&mut conn, &stream, &group, "not-an-id", 0)
            .await
            .expect_err("an unparsable id is refused");
        assert_ne!(
            read_refusal(&e),
            ReadRefusal::NoGroup,
            "only the server's NOGROUP goes under that label, and this one is \
             {e:?}"
        );

        let _: i64 = redis::cmd("DEL")
            .arg(stream.as_str())
            .query_async(&mut raw)
            .await
            .expect("del");
    }

    /// A refused read is fixed by the loop that saw it, and only one kind is.
    ///
    /// `NOGROUP` is answered to every read after a group disappears, so nothing
    /// but a create ends it: the loop has to make that create itself. Every
    /// other refusal is the connection's or the server's, and creating a group
    /// over it would be a guess at somebody else's state.
    ///
    /// The refusal comes back either way: the recovery says the next read will
    /// not be refused for this reason, not that this one was not.
    #[tokio::test]
    async fn only_a_missing_group_is_put_back() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let calls = Arc::new(AtomicUsize::new(0));

        let other = Arc::clone(&calls);
        let refusal = recover_refused_read(ReadRefusal::Other, || async move {
            other.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .await;
        assert_eq!(refusal, ReadRefusal::Other);
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "a transport failure is not a missing group"
        );

        let missing = Arc::clone(&calls);
        let refusal = recover_refused_read(ReadRefusal::NoGroup, || async move {
            missing.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .await;
        assert_eq!(
            refusal,
            ReadRefusal::NoGroup,
            "the refusal still belongs in the counter"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    /// The create is its own round trip and can fail: a server that went away
    /// between the read and the create must leave the loop counting and
    /// retrying rather than panicking or forgetting the refusal.
    #[tokio::test]
    async fn a_create_that_fails_leaves_the_refusal_counted() {
        let refusal = recover_refused_read(ReadRefusal::NoGroup, || async {
            Err(SFError::Redis("connection refused".into()))
        })
        .await;
        assert_eq!(refusal, ReadRefusal::NoGroup);
    }

    /// The recovery against a live server, because the question is whether the
    /// server accepts the create the loop makes — a group deleted together with
    /// its stream key is exactly the shape a redis restart leaves behind.
    #[tokio::test]
    async fn a_group_lost_with_its_stream_is_put_back_by_the_recovery() {
        let redis_url = cog_test_support::redis_url();
        let raw_client = redis::Client::open(redis_url.as_str()).expect("redis client");
        let mut raw = match raw_client.get_multiplexed_async_connection().await {
            Ok(c) => c,
            Err(_) => {
                eprintln!("SKIP: Redis not available");
                return;
            }
        };
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let stream = format!("cog-test:lost-group-{suffix}");
        let group = format!("lost-{suffix}");
        let _: i64 = redis::cmd("DEL")
            .arg(stream.as_str())
            .query_async(&mut raw)
            .await
            .expect("del");

        let backend = RedisMessageBackend::new(&redis_url).await.unwrap();
        let mut conn = backend.connection.read().await.clone();
        backend
            .create_consumer_group(&stream, &group)
            .await
            .unwrap();

        // The key goes away and the group goes with it.
        let _: i64 = redis::cmd("DEL")
            .arg(stream.as_str())
            .query_async(&mut raw)
            .await
            .expect("del");
        let e = group_read(&mut conn, &stream, &group, ">", 0)
            .await
            .expect_err("a group that went with its stream is gone");
        assert_eq!(read_refusal(&e), ReadRefusal::NoGroup, "{e}");

        let refusal = recover_refused_read(read_refusal(&e), || {
            ensure_stream_group(&mut conn, &stream, &group)
        })
        .await;
        assert_eq!(refusal, ReadRefusal::NoGroup);

        // Answered, not refused: an empty stream under a live group is nil.
        // A short block rather than 0, which the server reads as "block for
        // ever" rather than "do not block".
        group_read(&mut conn, &stream, &group, ">", 100)
            .await
            .expect("the group is back");

        // And it delivers what is published after the loss, which is the point
        // of putting it back rather than waiting for the pod to be replaced.
        backend.publish(&stream, b"after-the-loss").await.unwrap();
        let item = group_read(&mut conn, &stream, &group, ">", 100)
            .await
            .unwrap();
        assert_eq!(
            item.map(|(_, payload)| payload),
            Some(b"after-the-loss".to_vec())
        );

        let _: i64 = redis::cmd("DEL")
            .arg(stream.as_str())
            .query_async(&mut raw)
            .await
            .expect("del");
    }

    /// The loop itself, not the helper: a group that disappears under a live
    /// consumer has to come back without the pod being replaced.
    ///
    /// Nothing else recreates a group, so a loop that only backs off answers
    /// `NOGROUP` for the rest of its life while the producers keep publishing
    /// into a stream nobody is reading — the state the cluster was found in
    /// after redis restarted under it. The messages go out in a loop because
    /// the create begins at the stream's tail: the one this test can claim is
    /// the one published after the loop put the group back, and when that
    /// happens depends on the loop's own block period and backoff. A loop that
    /// never recovers delivers none of them.
    #[tokio::test]
    async fn a_live_loop_recovers_the_group_it_lost() {
        let redis_url = cog_test_support::redis_url();
        let raw_client = redis::Client::open(redis_url.as_str()).expect("redis client");
        let mut raw = match raw_client.get_multiplexed_async_connection().await {
            Ok(c) => c,
            Err(_) => {
                eprintln!("SKIP: Redis not available");
                return;
            }
        };
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let stream = format!("cog-test:loop-recovery-{suffix}");
        let group = format!("loop-{suffix}");
        let _: i64 = redis::cmd("DEL")
            .arg(stream.as_str())
            .query_async(&mut raw)
            .await
            .expect("del");

        let backend = RedisMessageBackend::new(&redis_url).await.unwrap();
        let mut sub = backend.subscribe(&stream, &group).await.unwrap();

        // Let the loop take its first read before the key is taken away, so the
        // loss lands on a consumer that is already reading rather than on one
        // that has not started.
        cog_core::ignore_lost!(
            tokio::time::timeout(std::time::Duration::from_millis(200), sub.next()).await
        );
        let _: i64 = redis::cmd("DEL")
            .arg(stream.as_str())
            .query_async(&mut raw)
            .await
            .expect("del");

        let mut delivered = None;
        for _ in 0..60 {
            backend.publish(&stream, b"after-the-loss").await.unwrap();
            if let Ok(Some(Ok((_, payload)))) =
                tokio::time::timeout(std::time::Duration::from_millis(500), sub.next()).await
            {
                delivered = Some(payload);
                break;
            }
        }
        assert_eq!(
            delivered,
            Some(b"after-the-loss".to_vec()),
            "the consumer never came back: its group is gone and nothing put it back"
        );

        let _: i64 = redis::cmd("DEL")
            .arg(stream.as_str())
            .query_async(&mut raw)
            .await
            .expect("del");
    }

    /// Two loops reading one name are two rows, and the name carries both.
    ///
    /// The unit tests in `read_health` build the loops themselves, so what they
    /// can show is what the record does with rows it was handed. This one takes
    /// the loops from the backend: the refusals come from the server -- the
    /// stream key holds a string, so group creation and every read of it are
    /// refused -- and the questions are whether the two subscriptions the
    /// backend hands out are counted as two, whether the second one's
    /// registration leaves the first one's refusals in place, and whether the
    /// surviving loop keeps counting after its sibling is dropped.
    #[tokio::test]
    async fn two_live_loops_on_one_name_are_counted_together_and_outlive_each_other() {
        let redis_url = cog_test_support::redis_url();
        let raw_client = redis::Client::open(redis_url.as_str()).expect("redis client");
        let mut raw = match raw_client.get_multiplexed_async_connection().await {
            Ok(c) => c,
            Err(_) => {
                eprintln!("SKIP: Redis not available");
                return;
            }
        };
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let stream = format!("cog-test:loops-{suffix}");
        let group = format!("loops-{suffix}");
        let _: () = redis::cmd("SET")
            .arg(stream.as_str())
            .arg("not-a-stream")
            .query_async(&mut raw)
            .await
            .expect("set");

        let backend = RedisMessageBackend::new(&redis_url).await.unwrap();
        let health = backend.read_health();
        let family = |health: &Arc<ReadHealth>| {
            health
                .families(crate::read_health::now_seconds())
                .into_iter()
                .find(|((seen, _), _)| seen == &stream)
                .map(|(_, family)| family)
                .unwrap_or_else(|| panic!("no family published for {stream}"))
        };

        // Two refusals of its own: one at once, one after the second of
        // backoff. One is enough for what is asserted, and the second makes the
        // reading below unlikely to be a single attempt's accident.
        let mut first = backend.subscribe(&stream, &group).await.unwrap();
        cog_core::ignore_lost!(
            tokio::time::timeout(std::time::Duration::from_millis(2100), first.next()).await
        );
        let first_alone = family(&health).failures();
        assert!(
            first_alone >= 2,
            "the first loop's refusals are counted while it is the only one: {first_alone}"
        );

        // The second loop gets one refusal attempt, which is all it needs: the
        // question is whether its registration leaves the first loop's count
        // standing.
        let mut second = backend.subscribe(&stream, &group).await.unwrap();
        cog_core::ignore_lost!(
            tokio::time::timeout(std::time::Duration::from_millis(700), second.next()).await
        );
        let both = family(&health);
        assert_eq!(both.loops, 2, "the name covers both loops: {both:?}");
        assert!(
            both.failures() > first_alone,
            "the second loop's refusal is in the name beside the first's, not \
             in place of it: {both:?} against {first_alone} before it registered"
        );

        // One loop leaves. The name is still read by the other, and the other
        // keeps counting: with the row keyed by the name, this drop deleted the
        // row and every later write was skipped, so the reading went to zero in
        // the one moment it mattered.
        drop(first);
        cog_core::ignore_lost!(
            tokio::time::timeout(std::time::Duration::from_millis(2400), second.next()).await
        );
        let after = family(&health);
        assert_eq!(
            after.loops, 1,
            "the name outlives its first loop: {after:?}"
        );
        assert!(
            after.failures() >= 2,
            "the loop still reading keeps counting after its sibling is gone: {after:?}"
        );

        let _: i64 = redis::cmd("DEL")
            .arg(stream.as_str())
            .query_async(&mut raw)
            .await
            .expect("del");
    }

    #[tokio::test]
    async fn test_pending_stats_missing_group_is_not_a_failure() {
        // Regression: pending_stats answered XPENDING's NOGROUP with Err, and
        // the pending observer counted every such read as a measurement
        // failure — stream_pending_measure_failing fired on a healthy queue
        // whose consumer group simply had not been created yet. A group that
        // does not exist holds nothing pending; that is Ok(None), not a
        // backend fault.
        let redis_url = cog_test_support::redis_url();
        let raw_client = redis::Client::open(redis_url.as_str()).expect("redis client");
        let mut raw = match raw_client.get_multiplexed_async_connection().await {
            Ok(c) => c,
            Err(_) => {
                eprintln!("SKIP: Redis not available");
                return;
            }
        };
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let stream = format!("cog-test:nogroup-{suffix}");
        let group = format!("nogroup-{suffix}");
        let _: i64 = redis::cmd("DEL")
            .arg(stream.as_str())
            .query_async(&mut raw)
            .await
            .expect("del");

        let backend: Arc<dyn MessageBackend> =
            Arc::new(RedisMessageBackend::new(&redis_url).await.unwrap());
        backend.publish(&stream, b"one").await.unwrap();

        // The stream exists but no consumer group has been created on it: the
        // read must say "no pending state" instead of failing.
        let stats = backend
            .pending_stats(&stream, &group, 0)
            .await
            .expect("pending_stats must not fail when the consumer group is absent");
        assert!(
            stats.is_none(),
            "a missing consumer group has no pending state to report, got {stats:?}"
        );

        let _: i64 = redis::cmd("DEL")
            .arg(stream.as_str())
            .query_async(&mut raw)
            .await
            .expect("del");
    }

    /// 未投递的条数与 PEL 里的条数是两个问题：清扫器要的是前者——消息还压在
    /// 队伍里就不是丢了，重投一份只是把队伍再加长一格。
    #[tokio::test]
    async fn stream_lag_counts_what_the_group_has_not_been_handed() {
        let redis_url = cog_test_support::redis_url();
        let raw_client = redis::Client::open(redis_url.as_str()).expect("redis client");
        let mut raw = match raw_client.get_multiplexed_async_connection().await {
            Ok(c) => c,
            Err(_) => {
                eprintln!("SKIP: Redis not available");
                return;
            }
        };
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let stream = format!("cog-test:lag-{suffix}");
        let group = format!("lag-{suffix}");

        let backend: Arc<dyn MessageBackend> =
            Arc::new(RedisMessageBackend::new(&redis_url).await.unwrap());
        // Group first, at the tip: everything published afterwards is what the
        // group has not been handed yet.
        backend
            .create_consumer_group(&stream, &group)
            .await
            .unwrap();
        assert_eq!(
            backend.stream_lag(&stream, &group).await.unwrap(),
            Some(0),
            "a group that has been handed nothing yet, on an empty stream"
        );

        backend.publish(&stream, b"one").await.unwrap();
        backend.publish(&stream, b"two").await.unwrap();
        backend.publish(&stream, b"three").await.unwrap();
        assert_eq!(
            backend.stream_lag(&stream, &group).await.unwrap(),
            Some(3),
            "three entries are waiting for this group and none has been delivered"
        );

        // Deliver one and leave it unacked: it leaves the lag (it has been
        // handed out) and enters the PEL -- the two figures answering
        // different questions is the whole point.
        let delivered: redis::streams::StreamReadReply = redis::cmd("XREADGROUP")
            .arg("GROUP")
            .arg(&group)
            .arg("consumer-1")
            .arg("COUNT")
            .arg(1)
            .arg("STREAMS")
            .arg(&stream)
            .arg(">")
            .query_async(&mut raw)
            .await
            .expect("xreadgroup");
        assert_eq!(delivered.keys.len(), 1);
        assert_eq!(
            backend.stream_lag(&stream, &group).await.unwrap(),
            Some(2),
            "the delivered-but-unacked entry is pending, not lagging"
        );
        assert_eq!(
            backend
                .pending_stats(&stream, &group, 0)
                .await
                .unwrap()
                .map(|stats| stats.count),
            Some(1)
        );

        let _: i64 = redis::cmd("DEL")
            .arg(stream.as_str())
            .query_async(&mut raw)
            .await
            .expect("del");
    }

    /// 组在积压之后才被建出来时，那份积压必须还是活的。
    ///
    /// 三个现场都是这个形状，而且都不是异常：服务端重启没带上流键之后
    /// `recover_refused_read` 补建组；发布器先往还没人读的 local 流里写了一
    /// 阵；一个组被删掉再建。组若建在队尾，流里已有的条目就被整批跳过——
    /// 不投递、不进 PEL、`lag` 报 0，三个读数同时说「干净」，没有任何一边能
    /// 发现丢了活。实测：三条无组时建在 `$` 上，交付零条、`lag 0`；同一条流
    /// 建在 `0` 上，`lag 3` 且三条全交出。
    #[tokio::test]
    async fn a_group_created_after_work_was_published_is_still_handed_that_work() {
        let redis_url = cog_test_support::redis_url();
        let raw_client = redis::Client::open(redis_url.as_str()).expect("redis client");
        let mut raw = match raw_client.get_multiplexed_async_connection().await {
            Ok(c) => c,
            Err(_) => {
                eprintln!("SKIP: Redis not available");
                return;
            }
        };
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let stream = format!("cog-test:late-group-{suffix}");
        let group = format!("late-group-{suffix}");

        let backend: Arc<dyn MessageBackend> =
            Arc::new(RedisMessageBackend::new(&redis_url).await.unwrap());

        // Work first, group second.
        backend.publish(&stream, b"one").await.unwrap();
        backend.publish(&stream, b"two").await.unwrap();
        backend.publish(&stream, b"three").await.unwrap();
        backend
            .create_consumer_group(&stream, &group)
            .await
            .unwrap();

        assert_eq!(
            backend.stream_lag(&stream, &group).await.unwrap(),
            Some(3),
            "this group has been handed none of the three entries on the stream"
        );

        let messages = read_n(&backend, &stream, &group, 3).await;
        let payloads: Vec<Vec<u8>> = messages
            .iter()
            .map(|(_, payload)| payload.clone())
            .collect();
        assert_eq!(
            payloads,
            vec![b"one".to_vec(), b"two".to_vec(), b"three".to_vec()],
            "the entries published before the group existed are owed to it, in order"
        );

        let _: i64 = redis::cmd("DEL")
            .arg(stream.as_str())
            .query_async(&mut raw)
            .await
            .expect("del");
    }

    /// 组不存在时没有「还欠多少条」可报：那是这个后端答不出，不是零。
    #[tokio::test]
    async fn stream_lag_without_a_group_is_not_a_reading() {
        let redis_url = cog_test_support::redis_url();
        let raw_client = redis::Client::open(redis_url.as_str()).expect("redis client");
        let mut raw = match raw_client.get_multiplexed_async_connection().await {
            Ok(c) => c,
            Err(_) => {
                eprintln!("SKIP: Redis not available");
                return;
            }
        };
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let stream = format!("cog-test:lag-nogroup-{suffix}");
        let group = format!("lag-nogroup-{suffix}");

        // 这一条判的是「没有组就没有欠账」，不是 sentinel 能不能立刻连上；整包并行
        // 跑时 sentinel 查询会撞上同时涌来的连接而超时，那时这条用例照样没有题目可判。
        // 与上面 raw 连接失败同一处置：说 SKIP，不把一次连不上读成 lag 语义红了。
        let backend: Arc<dyn MessageBackend> = match RedisMessageBackend::new(&redis_url).await {
            Ok(backend) => Arc::new(backend),
            Err(e) => {
                eprintln!("SKIP: Redis backend not available: {e}");
                return;
            }
        };
        backend.publish(&stream, b"one").await.unwrap();
        assert_eq!(
            backend.stream_lag(&stream, &group).await.unwrap(),
            None,
            "no group means nothing has been delivered, so there is no backlog to report"
        );

        let _: i64 = redis::cmd("DEL")
            .arg(stream.as_str())
            .query_async(&mut raw)
            .await
            .expect("del");
    }

    /// Deleting a stream the caller owns takes its entries and its consumer
    /// groups with it.
    ///
    /// The trait cannot remove an entry any other way, so a request-scoped
    /// stream — one opened for a single exchange and read by nobody else —
    /// would otherwise be a key per request for the life of the deployment.
    /// The group matters as much as the entries: groups left on an emptied
    /// stream keep pending ids that point at nothing.
    #[tokio::test]
    async fn a_deleted_stream_takes_its_entries_and_groups_with_it() {
        let redis_url = cog_test_support::redis_url();
        let backend = match RedisMessageBackend::new(&redis_url).await {
            Ok(b) => b,
            Err(_) => {
                eprintln!("SKIP: Redis not available");
                return;
            }
        };
        let raw_client = redis::Client::open(redis_url.as_str()).expect("redis client");
        let mut raw = match raw_client.get_multiplexed_async_connection().await {
            Ok(c) => c,
            Err(_) => {
                eprintln!("SKIP: Redis not available");
                return;
            }
        };

        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let stream = format!("cog-test:delete-{suffix}");
        let group = format!("delete-{suffix}");

        backend
            .create_consumer_group(&stream, &group)
            .await
            .unwrap();
        backend.publish(&stream, b"one").await.unwrap();
        backend.publish(&stream, b"two").await.unwrap();
        assert_eq!(
            backend.stream_lag(&stream, &group).await.unwrap(),
            Some(2),
            "two entries are waiting before the delete"
        );

        backend.delete_stream(&stream).await.unwrap();

        let exists: i64 = redis::cmd("EXISTS")
            .arg(stream.as_str())
            .query_async(&mut raw)
            .await
            .expect("exists");
        assert_eq!(exists, 0, "the key is gone, not merely emptied");
        // XINFO GROUPS answers only for a key that exists, so its refusal is
        // the group's obituary too: there is no stream left for a group to be
        // attached to.
        let groups: Result<redis::Value, redis::RedisError> = redis::cmd("XINFO")
            .arg("GROUPS")
            .arg(stream.as_str())
            .query_async(&mut raw)
            .await;
        match groups {
            Err(e) => assert!(
                e.to_string().contains("no such key"),
                "the refusal is the missing key, not something else: {e}"
            ),
            Ok(rows) => assert!(
                matches!(rows, redis::Value::Array(ref a) if a.is_empty()),
                "a surviving key must carry no groups: {rows:?}"
            ),
        }
    }
}
