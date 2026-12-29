use crate::{AgentEvent, SFResult};
use chrono::{DateTime, NaiveDate, Utc};
use futures::Stream;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::pin::Pin;
use std::sync::Arc;

// Re-export futures::Stream so consumers can work with AgentEventStream without
// adding a separate futures dependency.

/// A boxed stream of [`AgentEvent`]s yielded by [`ObservabilityGateway::subscribe_events`].
pub type AgentEventStream = Pin<Box<dyn Stream<Item = SFResult<AgentEvent>> + Send>>;

/// Filter criteria for event subscription.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct EventFilter {
    pub agent_id: Option<String>,
    pub task_id: Option<String>,
    pub squad_id: Option<String>,
    pub event_types: Option<Vec<String>>,
    pub since: Option<DateTime<Utc>>,
}

/// Metrics snapshot for a single task.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TaskMetrics {
    pub task_id: String,
    pub total_tokens: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub tool_calls: u32,
    pub iterations: u32,
    pub duration_ms: u64,
    pub timestamp: DateTime<Utc>,
}

/// A single structured log entry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LogEntry {
    pub timestamp: DateTime<Utc>,
    pub level: String,
    pub source: String,
    pub message: String,
    pub metadata: serde_json::Value,
}

/// Index entry for a raw Protobuf log segment.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RawLogIndex {
    pub stream: String,
    pub date: NaiveDate,
    pub file_path: String,
    pub encoding: String,
    pub record_count: u64,
    pub byte_size: u64,
    pub created_at: DateTime<Utc>,
}

/// The verdict a cluster overview carries over its alert evidence.
///
/// One declaration: the gateway decides it, both storage backends default to
/// it, and the panel colours it. Every one of those reads these words instead
/// of spelling the same three strings again — a word spelled by hand at a
/// consumer is a value no producer emits, and it reads on screen exactly like
/// "the source said nothing".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClusterHealth {
    /// The alert source answered and nothing was firing.
    Healthy,
    /// The source answered and something was firing.
    Degraded,
    /// No source answered. "I did not look" — kept apart from "nothing is
    /// firing" on purpose.
    Unknown,
}

impl ClusterHealth {
    /// Every word this vocabulary has. Readers that must cover all of them
    /// iterate this rather than listing the variants again.
    pub const ALL: [ClusterHealth; 3] = [
        ClusterHealth::Healthy,
        ClusterHealth::Degraded,
        ClusterHealth::Unknown,
    ];

    /// The word this verdict travels as, on the wire and in the panel.
    pub fn as_str(&self) -> &'static str {
        match self {
            ClusterHealth::Healthy => "healthy",
            ClusterHealth::Degraded => "degraded",
            ClusterHealth::Unknown => "unknown",
        }
    }

    /// Read a word back. Case-insensitive, because the wire is the only place
    /// these words are not already typed.
    pub fn parse(word: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|health| health.as_str().eq_ignore_ascii_case(word))
    }
}

/// Serialised through [`ClusterHealth::as_str`] rather than through a
/// `#[serde(rename)]` on each variant: a rename attribute is a second place the
/// word is written, and the two can part company without the compiler saying
/// so.
impl Serialize for ClusterHealth {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// A word outside [`ClusterHealth::ALL`] is an error, not a silent `Unknown`:
/// the two mean opposite things, and folding them together would report a
/// vocabulary mismatch as "nobody looked".
impl<'de> Deserialize<'de> for ClusterHealth {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let word = String::deserialize(deserializer)?;
        Self::parse(&word).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "unknown cluster health {word:?}; declared words are {:?}",
                ClusterHealth::ALL.map(|health| health.as_str())
            ))
        })
    }
}

/// Cluster-wide observability overview.
///
/// Every count here is `Option`: `None` means the backend could not produce
/// that reading, and it must stay distinguishable from a zero. A field that
/// silently reports 0 for "I did not look" is worse than a missing one — the
/// consumer cannot tell an idle cluster from a broken reader, and the number
/// arrives in exactly the shape of a real one.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ClusterOverview {
    pub total_agents: Option<usize>,
    pub active_agents: Option<usize>,
    pub total_tasks: Option<usize>,
    pub active_tasks: Option<usize>,
    pub queued_tasks: Option<usize>,
    pub failed_tasks: Option<usize>,
    pub avg_task_duration_ms: Option<u64>,
    /// Verdict over the alert面: `degraded` while anything is firing,
    /// `healthy` when the source answered and nothing was, `unknown` when no
    /// source answered at all. The scope is exactly that evidence — a
    /// "healthy" here claims nothing is firing, not that every component was
    /// verified working.
    pub cluster_health: ClusterHealth,
    pub timestamp: DateTime<Utc>,
    pub total_squads: Option<usize>,
    pub active_squads: Option<usize>,
}

/// Squad lifecycle status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SquadStatus {
    Pending,
    Running,
    Complete,
    Failed,
    Retrying,
}

/// Summarized view of an agent within a squad.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentSummary {
    pub agent_id: String,
    pub state: crate::AgentState,
    pub task_id: Option<String>,
    pub last_heartbeat: DateTime<Utc>,
}

/// Summarized view of a squad within a crew.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SquadSummary {
    pub squad_id: String,
    pub status: SquadStatus,
    pub agent_count: usize,
    pub completed_agent_count: usize,
}

/// Full state of a squad.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SquadState {
    pub squad_id: String,
    pub task_id: String,
    pub status: SquadStatus,
    pub agents: Vec<AgentSummary>,
    pub completion_pct: f32,
    pub retry_count: u32,
    pub snapshot_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// The header a hop copies verbatim so the next process continues the trace.
///
/// Spelled here rather than at each writer: this crate stamps it on outbound
/// calls, the gateway stamps it on its own, and the trace store reads it back
/// off the wire. A hop that renames one copy writes a header nobody reads, and
/// the chain simply ends there -- what the operator sees is a shorter trace,
/// which is exactly what a request that never left would look like. Nothing
/// errors, so the three sides only move together if they share a name.
pub const TRACEPARENT_HEADER: &str = "traceparent";

/// See [`TRACEPARENT_HEADER`]. The in-house pair below carries the same ids for
/// hops that predate `traceparent`; they are read as a fallback, in the same
/// way, so a rename is equally silent.
pub const TRACE_ID_HEADER: &str = "x-trace-id";

/// See [`TRACEPARENT_HEADER`].
pub const SPAN_ID_HEADER: &str = "x-span-id";

/// See [`TRACEPARENT_HEADER`].
pub const PARENT_SPAN_ID_HEADER: &str = "x-parent-span-id";

/// Active trace context for a single request/task.
/// Carried through the async call stack and injected into:
/// - AgentEvent metadata
/// - RawEnvelope meta.trace_id / meta.span_id
/// - HTTP headers (`traceparent`, plus the bare x-trace-id / x-span-id)
///
/// `traceparent` is the carrier that survives a process boundary without a
/// shared code base: it is a plain header every hop can copy verbatim, so a
/// request that starts at the gateway and ends in a build Job can be read back
/// as one chain. The bare `x-trace-id` pair stays because in-process readers
/// (event metadata, raw records) already key on the id alone; both are written
/// from this one struct so they cannot name different traces.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TraceContext {
    pub trace_id: String,
    pub span_id: String,
    pub parent_span_id: Option<String>,
    pub sampled: bool,
}

impl TraceContext {
    pub fn new(trace_id: impl Into<String>, span_id: impl Into<String>) -> Self {
        Self {
            trace_id: trace_id.into(),
            span_id: span_id.into(),
            parent_span_id: None,
            sampled: true,
        }
    }

    /// Mint a context whose ids are legal in a `traceparent` header: 16 bytes
    /// (32 hex) for the trace, 8 bytes (16 hex) for the span. A span id of the
    /// wrong width is not a cosmetic detail — every hop that copies this pair
    /// into a header would be copying something a W3C parser rejects, and the
    /// chain would break exactly where it crosses a process boundary.
    pub fn generate() -> Self {
        Self {
            trace_id: uuid::Uuid::new_v4().to_string().replace("-", ""),
            span_id: uuid::Uuid::new_v4().to_string().replace("-", "")[..16].to_string(),
            parent_span_id: None,
            sampled: true,
        }
    }

    pub fn with_parent(mut self, parent_span_id: impl Into<String>) -> Self {
        self.parent_span_id = Some(parent_span_id.into());
        self
    }

    /// Render the W3C `traceparent` value: `00-<trace32>-<span16>-<flags>`.
    ///
    /// Returns `None` when this context's ids are not the widths the format
    /// allows (an id minted by an older path can be 32 hex). Emitting a header
    /// a spec-compliant receiver would reject is worse than emitting nothing:
    /// the downstream hop generates a fresh trace, and the chain splits with no
    /// error anywhere. The caller can see the `None` and decide.
    pub fn to_traceparent(&self) -> Option<String> {
        if !is_lower_hex(&self.trace_id, 32) || !is_lower_hex(&self.span_id, 16) {
            return None;
        }
        if is_all_zero(&self.trace_id) || is_all_zero(&self.span_id) {
            return None;
        }
        Some(format!(
            "00-{}-{}-{}",
            self.trace_id,
            self.span_id,
            if self.sampled { "01" } else { "00" }
        ))
    }

    /// Parse a W3C `traceparent` value received from another process.
    ///
    /// Ids are normalised to lowercase: the format is lowercase-only, and a
    /// peer that sends uppercase is still naming the same trace, so rejecting
    /// it would split the chain over a case difference. Everything else that
    /// does not match the shape is rejected, because a malformed id accepted
    /// here becomes a trace nobody can join later.
    pub fn from_traceparent(value: &str) -> Option<Self> {
        let mut parts = value.trim().split('-');
        let version = parts.next()?;
        let trace_id = parts.next()?;
        let span_id = parts.next()?;
        let flags = parts.next()?;
        if parts.next().is_some() || version != "00" {
            return None;
        }
        if !is_hex(trace_id, 32) || !is_hex(span_id, 16) || !is_hex(flags, 2) {
            return None;
        }
        let trace_id = trace_id.to_ascii_lowercase();
        let span_id = span_id.to_ascii_lowercase();
        if is_all_zero(&trace_id) || is_all_zero(&span_id) {
            return None;
        }
        let sampled = u8::from_str_radix(flags, 16).map(|f| f & 0x01 == 1).ok()?;
        Some(Self {
            trace_id,
            span_id,
            parent_span_id: None,
            sampled,
        })
    }

    pub fn to_headers(&self) -> HashMap<String, String> {
        let mut h = HashMap::new();
        h.insert(TRACE_ID_HEADER.into(), self.trace_id.clone());
        h.insert(SPAN_ID_HEADER.into(), self.span_id.clone());
        if let Some(tp) = self.to_traceparent() {
            h.insert(TRACEPARENT_HEADER.into(), tp);
        }
        if let Some(ref p) = self.parent_span_id {
            h.insert(PARENT_SPAN_ID_HEADER.into(), p.clone());
        }
        h
    }

    /// Read a context out of inbound headers.
    ///
    /// `traceparent` wins when present: it is the header another process
    /// wrote, so it names the trace this request belongs to. The bare
    /// `x-trace-id` pair is the in-house fallback for hops that predate it.
    pub fn from_headers(headers: &HashMap<String, String>) -> Option<Self> {
        if let Some(tp) = headers.get(TRACEPARENT_HEADER) {
            if let Some(mut ctx) = Self::from_traceparent(tp) {
                ctx.parent_span_id = headers.get(PARENT_SPAN_ID_HEADER).cloned();
                return Some(ctx);
            }
        }
        let trace_id = headers.get(TRACE_ID_HEADER)?;
        let span_id = headers.get(SPAN_ID_HEADER)?;
        Some(Self {
            trace_id: trace_id.clone(),
            span_id: span_id.clone(),
            parent_span_id: headers.get(PARENT_SPAN_ID_HEADER).cloned(),
            sampled: true,
        })
    }
}

/// True when `s` is exactly `len` ASCII hex digits.
fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// True when `s` is exactly `len` lowercase ASCII hex digits — the only form
/// the W3C header allows on the wire.
fn is_lower_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_all_zero(s: &str) -> bool {
    s.bytes().all(|b| b == b'0')
}

/// Prometheus-compatible metrics exporter.
pub trait MetricsExporter: Send + Sync {
    /// Encode metrics into Prometheus text format.
    fn encode(&self) -> crate::SFResult<Vec<u8>>;
}

// ─── Search Backend ────────────────────────────────────────────────────────

/// Single search result.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResult {
    /// Index-local key derived by the search backend from the document path;
    /// not a fact identity and not stored as one.
    pub key: String,
    pub index: String,
    pub score: f64,
    pub highlights: Vec<String>,
    pub source: serde_json::Value,
}

/// Search backend trait — abstracts Elasticsearch / OpenSearch implementations.
#[async_trait::async_trait]
pub trait SearchBackend: Send + Sync {
    /// Search across one or more indices.
    async fn search(
        &self,
        indices: &[String],
        query: &str,
        limit: usize,
    ) -> crate::SFResult<Vec<SearchResult>>;
}

// ─── Replay Engine ─────────────────────────────────────────────────────────

/// Replay engine trait — deterministic re-execution from a persisted trace.
#[async_trait::async_trait]
pub trait ReplayEngine: Send + Sync {
    /// Load a trace by id and replay its events.
    /// Returns the number of events replayed.
    async fn replay(
        &self,
        trace_id: &str,
        event_handler: Box<dyn FnMut(crate::AgentEvent) -> crate::SFResult<()> + Send>,
    ) -> crate::SFResult<u64>;
}

// ─── Observable trait + helpers (merged from observable.rs) ────────────────

/// 原始指标数据点 —— 各业务 crate 暴露原始数据，cog-eval 负责计算最终指标值。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawMetric {
    pub name: String,
    pub value: f64,
    pub timestamp_ms: u64,
    pub labels: HashMap<String, String>,
}

impl RawMetric {
    pub fn new(name: impl Into<String>, value: f64) -> Self {
        let timestamp_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        Self {
            name: name.into(),
            value,
            timestamp_ms,
            labels: HashMap::new(),
        }
    }

    pub fn with_label(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.labels.insert(key.into(), value.into());
        self
    }
}

/// 工具调用快照 —— 用于 TraceFragment 中记录一次工具调用。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCallSnapshot {
    pub tool_name: String,
    pub params: serde_json::Value,
    pub result: Option<serde_json::Value>,
    pub error: Option<String>,
    pub duration_ms: u64,
}

/// 执行轨迹片段 —— 记录单步的完整上下文，用于 D2/D3/D4/D8 等维度的回放与评估。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceFragment {
    pub step_index: usize,
    pub action_type: String,
    pub action_params: serde_json::Value,
    pub thought: Option<String>,
    pub screenshot_hash: Option<String>,
    pub ui_state: Option<serde_json::Value>,
    pub tool_calls: Vec<ToolCallSnapshot>,
    pub duration_ms: u64,
    pub success: bool,
    pub error: Option<String>,
}

/// 一个 observable 会按它分支的维度，以及它在该维度上的序列基数是否有界。
///
/// `bounded` 是给**消费侧**看的：只有有界的维度才允许进周期抓取。逐对象取键的
/// 维度（按 `task_id` 逐 step、按会话 id 逐消息……）在长跑里只会增长，抓它等于把
/// 无界基数引进抓取体，时间一长既压垮抓取也压垮存储。
///
/// 有界性挂在**这个 observable 的这个维度**上，不是挂在维度名上：同一个 "D1" 在
/// 编排面上是累计计数器（有界），在 agent 面上是逐 step 记录（无界），按名字一刀
/// 切会把有界的那半也挡在外面。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DimensionSpec {
    pub name: String,
    pub bounded: bool,
}

impl DimensionSpec {
    /// 该维度的序列基数有界，可以进周期抓取。
    pub fn bounded(name: &str) -> Self {
        Self {
            name: name.into(),
            bounded: true,
        }
    }

    /// 该维度逐对象取键，基数无界，不得进周期抓取；仍可由明确知道自己在干什么的
    /// 消费者按需单采。
    pub fn unbounded(name: &str) -> Self {
        Self {
            name: name.into(),
            bounded: false,
        }
    }
}

/// 可观测性 trait —— 各业务 crate 实现此 trait 暴露原始数据。
#[async_trait::async_trait]
pub trait Observable: Send + Sync {
    async fn collect_metrics(&self, dimension: &str) -> SFResult<Vec<RawMetric>>;
    async fn collect_trace(&self, task_id: &str) -> SFResult<Vec<TraceFragment>>;
    /// 这个 observable 会按哪些维度分支，以及每个维度的基数是否有界。
    ///
    /// 返回空集是"读数不随维度变"的意思：卷占用、trace 分层积压这类 gauge 对每个
    /// 维度都是同一个数，采集侧只采一次。
    fn available_dimensions(&self) -> Vec<DimensionSpec>;
}

/// 按每个 observable 自己声明的维度采集：只问它声明过、且声明为有界、且没被
/// `allow` 挡在外面的那些维度；一个可采的维度都没有的 observable 只采一次。
///
/// 问谁、问哪些，判据都在产出侧——`available_dimensions()` 是产出侧对自己行为的
/// 陈述，消费侧照它来。手写一张"抓哪些维度"的清单当权威，新声明的有界维度会静默
/// 不进抓取（产出侧加了个维度，什么都不报错，就是读数永远不出现），而没声明过的
/// 维度会被问一遍：那些返回空还好，返回"与维度无关的那部分读数"的就会在同一个抓取
/// 体里重复出现——值一样时 Prometheus 当作重复样本丢掉，值在两采之间变一次就变成
/// 同一时间戳冲突的样本而被拒，那一条序列在该次抓取里没有读数。
///
/// `allow` 是叠加在声明之上的**收窄**，不是替代：空 = 不限额，按声明的有界维度全采；
/// 非空 = 只采其中被点名的。无界的维度无论在不在 `allow` 里都不采——它是否该进抓取
/// 由产出侧的有界性声明决定，不由部署方的一个字符串决定。
pub async fn collect_metrics_for_dimensions(
    observables: &[Arc<dyn Observable>],
    allow: &[String],
) -> Vec<RawMetric> {
    let unrestricted = allow.is_empty();
    let mut all = Vec::new();
    for observable in observables {
        let wanted: Vec<String> = observable
            .available_dimensions()
            .into_iter()
            .filter(|spec| {
                spec.bounded && (unrestricted || allow.iter().any(|name| name == &spec.name))
            })
            .map(|spec| spec.name)
            .collect();

        if wanted.is_empty() {
            match observable.collect_metrics("").await {
                Ok(mut metrics) => all.append(&mut metrics),
                Err(e) => tracing::warn!(error = %e, "Observable::collect_metrics failed"),
            }
            continue;
        }
        for dimension in wanted {
            match observable.collect_metrics(&dimension).await {
                Ok(mut metrics) => all.append(&mut metrics),
                Err(e) => {
                    tracing::warn!(dimension = %dimension, error = %e, "Observable::collect_metrics failed")
                }
            }
        }
    }
    all
}

/// 从多个 Observable 聚合指定任务的轨迹片段（便捷函数）。
pub async fn collect_all_traces(
    observables: &[Arc<dyn Observable>],
    task_id: &str,
) -> Vec<TraceFragment> {
    let mut all = Vec::new();
    for observable in observables {
        match observable.collect_trace(task_id).await {
            Ok(traces) => all.extend(traces),
            Err(e) => {
                tracing::warn!(task_id = %task_id, error = %e, "Observable::collect_trace failed")
            }
        }
    }
    all
}

// ─── ObservabilityGateway (merged from storage/observability.rs) ───────────

/// Unified observability gateway for the Supervisor layer.
/// Aggregates queries across all 15 data types so that Supervisor only
/// depends on this single interface rather than individual storage clients.
#[async_trait::async_trait]
pub trait ObservabilityGateway: Send + Sync {
    async fn subscribe_events(&self, filter: EventFilter) -> SFResult<AgentEventStream>;

    async fn get_agent_state(&self, agent_id: &str) -> SFResult<crate::AgentState>;

    async fn get_task_checkpoint(&self, task_id: &str) -> SFResult<Option<crate::TaskCheckpoint>>;

    async fn get_task_metrics(&self, task_id: &str) -> SFResult<TaskMetrics>;

    /// Persist the census of one finished run against its task — the write side
    /// of [`Self::get_task_metrics`].
    ///
    /// Required, with no default: a default would compile into every backend
    /// and quietly drop the reading, leaving the per-task readers (the panel,
    /// the task metrics route, the cluster overview) deriving "no tokens were
    /// spent" from a table nothing ever writes.
    async fn record_task_metrics(&self, metrics: TaskMetrics) -> SFResult<()>;

    async fn get_task_logs(&self, task_id: &str, limit: usize) -> SFResult<Vec<LogEntry>>;

    /// Persist one structured log line against the task that produced it -- the
    /// write side of [`Self::get_task_logs`].
    ///
    /// Required, with no default, for the reason [`Self::record_task_metrics`]
    /// is: until this existed the two storage backends each carried their own
    /// inherent `record_log` and nothing in the tree ever called it, so
    /// `/api/v1/tasks/{id}/logs` answered `[]` for every task ever run. An
    /// empty answer from a route that has a reader is not the same reading as
    /// "this task logged nothing"; it is the reader being told a false thing
    /// about a table no producer writes.
    async fn record_task_log(&self, task_id: &str, entry: LogEntry) -> SFResult<()>;

    async fn get_snapshot_url(&self, snapshot_id: &str) -> SFResult<String>;

    async fn get_raw_log_index(
        &self,
        stream: &str,
        date: chrono::NaiveDate,
    ) -> SFResult<Vec<RawLogIndex>>;

    async fn get_cluster_overview(&self) -> SFResult<ClusterOverview>;

    async fn get_squad_state(&self, squad_id: &str) -> SFResult<SquadState>;

    fn publish_event(&self, event: AgentEvent);
}

// ─── Where startup got to ──────────────────────────────────────────────────

/// Reports that this process has reached a named point in its startup.
///
/// The reader that attributes the birth footprint owns the series and its
/// closed phase list; a crate that loads a model only knows which instant it is
/// at. Linking the reader to say one sentence means the loading crate cannot be
/// built, tested or reused without the exporter and everything the exporter
/// pulls in, so the seam is this trait: the host publishes an implementation
/// and the crate reports through it.
///
/// The phase is `&'static str` rather than `&str` because the series' identity
/// is a closed set of literals: a name built at run time is a name the reader
/// has to trust, and the reader's list is what decides whether a mark becomes a
/// series at all. An implementation that receives a name outside its own set
/// drops it, which is why the argument carries no error channel — a mark that
/// names nothing is a caller's typo, not a failure to report upward.
pub trait BootPhaseMarker: Send + Sync {
    fn mark(&self, phase: &'static str);
}

// ─── Token spend, read from the durable rollup ─────────────────────────────

/// One `(actor, origin, upstream, protocol)` line of token spend, summed over
/// the closed accounting windows a reader asked for.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActorUsage {
    /// Calling component as the gateway normalized it (`self_review`,
    /// `agent:<role>`, `unknown`).
    pub actor: String,
    /// Environment the calls were made from, one of the ledger's closed set:
    /// `gateway_pool`, `resident_worker`, `interactive`, `sandbox`, `eval`, or
    /// `unknown` for a caller that declared none. A separate axis from `actor`
    /// because the same component runs in more than one environment.
    pub origin: String,
    /// Pool identity of the upstream that served the calls.
    pub upstream: String,
    /// Which face the request asked for. Not which numeric convention the row
    /// is in: the gateway reduces an OpenAI-shaped `prompt_tokens` by its
    /// cached count before recording it, so `tokens_input` is the uncached half
    /// of the prompt on every face and `tokens_input + tokens_cached` is the
    /// whole prompt. A reader may therefore sum across faces and compute one
    /// hit ratio; this column only says who asked.
    pub api_style: String,
    /// Every metered call in the range, failed ones included.
    pub calls: i64,
    /// The failed subset of [`Self::calls`]. Kept beside it rather than folded
    /// in: an error row carries zero tokens by construction, so a range whose
    /// every call failed and a range with no traffic at all sum to the same
    /// token count, and the failure count is what tells the two apart.
    pub failed_calls: i64,
    pub tokens_input: i64,
    pub tokens_output: i64,
    pub tokens_cached: i64,
    /// The written half of the cache, summed over the same windows.
    ///
    /// `None` when the line cannot answer it: the OpenAI-compatible face never
    /// reports what it wrote, and no window folded before this half was
    /// recorded carries it. `Some(0)` is a measurement and must render as one;
    /// `None` must not render as zero, or "nobody asked the upstream to keep
    /// anything" and "this face does not say" become the same finding.
    #[serde(default)]
    pub tokens_cache_created: Option<i64>,
    /// Mean wall time across the calls the line covers, weighted by call count
    /// so that it is the mean of the calls rather than the mean of the windows.
    pub avg_latency_ms: i64,
}

/// One rolled read: the spend lines, and the range of windows they were summed
/// over.
///
/// The range travels with the rows because an unfolded range and an idle one
/// are otherwise the same answer — an empty list. The fold lands one window per
/// closed hour, so the trailing hour every caller reaches for first is exactly
/// the one that is not folded yet; without the endpoints a reader cannot tell
/// that from a platform that spent nothing. `covered_since` and
/// `covered_until` are both `None` when no closed window fell inside the range
/// that was asked for, and never one without the other.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RolledUsage {
    /// Start of the oldest window summed.
    pub covered_since: Option<DateTime<Utc>>,
    /// End of the newest window summed.
    pub covered_until: Option<DateTime<Utc>>,
    pub actors: Vec<ActorUsage>,
}

/// One fold row left at its own window's granularity: what a single
/// `(actor, origin, upstream, protocol)` spent inside one accounting window.
///
/// Same axes as [`ActorUsage`], different granularity. Neither can be derived
/// from the other: summing these rows gives that one, and what that one erases
/// — that a day's spend happened in one hour — is exactly what this answers.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WindowSpend {
    pub window_start: DateTime<Utc>,
    pub window_end: DateTime<Utc>,
    pub actor: String,
    pub origin: String,
    pub upstream: String,
    pub api_style: String,
    pub calls: i64,
    pub failed_calls: i64,
    pub tokens_input: i64,
    pub tokens_output: i64,
    pub tokens_cached: i64,
    /// Same three states as [`ActorUsage::tokens_cache_created`], at one
    /// window's granularity.
    #[serde(default)]
    pub tokens_cache_created: Option<i64>,
}

/// The fold read window by window rather than summed, with the range it covers.
///
/// The endpoints carry the same meaning as [`RolledUsage`]'s and are present or
/// absent as a pair: they name the windows actually returned, never the range
/// the caller asked for, so an uncovered request reads as an empty range rather
/// than as an idle platform.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UsageSeries {
    pub covered_since: Option<DateTime<Utc>>,
    pub covered_until: Option<DateTime<Utc>>,
    pub rows: Vec<WindowSpend>,
}

/// One actor's total inside one window, used as a short "who used it" hint.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UsageWindowActor {
    pub actor: String,
    /// Input (including cached) + output, the same total the timeline bar uses.
    pub tokens: i64,
}

/// One closed accounting window summed across every actor and upstream line.
///
/// An idle window is an explicit zero row: presence of the row is what keeps
/// "measured and had no calls" distinct from "not covered yet".
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UsageWindow {
    pub window_start: DateTime<Utc>,
    pub window_end: DateTime<Utc>,
    pub calls: i64,
    pub failed_calls: i64,
    pub tokens_input: i64,
    pub tokens_output: i64,
    pub tokens_cached: i64,
    #[serde(default)]
    pub tokens_cache_created: Option<i64>,
    #[serde(default)]
    pub top_actors: Vec<UsageWindowActor>,
}

/// The timeline read: one row per covered window, with the range it covers.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UsageWindows {
    pub covered_since: Option<DateTime<Utc>>,
    pub covered_until: Option<DateTime<Utc>>,
    pub rows: Vec<UsageWindow>,
}

/// Reader of the durable token-spend rollup.
///
/// Implemented by `cog-observability`, which owns the ledger and its fold, and
/// consumed by the gateway's operator surface. A spend question is answered
/// from the fold rather than by scanning the per-call ledger: the per-call
/// table grows without bound while the same question ("where did yesterday's
/// tokens go") is asked repeatedly, so re-deriving it on every read would put
/// a full scan behind every dashboard refresh. A window that has not been
/// folded yet is absent from the sum, which is why the fold catches up on a
/// timer rather than only when a reader arrives — and why the read reports the
/// range it covered rather than the range it was asked for.
///
/// Required, with no default, for the reason the other reading contracts give:
/// a default would compile into every backend and answer "no tokens were
/// spent" from a source nothing derives, hiding the very spend the face exists
/// to expose.
#[async_trait::async_trait]
pub trait LlmUsageReader: Send + Sync {
    /// Token spend per `(actor, upstream, protocol)` over the closed windows
    /// that fall inside `[since, until)`, summed across them, with the endpoints
    /// of the range those windows cover.
    ///
    /// The returned range is the implementation's own answer, not a restatement
    /// of `since` and `until`: it names the windows that were actually summed,
    /// so a partial answer is visible as a range narrower than the request
    /// rather than as a short sum.
    async fn usage_by_actor_rolled(
        &self,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> SFResult<RolledUsage>;

    /// The same fold, one row per window instead of one row per actor.
    ///
    /// A separate read rather than a flag on the summed one: "who spent the
    /// most over this range" and "when did it spike" are different questions,
    /// and a caller that asked the first has no use for the second's row count
    /// — nor does it want the fold to return a day of rows to answer it.
    async fn usage_series(
        &self,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> SFResult<UsageSeries>;

    /// One row per closed window with the whole window summed, plus a short
    /// top-actor hint for the timeline tooltip.
    async fn usage_windows(
        &self,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> SFResult<UsageWindows>;
}

/// One LLM call a call site decided not to make, and the recorded reason.
///
/// A spend ledger can only ever hold the calls that happened, so a call site
/// that stopped calling and a call site that was deliberately skipped are the
/// same reading on that table: nothing. This is the other half — the saving
/// stated where the decision is taken — and it is what lets a window with no
/// spend be read as either a hole or a decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmSkipRecord {
    /// The stage whose calls were saved, named by the call site itself. It is
    /// the same string the realtime `self_review_verdict_total` series labels
    /// `stage` with, and `reason` is that series' `decided_by`, so the durable
    /// record and the live series name one cell rather than two that have to be
    /// matched up by hand.
    pub stage: String,
    /// Why the call was not made, from the call site's own closed set of
    /// reasons. A `&'static str` rather than a `String` on purpose: the reason
    /// is read as a cell of a fixed vocabulary, and a value built at run time
    /// could open a cell no reader was ever told about while looking exactly
    /// like a reason that stopped happening.
    pub reason: &'static str,
    /// The task whose call was saved; `None` when the skip is not tied to a
    /// task (for example a gate decided before any task was created). Keeping
    /// the task nullable is the same choice the usage ledger makes: an unnamed
    /// skip is a state of its own, not a placeholder gathered into a task.
    pub task_id: Option<String>,
}

/// Writing face of the saved-call ledger.
///
/// Implemented by `cog-observability`, which owns the durable side, and
/// consumed by the crates whose call sites skip work. Required, with no
/// default, for the reason the reading contracts give: a default would compile
/// into every backend and answer "nothing was ever saved" from a source nothing
/// derives — which is the reading this face exists to make impossible.
#[async_trait::async_trait]
pub trait LlmSkipSink: Send + Sync {
    /// Record one saved call. The write is awaited rather than queued, so a
    /// caller that returns from it knows the saving is on the record: a
    /// background queue would lose exactly the records around a rollout, which
    /// is when a pipeline is most likely to be skipping work.
    async fn record_skip(&self, record: &LlmSkipRecord) -> SFResult<()>;
}

// ─── Self-Evolution Metrics ────────────────────────────────────────────────

/// Counter-style metrics for the self-evolution pipeline.
/// Implemented by `cog-observability` and consumed by `cog-reflection`.
#[async_trait::async_trait]
pub trait EvolutionMetrics: Send + Sync {
    async fn record_event(&self, failed: bool);
    async fn record_change_applied(&self);
    async fn record_change_failed(&self);

    /// Record one change refused by the gate, under the criterion it failed.
    ///
    /// Beside [`Self::record_change_failed`], not instead of it: that one counts
    /// every way a change can fail — build, staging, landing — of which the
    /// gate's verdicts are one kind, and folding the criteria into it would
    /// make a number that answers neither question. This one answers which
    /// criterion, which is what tells a reader whether to fix generation, the
    /// freshness of what generation reads, or the verification run itself.
    ///
    /// Required, with no default. A default would compile everywhere and drop
    /// the reading, leaving a counter that is absent rather than zero — and an
    /// absent series reads as "nothing was refused", which is the failure this
    /// axis exists to expose.
    async fn record_change_rejected(&self, cause: crate::RejectionCause);

    /// Record one change the formatter had to rewrite before it could be
    /// judged.
    ///
    /// The verification conforms a change the formatter rewrites, because
    /// returning it costs a whole generation round while the rewrite is
    /// deterministic and instant — and the file that lands is the one the tests
    /// ran against, whichever way the change reaches the base branch. What that
    /// leaves unread is the producer: a generator whose output never needs a
    /// rewrite and one that always does both commit clean code, and without
    /// this count the second reads as the first. Beside
    /// [`Self::record_change_rejected`], not in place of it: a change that was
    /// conformed did not fail anything, and counting it as refused would make
    /// the criterion axis report failures that never happened.
    ///
    /// Required, with no default, for the same reason as the criterion axis.
    async fn record_change_reformatted(&self);
}

// ─── Infrastructure vs business traffic ────────────────────────────────────

/// The path every HTTP surface serves Prometheus text on.
///
/// The extension executor, the gateway, the security gateway and the binary's
/// three standalone observability subcommands answer on it; the security
/// gateway also serves the JSON projection under the same name, and the
/// Pushgateway client builds `/metrics/job/...` from it. The declaration lives
/// here because a copy in each crate is how one surface ends up answering on a
/// path the others never heard of, and nothing fails when it happens: the
/// scraper gets a 404 from one replica and a reading that looks like a quiet
/// pod.
pub const METRICS_PATH: &str = "/metrics";

/// The JSON projection of the same reading, under [`METRICS_PATH`].
///
/// A separate declaration rather than a runtime concatenation so route
/// registration stays static; a unit test keeps it from drifting out from
/// under the parent path.
pub const METRICS_JSON_PATH: &str = "/metrics/json";
/// Anonymous memory held under one host slice.
pub const HOST_SLICE_ANON_BYTES_METRIC: &str = "cogneva_host_slice_anon_bytes";

/// Page cache and other file-backed memory held under one host slice.
pub const HOST_SLICE_FILE_BYTES_METRIC: &str = "cogneva_host_slice_file_bytes";

/// One series per node whose ledger ran, always 1.
pub const HOST_LEDGER_NODE_INFO_METRIC: &str = "cogneva_host_ledger_node_info";

/// How many host slices this node's ledger could actually read.
pub const HOST_LEDGER_SLICES_READABLE_METRIC: &str = "cogneva_host_ledger_slices_readable";

/// Per-pod cgroup working-set memory read by the host ledger.
pub const POD_CGROUP_MEMORY_BYTES_METRIC: &str = "cogneva_pod_cgroup_memory_working_set_bytes";

/// Per-pod cgroup cumulative CPU seconds read by the host ledger.
pub const POD_CGROUP_CPU_SECONDS_TOTAL_METRIC: &str = "cogneva_pod_cgroup_cpu_seconds_total";

/// Whether an `endpoint` label names an infrastructure route rather than
/// business work.
///
/// Liveness probes (`/health`, `/health/live`, `/health/ready`) and the
/// scraper's own poll of [`METRICS_PATH`] run on a fixed timer, always answer
/// 2xx, and carry no user intent. Folded into the same counter as business
/// requests they pad the denominator of every ratio computed over it: probes
/// tick several times a minute while real traffic can fall to zero, so the
/// ratio ends up dominated by requests that cannot fail and a regression
/// affecting only business endpoints hides inside it.
///
/// The producer keeps these routes out of the business series; consumers
/// filter them out of any body that still carries them, because a scrape can
/// reach a replica running an older revision, or read counter totals written
/// before the producer stopped emitting them. Liveness stays observed: a
/// failing probe surfaces as the pod's readiness state and restart count.
pub fn is_infra_endpoint(endpoint: &str) -> bool {
    let metrics = endpoint.strip_prefix(METRICS_PATH);
    endpoint == "/health"
        || endpoint.starts_with("/health/")
        || metrics.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The `endpoint` label of a rendered Prometheus series line, if it has one.
/// `None` for lines without the label: an unclassified series must not be
/// mistaken for infrastructure, since dropping it would lose real traffic.
pub fn series_endpoint(line: &str) -> Option<&str> {
    let rest = line.split_once("endpoint=\"")?.1;
    rest.split_once('"').map(|(value, _)| value)
}

/// Metric names this codebase used to publish and no longer does.
///
/// A retired name is not a reading. Nothing will write it again, so its newest
/// sample is the newest it will ever have — and the rule that each series keeps
/// its newest row would hold that row forever, which is how a renamed metric
/// becomes a series `/metrics` serves and nothing ever updates.
///
/// It covers every place a series is stored, not just the sample log: a
/// counter's and a histogram's current value live in their own accumulation
/// tables, one row per label set, rewritten in place. Those rows have no rank
/// to fall down and no age to reach, so without this list a retired counter is
/// not merely held — it is never deleted at all, and a frozen total reads as
/// "no traffic" rather than as "this metric is gone".
///
/// The list lives in core rather than beside the exporter because the exporter
/// and the retirement pass both need it, and copies would drift — the drift
/// being silent, a name retired in one copy and not the other leaves exactly the
/// zombie this list exists to prevent.
///
/// Removing a name from the code that recorded it means adding it here. The
/// list only ever widens what may be deleted, never narrows the protection a
/// live series has, so forgetting the step reproduces today's behaviour rather
/// than deleting something a live series needed. The opposite error is the
/// dangerous one — naming a metric that is still produced releases a live
/// series' current value — and it is the one a gate holds down: the names here
/// must appear nowhere else in the workspace outside this declaration, so a
/// producer cannot come back without turning it red.
pub const RETIRED_METRIC_NAMES: &[&str] = &[
    "metrics_samples_retention_seconds",
    "cogneva_change_dispatch_rows",
    // The declared daily ceiling left the gateway's request path: the platform
    // stopped capping its own spending, so nothing declares a ceiling any more
    // and this series would have kept its last value (the "none declared" 0)
    // as the current reading forever. The spend and its age stay live; only the
    // declaration went.
    "llm_budget_tokens",
];

/// Whether `name` is a retired metric. See [`RETIRED_METRIC_NAMES`].
///
/// Asked by the exposition as well as by the pass that deletes the rows. The
/// pass runs on a cadence and only where a store is reachable, so between the
/// deployment that retired the name and the pass that clears it there is a
/// window in which the stored rows are still there — and refusing to serve them
/// is what makes the retirement take effect at deploy time rather than at
/// whatever moment the next pass lands.
pub fn is_retired_metric(name: &str) -> bool {
    RETIRED_METRIC_NAMES.contains(&name)
}

#[cfg(test)]
mod infra_endpoint_tests {
    use super::{
        collect_metrics_for_dimensions, is_infra_endpoint, is_retired_metric, series_endpoint,
        DimensionSpec, Observable, RawMetric, SFResult, TraceFragment, METRICS_JSON_PATH,
        METRICS_PATH, RETIRED_METRIC_NAMES,
    };
    use std::sync::Arc;

    #[test]
    fn the_json_path_sits_under_the_text_path() {
        assert_eq!(
            METRICS_JSON_PATH.strip_prefix(METRICS_PATH),
            Some("/json"),
            "the JSON endpoint has to be a child of the text endpoint; otherwise it is a \
             second path that only looks related"
        );
        assert!(is_infra_endpoint(METRICS_JSON_PATH));
    }

    #[test]
    fn classified_as_infra() {
        for endpoint in [
            "/health",
            "/health/live",
            "/health/ready",
            "/metrics",
            "/metrics/",
        ] {
            assert!(is_infra_endpoint(endpoint), "{endpoint} must be infra");
        }
    }

    #[test]
    fn business_routes_are_not_infra() {
        // `/healthz` and `/metrics-report` only share a prefix with the probe
        // routes; treating them as infra would drop real traffic.
        for endpoint in [
            "/healthz",
            "/metrics-report",
            "/api/v1/tasks",
            "/",
            "unmatched",
        ] {
            assert!(!is_infra_endpoint(endpoint), "{endpoint} must not be infra");
        }
    }

    #[test]
    fn reads_endpoint_label() {
        let line =
            "http_requests_total{method=\"GET\",endpoint=\"/health/ready\",status=\"200\"} 42";
        assert_eq!(series_endpoint(line), Some("/health/ready"));
    }

    #[test]
    fn absent_label_is_not_infra() {
        // A series without the label carries no classification; it must fall
        // through to the caller's default rather than be dropped.
        let line = "http_requests_total{method=\"GET\",status=\"200\"} 42";
        assert_eq!(series_endpoint(line), None);
        assert!(!series_endpoint(line).is_some_and(is_infra_endpoint));
    }

    /// Counts how many times the endpoint asked it, per dimension.
    struct CountingObservable {
        dimensions: Vec<DimensionSpec>,
        asked: std::sync::Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl Observable for CountingObservable {
        async fn collect_metrics(&self, dimension: &str) -> SFResult<Vec<RawMetric>> {
            self.asked.lock().unwrap().push(dimension.to_string());
            Ok(vec![RawMetric::new("a_gauge", 1.0)])
        }
        async fn collect_trace(&self, _task_id: &str) -> SFResult<Vec<TraceFragment>> {
            Ok(Vec::new())
        }
        fn available_dimensions(&self) -> Vec<DimensionSpec> {
            self.dimensions.clone()
        }
    }

    /// An observable that ignores the dimension is pulled once, not once per
    /// configured dimension. Pulling it per dimension repeats every series in
    /// the scrape body: identical copies collapse, but a value that moves
    /// between two pulls lands as a second sample for the same timestamp and
    /// the series loses its reading for that scrape.
    #[tokio::test]
    async fn a_dimensionless_observable_is_pulled_once() {
        let dimensions = vec!["D4".to_string(), "D5".to_string(), "D8".to_string()];

        let flat = Arc::new(CountingObservable {
            dimensions: Vec::new(),
            asked: Default::default(),
        });
        let flat_dyn: Arc<dyn Observable> = flat.clone();
        let metrics = collect_metrics_for_dimensions(&[flat_dyn], &dimensions).await;
        assert_eq!(metrics.len(), 1);
        assert_eq!(flat.asked.lock().unwrap().len(), 1);
    }

    /// An observable is asked for the dimensions it declares, and for nothing
    /// else. Asking a branched observable for a dimension it does not answer
    /// is not harmless: an implementation that also returns a
    /// dimension-independent core emits that core again for every extra
    /// question, and the second copy of a counter that moved between the two
    /// calls is a duplicate sample for one timestamp, which loses the series
    /// for that scrape.
    #[tokio::test]
    async fn a_branched_observable_is_asked_only_what_it_declares() {
        let dimensions = vec!["D4".to_string(), "D5".to_string(), "D8".to_string()];

        let branched = Arc::new(CountingObservable {
            dimensions: vec![DimensionSpec::bounded("D4"), DimensionSpec::bounded("D5")],
            asked: Default::default(),
        });
        let branched_dyn: Arc<dyn Observable> = branched.clone();
        collect_metrics_for_dimensions(&[branched_dyn], &dimensions).await;
        assert_eq!(
            *branched.asked.lock().unwrap(),
            vec!["D4".to_string(), "D5".to_string()]
        );
    }

    /// A dimension declared unbounded stays out of the scrape even when the
    /// allowance names it, and even when nothing else is left to ask — the
    /// observable is then pulled once for whatever it has that does not vary
    /// by dimension, which is exactly the readings that are safe to take.
    #[tokio::test]
    async fn an_unbounded_dimension_is_not_scraped_even_when_named() {
        let unbounded_only = Arc::new(CountingObservable {
            dimensions: vec![
                DimensionSpec::unbounded("D1"),
                DimensionSpec::unbounded("D2"),
            ],
            asked: Default::default(),
        });
        let unbounded_dyn: Arc<dyn Observable> = unbounded_only.clone();

        // No allowance: the declaration is the whole rule.
        collect_metrics_for_dimensions(std::slice::from_ref(&unbounded_dyn), &[]).await;
        assert_eq!(*unbounded_only.asked.lock().unwrap(), vec!["".to_string()]);

        // Naming it explicitly must not open it: whether it may be scraped is
        // the producer's boundedness claim, not a deployment's string.
        unbounded_only.asked.lock().unwrap().clear();
        collect_metrics_for_dimensions(&[unbounded_dyn], &["D1".to_string()]).await;
        assert_eq!(*unbounded_only.asked.lock().unwrap(), vec!["".to_string()]);
    }

    /// An allowance narrows what is declared; it does not replace it. A
    /// dimension nobody declares is asked of nobody, so listing it changes
    /// nothing — and an empty allowance means "no narrowing", not "ask
    /// nothing", which would silently blank the whole endpoint.
    #[tokio::test]
    async fn the_allowance_only_narrows() {
        let declared = Arc::new(CountingObservable {
            dimensions: vec![DimensionSpec::bounded("D4"), DimensionSpec::bounded("D6")],
            asked: Default::default(),
        });
        let declared_dyn: Arc<dyn Observable> = declared.clone();

        collect_metrics_for_dimensions(std::slice::from_ref(&declared_dyn), &[]).await;
        assert_eq!(
            *declared.asked.lock().unwrap(),
            vec!["D4".to_string(), "D6".to_string()]
        );

        declared.asked.lock().unwrap().clear();
        collect_metrics_for_dimensions(&[declared_dyn], &["D4".to_string(), "D9".to_string()])
            .await;
        assert_eq!(*declared.asked.lock().unwrap(), vec!["D4".to_string()]);
    }

    /// The list has to name something, and every name in it has to be one the
    /// lookup agrees with: a list that matched nothing would leave every zombie
    /// series in place while looking like it was handled.
    #[test]
    fn every_retired_name_is_matched_by_the_lookup() {
        assert!(
            !RETIRED_METRIC_NAMES.is_empty(),
            "a retirement list with no names releases nothing"
        );
        for name in RETIRED_METRIC_NAMES {
            assert!(
                is_retired_metric(name),
                "{name} is declared retired and the lookup does not match it"
            );
        }
    }

    /// And it has to match exactly one name — a predicate that matched
    /// everything would strip the newest-row floor from every live series.
    #[test]
    fn the_lookup_matches_nothing_else() {
        for name in [
            "metrics_samples_rows",
            "memory_operations_total",
            "memory_unextracted_raw",
        ] {
            assert!(!is_retired_metric(name), "{name} is a live series");
        }
    }
}
