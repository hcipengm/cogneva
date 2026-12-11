/// Structured JSON logging — three-layer consumer support.
/// **Human layer**: pretty-print console output for developers/SREs.
/// **Machine layer**: JSON Lines with standardized fields for Loki ingestion.
/// **Agent layer**: span-attached log events that flow into Snapshot replay.
///   timestamp, level, service, version, hostname, trace_id, span_id,
///   task_id, agent_id, context
use std::collections::HashMap;
use tracing::{Event, Subscriber};
use tracing_subscriber::fmt::format::FmtSpan;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

use cog_core::{HttpClient, HttpRequest, MetricsBackend};
use std::sync::Arc;

use std::collections::BTreeMap;
use std::sync::OnceLock;

/// Loki 推送失败后的退避基数：100ms，按尝试次数翻倍。
///
/// 第一次失败几乎都是对端刚重启，100ms 后重试就是一次正常写入；翻倍让连续
/// 失败退到秒级，不会在 Loki 长时间不可用时把它压死。
// cap: fixed — 第一次失败几乎都是对端刚重启，100ms 后重试就是一次正常写入；翻倍让连续失败退到秒级，不会把长时间不可用的 Loki 压死
// keep: 删掉后对端刚重启的第一次失败直接放弃，或连续失败把 Loki 压死；由「翻倍让连续失败退到秒级」兜住
const BACKOFF_BASE_MS: u64 = 100;

pub type LogFilterHandle =
    tracing_subscriber::reload::Handle<EnvFilter, tracing_subscriber::Registry>;

/// Where the console layer writes. Most processes log to stdout, but a command
/// whose stdout is itself a protocol (the renderer's manifest stream) must keep
/// that stream byte-clean while still letting its diagnostics reach the
/// container log. stderr is the other half of the same container's logs.
#[derive(Clone, Copy)]
enum LogSink {
    Stdout,
    Stderr,
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogSink {
    type Writer = Box<dyn std::io::Write + Send + 'a>;

    fn make_writer(&'a self) -> Self::Writer {
        match self {
            LogSink::Stdout => Box::new(std::io::stdout()),
            LogSink::Stderr => Box::new(std::io::stderr()),
        }
    }
}

/// 控制台日志的时间戳按容器本机时区打印，并把偏移量写进那一行。
///
/// 默认定时器是 `SystemTime`：它一律按 UTC 打印、结尾写 `Z`。容器默认没有本地时区，
/// 于是运维在 `kubectl logs` 里读到 09:41，墙上的钟是 17:41——同一件事两个时刻，
/// 差额只存在于读它的人脑子里，而且这件事不出现在任何一处读数上。清单给每个容器
/// 带上 `TZ` 之后，进程照本机时区打印即可。
///
/// 偏移量必须印出来，不能只印钟面：日志会和账本（存 UTC）、Prometheus（epoch）
/// 并排放，同一次事故要在两处对上；一行没有偏移的 `17:41:29` 在那时有两种读法。
#[derive(Clone, Copy, Debug, Default)]
pub struct LocalTime;

impl tracing_subscriber::fmt::time::FormatTime for LocalTime {
    fn format_time(&self, w: &mut tracing_subscriber::fmt::format::Writer<'_>) -> std::fmt::Result {
        write!(w, "{}", local_stamp(chrono::Local::now().fixed_offset()))
    }
}

/// 一个时刻在日志里的写法：本机钟面 ＋ 显式偏移（`2026-11-04T17:41:29.123456+08:00`）。
///
/// 参数收的是带固定偏移的时刻而不是本机时刻，为的是这一条可以直接验：给定
/// `09:41:29Z` 与 `+08:00`，它必须印出 `17:41:29.123456+08:00`，且读回来还是同一个
/// 瞬间——钟面错了会把同一行日志指到别的时刻，偏移丢了则读它的人得自己猜。
pub fn local_stamp(at: chrono::DateTime<chrono::FixedOffset>) -> String {
    at.format("%Y-%m-%dT%H:%M:%S%.6f%:z").to_string()
}

/// An owned, type-erased output layer stack that can sit on subscriber `S`.
pub(crate) type BoxedLayer<S> = Box<dyn Layer<S> + Send + Sync + 'static>;

/// The subscriber stack installed by [`install_early_subscriber`]: a
/// reloadable `EnvFilter` directly on the registry (so the returned
/// [`LogFilterHandle`] keeps its canonical type) with a swappable output
/// stack on top.
pub(crate) type EarlyRegistry = tracing_subscriber::layer::Layered<
    tracing_subscriber::reload::Layer<EnvFilter, tracing_subscriber::Registry>,
    tracing_subscriber::Registry,
>;

/// Handles captured by the early subscriber so the observability plugin can
/// upgrade the output stack in place instead of installing a second global
/// subscriber (which would silently fail and drop the configured format).
pub(crate) struct EarlyHandles {
    pub(crate) filter: LogFilterHandle,
    pub(crate) output: tracing_subscriber::reload::Handle<BoxedLayer<EarlyRegistry>, EarlyRegistry>,
}

static EARLY: OnceLock<EarlyHandles> = OnceLock::new();

/// Install a minimal global subscriber as the very first step of process
/// startup, before config loading and plugin initialization.
///
/// The full log stack (JSON/pretty format, Loki mirror, context fields) is
/// installed by the observability plugin, which initialises only after its
/// dependencies (net, storage). Without an early subscriber every `tracing`
/// event emitted before that point — config load, identity seeding, all
/// layer-0 plugin init logs — falls into tracing's no-op default subscriber
/// and is silently lost, which is exactly the window where startup failures
/// happen. The early subscriber prints to stdout at `RUST_LOG` (default
/// `info`); when [`init_subscriber_with_pusher`] or the Jaeger initializer
/// runs later it hot-swaps the output stack and reloads the filter, so no
/// event is dropped on either side of the swap.
///
/// Idempotent in effect: if a global subscriber already exists the install
/// fails, a note goes to stderr, and later initializers fall back to their
/// direct-install path.
pub fn install_early_subscriber() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let (reloadable_filter, filter_handle) = tracing_subscriber::reload::Layer::new(filter);
    let early_output = tracing_subscriber::fmt::layer()
        .compact()
        .with_timer(LocalTime)
        .with_target(true)
        .with_line_number(true)
        .with_writer(std::io::stdout);
    let (reloadable_output, output_handle) =
        tracing_subscriber::reload::Layer::new(Box::new(early_output) as BoxedLayer<EarlyRegistry>);
    match tracing_subscriber::registry()
        .with(reloadable_filter)
        .with(reloadable_output)
        .try_init()
    {
        Ok(()) => {
            let _ = EARLY.set(EarlyHandles {
                filter: filter_handle,
                output: output_handle,
            });
        }
        Err(e) => eprintln!(
            "early log subscriber not installed ({e}); \
             the observability plugin will install the full stack directly"
        ),
    }
}

pub(crate) fn early_handles() -> Option<&'static EarlyHandles> {
    EARLY.get()
}

/// Replace the early subscriber's output stack and filter level in place.
/// Events keep flowing across the swap; failures are reported on stderr
/// because by this point stderr is the only guaranteed log sink.
pub(crate) fn upgrade_early(
    handles: &EarlyHandles,
    output: BoxedLayer<EarlyRegistry>,
    filter: EnvFilter,
) {
    if let Err(e) = handles.output.modify(|slot| *slot = output) {
        eprintln!("failed to swap early log output stack: {e}");
    }
    if let Err(e) = handles.filter.reload(filter) {
        eprintln!("failed to reload early log filter: {e}");
    }
}

/// Build the configured console/mirror output stack: format layer +
/// standardized context fields + optional Loki mirror. Generic over the
/// subscriber it will sit on (plain registry for direct installs, the early
/// registry stack for in-place upgrades).
fn output_stack<S>(
    format: crate::LogFormat,
    pusher: Option<Arc<LokiBackgroundPusher>>,
    service: &str,
    sink: LogSink,
) -> BoxedLayer<S>
where
    S: Subscriber + for<'a> LookupSpan<'a> + 'static,
{
    let loki_layer = pusher.map(|p| LokiLayer::new(p, service));
    match format {
        crate::LogFormat::Json => {
            let json_layer = tracing_subscriber::fmt::layer()
                .json()
                .with_timer(LocalTime)
                .with_span_events(FmtSpan::CLOSE)
                .with_current_span(true)
                .with_target(true)
                .with_thread_ids(true)
                .with_line_number(true)
                .with_file(true)
                .flatten_event(true)
                .with_writer(sink);
            Box::new(json_layer.and_then(SfContextLayer).and_then(loki_layer))
        }
        crate::LogFormat::Pretty => {
            let pretty_layer = tracing_subscriber::fmt::layer()
                .pretty()
                .with_timer(LocalTime)
                .with_span_events(FmtSpan::CLOSE)
                .with_target(true)
                .with_thread_ids(true)
                .with_line_number(true)
                .with_file(true)
                .with_writer(sink);
            Box::new(pretty_layer.and_then(SfContextLayer).and_then(loki_layer))
        }
    }
}

/// Initialize the global subscriber with the configured format and level.
/// Returns a [`LogFilterHandle`] so callers can hot-reload the `EnvFilter`
/// without restarting the process.
pub fn init_subscriber(log_level: &str, format: crate::LogFormat) -> LogFilterHandle {
    init_subscriber_with_pusher(log_level, format, None, "cogneva")
}

fn init_subscriber_on(
    log_level: &str,
    format: crate::LogFormat,
    service: &str,
    sink: LogSink,
) -> LogFilterHandle {
    init_subscriber_with_pusher_on(log_level, format, None, service, sink)
}

/// Same as [`init_subscriber`] but additionally mirrors every event into Loki
/// through `pusher`. Pass `None` to skip the mirror (console-only logging).
///
/// When [`install_early_subscriber`] ran earlier in this process the full
/// stack is swapped into the existing global subscriber (the only way to
/// keep both the boot logs and the configured format — a global subscriber
/// can be installed just once); otherwise it is installed directly.
pub fn init_subscriber_with_pusher(
    log_level: &str,
    format: crate::LogFormat,
    pusher: Option<Arc<LokiBackgroundPusher>>,
    service: &str,
) -> LogFilterHandle {
    init_subscriber_with_pusher_on(log_level, format, pusher, service, LogSink::Stdout)
}

fn init_subscriber_with_pusher_on(
    log_level: &str,
    format: crate::LogFormat,
    pusher: Option<Arc<LokiBackgroundPusher>>,
    service: &str,
    sink: LogSink,
) -> LogFilterHandle {
    let filter = EnvFilter::try_new(log_level).unwrap_or_else(|_| EnvFilter::new("info"));

    if let Some(handles) = early_handles() {
        upgrade_early(handles, output_stack(format, pusher, service, sink), filter);
        return handles.filter.clone();
    }

    let (reloadable_filter, handle) = tracing_subscriber::reload::Layer::new(filter);
    if let Err(e) = tracing_subscriber::registry()
        .with(reloadable_filter)
        .with(output_stack(format, pusher, service, sink))
        .try_init()
    {
        eprintln!("log subscriber not installed: {e}");
    }

    handle
}

/// The console-format switch, declared here because this crate owns both
/// readers of it: the node-side subscriber below and the assembled
/// application's gateway subscriber. Two literals would keep compiling after a
/// rename and leave one of them reading a name nothing sets, which is
/// indistinguishable from "the operator left it alone".
pub const LOG_FORMAT: &str = "COGNEVA_LOG_FORMAT";

/// Log level and console format for a process that reads them from the
/// environment rather than from a plugin context.
///
/// `COGNEVA_LOG_LEVEL` wins over `RUST_LOG` because the former is what the
/// deployment renders for a workload that has no `cogneva.json`; the latter is
/// the operator's shell override. Both absent means `info`.
pub fn level_and_format() -> (String, crate::LogFormat) {
    let level = std::env::var(cog_core::env::LOG_LEVEL)
        .or_else(|_| std::env::var("RUST_LOG"))
        .unwrap_or_else(|_| "info".into());
    let format = if std::env::var(LOG_FORMAT)
        .map(|v| v.eq_ignore_ascii_case("json"))
        .unwrap_or(false)
    {
        crate::LogFormat::Json
    } else {
        crate::LogFormat::Pretty
    };
    (level, format)
}

/// 由声明的 `observability.loki` 建出推送端与它的循环载体：三格原样生效。
///
/// 这份配置有三个装配点——本文件的 `init_from_env`、观测插件的 `init`、网关自己的
/// 日志装配——它们曾各写一遍同样的链，于是各写一遍同样的 `.max(1)`：声明
/// `max_retries = 0`（合法的「不重试」，配置加载处专门为它留了这条路）在这两处被
/// 悄悄换成一次重试。同一格有几个消费者，就有几处把它改写成别的数的地方；造在
/// 这里，消费者只剩一处。刷盘间隔与批大小声明 0 在配置加载时按字段名拒绝，所以
/// 这里不必再兜一次：能走到这儿的声明就是能生效的声明。
pub fn client_and_pusher(
    config: &crate::LokiConfig,
    http_client: Arc<dyn HttpClient>,
    service: &str,
) -> (Arc<LokiPushClient>, Arc<LokiBackgroundPusher>) {
    let client = Arc::new(
        LokiPushClient::new(&config.endpoint)
            .with_max_retries(config.max_retries)
            .with_timeout(config.timeout_secs)
            .with_label(crate::LABEL_SERVICE, service)
            .with_client(http_client),
    );
    let pusher = Arc::new(LokiBackgroundPusher::new(
        client.clone(),
        std::time::Duration::from_secs(config.flush_interval_sec),
        config.max_batch_size,
    ));
    (client, pusher)
}

/// Install the subscriber for a process that never reaches the plugin
/// assembly: a node-side daemon, a one-shot Job, or a subcommand entry point.
///
/// The reason this exists at all is that stdout belongs to the container, and
/// the container is deleted the moment anyone wants to read it. A process that
/// only writes stdout therefore loses the narrative of every failure that
/// killed it, at exactly the moment the failure matters — the deploy that
/// rolled back, the Job that exited non-zero, the daemon that crash-looped.
/// The verdicts these processes produce are already written to files and
/// tables; what is lost is why.
///
/// It reads the same `observability` section and the same env overrides as the
/// assembled application, so `COGNEVA_LOKI_ENDPOINT` alone decides whether a
/// workload's lines outlive its pod. Nothing set means `loki.enabled` stays at
/// its default of false and the process keeps the plain stdout subscriber it
/// had before — a missing observability backend must never keep a daemon from
/// starting.
///
/// `service` becomes the stream's `service_name`. It has to be the workload's
/// own name: by the time anyone reads the stream the pod that wrote a line is
/// gone, so one stream shared by several processes leaves no way to tell which
/// of them went silent.
///
/// Jaeger is deliberately not consulted here. Its initializer owns the global
/// subscriber in the assembled application, but no standalone entry point runs
/// that initializer, so skipping Loki on `jaeger.enabled` would drop these
/// processes' logs for a mirror that was never installed.
/// `make_client` builds the outbound client only when this process is
/// configured to push. It is a closure rather than a client because the
/// implementation lives in a crate this one may not depend on: components talk
/// to each other through `cog-core`, and the assembly layer is the one place
/// allowed to know which HTTP implementation the process runs. Calling it only
/// when a push is configured keeps a stdout-only process from paying for an
/// HTTP stack it will never use.
pub fn init_from_env<F>(service: &str, make_client: F) -> LogFilterHandle
where
    F: FnOnce() -> Result<Arc<dyn HttpClient>, String>,
{
    init_from_env_on(service, make_client, LogSink::Stdout)
}

/// Same as [`init_from_env`], but the console layer writes to stderr.
///
/// For a process whose stdout is a protocol (the renderer's `kubectl apply -f -`
/// stream), a single log line on stdout makes the whole stream unparseable.
/// stderr still reaches the container log, so nothing is lost.
pub fn init_from_env_to_stderr<F>(service: &str, make_client: F) -> LogFilterHandle
where
    F: FnOnce() -> Result<Arc<dyn HttpClient>, String>,
{
    init_from_env_on(service, make_client, LogSink::Stderr)
}

fn init_from_env_on<F>(service: &str, make_client: F, sink: LogSink) -> LogFilterHandle
where
    F: FnOnce() -> Result<Arc<dyn HttpClient>, String>,
{
    let (level, format) = level_and_format();

    let config = match crate::ObservabilityExportersConfig::load() {
        Ok(config) => config,
        Err(e) => {
            // The subscriber goes in first: the warning below is itself a
            // tracing event, and without a subscriber it lands nowhere.
            let handle = init_subscriber_on(&level, format, service, sink);
            tracing::warn!(
                error = %e,
                "观测配置读不出来，这个进程只写控制台，日志随容器一起消失"
            );
            return handle;
        }
    };

    if !config.loki.enabled {
        return init_subscriber_with_pusher_on(&level, format, None, service, sink);
    }

    let client = match make_client() {
        Ok(client) => client,
        Err(e) => {
            let handle = init_subscriber_with_pusher_on(&level, format, None, service, sink);
            tracing::warn!(
                error = %e,
                "造不出出站 HTTP 客户端，日志只写控制台，日志随容器一起消失"
            );
            return handle;
        }
    };

    // 三格原样生效：`max_retries = 0` 是「不重试」的合法声明（首投失败即返回），
    // 另外两格声明 0 在 `ObservabilityExportersConfig::load_from` 按字段名拒绝
    // ——0 秒的刷盘间隔会让 `tokio::time::interval` panic，0 条的批则永远凑不满。
    let (_, pusher) = client_and_pusher(&config.loki, client, service);
    let handle =
        init_subscriber_with_pusher_on(&level, format, Some(pusher.clone()), service, sink);

    // `run_loop` spawns its own task, so there is nothing to await here — but
    // spawning needs a runtime. Every current caller is an async entry point;
    // a future synchronous one should get stdout-only logging rather than a
    // panic, which is what the guard is for.
    if tokio::runtime::Handle::try_current().is_ok() {
        drop(pusher.run_loop());
    } else {
        tracing::warn!(
            service,
            "没有 async 运行时，Loki 推手起不了循环，日志只写标准输出"
        );
    }
    handle
}

/// `tracing` layer that mirrors events to a [`LokiBackgroundPusher`].
///
/// Without this the Loki client has nothing feeding it — the structured logs
/// land in Loki only if something converts tracing events into [`LogEntry`].
pub struct LokiLayer {
    pusher: Arc<LokiBackgroundPusher>,
    service: String,
}

impl LokiLayer {
    pub fn new(pusher: Arc<LokiBackgroundPusher>, service: impl Into<String>) -> Self {
        Self {
            pusher,
            service: service.into(),
        }
    }
}

/// Collects an event's fields into a [`LogEntry`] shape.
#[derive(Default)]
struct LokiFieldVisitor {
    message: String,
    event: Option<String>,
    fields: HashMap<String, serde_json::Value>,
}

impl LokiFieldVisitor {
    fn record(&mut self, name: &str, value: serde_json::Value) {
        match name {
            "message" => {
                if let serde_json::Value::String(s) = &value {
                    self.message = s.clone();
                } else {
                    self.message = value.to_string();
                }
            }
            "event" => {
                self.event = Some(match value {
                    serde_json::Value::String(s) => s,
                    other => other.to_string(),
                });
            }
            other => {
                self.fields.insert(other.to_string(), value);
            }
        }
    }
}

impl tracing::field::Visit for LokiFieldVisitor {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        let name = field.name();
        // The fmt macros render `%x` through record_debug as a quoted string;
        // LogEntry carries plain text, so unwrap the debug quoting for strings.
        let text = format!("{value:?}");
        let plain = text
            .strip_prefix('"')
            .and_then(|t| t.strip_suffix('"'))
            .map(|t| t.to_string())
            .unwrap_or(text);
        self.record(name, serde_json::Value::String(plain));
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        self.record(field.name(), serde_json::Value::String(value.to_string()));
    }
}

impl<S> Layer<S> for LokiLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_event(&self, event: &Event<'_>, _ctx: tracing_subscriber::layer::Context<'_, S>) {
        let mut visitor = LokiFieldVisitor::default();
        event.record(&mut visitor);
        let meta = event.metadata();
        visitor.fields.insert(
            "service".into(),
            serde_json::Value::String(self.service.clone()),
        );
        visitor.fields.insert(
            "target".into(),
            serde_json::Value::String(meta.target().to_string()),
        );

        let message = if visitor.message.is_empty() {
            meta.target().to_string()
        } else {
            visitor.message
        };
        self.pusher.enqueue(LogEntry {
            timestamp: chrono::Utc::now(),
            level: meta.level().to_string().to_lowercase(),
            event: visitor.event.unwrap_or_else(|| meta.target().to_string()),
            trace_id: None,
            span_id: None,
            task_id: None,
            agent_id: None,
            message,
            context: visitor.fields,
        });
    }
}

/// Custom tracing layer that injects Cogneva standardized context fields.
///   service, version, hostname, trace_id, span_id, task_id, agent_id
pub(crate) struct SfContextLayer;

impl<S> Layer<S> for SfContextLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_event(&self, _event: &Event<'_>, _ctx: tracing_subscriber::layer::Context<'_, S>) {
        // The JSON formatter already captures span context via
        // `with_current_span` and `with_span_events`.  Additional
        // SF-specific fields (service, version, hostname) are injected
        // via the `tracing::info!` macros below.
    }
}

/// Write a structured business log entry.
/// # Example
/// ```rust,ignore
/// use cog_observability::log_event;
/// log_event!("task_started", task_id = "t-123", agent_id = "a-456",
///            context = { "input_size": 1024 });
/// ```
#[macro_export]
macro_rules! log_event {
    ($event:expr, $($key:ident = $value:expr),* $(,)?) => {
        {
            let mut ctx = ::std::collections::HashMap::new();
            $(
                ctx.insert(stringify!($key), json!($value));
            )*
            info!(
                event = %$event,
                service = "cogneva",
                version = env!("CARGO_PKG_VERSION"),
                context = %json!(ctx),
                ""
            );
        }
    };
}

/// In-memory log buffer for short-term querying (last N entries).
/// Used by the Agent layer for quick context retrieval during replay.
pub struct LogBuffer {
    capacity: usize,
    entries: std::sync::Mutex<Vec<LogEntry>>,
}

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub timestamp: chrono::DateTime<chrono::Utc>,
    pub level: String,
    pub event: String,
    pub trace_id: Option<String>,
    pub span_id: Option<String>,
    pub task_id: Option<String>,
    pub agent_id: Option<String>,
    pub message: String,
    pub context: HashMap<String, serde_json::Value>,
}

impl LogBuffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: std::sync::Mutex::new(Vec::with_capacity(capacity)),
        }
    }

    pub fn push(&self, entry: LogEntry) {
        let mut buf = self.entries.lock().unwrap();
        if buf.len() >= self.capacity {
            buf.remove(0);
        }
        buf.push(entry);
    }

    pub fn query_by_task(&self, task_id: &str, limit: usize) -> Vec<LogEntry> {
        let buf = self.entries.lock().unwrap();
        buf.iter()
            .rev()
            .filter(|e| e.task_id.as_deref() == Some(task_id))
            .take(limit)
            .cloned()
            .collect()
    }

    pub fn query_by_agent(&self, agent_id: &str, limit: usize) -> Vec<LogEntry> {
        let buf = self.entries.lock().unwrap();
        buf.iter()
            .rev()
            .filter(|e| e.agent_id.as_deref() == Some(agent_id))
            .take(limit)
            .cloned()
            .collect()
    }

    pub fn recent(&self, limit: usize) -> Vec<LogEntry> {
        let buf = self.entries.lock().unwrap();
        buf.iter().rev().take(limit).cloned().collect()
    }
}

/// Loki push client.
/// Sends structured log entries to Loki via HTTP POST to
/// `/loki/api/v1/push`.  Groups entries by level and service labels.
pub struct LokiPushClient {
    endpoint: String,
    base_labels: HashMap<String, String>,
    client: Option<Arc<dyn HttpClient>>,
    max_retries: u32,
    timeout_secs: u64,
}

impl LokiPushClient {
    pub fn new(endpoint: impl Into<String>) -> Self {
        let mut base_labels = HashMap::new();
        base_labels.insert(crate::LABEL_JOB.into(), "cogneva".into());
        base_labels.insert(crate::LABEL_SERVICE.into(), "cogneva".into());
        Self {
            endpoint: endpoint.into(),
            base_labels,
            client: None,
            max_retries: 3,
            // roundtrip: 一次导出/探针请求的上游答复
            timeout_secs: 10,
        }
    }

    pub fn with_label(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.base_labels.insert(key.into(), value.into());
        self
    }

    pub fn with_max_retries(mut self, retries: u32) -> Self {
        self.max_retries = retries;
        self
    }

    pub fn with_timeout(mut self, secs: u64) -> Self {
        self.timeout_secs = secs;
        self
    }

    pub fn with_client(mut self, client: Arc<dyn HttpClient>) -> Self {
        self.client = Some(client);
        self
    }

    /// Push log entries to Loki.
    /// Entries are grouped by `level` label into separate streams.
    /// Each stream carries the base labels plus per-entry metadata.
    pub async fn push(&self, entries: Vec<LogEntry>) -> Result<(), anyhow::Error> {
        if entries.is_empty() {
            return Ok(());
        }

        let client = self
            .client
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("LokiPushClient has no HttpClient configured"))?;

        let payload = self.build_payload(entries);
        let url = format!("{}/loki/api/v1/push", self.endpoint.trim_end_matches('/'));

        let mut attempt = 0u32;
        loop {
            let req = HttpRequest::post(&url)
                .header("Content-Type", cog_core::CONTENT_TYPE_JSON)
                .json(&payload)
                .map_err(|e| anyhow::anyhow!("JSON serialization failed: {}", e))?
                .timeout(self.timeout_secs);

            match client.execute(req).await {
                Ok(resp) if resp.is_success() => return Ok(()),
                Ok(resp) => {
                    attempt += 1;
                    if attempt >= self.max_retries {
                        return Err(anyhow::anyhow!(
                            "Loki push failed with status {} after {} retries",
                            resp.status,
                            self.max_retries
                        ));
                    }
                    tracing::warn!(
                        status = resp.status,
                        attempt,
                        "Loki push failed, retrying..."
                    );
                }
                Err(e) => {
                    attempt += 1;
                    if attempt >= self.max_retries {
                        return Err(anyhow::anyhow!(
                            "Loki push request failed after {} retries: {}",
                            self.max_retries,
                            e
                        ));
                    }
                    tracing::warn!(error = %e, attempt, "Loki push request failed, retrying...");
                }
            }

            tokio::time::sleep(tokio::time::Duration::from_millis(
                BACKOFF_BASE_MS * (1u64 << attempt),
            ))
            .await;
        }
    }

    fn build_payload(&self, entries: Vec<LogEntry>) -> serde_json::Value {
        // 流标签必须是对象（`{"job":"…"}`），不能是标签集字面量字符串：Loki 的
        // loghttp 解码器对字符串形式一律 400（`Value looks like object`），
        // 只有对象形式收得下。按标签集分组，键用 BTreeMap 保证流顺序确定。
        let mut streams: BTreeMap<BTreeMap<String, String>, Vec<(String, String)>> =
            BTreeMap::new();
        for entry in entries {
            let level = entry.level.clone();
            let mut labels: BTreeMap<String, String> = BTreeMap::new();
            labels.insert(
                crate::LABEL_JOB.into(),
                self.base_labels
                    .get(crate::LABEL_JOB)
                    .cloned()
                    .unwrap_or_else(|| "cogneva".to_string()),
            );
            labels.insert(
                crate::LABEL_SERVICE.into(),
                self.base_labels
                    .get(crate::LABEL_SERVICE)
                    .cloned()
                    .unwrap_or_else(|| "cogneva".to_string()),
            );
            labels.insert(crate::LABEL_LEVEL.into(), level.clone());
            let timestamp_ns = format!("{}", entry.timestamp.timestamp_nanos_opt().unwrap_or(0));
            let mut line = format!(
                "[{}] {} {}",
                entry.timestamp.to_rfc3339(),
                level.to_uppercase(),
                entry.message
            );
            // This mirror is the durable face, and the layer above fills
            // `context` with every field the event carried -- including the
            // module `target`, which nothing else here publishes. Rendering only
            // the message turned each structured line into an assertion with no
            // subject: a probe failure reached the store saying only that it had
            // failed, with the upstream and the error text gone, and the console
            // (which does print fields) was the only place they ever appeared.
            // Sorted so the same event reads the same way on every scrape; a
            // HashMap's order would make two lines from one call differ.
            let mut fields: Vec<(&String, &serde_json::Value)> = entry.context.iter().collect();
            fields.sort_by(|a, b| a.0.cmp(b.0));
            for (name, value) in fields {
                let text = match value {
                    serde_json::Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                line.push_str(&format!(", {name}: {text}"));
            }
            streams
                .entry(labels)
                .or_default()
                .push((timestamp_ns, line));
        }

        let streams_json: Vec<serde_json::Value> = streams
            .into_iter()
            .map(|(stream, values)| {
                serde_json::json!({
                    "stream": stream,
                    "values": values.into_iter().map(|(ts, line)| {
                        serde_json::json!([ts, line])
                    }).collect::<Vec<_>>(),
                })
            })
            .collect();

        serde_json::json!({ "streams": streams_json })
    }
}

/// This loop's name in the liveness census.
pub const LOKI_FLUSH_LOOP: &str = "loki_flush";

/// Background task that periodically flushes buffered log entries to Loki.
pub struct LokiBackgroundPusher {
    client: Arc<LokiPushClient>,
    interval: std::time::Duration,
    max_batch_size: usize,
    buffer: std::sync::Mutex<Vec<LogEntry>>,
    /// Where a flush's outcome is written.
    ///
    /// Resolved after construction, not in `new`: the backend that provides it
    /// is built later in gateway startup than this pusher, so a handle asked for
    /// here would be `None` and every round's outcome would be missing for good.
    /// The loop is started by whoever sets this, so it never runs a round its
    /// sink cannot record.
    metrics: OnceLock<Arc<dyn MetricsBackend>>,
}

impl LokiBackgroundPusher {
    pub fn new(
        client: Arc<LokiPushClient>,
        interval: std::time::Duration,
        max_batch_size: usize,
    ) -> Self {
        Self {
            client,
            interval,
            max_batch_size,
            buffer: std::sync::Mutex::new(Vec::with_capacity(max_batch_size)),
            metrics: OnceLock::new(),
        }
    }

    /// Attach the sink for this pusher's flush outcomes.
    ///
    /// A no-op once set, so a caller that reaches here twice keeps the first
    /// handle. `None` leaves the pusher silent, which is what a deployment
    /// without a metrics backend gets — the loop still ships logs, it just has
    /// nowhere to report a round that dropped them.
    pub fn set_metrics(&self, metrics: Option<Arc<dyn MetricsBackend>>) {
        if let Some(metrics) = metrics {
            let _ = self.metrics.set(metrics);
        }
    }

    pub fn enqueue(self: &Arc<Self>, entry: LogEntry) {
        let mut buf = self.buffer.lock().unwrap();
        buf.push(entry);
        if buf.len() >= self.max_batch_size {
            let batch = std::mem::replace(&mut *buf, Vec::with_capacity(self.max_batch_size));
            drop(buf);
            let this = Arc::clone(self);
            tokio::spawn(async move {
                this.push_batch(batch).await;
            });
        }
    }

    /// Push one batch and stamp how it ended.
    ///
    /// Both triggers — the batch-size one in `enqueue` and the interval one in
    /// the loop — come through here, so one reading covers the whole path. The
    /// value is the entry count, not the batch count: a failed push consumed the
    /// batch, so those entries are lost and the number that matters is how many.
    async fn push_batch(&self, batch: Vec<LogEntry>) {
        let entries = batch.len();
        let delivered = match self.client.push(batch).await {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!("Loki background push failed: {}", e);
                false
            }
        };
        Self::record_flush(self.metrics.get(), delivered, entries).await;
    }

    /// Record one push's fate on the Loki flush counter.
    ///
    /// `delivered` is true when the batch reached Loki; `entries` is how many log
    /// lines the batch carried. A failed push is a loss, not a retry — the push
    /// consumes the batch, so those entries are gone and nothing sends them again.
    async fn record_flush(
        metrics: Option<&Arc<dyn MetricsBackend>>,
        delivered: bool,
        entries: usize,
    ) {
        let Some(metrics) = metrics else {
            return;
        };
        let mut labels = HashMap::new();
        labels.insert(
            crate::alerts::LABEL_OUTCOME.to_string(),
            if delivered {
                crate::alerts::OUTCOME_DELIVERED
            } else {
                crate::alerts::OUTCOME_FAILED
            }
            .to_string(),
        );
        if let Err(e) = metrics
            .record_counter(
                cog_core::metric_names::LOKI_FLUSH_TOTAL,
                entries as f64,
                labels,
            )
            .await
        {
            tracing::warn!(error = %e, "loki flush: could not record outcome");
        }
    }

    /// Start the flush loop and hand back its handle.
    ///
    /// Returns the handle rather than running the loop because the loop now
    /// lives under the supervisor, which needs its body as a value it can build
    /// again — see `cog_core::loop_health`.
    pub fn run_loop(self: Arc<Self>) -> tokio::task::JoinHandle<()> {
        // No shutdown path exists for this pusher, so any exit is one nobody
        // asked for, and the entries it is holding are never sent. Its cadence
        // is the flush interval — one iteration per tick, whether or not there
        // was anything to push.
        cog_core::loop_health::spawn_unstoppable(
            LOKI_FLUSH_LOOP,
            cog_core::loop_health::Cadence::Periodic(self.interval),
            // Rebuilt per attempt, so everything the body consumes is cloned here.
            move |beat| {
                let this = Arc::clone(&self);
                async move {
                    let mut interval = tokio::time::interval(this.interval);
                    loop {
                        beat.beat();
                        interval.tick().await;
                        let batch = {
                            let mut buf = this.buffer.lock().unwrap();
                            if buf.is_empty() {
                                continue;
                            }
                            std::mem::replace(&mut *buf, Vec::with_capacity(this.max_batch_size))
                        };
                        this.push_batch(batch).await;
                    }
                }
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(level: &str, message: &str) -> LogEntry {
        LogEntry {
            timestamp: chrono::DateTime::from_timestamp(1_700_000_000, 0).unwrap(),
            level: level.into(),
            event: "probe".into(),
            trace_id: None,
            span_id: None,
            task_id: None,
            agent_id: None,
            message: message.into(),
            context: HashMap::new(),
        }
    }

    /// 流标签必须是对象：Loki 的 loghttp 解码器拒收标签集字面量字符串
    /// （`map[level:…]` 形式的 `"stream"` 会 400 `Value looks like object`）。
    #[test]
    fn payload_stream_is_object_not_label_literal() {
        let client =
            LokiPushClient::new("http://loki:3100").with_label(crate::LABEL_SERVICE, "probe");
        let payload = client.build_payload(vec![entry("info", "hello")]);

        let streams = payload
            .get("streams")
            .and_then(|v| v.as_array())
            .expect("streams array");
        assert_eq!(streams.len(), 1);
        let stream = streams[0].get("stream").expect("stream field");
        assert!(
            stream.is_object(),
            "stream must be a JSON object, got {stream}"
        );
        assert_eq!(
            stream.get(crate::LABEL_SERVICE).and_then(|v| v.as_str()),
            Some("probe")
        );
        assert_eq!(
            stream.get(crate::LABEL_LEVEL).and_then(|v| v.as_str()),
            Some("info")
        );
        assert_eq!(
            stream.get(crate::LABEL_JOB).and_then(|v| v.as_str()),
            Some("cogneva")
        );

        let values = streams[0]
            .get("values")
            .and_then(|v| v.as_array())
            .expect("values array");
        assert_eq!(values.len(), 1);
        assert_eq!(values[0].as_array().expect("entry pair").len(), 2);
    }

    /// 同一标签集合并成一条流，级别不同则分属不同流。
    #[test]
    fn payload_groups_entries_by_label_set() {
        let client =
            LokiPushClient::new("http://loki:3100").with_label(crate::LABEL_SERVICE, "probe");
        let payload = client.build_payload(vec![
            entry("info", "a"),
            entry("info", "b"),
            entry("warn", "c"),
        ]);
        let streams = payload.get("streams").and_then(|v| v.as_array()).unwrap();
        assert_eq!(streams.len(), 2, "info 两条合一，warn 单独一条");
    }

    /// 耐久行必须带事件的字段。`context` 是这一层专门收集的，只渲染 message
    /// 会把「上游探测仍失败」这类带载荷的事件降成一句没有主语的话——库能看见
    /// 它失败了，看不见是谁、为什么。
    #[test]
    fn payload_line_carries_the_events_fields() {
        let client =
            LokiPushClient::new("http://loki:3100").with_label(crate::LABEL_SERVICE, "probe");
        let mut with_fields = entry("warn", "LLM 上游探测仍失败，指数加窗");
        with_fields
            .context
            .insert("upstream".into(), serde_json::json!("https://a/v1"));
        with_fields.context.insert(
            "error".into(),
            serde_json::json!("HTTP 429: quota exceeded"),
        );
        with_fields
            .context
            .insert("consecutive_failures".into(), serde_json::json!(9));

        let line_of = |e: LogEntry| {
            let payload = client.build_payload(vec![e]);
            payload["streams"][0]["values"][0][1]
                .as_str()
                .expect("line")
                .to_string()
        };
        let line = line_of(with_fields.clone());
        assert!(line.contains("LLM 上游探测仍失败"), "message kept: {line}");
        assert!(
            line.contains("upstream: https://a/v1"),
            "upstream carried: {line}"
        );
        assert!(
            line.contains("error: HTTP 429: quota exceeded"),
            "error carried: {line}"
        );
        assert!(
            line.contains("consecutive_failures: 9"),
            "non-string field carried: {line}"
        );
        // 键序确定：同一事件两次必须逐字节相同（HashMap 的迭代序不是）
        assert_eq!(line, line_of(with_fields), "field order must be stable");
    }

    /// 数事件的假输出层：模拟早期兜底栈与升级后的正式栈。
    #[derive(Clone)]
    struct Capture(std::sync::Arc<std::sync::atomic::AtomicUsize>);

    impl Capture {
        fn new() -> Self {
            Self(std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)))
        }

        fn count(&self) -> usize {
            self.0.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    impl<S: Subscriber> Layer<S> for Capture {
        fn on_event(&self, _event: &Event<'_>, _ctx: tracing_subscriber::layer::Context<'_, S>) {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// 早期订阅者的热替换契约：升级前的事件不丢（这正是 init 日志丢失的
    /// 修复点）、升级后旧输出栈彻底让位、过滤器可就地重载生效。
    /// 用 with_default 走线程本地分发，不碰进程级 EARLY OnceLock。
    #[test]
    fn early_subscriber_captures_then_hot_swaps_output_and_filter() {
        let early = Capture::new();
        let late = Capture::new();

        let (reloadable_filter, filter_handle) =
            tracing_subscriber::reload::Layer::new(EnvFilter::new("info"));
        let (reloadable_output, output_handle) = tracing_subscriber::reload::Layer::new(Box::new(
            early.clone(),
        )
            as BoxedLayer<EarlyRegistry>);
        let subscriber = tracing_subscriber::registry()
            .with(reloadable_filter)
            .with(reloadable_output);
        let handles = EarlyHandles {
            filter: filter_handle,
            output: output_handle,
        };

        tracing::subscriber::with_default(subscriber, || {
            // 升级前：兜底栈收得到事件（修复前这些全部落进 no-op 订阅者）。
            tracing::info!(target: "early-subscriber-test", "boot event before upgrade");
            assert_eq!(early.count(), 1, "early stack must capture boot events");
            assert_eq!(late.count(), 0);

            // 热替换输出栈：旧栈让位，新栈接管，事件流不中断。
            upgrade_early(&handles, Box::new(late.clone()), EnvFilter::new("info"));
            tracing::info!(target: "early-subscriber-test", "event after upgrade");
            assert_eq!(early.count(), 1, "swapped-out stack must stop receiving");
            assert_eq!(late.count(), 1, "upgraded stack must receive events");

            // 过滤器就地重载到 warn：info 被挡、warn 通过。
            upgrade_early(&handles, Box::new(late.clone()), EnvFilter::new("warn"));
            tracing::info!(target: "early-subscriber-test", "should be filtered out");
            assert_eq!(late.count(), 1, "reloaded filter must block info");
            tracing::warn!(target: "early-subscriber-test", "should pass");
            assert_eq!(late.count(), 2, "reloaded filter must pass warn");
        });
    }

    /// An HTTP client that answers everything with 200 or fails everything,
    /// so a flush can be driven through its real push path without a server.
    #[derive(Debug)]
    struct FakeHttp {
        ok: bool,
    }

    #[async_trait::async_trait]
    impl HttpClient for FakeHttp {
        async fn execute(&self, _req: HttpRequest) -> cog_core::SFResult<cog_core::HttpResponse> {
            if self.ok {
                Ok(cog_core::HttpResponse {
                    status: 200,
                    headers: HashMap::new(),
                    body: Vec::new(),
                })
            } else {
                Err(cog_core::SFError::Agent("push refused".into()))
            }
        }
    }

    fn pusher(ok: bool) -> Arc<LokiBackgroundPusher> {
        let client = Arc::new(
            LokiPushClient::new("http://loki:3100")
                .with_max_retries(1)
                .with_client(Arc::new(FakeHttp { ok })),
        );
        Arc::new(LokiBackgroundPusher::new(
            client,
            std::time::Duration::from_secs(60),
            10,
        ))
    }

    /// 声明就是生效值。`max_retries = 0` 是合法的「不重试」，装配点不许把它夹成
    /// 一次——三个装配点各写一遍 `.max(1)` 时，节点侧那处读对了、插件与网关两处
    /// 读错了，而配置面看到的仍是 0。这条测试问的是装配出来的端，不是配置结构。
    #[test]
    fn the_declared_loki_budget_reaches_the_assembled_pusher() {
        let config = crate::LokiConfig {
            enabled: true,
            endpoint: "http://loki:3100".into(),
            max_retries: 0,
            timeout_secs: 7,
            flush_interval_sec: 2,
            max_batch_size: 64,
        };
        let http: Arc<dyn HttpClient> = Arc::new(FakeHttp { ok: true });
        let (push, pusher) = client_and_pusher(&config, http, "probe");
        assert_eq!(push.max_retries, 0, "声明的「不重试」被装配点改写了");
        assert_eq!(push.timeout_secs, 7);
        assert_eq!(pusher.interval, std::time::Duration::from_secs(2));
        assert_eq!(pusher.max_batch_size, 64);
    }

    /// A push that failed and a push that succeeded must land in different
    /// cells, and the cell must carry the entry count — a failed flush is a
    /// loss, so the number that matters is how many log lines it dropped. The
    /// test drives `push_batch` (the one path both triggers use), not the
    /// recording helper, so a mutation in the wiring is seen.
    #[tokio::test]
    async fn every_flush_lands_in_exactly_one_cell() {
        let metrics = Arc::new(crate::metrics::PrometheusMetricsBackend::new(""));
        let sink: Arc<dyn MetricsBackend> = metrics.clone();

        let delivered = pusher(true);
        delivered.set_metrics(Some(sink.clone()));
        delivered
            .push_batch(vec![entry("info", "a"), entry("info", "b")])
            .await;

        let failed = pusher(false);
        failed.set_metrics(Some(sink.clone()));
        failed
            .push_batch(vec![
                entry("info", "x"),
                entry("info", "y"),
                entry("info", "z"),
            ])
            .await;

        let totals = metrics
            .query_counter_totals("cogneva_loki_flush_total")
            .await
            .expect("counter totals are readable from the registry");
        assert_eq!(totals.len(), 2, "one series per outcome: {totals:?}");

        let value_of = |outcome: &str| {
            totals
                .iter()
                .find(|s| s.labels.get("outcome").map(String::as_str) == Some(outcome))
                .map(|s| s.value)
        };
        assert_eq!(value_of("delivered"), Some(2.0));
        assert_eq!(value_of("failed"), Some(3.0));
    }

    /// A pusher whose sink was never attached still pushes, and records nothing
    /// — the loop must not panic when the deployment has no metrics backend.
    #[tokio::test]
    async fn a_missing_sink_records_nothing_and_does_not_panic() {
        let p = pusher(false);
        p.push_batch(vec![entry("info", "x")]).await;
    }
}
