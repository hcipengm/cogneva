//!Systematic storage trait contracts for Cogneva.
//!All storage backend traits are centralized here so that consumers
//!can import them through a single module rather than scattering
//!`use cog_core::backend::*` across the workspace.
//!Design principle:
// - `cog-core` defines the contract (trait + types + error).
// - `cog-storage` implements the contract (Postgres, Redis, Qdrant, S3, ...).
// - `cog-memory` uses `cog-storage` clients to implement the permanent
//   memory domain layer (Raw → Schema → Summary).

use crate::contract::llm::UpstreamFailure;
use crate::contract::metric_names::MetricName;
use crate::contract::outcome::FailureCause;
use crate::{SFError, SFResult};
use async_trait::async_trait;
use bytes::Bytes;
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::time::Duration;
use uuid::Uuid;

/// A single time-series sample returned by
/// [`MetricsBackend::query_gauge_range`].
#[derive(Debug, Clone)]
pub struct MetricSample {
    pub timestamp: DateTime<Utc>,
    pub value: f64,
    pub labels: HashMap<String, String>,
}

/// Upper bounds of the buckets a histogram series is recorded into.
///
/// The unit has to match the observations. A seconds-scale scheme fed
/// millisecond values puts every observation into the top bucket, and
/// `histogram_quantile` then reports that boundary as if it were the measured
/// latency — a plausible-looking number that is not a measurement. The `_ms`
/// suffix is the series' own unit declaration, so it selects the scheme; a name
/// declaring no unit keeps the seconds-scale default.
///
/// Lives here rather than beside either backend because the accumulated bucket
/// counts and the exposition have to describe the same boundaries. Two copies
/// of this scheme would drift into two answers for one metric name, and the
/// reader has no way to tell which one a given number came from.
pub fn histogram_bucket_bounds(name: &str) -> Vec<f64> {
    // 1 ms doubling to ~65 s: covers a fast local call and a slow model turn
    // without spending buckets below a millisecond. The seconds-scale default
    // starts three decades lower, at 1 ms, for the same span.
    let (first, count) = if name.ends_with("_ms") {
        (1.0_f64, 17)
    } else {
        (0.001_f64, 15)
    };
    (0..count).map(|i| first * 2f64.powi(i)).collect()
}

/// The cumulative state of one histogram series, as a scrape reads it.
///
/// Cumulative, not per-bucket: Prometheus derives rates and quantiles by
/// differencing successive scrapes, so a bucket whose value can decrease is
/// unreadable. The bounds travel with the counts because a reader must be able
/// to see which boundary each number belongs to without re-deriving the scheme.
#[derive(Debug, Clone)]
pub struct HistogramTotals {
    pub labels: HashMap<String, String>,
    /// Finite upper bound and the number of observations that fell in that
    /// bucket alone. Ascending by bound. Kept per-bucket because that is what a
    /// backend accumulates; [`Self::cumulative_buckets`] is what a scrape
    /// reads.
    pub buckets: Vec<(f64, u64)>,
    /// Observations above the top finite bound. Reported as the `+Inf` bucket.
    pub overflow: u64,
    /// Every observation, including those in [`Self::overflow`].
    pub count: u64,
    pub sum: f64,
    /// When the most recent observation of this series arrived.
    ///
    /// An accumulation can report that it is cumulative but never that it is
    /// current: a series whose producer went away and one whose producer is
    /// merely quiet render as the same plausible value. The time of the last
    /// observation is what separates them, and it has to come from the same row
    /// the value does — taken from the sample log instead it would go blank
    /// exactly when pruning removed that name's history, reporting a live
    /// metric as a dead one.
    pub updated_at: DateTime<Utc>,
}

impl HistogramTotals {
    /// Cumulative bucket counts, with the `+Inf` bucket appended.
    ///
    /// The `+Inf` line is not stored: by definition it equals the observation
    /// count, and a stored copy could disagree with the count it claims to
    /// mirror.
    pub fn cumulative_buckets(&self) -> Vec<(f64, u64)> {
        let mut out = Vec::with_capacity(self.buckets.len() + 1);
        let mut running = 0u64;
        for (bound, observations) in &self.buckets {
            running += observations;
            out.push((*bound, running));
        }
        out.push((f64::INFINITY, self.count));
        out
    }
}

/// Comment prefix in a Prometheus exposition body that declares how its
/// `_total` series are meant to be read.
///
/// The producer and the scrape-side consumer live in different crates and
/// version independently, so the declaration travels in the body itself rather
/// than in a shared config value that only one side would be holding at any
/// given moment. A body without this marker is read as a sliding-window sum,
/// which is what every producer emitted before the marker existed.
pub const COUNTER_SEMANTICS_MARKER: &str = "# cogneva_counter_semantics";

/// The `_total` series are cumulative since recording began, matching
/// Prometheus's `counter` type: rates come from differencing two scrapes.
pub const COUNTER_SEMANTICS_CUMULATIVE: &str = "cumulative";

/// The marker line a producer writes to declare cumulative `_total` series.
/// Includes no trailing newline.
pub fn cumulative_semantics_declaration() -> String {
    format!("{COUNTER_SEMANTICS_MARKER} {COUNTER_SEMANTICS_CUMULATIVE}")
}

/// How many per-series reads a batch read keeps in flight.
///
/// The batch methods on [`MetricsBackend`] are meant to be answered by one
/// store query. Their default implementation falls back to asking the store
/// once per series, and those reads run together up to this bound: a scrape
/// asks for every family, and one-at-a-time turns the exposition's cost into
/// the sum of its round trips — measured on this deployment at a median of
/// 0.7 s per scrape, with roughly one scrape in five exceeding the scraper's
/// own 10 s timeout, which downstream reads as a target that keeps going away.
///
/// The bound is small on purpose. The store serves from a bounded pool: a
/// scrape that asks for more connections than exist does not finish sooner, it
/// queues and holds connections the writers whose readings it is about to read
/// would otherwise have. Eight is far below the default pool ceiling (50).
// cap: fixed — 一个抓取同时占住的连接数上限；远低于连接池上限（默认 50），留给正在写这些读数的写者
// keep: 删掉后一个抓取占满连接池，正在写这些读数的写者没有连接可用；由「远低于连接池上限，留给写者」兜住
pub const METRIC_BATCH_READ_CONCURRENCY: usize = 8;

/// Read one answer per name, up to [`METRIC_BATCH_READ_CONCURRENCY`] in
/// flight, preserving the input order.
async fn buffered_reads<T, F, Fut>(names: Vec<String>, read: F) -> Vec<(String, SFResult<T>)>
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = SFResult<T>>,
{
    use futures::stream::StreamExt as _;
    futures::stream::iter(names)
        .map(|name| {
            let answer = read(name.clone());
            async move { (name, answer.await) }
        })
        .buffered(METRIC_BATCH_READ_CONCURRENCY)
        .collect()
        .await
}

/// Gather buffered per-name answers into the batch shape.
///
/// The first failing read fails the batch: the caller's fallback logs the
/// failure per name, and a batch that silently dropped one family would make
/// the scrape's coverage depend on which read happened to fail.
fn collect_batch<T>(answers: Vec<(String, SFResult<T>)>) -> SFResult<Vec<(String, T)>> {
    answers
        .into_iter()
        .map(|(name, answer)| Ok((name, answer?)))
        .collect()
}

/// Runtime metrics-collection abstraction for time-series data.
/// Infrastructure-layer metrics trait for runtime health recording.
/// Implementations: Memory (testing), Prometheus (production).
///
/// The three write methods take a [`crate::MetricName`] rather than a string:
/// whether a stored series still has a producer is judged by comparing the
/// store's held names against [`crate::metric_names::ALL`], and a write path
/// that accepted an unregistered name would make that judgement accuse a live
/// series. Read methods stay on `&str` — a query names a series it was handed,
/// it does not introduce one.
#[async_trait]
pub trait MetricsBackend: Send + Sync {
    /// Record a gauge value (point-in-time measurement).
    async fn record_gauge(
        &self,
        name: MetricName,
        value: f64,
        labels: HashMap<String, String>,
    ) -> SFResult<()>;

    /// Increment a counter by `value`.
    ///
    /// The increment is additive: `value` is added to whatever total the same
    /// series already holds, so a write of zero creates a series at zero and
    /// leaves a series someone else has counted up where it was. A boot-time
    /// seed of a closed set relies on exactly that, and a backend that assigned
    /// instead of adding would reset the whole family on every restart while
    /// nothing at the call site changed to say so. The cumulative declaration
    /// above is the same claim read from the scrape side.
    async fn record_counter(
        &self,
        name: MetricName,
        value: f64,
        labels: HashMap<String, String>,
    ) -> SFResult<()>;

    /// Record a histogram observation.
    async fn record_histogram(
        &self,
        name: MetricName,
        value: f64,
        labels: HashMap<String, String>,
    ) -> SFResult<()>;

    /// Query gauge samples for a metric over a time range.
    async fn query_gauge_range(
        &self,
        name: &str,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> SFResult<Vec<MetricSample>>;

    /// The newest sample of every label set of a gauge, with no time window.
    ///
    /// A gauge's reader wants the current value of each series, and how far
    /// back to look is the reader's question — Prometheus already answers it
    /// with its own scrape interval. A window here would be the exporter
    /// deciding it on every reader's behalf, and a window narrower than the
    /// producer's own publish cadence blanks a series that is alive and merely
    /// slow, showing "no data" where the truth is "nothing is pending". Each
    /// sample carries its own timestamp, so a value that stopped being
    /// refreshed still reads as stale rather than as fresh.
    async fn query_gauge_latest(&self, name: &str) -> SFResult<Vec<MetricSample>>;

    /// Query counter samples for a metric over a time range.
    async fn query_counter_range(
        &self,
        name: &str,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> SFResult<Vec<MetricSample>>;

    /// Query the cumulative value of every label set of a counter.
    ///
    /// This is the counter's total since the backend began recording it, not a
    /// window of it. Prometheus consumers derive rates by differencing
    /// successive scrapes, so a series declared `counter` has to be monotonic;
    /// a windowed value decreases as old samples age out and makes `rate()`
    /// meaningless. Backends that cannot answer this return an empty set
    /// rather than a windowed approximation.
    async fn query_counter_totals(&self, name: &str) -> SFResult<Vec<MetricSample>>;

    /// The cumulative bucket state of every label set of a histogram.
    ///
    /// This is the histogram's counterpart to [`Self::query_counter_totals`],
    /// and it exists for the same reason: a scrape has to see buckets that only
    /// ever grow, or `rate()` and `histogram_quantile()` have nothing stable to
    /// difference. A windowed read cannot provide that — the bucket counts
    /// shrink as observations age out, which reads downstream as negative
    /// traffic. Which window a reader cares about is the reader's decision, so
    /// the backend answers with the whole accumulation and lets the query side
    /// narrow it.
    ///
    /// Backends that cannot answer this return an empty set rather than a
    /// windowed approximation.
    async fn query_histogram_totals(&self, name: &str) -> SFResult<Vec<HistogramTotals>>;

    /// Query histogram samples for a metric over a time range.
    async fn query_histogram_range(
        &self,
        name: &str,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> SFResult<Vec<MetricSample>>;

    /// The names this backend can currently answer [`MetricType`] queries for.
    ///
    /// An exposition that hard-codes the names it expects loses every metric a
    /// producer adds later: the producer side has no way to make the consumer
    /// notice. Asking the backend instead means a recorded metric reaches the
    /// exposition, and the only thing left for a human to add is its
    /// description.
    ///
    /// Names are those the backend holds data for, not every name the code
    /// mentions: a name nothing has recorded yet is absent, which is what makes
    /// "declared but never produced" visible rather than papered over.
    async fn list_metric_names(&self, metric_type: MetricType) -> SFResult<Vec<String>>;

    /// Every gauge's newest sample, grouped by series name, in one read.
    ///
    /// A scrape needs all of them at once, and asking name by name turns one
    /// exposition into one round trip per family. On a store-backed backend
    /// each of those round trips is a query against a shared database, so the
    /// scrape's cost grows with the number of families and lands on the same
    /// database the application is using — a read the exposition itself makes
    /// expensive. The grouping is by name because rendering needs the name
    /// beside its samples; within a name the order is the backend's.
    ///
    /// The default composes [`Self::list_metric_names`] with
    /// [`Self::query_gauge_latest`], keeping [`METRIC_BATCH_READ_CONCURRENCY`]
    /// reads in flight so the fallback is no slower than the per-name read it
    /// replaces. Backends that can answer in a single query override it; the
    /// result must be the same series, not a cheaper approximation of them.
    async fn gauge_latest_all(&self) -> SFResult<Vec<(String, Vec<MetricSample>)>> {
        let names = self.list_metric_names(MetricType::Gauge).await?;
        let answers = buffered_reads(
            names,
            |name| async move { self.query_gauge_latest(&name).await },
        )
        .await;
        collect_batch(answers)
    }

    /// Every counter's cumulative totals, grouped by series name, in one read.
    ///
    /// The counterpart of [`Self::gauge_latest_all`] for the kind whose values
    /// Prometheus differences between scrapes. Same default, same override
    /// contract: the same series, not a windowed shortcut.
    async fn counter_totals_all(&self) -> SFResult<Vec<(String, Vec<MetricSample>)>> {
        let names = self.list_metric_names(MetricType::Counter).await?;
        let answers = buffered_reads(names, |name| async move {
            self.query_counter_totals(&name).await
        })
        .await;
        collect_batch(answers)
    }

    /// Every histogram's cumulative bucket state, grouped by series name, in
    /// one read.
    ///
    /// The counterpart of [`Self::gauge_latest_all`] for histograms. The same
    /// default and the same override contract apply.
    async fn histogram_totals_all(&self) -> SFResult<Vec<(String, Vec<HistogramTotals>)>> {
        let names = self.list_metric_names(MetricType::Histogram).await?;
        let answers = buffered_reads(names, |name| async move {
            self.query_histogram_totals(&name).await
        })
        .await;
        collect_batch(answers)
    }

    /// Check whether the backend is healthy and accessible.
    async fn health_check(&self) -> SFResult<()>;
}

/// A live metrics registry that can also be scraped.
///
/// [`MetricsBackend`] answers questions *about* metrics that were recorded; it
/// deliberately says nothing about how a scrape is rendered, because a durable
/// backend (Postgres, an in-memory map) has no exposition of its own. A
/// process that serves `/metrics` needs the other half — the exact bytes a
/// scraper reads — and that half belongs to the registry the process records
/// into, not to the HTTP surface that forwards it.
///
/// The split is why this is a second trait rather than a method on
/// `MetricsBackend`: adding `encode` there would force every durable backend to
/// invent an exposition, and an invented one reads as authoritative while
/// disagreeing with what the producer actually holds.
///
/// The encoding is a plain byte vector so that the format stays the
/// implementation's business: a caller forwarding it to an HTTP response must
/// not have to link the format's library to do it.
pub trait ScrapableMetrics: MetricsBackend {
    /// Render every recorded series in the exposition format the scraper reads.
    ///
    /// An error means the registry could not be rendered at all; it does not
    /// mean "nothing recorded". A caller answering a scrape with an empty body
    /// on error makes a live, silent process look like a dead one.
    fn encode(&self) -> Result<Vec<u8>, String>;
}

/// Which of the three metric kinds a name is recorded under.
///
/// The kinds are not interchangeable at read time: a gauge is read over a
/// window and takes its newest sample, a counter is read from its cumulative
/// total because a `_total` series has to stay monotonic, and a histogram is
/// read over a window. A caller asking for names therefore has to say which
/// kind it means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MetricType {
    Gauge,
    Counter,
    Histogram,
}

impl MetricType {
    /// Every kind, for readers that have to enumerate the set.
    ///
    /// The stored name is decided by [`Self::as_str`] and nowhere else; a
    /// query that spells `gauge` itself is a second copy of the word, and the
    /// two agree only until one is renamed. A reader that fills its predicate
    /// from this list cannot drift, and a kind added here reaches it without an
    /// edit anywhere else.
    pub const ALL: [MetricType; 3] = [
        MetricType::Gauge,
        MetricType::Counter,
        MetricType::Histogram,
    ];

    /// The string this kind is stored under in `cog_metrics_samples`.
    pub fn as_str(self) -> &'static str {
        match self {
            MetricType::Gauge => "gauge",
            MetricType::Counter => "counter",
            MetricType::Histogram => "histogram",
        }
    }
}

/// Running the schema statements a store owns, without the store knowing what
/// runs them.
///
/// A store creates its own tables and indexes at startup, and the two things it
/// needs from whoever runs that text are not backend-shaped: an attempt must
/// give its locks back rather than leave a reader queued behind them, and a
/// batch that cannot get them must be replayable as a whole. Both come from
/// *how* the statements are run and neither from what they run against, so the
/// consumer asks for this trait instead of naming a database crate.
///
/// The stores reach a runner directly today; that edge is registered as owed a
/// route through this trait, which is why the trait exists before its first
/// implementation does.
#[async_trait]
pub trait SchemaRunner: Send + Sync {
    /// Run one schema text, bounding how long any single attempt waits for a lock.
    ///
    /// The text may hold several statements and they run as one unit, so a
    /// statement that waits keeps the locks the earlier ones already took.
    async fn apply_schema(&self, ddl: &str) -> SFResult<()>;
}

/// Where this process' PostgreSQL is, and how many connections one pool may
/// take from it.
///
/// The location has three sources in order -- an environment variable and two
/// config paths -- and they are one fact, not three: a component that opens its
/// own pool for its own tables has to reach the same database as the component
/// that publishes the shared backends, or the process keeps half its state
/// somewhere else and nothing says so. Carried as a value rather than left to
/// each crate to resolve, because a second copy of that order is a second
/// answer the day the first one changes.
///
/// The ceiling rides along because it is not a separate decision. The server's
/// `max_connections` is divided between the processes on the host and the pools
/// in each process; a crate that opens one more pool and picks its own size is
/// spending from that division without reading it, and the overrun shows up as
/// another component being refused a connection. One number, handed out by the
/// component that did the division.
///
/// `url: None` is "this deployment has no database", which is a state the
/// callers already handle: it is the same state as a pool that was never
/// opened.
#[derive(Debug, Clone, Default)]
pub struct DatabaseEndpoint {
    /// The connection string, if this deployment has one.
    pub url: Option<String>,
    /// How many connections one pool may hold, as the division came out.
    pub pool_ceiling: u32,
}

impl DatabaseEndpoint {
    /// The connection string, if this deployment has one.
    pub fn as_str(&self) -> Option<&str> {
        self.url.as_deref()
    }
}

/// 一句话问「这个库现在还答不答」。
///
/// 健康矩阵要报 postgres 的生死，而它不该持有一个连接池——池是落库那一侧的
/// 资产，报健康的那一侧只需要一个能回答是或否的入口。实现留在拥有数据库的
/// crate，探针按契约问。
#[async_trait::async_trait]
pub trait DatabaseHealth: Send + Sync {
    /// One round trip to the database. `Err` means it did not answer.
    async fn ping(&self) -> SFResult<()>;
}

/// Runtime object-storage abstraction for large blobs (files, snapshots, raw sources).
/// Implementations: Memory (testing), FileSystem (local dev), S3/SeaweedFS (production).
#[async_trait]
pub trait ObjectBackend: Send + Sync {
    /// Store an object and return its URI.
    async fn put(&self, key: &str, data: &[u8]) -> SFResult<String>;

    /// Retrieve an object by key.
    async fn get(&self, key: &str) -> SFResult<Option<Vec<u8>>>;

    /// Delete an object.
    async fn delete(&self, key: &str) -> SFResult<()>;

    /// Generate a presigned URL for temporary access (no-op for memory/fs backends).
    async fn presign_url(&self, key: &str, expiry_secs: u64) -> SFResult<String>;

    /// 让这个后端此刻真的能服务：它存放的根（桶／目录）在，写出去的引用解得开。
    ///
    /// 默认什么都不做：文件后端按需建目录，内存后端没有可准备的东西。S3 一类要
    /// 先确认桶在——引用（`artifact://…`、`s3://<bucket>/<key>`）能不能取回全文
    /// 取决于桶是否存在，而「配置里写了桶」与「存储上有这个桶」是两件事
    /// （2026-11-27 现场：配置了 `seaweedfs` 与桶 `cogneva`，存储上一个桶都没有）。
    async fn ensure_ready(&self) -> SFResult<()> {
        Ok(())
    }

    /// Check whether an object exists.
    async fn exists(&self, key: &str) -> SFResult<bool>;

    /// List object keys matching an optional prefix.
    async fn list(&self, prefix: Option<&str>) -> SFResult<Vec<String>>;

    /// 边来边写：开一段写、一块块交、最后封口。
    ///
    /// 与 [`Self::put`] 的差别是**谁攒**：`put` 要求调用方先把整段字节交进来，于是
    /// 任何「大块字节」的写都必须在内存里攒齐——工具结果、归档、备份包都一样。
    /// 这一条让攒这件事落在后端：块到了就写，进程的内存不随对象大小走。
    ///
    /// **默认是不支持，而不是一个缓冲式的默认实现。** 后者会让 `put` 换一个名字继续
    /// 活着，而调用方无法分辨它拿到的是真流式还是一段在内存里攒齐的字节——那正是这
    /// 条契约要拆掉的东西，包成新名字只会让它更难找。没实现的后端如实报错，调用方
    /// 据此知道这一处还不能边写边落。
    async fn open_write(&self, _key: &str) -> SFResult<Box<dyn ObjectWrite>> {
        Err(SFError::Config(
            "this object backend has no streaming write: it still needs the whole \
             object in memory before it lands"
                .to_string(),
        ))
    }
}

/// 一段正在写的对象。
///
/// 三条形状：块到了就写（[`Self::write`]）、封口之后才算存在（[`Self::finish`]）、
/// 中途不要了就丢掉（[`Self::abort`]）。**写进去的字节在封口之前不属于这个对象**：
/// 一个读到一半的读者要么看不到它，要么看到完整的那一份，不存在「看到半段」。
#[async_trait::async_trait]
pub trait ObjectWrite: Send {
    /// 写一块。块就是这一拍手上的字节，不合并、不切分。
    async fn write(&mut self, chunk: &[u8]) -> SFResult<()>;

    /// 封口：把这一段收尾，返回它的 URI。封口之后它才对读者存在。
    async fn finish(self: Box<Self>) -> SFResult<String>;

    /// 放弃这一段：已经写下去的部分要收掉，不能留成一个没人引用的半段。
    async fn abort(self: Box<Self>) -> SFResult<()>;
}

/// Unified raw data envelope.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RawRecord {
    pub meta: RawMeta,
    pub context: RawContext,
    pub payload: RawPayload,
}

/// Metadata for a raw record.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RawMeta {
    pub version: String,
    pub stream: String,
    pub recorded_at: DateTime<Utc>,
    pub recorded_by: String,
    pub sequence: u64,
    pub trace_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub span_id: Option<String>,
}

/// Contextual identifiers for a raw record.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct RawContext {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<Uuid>,
}

/// Payload of a raw record.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RawPayload {
    pub direction: String,
    pub transport: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    pub raw: Value,
}

/// Abstraction for durable raw-data logging.
/// Every crate that produces raw data (WebSocket frames, LLM requests,
/// task events, etc.) writes through a shared `Arc<dyn RawLogger>`.
#[async_trait]
pub trait RawLogger: Send + Sync {
    /// Write a single raw record.
    async fn write(&self, record: RawRecord) -> SFResult<()>;

    /// Force any buffered data to persistent storage.
    async fn flush(&self) -> SFResult<()>;

    /// Shut down the logger, flushing all buffered data.
    async fn shutdown(&self) -> SFResult<()>;

    /// Write a record from its already-encoded protobuf wire bytes.
    /// Use this when forwarding records between nodes to avoid the
    /// decode → re-encode roundtrip.
    async fn write_proto(&self, encoded: Bytes) -> SFResult<()>;

    /// Read every record persisted for `stream`, decoding from binary
    /// (Protobuf or Protobuf+zstd) or JSONL as needed.
    /// Default implementation returns an empty list — useful for loggers
    /// without persistent storage (e.g. `NoopRawLogger`).
    async fn read_proto(&self, _stream: &str) -> SFResult<Vec<RawRecord>> {
        Ok(Vec::new())
    }
}

/// Output format for `FileRawLogger`.
/// `Jsonl` is the legacy default (one JSON record per line). `Proto` and
/// `ProtoZstd` write length-delimited Protobuf records.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RawLoggerFormat {
    /// Backward-compatible default: existing deployments keep emitting JSONL
    /// until they explicitly opt into Protobuf via the config flag.
    #[default]
    Jsonl,
    Proto,
    ProtoZstd,
}

impl RawLoggerFormat {
    /// File extension (without the leading dot) used for new files.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Jsonl => "jsonl",
            Self::Proto => "proto.bin",
            Self::ProtoZstd => "proto.bin.zst",
        }
    }
}

/// The format a persisted raw-log file is written in, read off its name.
///
/// A raw file is identified by `(stream, date, format)`. The logger rotates by
/// date *and* by format: changing the configured format opens a second file for
/// the same stream and date rather than re-encoding the first, so one
/// `(stream, date)` can hold two files. Anything that keys a file by
/// `(stream, date)` alone — the index that locates archived files, for one —
/// collapses those two onto a single key and silently drops the loser.
///
/// This is deliberately narrower than [`RawLoggerFormat`]: after warm-tier
/// compression a `proto.bin` file is named `proto.bin.zst`, which is also the
/// extension `ProtoZstd` writes, so the logger format is not recoverable from a
/// name. The pre-compression extension is, and that is what this records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RawFileFormat {
    Jsonl,
    Proto,
}

impl RawFileFormat {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Jsonl => "jsonl",
            Self::Proto => "proto",
        }
    }

    /// The format a rotation file was written in. Warm-tier files keep the
    /// extension they were compressed from (`2026-09-14.jsonl.zst`), so the
    /// compression suffix comes off first. `None` means the name is not one the
    /// logger writes, and the caller must leave the file alone rather than
    /// invent a key for it.
    pub fn from_file_name(file_name: &str) -> Option<Self> {
        let name = file_name.strip_suffix(".zst").unwrap_or(file_name);
        if name.ends_with(&format!(".{}", RawLoggerFormat::Jsonl.extension())) {
            Some(Self::Jsonl)
        } else if name.ends_with(&format!(".{}", RawLoggerFormat::Proto.extension())) {
            Some(Self::Proto)
        } else {
            None
        }
    }
}

impl std::str::FromStr for RawFileFormat {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "jsonl" => Ok(Self::Jsonl),
            "proto" => Ok(Self::Proto),
            _ => Err(()),
        }
    }
}

/// Configuration for `FileRawLogger`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RawLoggerConfig {
    pub enabled: bool,
    /// Base directory where stream subdirectories are created.
    pub base_dir: String,
    /// Maximum records to buffer in memory before forcing a file write.
    pub max_buffer_size: usize,
    /// On-disk format for newly opened files.
    #[serde(default)]
    pub format: RawLoggerFormat,
    /// Compression level used when `format == ProtoZstd`. Defaults to 3 if
    /// unset, matching the design doc's "warm tier" recommendation.
    #[serde(default)]
    pub zstd_level: Option<i32>,
    /// How often buffered records are forced to disk.
    ///
    /// The record count alone is not enough: at a low traffic rate a stream can
    /// sit under `max_buffer_size` for hours, so everything written since the
    /// last flush — up to that many records — dies with the process. The raw
    /// stream is the traceability backbone, so the exposure is bounded by time
    /// as well as by count. Zero or unset disables the timer and leaves only
    /// the count trigger.
    #[serde(default = "default_flush_interval_secs")]
    pub flush_interval_secs: u64,
}

// 一条记录的大小在几百字节量级：一千条留在内存里是几百 KB，是一次刷盘能背得动
// 的量；再多，进程死掉时丢的那一段就不再是一瞬间的读数。
// cap: fixed — 一千条几百 KB：一次刷盘背得动，死掉时丢的只是一瞬间的读数
// keep: 删掉后回到「一千条几百 KB：一次刷盘背得动，死掉时丢的只是一瞬间的读数」所描述的情形；由这条约定兜住
const RAW_LOG_MAX_BUFFER_RECORDS: usize = 1000;

// 一秒：计时器与条数两个触发谁先到谁刷，一秒是「事件驱动的一拍」的下限——再短
// 就退化成每条记录一次刷盘。
// cap: fixed — 一秒：再短就退化成每条一次刷盘，一拍的下限就是这个节拍
// keep: 删掉后刷盘退化成每条一次，一拍的下限跟着每条日志走；由「一拍的下限就是这个节拍」兜住
const RAW_LOG_FLUSH_INTERVAL_SECS: u64 = 1;

fn default_flush_interval_secs() -> u64 {
    RAW_LOG_FLUSH_INTERVAL_SECS
}

impl Default for RawLoggerConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            base_dir: String::new(),
            max_buffer_size: RAW_LOG_MAX_BUFFER_RECORDS,
            format: RawLoggerFormat::default(),
            zstd_level: None,
            flush_interval_secs: default_flush_interval_secs(),
        }
    }
}

/// Trait for persistent state backends.
#[async_trait]
pub trait StateBackend: Send + Sync {
    async fn get_agent_state(&self, agent_id: &str) -> SFResult<Option<crate::AgentState>>;
    async fn set_agent_state(&self, agent_id: &str, state: &crate::AgentState) -> SFResult<()>;

    /// Compare-and-swap agent state.
    /// Atomically sets `agent_id` to `new` only if the current state
    /// equals `expected`. Returns `true` if the swap succeeded.
    async fn cas_agent_state(
        &self,
        agent_id: &str,
        expected: &crate::AgentState,
        new: &crate::AgentState,
    ) -> SFResult<bool>;

    async fn get_checkpoint(&self, task_id: &str) -> SFResult<Option<crate::TaskCheckpoint>>;
    async fn save_checkpoint(&self, checkpoint: &crate::TaskCheckpoint) -> SFResult<()>;
    async fn append_event(&self, task_id: &str, event: &crate::Event) -> SFResult<u64>;
    async fn get_events(
        &self,
        task_id: &str,
        offset: u64,
        limit: usize,
    ) -> SFResult<Vec<crate::Event>>;
    async fn get_board(&self, task_id: &str) -> SFResult<Option<crate::ContextBoard>>;
    async fn set_board_field(&self, task_id: &str, field: &str, value: &str) -> SFResult<()>;
    async fn delete_checkpoint(&self, task_id: &str) -> SFResult<()>;
    async fn delete_board(&self, task_id: &str) -> SFResult<()>;
    async fn remove_board_field(&self, task_id: &str, field: &str) -> SFResult<()>;

    // ─── 计划基线（task_plan）───
    //
    // 一张只含计划列的独立表：任务「打算怎么做」。它没有状态列——状态的唯一
    // 正本在任务图上，两张表各存一份状态就是两份真值。
    //
    // 默认实现是 `NotImplemented` 而不是空集合：一个读不出基线、却回答「没有
    // 基线」的后端，会把「这个部署没有计划面」与「这些都还没排期」读成同一件
    // 事，而后者会让甘特面画满一屏「未排期」，看着像计划没填，其实是没人问。

    /// 写入（或推进）一条任务的计划基线。
    async fn save_task_plan(&self, plan: &crate::TaskPlan) -> SFResult<()> {
        let _ = plan;
        Err(SFError::NotImplemented("save_task_plan".into()))
    }

    /// 一条任务的计划基线；从未排过期时为 `None`。
    async fn task_plan(
        &self,
        workspace_id: &str,
        task_id: &str,
    ) -> SFResult<Option<crate::TaskPlan>> {
        let _ = (workspace_id, task_id);
        Err(SFError::NotImplemented("task_plan".into()))
    }

    /// 这个 workspace 里全部的计划基线。
    async fn task_plans(&self, workspace_id: &str) -> SFResult<Vec<crate::TaskPlan>> {
        let _ = workspace_id;
        Err(SFError::NotImplemented("task_plans".into()))
    }

    /// 按种类统计**已经跑完**的任务：中位花销与中位时长，样本数不足
    /// `min_samples` 的种类不出现。
    ///
    /// 它是排期的唯一估算来源：派发侧给一件还没有基线的新任务排期时读它，读到
    /// 就用（样本是实测的），读不到就不排——「这一类还没有样本」与「这一类排期
    /// 是零」在甘特面上必须读起来不一样。
    async fn task_kind_records(
        &self,
        workspace_id: &str,
        min_samples: u64,
    ) -> SFResult<Vec<crate::TaskKindRecord>> {
        let _ = (workspace_id, min_samples);
        Err(SFError::NotImplemented("task_kind_records".into()))
    }

    /// Save the full DAG executor state for a workspace.
    async fn save_dag_state(&self, workspace_id: &str, state: &serde_json::Value) -> SFResult<()> {
        let _ = workspace_id;
        let _ = state;
        Ok(())
    }

    /// Load the full DAG executor state for a workspace.
    async fn load_dag_state(&self, workspace_id: &str) -> SFResult<Option<serde_json::Value>> {
        let _ = workspace_id;
        Ok(None)
    }

    // ─── Fine-grained DAG state operations (multi-instance support) ───
    //
    // 存储权威模式的契约面。DagExecutor 在后端 supports_fine_grained()=true
    // 时把所有任务状态读写切到这组方法，内存不再持有权威副本。
    // 语义钉死（所有实现必须一致，不得弱于此规格）：
    // - 依赖边从 Task.blocked_by 派生，实现不得维护独立的反向索引双写
    // - dag_complete_task：仅 Running → Completed，否则 TaskFailed；
    //   同事务内判定依赖全部就绪的 Pending 下游并返回其 id（不翻转状态——
    //   Scheduled 的单一含义是"已发布到 ready 流"，翻转由发布方
    //   schedule_task 完成，否则下游会卡在 Scheduled 永远不被发布）
    // - dag_fail_task：retry_count < max_retries 时 retry_count+1、回
    //   Pending、记 error，返回 (true, [])；否则 Failed 并递归级联取消
    //   全部非终态下游，返回 (false, cancelled_ids)
    // - dag_cancel_task：根任务无条件 Cancelled（终态则 TaskFailed），
    //   递归级联取消全部非终态下游，返回下游被取消 id（不含根）
    // - dag_transition_task：单任务 CAS——当前状态不在 expected 里则
    //   TaskFailed 且不写库，否则整体替换为 updated

    /// Whether this backend implements the fine-grained DAG operations.
    /// `false` means only the snapshot methods above are available.
    fn dag_supports_fine_grained(&self) -> bool {
        false
    }

    /// Get a single task from the DAG state.
    async fn dag_get_task(
        &self,
        workspace_id: &str,
        task_id: &str,
    ) -> SFResult<Option<crate::Task>> {
        let _ = workspace_id;
        let _ = task_id;
        Err(SFError::NotImplemented("dag_get_task".into()))
    }

    /// Save or update a single task in the DAG state (upsert).
    async fn dag_set_task(
        &self,
        workspace_id: &str,
        task_id: &str,
        _task: &crate::Task,
    ) -> SFResult<()> {
        let _ = workspace_id;
        let _ = task_id;
        Err(SFError::NotImplemented("dag_set_task".into()))
    }

    /// 编辑改完验证的唯一收口写者：一次事务里写新的任务事实（`now`/`gap`、
    /// 验证结论与通过时的 `completed`）。`ok=true` 要求 `gap` 为空；失败把
    /// `gap` 写成缺什么并留在未落。默认未实现，存储实现负责原子落盘。
    #[allow(clippy::too_many_arguments)]
    async fn record_edit_completion(
        &self,
        workspace_id: &str,
        task_id: &str,
        _now: &str,
        _gap: &str,
        _ok: bool,
        _verdict: &serde_json::Value,
        _actor: &str,
    ) -> SFResult<()> {
        let _ = (workspace_id, task_id);
        Err(SFError::NotImplemented("record_edit_completion".into()))
    }

    /// Latest editor-completion verdict fact for a task, when the store can
    /// read the event stream. Used to reuse a failed (or passed) judgment for
    /// the same `(task_id, terminal_sha256, change_fingerprint)` instead of
    /// buying another evaluator call. Default `None` for stores that do not
    /// keep the stream.
    async fn latest_completion_review(
        &self,
        _workspace_id: &str,
        _task_id: &str,
    ) -> SFResult<Option<serde_json::Value>> {
        Ok(None)
    }

    /// Single-task compare-and-swap on status: replace the stored task with
    /// `updated` only if its current status is in `expected`. Returns
    /// `TaskFailed` (with the current status in the message) without writing
    /// when the guard fails, `Task not found` when the task does not exist.
    async fn dag_transition_task(
        &self,
        workspace_id: &str,
        task_id: &str,
        _expected: &[crate::TaskStatus],
        _updated: &crate::Task,
    ) -> SFResult<()> {
        let _ = workspace_id;
        let _ = task_id;
        Err(SFError::NotImplemented("dag_transition_task".into()))
    }

    /// [`Self::dag_transition_task`] with the owner as a second guard.
    ///
    /// The write lands only when the stored row is in one of `expected` **and**
    /// its `owner_unit` is `owner`. The caller has already read the row and
    /// checked that the owner is the unit it acts for; this guard is what keeps
    /// that check true at the moment of the write. Without it a handover that
    /// rebinds the row between the read and the write is silently overwritten
    /// by a snapshot taken before it -- the old owner would still act on a task
    /// that is no longer theirs, and the row would carry the old binding back.
    ///
    /// `updated` must itself name `owner`: a transition cannot move a task to
    /// a different owner, because that is the handover's decision, made in its
    /// own transaction.
    ///
    /// Failures are [`SFError::Conflict`] -- the row moved -- rather than
    /// `TaskFailed`, except when the task does not exist at all.
    async fn dag_transition_owned_task(
        &self,
        workspace_id: &str,
        task_id: &str,
        _expected: &[crate::TaskStatus],
        _updated: &crate::Task,
        _owner: &str,
    ) -> SFResult<()> {
        let _ = workspace_id;
        let _ = task_id;
        Err(SFError::NotImplemented("dag_transition_owned_task".into()))
    }

    /// 接活：把一条还在等人接的行交给 `updated` 里写的那个人，原子地。
    ///
    /// 与 [`Self::dag_transition_task`] 的差别只有一道守卫，而那道守卫就是「接活
    /// 只能成功一次」：写入只在**这一行此刻没有人持有时**落地。判据读的是存储里
    /// 那一行自己的认领与租约，不是调用方读到的快照——两个消费者同时读到「待接」
    /// 时，只有一个的写会落下来，另一个拿到 [`SFError::Conflict`]，于是同一条活
    /// 不会被两个人同时认走。
    ///
    /// 状态门槛仍是调用方给的 `expected`：一条已经跑完或已被取消的行不在任何
    /// 一份 `expected` 里，因为接活不是复活。
    ///
    /// 默认实现返回 `NotImplemented`，与同一族的另外两个迁移方法一致：没有存储的
    /// 后端不该悄悄把认领做成一次无条件覆盖。
    async fn dag_claim_task(
        &self,
        workspace_id: &str,
        task_id: &str,
        _expected: &[crate::TaskStatus],
        _updated: &crate::Task,
    ) -> SFResult<()> {
        let _ = workspace_id;
        let _ = task_id;
        Err(SFError::NotImplemented("dag_claim_task".into()))
    }

    /// Remove a task from the DAG state.
    async fn dag_remove_task(&self, workspace_id: &str, task_id: &str) -> SFResult<()> {
        let _ = workspace_id;
        let _ = task_id;
        Err(SFError::NotImplemented("dag_remove_task".into()))
    }

    /// List all task IDs in a workspace.
    async fn dag_list_tasks(&self, workspace_id: &str) -> SFResult<Vec<String>> {
        let _ = workspace_id;
        Err(SFError::NotImplemented("dag_list_tasks".into()))
    }

    /// List all tasks in a workspace. The default loops over
    /// [`Self::dag_list_tasks`] + [`Self::dag_get_task`]; backends should
    /// override with a single query.
    async fn dag_get_all_tasks(&self, workspace_id: &str) -> SFResult<Vec<crate::Task>> {
        let ids = self.dag_list_tasks(workspace_id).await?;
        let mut tasks = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(t) = self.dag_get_task(workspace_id, &id).await? {
                tasks.push(t);
            }
        }
        Ok(tasks)
    }

    /// 一个工作区里某一类任务：台账读它自己那几十行，不把整张图读一遍。
    ///
    /// 默认实现读全量再筛，正确但慢；库把种类存在列上时应当覆盖，让筛选发生在查询里
    /// （现网 `default` 工作区单次读六万行，而台账只有其中几百行）。种类词是
    /// [`crate::TaskType::kind_key`] 的那一个拼法，与写入时落进 `kind` 列的同一个字符串。
    async fn dag_get_tasks_of_type(
        &self,
        workspace_id: &str,
        task_type: &str,
    ) -> SFResult<Vec<crate::Task>> {
        Ok(self
            .dag_get_all_tasks(workspace_id)
            .await?
            .into_iter()
            .filter(|task| task.task_type.kind_key() == task_type)
            .collect())
    }

    /// The rows in a workspace that can still bear on a dispatch decision.
    ///
    /// [`crate::TaskStatus::affects_dispatch`] is the rule and this is the
    /// reader that applies it: `Failed` and `Cancelled` rows are left out,
    /// `Completed` is kept because `blocked_by` resolves through it.
    ///
    /// The dispatch loop asks this on every pass, and a workspace that has been
    /// running for a week is mostly history — measured on 2026-11-05, one pass
    /// read 9,916 rows of which 5,843 could not change its answer, at ~1.9 s
    /// per read. The default filters [`Self::dag_get_all_tasks`], which is
    /// correct but reads everything; a backend that stores the status in a
    /// column should override this so the exclusion happens in the query.
    async fn dag_get_live_tasks(&self, workspace_id: &str) -> SFResult<Vec<crate::Task>> {
        Ok(self
            .dag_get_all_tasks(workspace_id)
            .await?
            .into_iter()
            .filter(|task| task.status.affects_dispatch())
            .collect())
    }

    /// The rows in a workspace that sit in one state.
    ///
    /// One question on the dispatch path asks about a single board column --
    /// "is this project's running column full?" -- and it is asked once per
    /// start attempt, which under a backlog is once per redelivery of a ready
    /// message. Answering it out of [`Self::dag_get_all_tasks`] reads the whole
    /// graph to count a handful of rows: on one host that was 9,901 rows and
    /// 72 MB per attempt, 1.7-6.4 s each (本机实测，2026-11-06), on a database
    /// whose every other reader was already waiting seconds for its turn.
    ///
    /// The default filters [`Self::dag_get_all_tasks`], which is correct but
    /// reads everything; a backend that stores the state in a column should
    /// override this so the selection happens in the query.
    async fn dag_get_tasks_in_status(
        &self,
        workspace_id: &str,
        status: crate::TaskStatus,
    ) -> SFResult<Vec<crate::Task>> {
        Ok(self
            .dag_get_all_tasks(workspace_id)
            .await?
            .into_iter()
            .filter(|task| task.status == status)
            .collect())
    }

    /// Counts of a workspace's rows, by state.
    ///
    /// The task-graph reading publishes one cell per state on every refresh, and
    /// it used to get them by pulling the whole graph back and counting here.
    /// A graph only grows: measured 2026-11-09, one workspace held 3,598 rows and
    /// that read took 1.0-1.8 s, 1,628 times an hour. Counting is a `GROUP BY`;
    /// asking for every row in order to produce eight integers makes the cost of
    /// the reading follow the workspace's history.
    ///
    /// The default counts [`Self::dag_get_all_tasks`], which is correct but reads
    /// everything; a backend that stores the status in a column should override
    /// this so the counting happens in the query.
    async fn dag_task_status_counts(&self, workspace_id: &str) -> SFResult<Vec<(String, u64)>> {
        let mut counts: Vec<(String, u64)> = Vec::new();
        for task in self.dag_get_all_tasks(workspace_id).await? {
            let key = task.status.as_str().to_string();
            match counts.iter_mut().find(|(state, _)| *state == key) {
                Some(cell) => cell.1 += 1,
                None => counts.push((key, 1)),
            }
        }
        Ok(counts)
    }

    /// The rows in a workspace that sit in any of `states`.
    ///
    /// The reading asks two questions of the same graph: how many rows are in
    /// each state, and what the rows that can still move look like. The second
    /// question is about [`crate::TaskStatus::Pending`], `Scheduled` and
    /// `Running` only -- a finished row's age is history, not a stall -- so the
    /// rows it reads for should be exactly those.
    ///
    /// The default filters [`Self::dag_get_all_tasks`]; a backend that stores the
    /// state in a column should override this so the exclusion happens in the
    /// query.
    async fn dag_get_tasks_in_states(
        &self,
        workspace_id: &str,
        states: &[crate::TaskStatus],
    ) -> SFResult<Vec<crate::Task>> {
        Ok(self
            .dag_get_all_tasks(workspace_id)
            .await?
            .into_iter()
            .filter(|task| states.contains(&task.status))
            .collect())
    }

    /// The rows in a workspace that carry a venue label.
    ///
    /// The venue board answers three numbers per venue by folding
    /// [`crate::Task::venue_label`], and every row without a label is read
    /// only to be dropped. A workspace that has been running for a while is
    /// almost entirely such rows -- 实测 2026-11-06: 9,987 of 9,991 rows
    /// carried no label, read on every poll of a board that shows four tasks,
    /// and a scan of the label took about a second. The default filters
    /// [`Self::dag_get_all_tasks`], which is correct but reads everything; a
    /// backend that stores the label should override this so the exclusion
    /// happens in the query.
    ///
    /// Terminal rows belong to the answer: the board's latest-verdict and
    /// written-back columns are read from tasks that are already done, so a
    /// backend that excluded everything [`crate::TaskStatus::affects_dispatch`]
    /// excludes would empty both columns while still returning rows.
    async fn dag_get_venue_tasks(&self, workspace_id: &str) -> SFResult<Vec<crate::Task>> {
        Ok(self
            .dag_get_all_tasks(workspace_id)
            .await?
            .into_iter()
            .filter(|task| task.venue_label().is_some())
            .collect())
    }

    /// Counts of the tasks this backend holds, by state, across every
    /// workspace it knows about.
    ///
    /// `None` means this backend cannot answer — it holds no enumerable task
    /// inventory — and that is deliberately not the same statement as a zero:
    /// a caller rendering "no reading" as "no tasks" reports a fleet it never
    /// looked at, and the reading looks exactly like a real one.
    async fn task_status_counts(&self) -> SFResult<Option<crate::TaskStatusCounts>> {
        Ok(None)
    }

    /// Get dependency list (task IDs this task is blocked by).
    /// Derived from the stored task's `blocked_by`.
    async fn dag_get_dependencies(
        &self,
        workspace_id: &str,
        task_id: &str,
    ) -> SFResult<Vec<String>> {
        let _ = workspace_id;
        let _ = task_id;
        Err(SFError::NotImplemented("dag_get_dependencies".into()))
    }

    /// Get dependents list (task IDs blocked by this task).
    /// Derived by scanning stored tasks' `blocked_by`.
    async fn dag_get_dependents(&self, workspace_id: &str, task_id: &str) -> SFResult<Vec<String>> {
        let _ = workspace_id;
        let _ = task_id;
        Err(SFError::NotImplemented("dag_get_dependents".into()))
    }

    /// Atomically complete a task and compute ready dependents.
    /// Guard: only `Running` tasks can complete (other states → TaskFailed).
    /// In the same atomic unit, dependents whose dependencies are all
    /// Completed are identified and their IDs returned — they stay `Pending`;
    /// flipping to `Scheduled` is the publisher's job (`Scheduled` means
    /// "published to the ready stream", nothing else).
    async fn dag_complete_task(
        &self,
        workspace_id: &str,
        task_id: &str,
        _result: serde_json::Value,
    ) -> SFResult<Vec<String>> {
        let _ = workspace_id;
        let _ = task_id;
        Err(SFError::NotImplemented("dag_complete_task".into()))
    }

    /// Atomically fail a task.
    /// `retry_count < max_retries`: bump retry_count, back to `Pending` with
    /// `retry_not_before = now + retry_delay`, returns `(true, [])`. Otherwise
    /// `Failed` + recursive cascade-cancel of all non-terminal downstream
    /// tasks, returns `(false, cancelled)`.
    /// `cause` 与 `error` 一起落到任务记录上：文本给人读，类型给判定读。
    ///
    /// `max_retries` 由调用方按失败原因算出，不是任务类型的固定配额：确定性
    /// 失败传 0。退避同理由调用方按任务类型与已尝试次数算出后传进来，实现侧
    /// 只负责让它随任务落库——判定重试的进程与之后重新投递它的进程可能不是
    /// 同一个，退避留在内存里就会丢。
    ///
    /// 参数到 8 个是形状问题，不是没收拾：失败这一格由四样互不相同的量描述
    /// （给人读的文本、上游的类型、谁付账、重试配额与退避），把它们合成一个
    /// 结构体要同时改三处实现和三个调用点，那是另一件事；在那之前，这里
    /// 借这条 `allow` 记下「是同一个契约被摊平了」，而不是掩盖某个参数没人要。
    #[allow(clippy::too_many_arguments)]
    async fn dag_fail_task(
        &self,
        workspace_id: &str,
        task_id: &str,
        _error: String,
        _cause: Option<UpstreamFailure>,
        _payer: Option<FailureCause>,
        _max_retries: u32,
        _retry_delay: std::time::Duration,
    ) -> SFResult<(bool, Vec<String>)> {
        let _ = workspace_id;
        let _ = task_id;
        Err(SFError::NotImplemented("dag_fail_task".into()))
    }

    /// Atomically cancel a task and recursive cascade-cancel all
    /// non-terminal downstream tasks. Returns the downstream cancelled IDs
    /// (excluding the root). Terminal root → TaskFailed.
    async fn dag_cancel_task(
        &self,
        workspace_id: &str,
        task_id: &str,
        _reason: String,
    ) -> SFResult<Vec<String>> {
        let _ = workspace_id;
        let _ = task_id;
        Err(SFError::NotImplemented("dag_cancel_task".into()))
    }

    /// Append one retry attempt to the task's shared retry history.
    async fn dag_append_retry(
        &self,
        workspace_id: &str,
        task_id: &str,
        _attempt: &crate::RetryAttempt,
    ) -> SFResult<()> {
        let _ = workspace_id;
        let _ = task_id;
        Err(SFError::NotImplemented("dag_append_retry".into()))
    }

    /// Get the shared retry history for a task.
    async fn dag_get_retry_history(
        &self,
        workspace_id: &str,
        task_id: &str,
    ) -> SFResult<Vec<crate::RetryAttempt>> {
        let _ = workspace_id;
        let _ = task_id;
        Err(SFError::NotImplemented("dag_get_retry_history".into()))
    }

    /// Clear all DAG state for a workspace.
    async fn dag_clear_workspace(&self, workspace_id: &str) -> SFResult<()> {
        let _ = workspace_id;
        Err(SFError::NotImplemented("dag_clear_workspace".into()))
    }
}

/// Sparse vector representation for keyword-aware retrieval.
/// Each non-zero dimension corresponds to a vocabulary token (e.g. BGE-M3
/// sparse output).  Compatible with Qdrant sparse-vector indexes.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Default)]
pub struct SparseEmbedding {
    pub indices: Vec<u32>,
    pub values: Vec<f32>,
}

impl SparseEmbedding {
    pub fn new(indices: Vec<u32>, values: Vec<f32>) -> Self {
        Self { indices, values }
    }
}

/// A single search result returned by [`VectorBackend::search`].
#[derive(Debug, Clone)]
pub struct VectorSearchResult {
    pub id: String,
    pub score: f32,
    pub metadata: Value,
}

/// Runtime vector-storage abstraction for semantic search and long-term memory.
/// Implementations: Qdrant (default), Milvus, Memory (testing).
#[async_trait]
pub trait VectorBackend: Send + Sync {
    /// Create a new collection with the given dimension.
    async fn create_collection(&self, collection: &str, dimension: usize) -> SFResult<()>;

    /// Delete a collection and all its vectors.
    async fn delete_collection(&self, collection: &str) -> SFResult<()>;

    /// Insert dense vectors with associated metadata.
    async fn insert(
        &self,
        collection: &str,
        vectors: Vec<Vec<f32>>,
        metadata: Vec<Value>,
    ) -> SFResult<Vec<String>>;

    /// Insert sparse vectors with associated metadata.
    /// Backends that do not support sparse vectors may return an error or
    /// implement a no-op fallback.
    async fn insert_sparse(
        &self,
        collection: &str,
        sparse: Vec<SparseEmbedding>,
        metadata: Vec<Value>,
    ) -> SFResult<Vec<String>>;

    /// Search for the top-k most similar dense vectors.
    async fn search(
        &self,
        collection: &str,
        vector: &[f32],
        top_k: usize,
    ) -> SFResult<Vec<VectorSearchResult>>;

    /// Search for the top-k most similar sparse vectors.
    /// Default implementation returns an empty result set so callers can
    /// gracefully degrade to dense-only search.
    async fn search_sparse(
        &self,
        collection: &str,
        sparse: &SparseEmbedding,
        top_k: usize,
    ) -> SFResult<Vec<VectorSearchResult>> {
        let _ = (collection, sparse, top_k);
        Ok(Vec::new())
    }

    /// Hybrid search combining dense and sparse vectors.
    /// The default implementation performs dense recall and sparse recall
    /// independently, then fuses the two result lists via Reciprocal Rank
    /// Fusion (RRF, k=60).  Production backends (e.g. Qdrant) should
    /// override this to perform native hybrid search when available.
    async fn search_hybrid(
        &self,
        collection: &str,
        dense: &[f32],
        sparse: Option<&SparseEmbedding>,
        top_k: usize,
    ) -> SFResult<Vec<VectorSearchResult>> {
        let dense_results = self.search(collection, dense, top_k * 2).await?;

        let sparse_results = if let Some(s) = sparse {
            self.search_sparse(collection, s, top_k * 2).await?
        } else {
            Vec::new()
        };

        if sparse_results.is_empty() {
            let mut out = dense_results;
            out.truncate(top_k);
            return Ok(out);
        }

        // RRF fusion (k=60).
        /// The damping constant of reciprocal rank fusion as the literature defines it
        /// (k = 60): it holds the weight of the lowest ranks near the weight of the
        /// highest instead of letting one list's top hit decide the fusion.
        // cap: fixed — 取的是 RRF 论文的 k = 60：它让最低那些名次的权重接近最高的，而不是让一张表的头名决定整次融合
        // keep: 删掉后换一个 k，最低名次的权重被压低，一张表的头名决定整次融合；由「RRF 论文的 k=60」兜住
        const RRF_K: f32 = 60.0;
        let mut fused_scores: std::collections::HashMap<String, f32> =
            std::collections::HashMap::new();

        for (rank, r) in dense_results.iter().enumerate() {
            let score = 1.0 / (RRF_K + (rank + 1) as f32);
            *fused_scores.entry(r.id.clone()).or_insert(0.0) += score;
        }

        for (rank, r) in sparse_results.iter().enumerate() {
            let score = 1.0 / (RRF_K + (rank + 1) as f32);
            *fused_scores.entry(r.id.clone()).or_insert(0.0) += score;
        }

        let mut ranked: Vec<(String, f32)> = fused_scores.into_iter().collect();
        ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        ranked.truncate(top_k);

        // Build final results preserving metadata from dense results when
        // available, otherwise from sparse results.
        let dense_map: std::collections::HashMap<String, VectorSearchResult> = dense_results
            .into_iter()
            .map(|r| (r.id.clone(), r))
            .collect();
        let sparse_map: std::collections::HashMap<String, VectorSearchResult> = sparse_results
            .into_iter()
            .map(|r| (r.id.clone(), r))
            .collect();

        let mut out = Vec::with_capacity(ranked.len());
        for (id, score) in ranked {
            if let Some(mut r) = dense_map
                .get(&id)
                .cloned()
                .or_else(|| sparse_map.get(&id).cloned())
            {
                r.score = score;
                out.push(r);
            }
        }
        Ok(out)
    }

    /// Delete vectors by their IDs.
    async fn delete(&self, collection: &str, ids: &[String]) -> SFResult<()>;

    /// Check whether a collection exists.
    async fn collection_exists(&self, collection: &str) -> SFResult<bool>;
}

/// WAL (Write-Ahead Log) record for event persistence.
/// Each record is a self-contained, serializable unit that can be
/// appended to a durable log and replayed later for recovery.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WalRecord {
    /// Monotonic sequence number within a session.
    pub seq: u64,
    /// Session identifier for grouping related records.
    pub session_id: String,
    /// Event type discriminator.
    pub event_type: WalEventType,
    /// JSON payload. Schema depends on event_type.
    pub payload: serde_json::Value,
    /// UTC timestamp of when the record was created.
    pub timestamp: DateTime<Utc>,
    /// Optional checksum for integrity verification (future).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checksum: Option<String>,
}

/// Event type classification for WAL records.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WalEventType {
    /// Agent lifecycle start.
    AgentStart,
    /// Agent lifecycle end.
    AgentEnd,
    /// A turn started.
    TurnStart,
    /// A turn ended.
    TurnEnd,
    /// LLM message started streaming.
    MessageStart,
    /// LLM message content delta.
    MessageDelta,
    /// LLM message finished.
    MessageEnd,
    /// Tool execution started.
    ToolExecutionStart,
    /// Tool execution progress.
    ToolExecutionDelta,
    /// Tool execution completed.
    ToolExecutionEnd,
    /// State machine transition.
    StateChange,
    /// Task status changed in orchestrator.
    TaskStatusChange,
    /// Self-review completed.
    SelfReview,
    /// A ReAct step started.
    ReActStepStart,
    /// A ReAct step ended.
    ReActStepEnd,
    /// Agent encountered an internal error.
    AgentError,
    /// Resource threshold breached.
    ResourceAlert,
    /// Heartbeat event.
    Heartbeat,
    /// Checkpoint saved successfully.
    CheckpointSaved,
    /// Custom application event.
    Custom { name: String },
}

/// WAL operation errors.
#[derive(Debug, thiserror::Error)]
pub enum WalError {
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[error("Backend error: {0}")]
    Backend(String),

    #[error("Record not found: session={session_id}, seq={seq}")]
    NotFound { session_id: String, seq: u64 },

    #[error("Corrupted record at seq={seq}: {reason}")]
    Corrupted { seq: u64, reason: String },
}

/// WAL backend trait.
/// Implementations provide durable storage for WAL records.
/// Higher-level logic (batching, compression, retention) lives in the consumer layer.
#[async_trait::async_trait]
pub trait WalBackend: Send + Sync + std::fmt::Debug {
    /// Append a single record to the log.
    /// Returns the sequence number assigned to the record.
    async fn append(&self, record: WalRecord) -> Result<u64, WalError>;

    /// Read records starting from the given sequence number (inclusive).
    async fn read_since(&self, session_id: &str, seq: u64) -> Result<Vec<WalRecord>, WalError>;

    /// Read the latest N records for a session.
    async fn read_latest(&self, session_id: &str, limit: usize)
        -> Result<Vec<WalRecord>, WalError>;

    /// Truncate records before the given sequence number for a session.
    async fn truncate_before(&self, session_id: &str, seq: u64) -> Result<(), WalError>;

    /// Get the next sequence number for a session.
    async fn next_seq(&self, session_id: &str) -> Result<u64, WalError>;
}

/// Helper to build WAL records with auto timestamp.
impl WalRecord {
    pub fn new(
        seq: u64,
        session_id: impl Into<String>,
        event_type: WalEventType,
        payload: serde_json::Value,
    ) -> Self {
        Self {
            seq,
            session_id: session_id.into(),
            event_type,
            payload,
            timestamp: Utc::now(),
            checksum: None,
        }
    }

    /// Encode this record as a JSON line (backward-compatible format).
    pub fn encode_to_json_line(&self) -> Result<String, WalError> {
        serde_json::to_string(self).map_err(WalError::Serialization)
    }

    /// Decode a record from a JSON line (backward-compatible format).
    pub fn decode_from_json_line(line: &str) -> Result<Self, WalError> {
        serde_json::from_str(line).map_err(WalError::Serialization)
    }
}

// Hot/Warm/Cold tier migration for raw-data files.
// `FileRawLogger` writes append-only length-delimited Protobuf files into
// `{base_dir}/{stream}/{YYYY-MM-DD}.proto.bin (or .proto.bin.zst when
// compression is enabled)`. Those files start in the **hot**
// tier (local SSD, uncompressed). After `hot_duration` they are compressed
// with zstd and stay locally as the **warm** tier. After `warm_duration`
// they are uploaded to the configured [`ObjectBackend`] (S3/COS/MinIO) and
// become the **cold** tier; the local copy is removed once the upload is
// verified.
// Each migrated file produces a [`RawLogIndexEntry`] persisted via a
// [`RawLogIndexStore`] (PostgreSQL in production, memory in tests). The
// query API in `cog-gateway` reads the same store to locate raw files.

/// Storage tier for raw-data files and traces.
/// `StorageTier` is the canonical name; `Tier` is kept as a backward-compatible alias.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StorageTier {
    Hot,
    Warm,
    Cold,
}

impl StorageTier {
    pub fn as_str(&self) -> &'static str {
        match self {
            StorageTier::Hot => "hot",
            StorageTier::Warm => "warm",
            StorageTier::Cold => "cold",
        }
    }
}

impl std::str::FromStr for StorageTier {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "hot" => Ok(StorageTier::Hot),
            "warm" => Ok(StorageTier::Warm),
            "cold" => Ok(StorageTier::Cold),
            _ => Err(()),
        }
    }
}

/// The tier an entry of `age` belongs in.
///
/// One answer shared by raw-log and trace migration, because both read the same
/// configured durations: derived separately, each could move its own boundary
/// while the config read the same. `warm_duration` is the time spent in warm,
/// so warm ends at `hot_duration + warm_duration`. An age that is negative or
/// unrepresentable in [`std::time::Duration`] (a clock skew placing a timestamp
/// in the future) is treated as zero, leaving that entry where it is rather
/// than demoting it on the strength of a bad timestamp.
pub fn tier_for_age(
    age: chrono::Duration,
    hot_duration: std::time::Duration,
    warm_duration: std::time::Duration,
) -> StorageTier {
    let age = age.to_std().unwrap_or_default();
    if age < hot_duration {
        StorageTier::Hot
    } else if age < hot_duration + warm_duration {
        StorageTier::Warm
    } else {
        StorageTier::Cold
    }
}

/// Tier-migration policy. Durations are measured from the file's modification
/// timestamp.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TierPolicy {
    /// Files newer than this stay in the hot tier (local, uncompressed).
    pub hot_duration: Duration,
    /// Files between `hot_duration` and `hot_duration + warm_duration`
    /// remain on local disk, compressed with zstd.
    pub warm_duration: Duration,
    /// zstd compression level for the warm tier (typical: 3).
    pub warm_compression_level: i32,
    /// zstd compression level for the cold tier (typical: 9).
    pub cold_compression_level: i32,
    /// How often the migrator scans for eligible files.
    pub scan_interval: Duration,
    /// Object-storage key prefix for cold-tier uploads.
    pub cold_key_prefix: String,
}

/// 默认热层保留 7 天：最近一周的原始流是排障与评测最常回看的那一段。
// cap: fixed — 最近一周的原始流是排障与评测最常回看的那一段；这是一次回看窗口的取舍，不是测量
// keep: 删掉后最近一周的原始流不在热层，排障与评测最常回看的那一段要跨层读；由「回看窗口的取舍」兜住
const DEFAULT_HOT_DURATION: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// 默认温层保留 90 天：超过一个季度的事件已经属于归档，但仍要能查。
// cap: fixed — 一个季度之后的事件属于归档但仍要能查；这是分层策略的取舍，不是测量
// keep: 删掉后一个季度内的归档不可查，分层策略把仍要能查的那段切掉；由「一个季度之后仍要能查」兜住
const DEFAULT_WARM_DURATION: Duration = Duration::from_secs(90 * 24 * 60 * 60);

/// zstd 的三档压缩级别：`0` 是库自己的默认档，`3` 是推荐区间里的快档，`9` 是
/// 高压缩档。
///
/// 三个存储面说的是同一件事——原始日志、冷热分层迁移、可观测快照各写一份，改
/// 一处忘一处，盘上就会出现「同一天的日志在两个 tier 用两种档压」。
// cap: fixed — zstd 语义：0 = 库默认档
// keep: 删掉后默认档由各处自己写，同一层用不同压缩档；由「zstd 库默认档」兜住
pub const COMPRESSION_LEVEL_DEFAULT: i32 = 0;
// cap: fixed — zstd 推荐压缩档（快档 3）
// keep: 删掉后热层用别的压缩档，写读两侧的档位对不上；由「zstd 快档 3」兜住
pub const COMPRESSION_LEVEL_WARM: i32 = 3;
// cap: fixed — zstd 推荐压缩档（高压缩档 9）
// keep: 删掉后冷层用别的压缩档，冷数据的存储代价随写入方走；由「zstd 高压缩档 9」兜住
pub const COMPRESSION_LEVEL_COLD: i32 = 9;

/// 默认每小时扫一次分层：分层是按时间的判据，密到分钟级只会重复搬同一批对象。
// cap: fixed — 分层是按时间的判据，密到分钟级只会重复搬同一批对象
// keep: 删掉后分层按分钟重扫，重复搬同一批对象；由「分层是按时间的判据」兜住
const DEFAULT_TIER_SCAN_INTERVAL: Duration = Duration::from_secs(3600);

impl Default for TierPolicy {
    fn default() -> Self {
        Self {
            hot_duration: DEFAULT_HOT_DURATION,
            warm_duration: DEFAULT_WARM_DURATION,
            warm_compression_level: COMPRESSION_LEVEL_WARM,
            cold_compression_level: COMPRESSION_LEVEL_COLD,
            scan_interval: DEFAULT_TIER_SCAN_INTERVAL,
            cold_key_prefix: "raw".into(),
        }
    }
}

/// One row of the `raw_log_index` table.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RawLogIndexEntry {
    // Hour of day (0-23) for hourly rollup granularity.
    pub hour: u8,
    pub stream_name: String,
    pub log_date: NaiveDate,
    /// Part of the key alongside `stream_name` and `log_date`: one day can hold
    /// two files for the same stream when the format changed mid-day.
    pub format: RawFileFormat,
    pub file_path: String,
    pub tier: StorageTier,
    pub size_bytes: u64,
    /// Number of events (records) in the file.
    pub event_count: u64,
    pub checksum: String,
    pub start_time: DateTime<Utc>,
    pub end_time: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

/// Filter used by [`RawLogIndexStore::query`].
#[derive(Debug, Clone, Default)]
pub struct RawLogQuery {
    pub hour: Option<u8>,
    pub stream: Option<String>,
    pub start: Option<DateTime<Utc>>,
    pub end: Option<DateTime<Utc>>,
    pub tier: Option<StorageTier>,
    pub limit: Option<usize>,
}

/// Persistence abstraction for `raw_log_index`. Implementations: in-memory
/// (tests) and PostgreSQL.
#[async_trait]
pub trait RawLogIndexStore: Send + Sync {
    async fn upsert(&self, entry: RawLogIndexEntry) -> SFResult<()>;
    async fn query(&self, q: &RawLogQuery) -> SFResult<Vec<RawLogIndexEntry>>;
}

#[cfg(test)]
mod streaming_write_tests {
    use super::*;

    /// 一个只实现了整段写的后端：它没有流式入口，于是第一次开写就必须**如实报错**。
    ///
    /// 这条用例钉的是那个默认实现：`put` 换一个名字继续活着（在内存里攒齐再落）会让
    /// 调用方分辨不出自己拿到的是真流式还是一段攒出来的字节，而整条契约要拆的正是
    /// 那件事。报错是「这里还不能边写边落」，是读数；悄悄缓冲是同一个行为换了名字。
    struct WholeObjectOnly;

    #[async_trait::async_trait]
    impl ObjectBackend for WholeObjectOnly {
        async fn put(&self, _key: &str, _data: &[u8]) -> SFResult<String> {
            Ok("uri".into())
        }
        async fn get(&self, _key: &str) -> SFResult<Option<Vec<u8>>> {
            Ok(None)
        }
        async fn delete(&self, _key: &str) -> SFResult<()> {
            Ok(())
        }
        async fn presign_url(&self, _key: &str, _expiry: u64) -> SFResult<String> {
            Ok("uri".into())
        }
        async fn exists(&self, _key: &str) -> SFResult<bool> {
            Ok(false)
        }
        async fn list(&self, _prefix: Option<&str>) -> SFResult<Vec<String>> {
            Ok(Vec::new())
        }
    }

    #[tokio::test]
    async fn a_backend_without_a_streaming_write_says_so() {
        let error = WholeObjectOnly
            .open_write("k")
            .await
            .err()
            .expect("没有流式入口的后端必须报错，而不是悄悄返回一个攒着写的句柄");
        let text = error.to_string();
        assert!(
            text.contains("no streaming write"),
            "判词要说出缺的是什么：{text}"
        );
        assert!(
            text.contains("whole object in memory"),
            "判词要说出它现在是哪一种写：{text}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 原始日志的缓冲条数与刷盘间隔各只有一处声明：默认值读常量，常量上面写着
    /// 它由什么钉住。`#[serde(default = …)]` 走的是同一个常量。
    #[test]
    fn the_raw_logger_reads_its_buffer_and_flush_interval() {
        let cfg = RawLoggerConfig::default();
        assert_eq!(cfg.max_buffer_size, RAW_LOG_MAX_BUFFER_RECORDS);
        assert_eq!(cfg.flush_interval_secs, RAW_LOG_FLUSH_INTERVAL_SECS);
        assert_eq!(default_flush_interval_secs(), RAW_LOG_FLUSH_INTERVAL_SECS);

        let body = include_str!("storage.rs")
            .split("impl Default for RawLoggerConfig")
            .nth(1)
            .expect("the impl is in this file")
            .split("\n}\n")
            .next()
            .unwrap();
        let bare: Vec<&str> = body
            .lines()
            .filter(|line| {
                line.split_once(':').is_some_and(|(field, value)| {
                    let value = value.trim().trim_end_matches(',');
                    !field.is_empty()
                        && field.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                        && value.starts_with(|c: char| c.is_ascii_digit())
                        && value != "0"
                })
            })
            .map(str::trim)
            .collect();
        assert!(bare.is_empty(), "默认值要读具名常量：{bare:?}");
    }
}
