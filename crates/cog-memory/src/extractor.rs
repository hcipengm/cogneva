use async_trait::async_trait;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use cog_core::{EmbeddingProvider, SFResult};
use cog_core::{RawSource, SchemaEntry, SchemaKind, SourceRef, SummaryEntry, NO_EMBEDDING_MODEL};

use cog_core::MemoryExtractor;

use crate::observable::{global_observable, PayloadOutcome};

/// Report how one prompt's payload came out, so the input budget's effect is
/// readable from outside this process.
///
/// The call is fire-and-forget on a process-global counter: an extraction that
/// is about to fail must not fail *because* its reading could not be taken, and
/// the reading is not part of the extraction's result. Nothing here knows the
/// tokens an upstream billed -- the gateway settles those -- only whether the
/// text this process sent was shortened to fit.
fn note_payload_outcome(outcome: PayloadOutcome) {
    global_observable().record_extraction_payload(outcome);
}

/// Fold one more mention of a fact into the pass's entries.
///
/// A pass that finds the same fact twice — two lines naming one event, an LLM
/// listing an entity it already listed — would otherwise hand the store two
/// entries carrying one identity, and the store would keep one of them. What
/// the store cannot recover on its own is how many times the pass saw it, so
/// the repeats are counted here, where they are still visible.
fn record(entries: &mut Vec<SchemaEntry>, entry: SchemaEntry) {
    match entries.iter_mut().find(|e| e.id == entry.id) {
        Some(existing) => existing.occurrences = existing.occurrences.saturating_add(1),
        None => entries.push(entry),
    }
}

/// A rule-based extractor for testing and baseline behaviour.
/// - Schema extraction looks for simple `@entity:Name` and
///   `@relation:Name->Target` patterns in text payloads.
/// - Summary generation returns a truncated text preview and no embedding,
///   so that the pipeline can be exercised without an LLM.
///
/// Importance here is a fixed prior per kind, not a measurement: a pattern
/// match says that something was written down, never how much it matters. The
/// prior is stated as a rating on the shared importance scale (see
/// [`cog_core::IMPORTANCE_RATING_MAX`]) so these entries sort against ones a
/// model rated, and it is deliberately undiscriminating — four kinds placed at
/// four adjacent ratings, nothing near the top. A rule extractor that claimed
/// a high rating would be asserting evidence it does not have, and a fallback
/// extractor runs precisely when no producer with better evidence is available.
#[derive(Debug, Clone, Default)]
pub struct RuleBasedExtractor;

/// Rating this extractor places a kind at, before conversion to the entry's
/// `importance`. See [`RuleBasedExtractor`] for why the numbers are a prior.
mod rating {
    /// An entity is named and nothing more is said about it.
    // cap: fixed — 是这种条目的等级编码，不是容量：实体只是被命名，关于它什么都没说
    // keep: 删掉后实体换一个等级编码，关于它「只是被命名」的读法变了；由「等级编码不是容量」兜住
    pub const ENTITY: u8 = 6;
    /// A relation carries the two ends it connects, so it says slightly more.
    // cap: fixed — 同上：关系带着它连的两端，所以比实体多说一点
    // keep: 删掉后关系与实体的等级混在一起，读者分不出谁多说了一点；由「关系带着它连的两端」兜住
    pub const RELATION: u8 = 7;
    /// An event is a thing that happened, at a point in time.
    // cap: fixed — 同上：事件是某个时刻发生过的事
    // keep: 删掉后事件换一格，读者把某个时刻发生过的事读成另一种条目；由「事件是某个时刻发生过的事」兜住
    pub const EVENT: u8 = 8;
    /// A preview is a slice of the payload, not a claim about the payload.
    // cap: fixed — 同上：摘要是载荷的一段切片，不是关于载荷的判断
    // keep: 删掉后摘要与判断混为一格，读者把载荷的切片读成关于载荷的判断；由「摘要是载荷的一段切片」兜住
    pub const SUMMARY: u8 = 5;
}

impl RuleBasedExtractor {
    pub fn new() -> Self {
        Self
    }

    fn parse_entities(text: &str) -> Vec<(String, String)> {
        let mut results = Vec::new();
        for line in text.lines() {
            if let Some(stripped) = line.trim().strip_prefix("@entity:") {
                let name = stripped.trim().to_string();
                let key = name.to_lowercase().replace(' ', "_");
                results.push((name, key));
            }
        }
        results
    }

    fn parse_relations(text: &str) -> Vec<(String, String, String)> {
        let mut results = Vec::new();
        for line in text.lines() {
            if let Some(stripped) = line.trim().strip_prefix("@relation:") {
                let parts: Vec<&str> = stripped.split("->").collect();
                if parts.len() == 2 {
                    results.push((
                        parts[0].trim().to_string(),
                        parts[1].trim().to_string(),
                        format!("{}_to_{}", parts[0].trim(), parts[1].trim()),
                    ));
                }
            }
        }
        results
    }

    fn parse_events(text: &str) -> Vec<(String, String)> {
        let mut results = Vec::new();
        for line in text.lines() {
            if let Some(stripped) = line.trim().strip_prefix("@event:") {
                let name = stripped.trim().to_string();
                let key = name.to_lowercase().replace(' ', "_");
                results.push((name, key));
            }
        }
        results
    }
}

#[async_trait]
impl MemoryExtractor for RuleBasedExtractor {
    async fn extract_schema(&self, source: &RawSource) -> SFResult<Vec<SchemaEntry>> {
        let text = String::from_utf8_lossy(&source.payload);
        let source_ref = SourceRef::new(format!("memory://{}", source.id), "rule_based/v1");

        let mut entries = Vec::new();

        for (name, key) in Self::parse_entities(&text) {
            record(
                &mut entries,
                SchemaEntry::identified(
                    &source.namespace,
                    SchemaKind::Entity,
                    name,
                    key,
                    source_ref.clone(),
                )
                .with_importance(cog_core::importance_from_rating(rating::ENTITY)),
            );
        }

        for (from, to, key) in Self::parse_relations(&text) {
            record(
                &mut entries,
                SchemaEntry::identified(
                    &source.namespace,
                    SchemaKind::Relation,
                    format!("{} -> {}", from, to),
                    key,
                    source_ref.clone(),
                )
                .with_properties(serde_json::json!({
                    "from": from,
                    "to": to,
                }))
                .with_importance(cog_core::importance_from_rating(rating::RELATION)),
            );
        }

        for (name, key) in Self::parse_events(&text) {
            record(
                &mut entries,
                SchemaEntry::identified(
                    &source.namespace,
                    SchemaKind::Event,
                    name,
                    key,
                    source_ref.clone(),
                )
                .with_importance(cog_core::importance_from_rating(rating::EVENT)),
            );
        }

        Ok(entries)
    }

    async fn generate_summary(&self, source: &RawSource) -> SFResult<SummaryEntry> {
        let text = String::from_utf8_lossy(&source.payload);
        let preview: String = text.chars().take(200).collect();
        let source_ref = SourceRef::new(format!("memory://{}", source.id), "rule_based/v1");

        Ok(SummaryEntry::new(
            format!("summary-{}", source.id),
            &source.namespace,
            preview,
            Vec::new(),
            NO_EMBEDDING_MODEL,
            source_ref,
        )
        .with_importance(cog_core::importance_from_rating(rating::SUMMARY)))
    }
}

/// High-level convenience wrapper that runs the full ingestion pipeline
/// for a single raw source.
///
/// [`Self::ingest`] 是记忆的另一个入口（网关的写入路由走这一条），而排除面
/// 必须守在每个入口上，不能只守事件总线那一条：同样的载荷从哪条路进来，
/// 决定了它落进哪一层，与它是什么数据无关。这里的拒收比事件总线那条更靠前
/// ——调用方拿到 `Err` 之后**不会**归档，所以 raw 层也不会留下这一份。
#[derive(Debug, Clone)]
pub struct IngestionPipeline<E: MemoryExtractor> {
    extractor: E,
    isolation: crate::isolation::BenchmarkIsolation,
}

impl<E: MemoryExtractor> IngestionPipeline<E> {
    pub fn new(extractor: E) -> Self {
        Self {
            extractor,
            isolation: crate::isolation::BenchmarkIsolation::default(),
        }
    }

    /// 挂上评测数据的排除面。不挂 = 两张表都空，只有标签那一条规则生效；
    /// 部署侧的配置在装配处接进来。
    pub fn with_isolation(mut self, isolation: crate::isolation::BenchmarkIsolation) -> Self {
        self.isolation = isolation;
        self
    }

    /// Run the extractor against a raw source and return both layers.
    ///
    /// 被排除面挡下的 raw 在这里就结束：不调抽取器（真抽取器是一次模型调用，
    /// 调用出去的内容已经离开了本系统），也不回一份空的层给调用方——空的
    /// schema 加一条空洞的 summary 落进层里，与「这条记忆抽出来就是空的」
    /// 同形，而它其实是「我们拒绝了这条记忆」。返回错误是这两种情形的区别。
    pub async fn ingest(&self, source: &RawSource) -> SFResult<(Vec<SchemaEntry>, SummaryEntry)> {
        if let Some(refusal) = self.isolation.refusal(source) {
            return Err(cog_core::SFError::Validation(format!(
                "refused: benchmark data is excluded from memory ({}); nothing was extracted or stored",
                refusal.as_str()
            )));
        }
        self.extractor.extract_all(source).await
    }
}

#[async_trait]
impl cog_core::MemoryIngestor for IngestionPipeline<RuleBasedExtractor> {
    async fn ingest(
        &self,
        source: &RawSource,
    ) -> cog_core::SFResult<(Vec<SchemaEntry>, SummaryEntry)> {
        self.ingest(source).await
    }
}

// ---------------------------------------------------------------------------
// The judgment half, handed to an employee
// ---------------------------------------------------------------------------

use cog_core::{SFError, Task};

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct ExtractedEntity {
    pub(crate) name: String,
    /// Free-form label for what sort of thing this is. Nothing downstream
    /// reads it: a row is built from the name, the properties and the
    /// importance. A caller handing in its own judgment therefore does not
    /// have to invent one, and refusing the whole judgment because it left
    /// this out would throw away the judgment to enforce a field no reader
    /// ever looks at.
    #[serde(default)]
    pub(crate) kind: String,
    /// Free-form attributes, kept in whatever shape the model wrote them.
    ///
    /// 这一格收的是模型自己编的键值，值的形状不由我们决定：参与者是一张
    /// 名单、计数是一个数、是否验证过是一个布尔。把它声明成 `String` 时，
    /// schema 里就成了 `additionalProperties: {"type":"string"}`，于是模型
    /// 写 `["Planner","Generator"]` 或 `true` 的每一次都被判为不合格——而
    /// 一次抽取的报酬就是这一份答案，判它不合格只会上游把**同一段提示词**
    /// 再发一遍。实测这条路上 24 小时 88 份 raw、150 次多余调用，多半是
    /// 这样来的：输入靠前缀缓存付半价，输出却是全新的，每一次重发都要为
    /// 几千个 token 的抽取结果重新付费。形状放开不损失任何东西——落库的
    /// `SchemaEntry::properties` 本来就是 `serde_json::Value`。
    #[serde(default)]
    pub(crate) properties: HashMap<String, serde_json::Value>,
    #[serde(default)]
    pub(crate) importance: u8, // 1-10
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct ExtractedRelation {
    pub(crate) source: String,
    pub(crate) target: String,
    pub(crate) relation_type: String,
    #[serde(default)]
    pub(crate) importance: u8, // 1-10
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct ExtractedEvent {
    pub(crate) name: String,
    pub(crate) timestamp: Option<String>,
    #[serde(default)]
    pub(crate) participants: Vec<String>,
    #[serde(default)]
    pub(crate) importance: u8, // 1-10
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct SchemaExtraction {
    #[serde(default)]
    pub(crate) entities: Vec<ExtractedEntity>,
    #[serde(default)]
    pub(crate) relations: Vec<ExtractedRelation>,
    #[serde(default)]
    pub(crate) events: Vec<ExtractedEvent>,
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct SummaryExtraction {
    pub(crate) text: String,
    #[serde(default)]
    pub(crate) importance: u8, // 1-10
}

/// The shape one call answers both layers in. The schema half is the same three
/// lists [`SchemaExtraction`] declares, so [`Self::split`] hands each half to
/// the same builder the single-layer paths use.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct CombinedExtraction {
    #[serde(default)]
    pub(crate) entities: Vec<ExtractedEntity>,
    #[serde(default)]
    pub(crate) relations: Vec<ExtractedRelation>,
    #[serde(default)]
    pub(crate) events: Vec<ExtractedEvent>,
    pub(crate) summary: SummaryExtraction,
}

impl CombinedExtraction {
    fn split(self) -> (SchemaExtraction, SummaryExtraction) {
        (
            SchemaExtraction {
                entities: self.entities,
                relations: self.relations,
                events: self.events,
            },
            self.summary,
        )
    }
}

/// How many distinct prompts one process keeps an answer for.
///
/// The duplicates this exists for arrive within about a minute of each other:
/// one conversation published once per run of the same task, each run carrying
/// its own event timestamp and therefore its own raw id. A small window covers
/// that, and the cap is on the number of answers (not on their inputs, which
/// are not retained) simply so a long-lived process cannot accumulate them.
// cap: fixed — 实测同一条提示词重复到达最多 6 份、相邻间隔中位数 16–56 秒（最长 627 秒）；按当天 1792 个不同提示词（约 75/小时）算，128 条覆盖一个半小时，远宽于该窗口，再宽只会让早没人问的那一段也命中
// keep: 删掉后这份 memo 无界，早没人问的那一段也占着内存并命中；由「128 条覆盖一个半小时」兜住
const EXTRACTION_MEMO_CAPACITY: usize = 128;

/// Answers already obtained for byte-identical prompts.
///
/// Two raw sources can carry the same text. Deduplicating by raw id does not
/// catch that — the ids differ, and the prompt carries no id — so every copy
/// used to be a full extraction over the same bytes. What is shared here is the
/// *answer*: the store entries are still built per source, with that source's
/// id and namespace, by the caller.
#[derive(Default)]
struct ExtractionMemo {
    order: VecDeque<String>,
    answers: HashMap<String, serde_json::Value>,
}

impl ExtractionMemo {
    fn get(&self, key: &str) -> Option<serde_json::Value> {
        self.answers.get(key).cloned()
    }

    fn put(&mut self, key: String, answer: serde_json::Value) {
        if self.answers.insert(key.clone(), answer).is_none() {
            self.order.push_back(key);
        }
        while self.order.len() > EXTRACTION_MEMO_CAPACITY {
            if let Some(old) = self.order.pop_front() {
                self.answers.remove(&old);
            }
        }
    }
}

/// How long one extraction declares it will take once an employee picks it up.
///
// 这一件活不声明工期，等待也不设上界：寿命由任务自己的租约与实测步间隔管，
// 等的人一直等到它到终态或者看见它被回收。曾经这里有 180（声明）与 170（等待），
// 后者是前者减十秒——两个数互为理由，谁也没有量过一次抽取要多久。
/// One work item in, one answer out.
///
/// The extractor has no idea which employee took the item, which is the point:
/// what it knows is what it asked. Keeping that behind a narrow face is also
/// what lets the caller be tested without a task graph — a fake that answers
/// from a script says whether the question was asked, not who answered it.
#[async_trait]
pub trait WorkItemRunner: Send + Sync {
    /// Hand over one item and return the answer it came back with.
    async fn answer(&self, task: Task) -> SFResult<serde_json::Value>;
}

/// The production runner: submit into the task graph, then read the row back.
///
/// The id is the caller's, so a pass that dies after submitting leaves a row
/// that the same transcript finds again — the orchestrator's idempotent insert
/// turns the repeat into a read, and no second model call is paid for it.
pub struct OrchestratorWorkItems {
    orchestrator: Arc<dyn cog_core::OrchestratorControl>,
    /// 抽取这一步的耗时记在哪：与记忆后端同一个直方图
    /// `memory_operation_latency_ms{operation}`，只是标签取 `extract`。批大小与
    /// 并发要由它的 p95 导出，所以它必须真的被写下来。
    metrics: Option<Arc<dyn cog_core::MetricsBackend>>,
    events: Option<Arc<dyn cog_core::EventStore>>,
}

impl OrchestratorWorkItems {
    pub fn new(orchestrator: Arc<dyn cog_core::OrchestratorControl>) -> Self {
        Self {
            orchestrator,
            metrics: None,
            events: None,
        }
    }

    pub fn with_metrics(mut self, metrics: Arc<dyn cog_core::MetricsBackend>) -> Self {
        self.metrics = Some(metrics);
        self
    }

    pub fn with_events(mut self, events: Arc<dyn cog_core::EventStore>) -> Self {
        self.events = Some(events);
        self
    }
}

impl OrchestratorWorkItems {
    /// 把这一次抽取的耗时写进与记忆后端同一个直方图（`operation="extract"`）。
    ///
    /// 写不进去不影响抽取本身：读数缺一格与把答案改坏是两件事，前者的代价是
    /// 批大小与并发暂时还只能用手按的数。
    async fn record_latency(&self, started: std::time::Instant, is_err: bool) {
        let Some(metrics) = self.metrics.as_ref() else {
            return;
        };
        let latency_ms = started.elapsed().as_secs_f64() * 1000.0;
        let mut labels = std::collections::HashMap::new();
        labels.insert(
            crate::observable::HOLDER_LABEL.to_string(),
            "extract".to_string(),
        );
        let _ = metrics
            .record_counter(
                cog_core::metric_names::MEMORY_OPERATIONS_TOTAL,
                1.0,
                labels.clone(),
            )
            .await;
        let _ = metrics
            .record_histogram(
                cog_core::metric_names::MEMORY_OPERATION_LATENCY_MS,
                latency_ms,
                labels.clone(),
            )
            .await;
        if is_err {
            let _ = metrics
                .record_counter(
                    cog_core::metric_names::MEMORY_OPERATION_ERRORS_TOTAL,
                    1.0,
                    labels,
                )
                .await;
        }
    }
}

impl std::fmt::Debug for OrchestratorWorkItems {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OrchestratorWorkItems")
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl WorkItemRunner for OrchestratorWorkItems {
    async fn answer(&self, mut task: Task) -> SFResult<serde_json::Value> {
        let goal = format!("Judge what is worth remembering in {}", task.id);
        let task_id = task.id.clone();
        let mut arrival: Option<String> = None;
        if let Some(events) = self.events.as_ref() {
            let event_id = events.next_event_id();
            let row = cog_core::IntentRow::new("memory-extract", "memory-extract", "", &goal, None);
            if events
                .append(cog_core::intent_received_event(&row, &event_id))
                .await
                .is_ok()
            {
                task.input["intent_id"] = serde_json::json!(event_id);
                arrival = Some(event_id);
            }
        }
        let started = std::time::Instant::now();
        let outcome = cog_core::contract::work_item::run_work_item(
            self.orchestrator.as_ref(),
            &goal,
            task,
            None,
        )
        .await;
        if outcome.is_ok() {
            if let (Some(events), Some(arrival)) = (self.events.as_ref(), arrival.as_deref()) {
                for event in cog_core::intent_triaged_events(
                    std::slice::from_ref(&arrival.to_string()),
                    "task",
                    "memory extraction work item submitted as a task",
                    &task_id,
                    "memory-extract",
                    chrono::Utc::now(),
                ) {
                    if let Err(e) = events.append(event).await {
                        tracing::warn!(task_id = %task_id, error = %e, "memory extract triage fact did not land");
                        break;
                    }
                }
            }
        }
        self.record_latency(started, outcome.is_err()).await;
        outcome
    }
}

/// The same runner, resolved from the plugin context on first use.
///
/// The memory plugin's `init` runs in a layer that says nothing about the
/// orchestrator's: a strong edge would make a memory-only assembly refuse to
/// start, and reading the service during `init` without one would race the
/// orchestrator's own publish. Resolving on first use is neither — by the time
/// an ingest pass asks, every plugin has finished `init`, and "nothing
/// published one" is answered once and honestly instead of as an empty graph.
pub struct LateOrchestratorWorkItems {
    orchestrator: cog_core::LateService<dyn cog_core::OrchestratorControl>,
    metrics: cog_core::LateService<dyn cog_core::MetricsBackend>,
    events: cog_core::LateService<dyn cog_core::EventStore>,
}

impl LateOrchestratorWorkItems {
    pub fn new(ctx: cog_core::PluginContext) -> Self {
        Self {
            orchestrator: cog_core::LateService::new(ctx.clone()),
            metrics: cog_core::LateService::new(ctx.clone()),
            events: cog_core::LateService::new(ctx),
        }
    }
}

impl std::fmt::Debug for LateOrchestratorWorkItems {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LateOrchestratorWorkItems")
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl WorkItemRunner for LateOrchestratorWorkItems {
    async fn answer(&self, task: Task) -> SFResult<serde_json::Value> {
        let orchestrator = self.orchestrator.get().ok_or_else(|| {
            SFError::Agent(
                "memory extraction has no task graph to hand its work to: no plugin published an \
                 orchestrator, so no employee could take the item"
                    .into(),
            )
        })?;
        let metrics = self.metrics.get();
        let events = self.events.get();
        let runner = match (metrics, events) {
            (Some(metrics), Some(events)) => OrchestratorWorkItems::new(orchestrator)
                .with_metrics(metrics)
                .with_events(events),
            (Some(metrics), None) => OrchestratorWorkItems::new(orchestrator).with_metrics(metrics),
            (None, Some(events)) => OrchestratorWorkItems::new(orchestrator).with_events(events),
            (None, None) => OrchestratorWorkItems::new(orchestrator),
        };
        runner.answer(task).await
    }
}

/// The model-driven [`MemoryExtractor`] implementation.
///
/// The judgment — what in this transcript is worth remembering — is handed to
/// whichever employee is free as one work item. Nothing here names an executor
/// or holds a prompt of its own beyond the wording of the question: the
/// material, the question and the answer's schema all travel in the item, and
/// the answer comes back to be stored by the mechanics below.
///
/// Layers, in the item:
/// - schema: named-entity, relation and event extraction;
/// - summary: one to three sentences, with an importance rating;
/// - combined: both, in one item, so a transcript is paid for once.
#[derive(Clone)]
pub struct AgentMemoryExtractor {
    runner: Arc<dyn WorkItemRunner>,
    embedder: Option<Arc<dyn EmbeddingProvider>>,
    /// 一次抽取最多把多少估算 token 的 transcript 发出去（0 = 不设界）。
    input_budget_tokens: usize,
    memo: Arc<Mutex<ExtractionMemo>>,
}

impl std::fmt::Debug for AgentMemoryExtractor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentMemoryExtractor")
            .field("embedder", &self.embedder.is_some())
            .finish_non_exhaustive()
    }
}

impl AgentMemoryExtractor {
    pub fn new(runner: Arc<dyn WorkItemRunner>) -> Self {
        Self {
            runner,
            embedder: None,
            input_budget_tokens: crate::config::DEFAULT_EXTRACTION_INPUT_BUDGET_TOKENS,
            memo: Arc::new(Mutex::new(ExtractionMemo::default())),
        }
    }

    /// Ask for one judged answer, unless this process already has the answer to
    /// this exact prompt.
    ///
    /// Keyed on the layer and the prompt text — which carries both the task
    /// wording and the payload — so the two layers can never answer for each
    /// other. The key is a digest because retaining the prompts themselves would
    /// keep a copy of every transcript that was extracted.
    ///
    /// The lock is never held across the call: a duplicate that arrives while
    /// the first is still running waits its turn rather than sharing it, which
    /// is what the observed duplicates do anyway (the upstream is serialized).
    ///
    /// The schema is part of the item rather than of a request option: the
    /// answer arrives as text from a loop that nothing here controls, so
    /// "conforming to this schema" has to be something the employee was told,
    /// and it is read back with the same tolerance a reader owes any reply.
    async fn judged<T>(&self, layer: &str, prompt: &str) -> SFResult<T>
    where
        T: schemars::JsonSchema + serde::de::DeserializeOwned + serde::Serialize,
    {
        let digest = blake3::hash(prompt.as_bytes()).to_hex();
        let key = format!("{layer}:{digest}");
        let remembered = self
            .memo
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&key);
        if let Some(answer) = remembered {
            return serde_json::from_value(answer).map_err(SFError::Serialization);
        }

        let schema = schemars::gen::SchemaGenerator::default().root_schema_for::<T>();
        let schema_json = serde_json::to_string_pretty(&schema).map_err(SFError::Serialization)?;
        let contract = format!(
            "Answer with one JSON object conforming to this JSON Schema and nothing else -- \
             no markdown fences and no commentary. What to judge is in `task`.\n\n{schema_json}"
        );
        let input = serde_json::json!({
            cog_core::contract::prompt::PROMPT_CONTRACT_KEY: contract,
            "task": prompt,
        });
        let task_id = format!("memory-extract-{layer}-{}", &digest[..16]);
        let mut task = Task::new(
            task_id,
            cog_core::TaskType::Custom(cog_core::contract::work_item::PLATFORM_AGENT_TASK.into()),
            input,
        );
        task.action_planner_meta = Some(cog_core::ActionPlannerMeta {
            verified: true,
            version: Some("1.0.0".into()),
            note: Some("Memory extraction; route to a standing employee".into()),
            source: Some(cog_core::ActionPlannerSource::UserProvided),
            confidence: None,
            timestamp: Some(chrono::Utc::now()),
        });
        // 这件活落在 memory 这个场地上。场地是活上的标签，不是接活那个人的
        // 身份：同一个员工明天接 wiki 的活，仍是同一个人。
        task.venue = Some("memory".into());
        task.add_how_it_ends(
            "The reply is one JSON object that parses against the schema the item carries, and \
             every extracted item rates its importance on the shared 1-10 scale",
        );

        let answer = self.runner.answer(task).await?;
        let value = answer_body(&answer)?;
        let typed: T = serde_json::from_value(value).map_err(SFError::Serialization)?;
        let value = serde_json::to_value(&typed).map_err(SFError::Serialization)?;
        self.memo
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .put(key, value);
        Ok(typed)
    }

    pub fn with_embedder(mut self, embedder: Arc<dyn EmbeddingProvider>) -> Self {
        self.embedder = Some(embedder);
        self
    }

    /// 一次抽取能发出去多少估算 token 的 transcript。装配处从
    /// `memory.ingest.extraction_input_budget_tokens` 接进来。
    ///
    /// 这个界原先由上游隐式给出：raw 层存的就是被窗口裁到 64k 的那份，于是
    /// 「发出去的对话不超过一个窗口」是免费成立的。raw 层改存完整历史之后，
    /// 一份跑了几百轮、中间裁过很多次的会话在 raw 里是全长的，抽取器就成了
    /// 链路上唯一一处没有界、却把整段文本发给模型的地方。
    pub fn with_input_budget_tokens(mut self, budget_tokens: usize) -> Self {
        self.input_budget_tokens = budget_tokens;
        self
    }

    /// What the model is asked to do for the schema layer.
    const SCHEMA_TASK: &'static str = "Extract structured information from the following \
         conversation or text. Identify entities, relations between them, and any events \
         mentioned.";

    /// What the model is asked to do for the summary layer.
    const SUMMARY_TASK: &'static str = "Summarize the following conversation or text, \
         focusing on key decisions, lessons learned, user preferences, and actionable \
         insights. Keep the summary concise (1-3 sentences).";

    /// Both layers are rated on the same 1-10 scale, so its wording is defined
    /// here once and shared by both tasks instead of being written out twice and
    /// left to drift. What is single is the definition, not the number of times
    /// the text reaches the model: a prompt that asks about both layers carries
    /// it once for each.
    const IMPORTANCE_TASK: &'static str = "Rate the importance of each extracted item on a \
         scale of 1-10, where 10 is critical information that will be valuable in future \
         conversations, and 1 is trivial.";

    /// The source is appended to the instructions exactly here, so every prompt
    /// path pays for the payload the same number of times — once.
    fn prompt(
        tasks: &str,
        source: &RawSource,
        input_budget_tokens: usize,
    ) -> (String, PayloadOutcome) {
        let (payload, outcome) = Self::bounded_payload(&source.payload, input_budget_tokens);
        (format!("{tasks}\n\n{payload}"), outcome)
    }

    /// 一次抽取发出去的正文：装得下就原样，装不下就留头留尾、省掉中间。
    ///
    /// 取舍按**整条消息**做，不按字符切：一条消息是一轮对话的最小完整单位，
    /// 切进去会留下半句工具调用或半条工具结果，读者会把它们当成真的消息。
    /// 省掉的那段在标记里报出条数与估算量，所以「少了一段」和「本来就短」
    /// 在文本里长得不一样。
    ///
    /// 回来的第二个值是这次是怎么装的。它和正文同一次算出、同一个出口，
    /// 所以「文本里有没有省略标记」与「读数说没说省了」不会各说各话。
    fn bounded_payload(payload: &[u8], budget_tokens: usize) -> (String, PayloadOutcome) {
        let text = String::from_utf8_lossy(payload);
        if budget_tokens == 0 {
            return (text.into_owned(), PayloadOutcome::Verbatim);
        }
        let Ok(messages) = serde_json::from_str::<Vec<cog_core::Message>>(&text) else {
            // 这条链路写下的 payload 是 `Vec<Message>` 的 JSON；解析不出来说明
            // 这份 raw 不是它写的（更早的格式、别处放进来的对象）。这一份按字符
            // 切，不走估算：界是硬的那一侧——一个字符最多两个 token（汉字），
            // 最多超出一倍——而且切法与内容无关，对它是什么格式不作假设。
            return Self::cut_head_chars(&text, budget_tokens);
        };
        let cost = |m: &cog_core::Message| cog_core::estimate_tokens(&m.content());
        let total: usize = messages.iter().map(cost).sum();
        if total <= budget_tokens {
            // 装得下就原样发：重新序列化一遍只是把同一份对话换个写法发出去，
            // 白花两次转义的差。
            return (text.into_owned(), PayloadOutcome::Verbatim);
        }
        let half = budget_tokens / 2;
        let mut head_len = 0usize;
        let mut head_cost = 0usize;
        for m in &messages {
            let c = cost(m);
            if head_cost + c > half {
                break;
            }
            head_cost += c;
            head_len += 1;
        }
        let mut tail_len = 0usize;
        let mut tail_cost = 0usize;
        for m in messages.iter().rev() {
            let c = cost(m);
            if tail_cost + c > half {
                break;
            }
            tail_cost += c;
            tail_len += 1;
        }
        // 单条就超过半个预算时两圈都停在 0：头尾各保一条——任务开头与结论
        // 是最值得留下的两段，宁可略过预算也不把整段对话换成一句「已省略」。
        // 只剩一条消息时两头收敛到同一条上（尾长按剩余条数夹住）。
        let head_len = head_len.max(1).min(messages.len());
        let tail_len = tail_len.max(1).min(messages.len() - head_len);
        if head_len + tail_len >= messages.len() {
            // 省不下任何一条整消息（只剩一条，或头尾已经相接）：原样发出。
            // 宁可这一条略过预算，也不把对话换成一句「已省略」。
            //
            // 这一支也算「超界」：它的正文确实比预算长。把它记成没超界，
            // 调预算的人会以为界管住了这一段。
            return (text.into_owned(), PayloadOutcome::Unsplittable);
        }
        let (Ok(head), Ok(tail)) = (
            serde_json::to_string(&messages[..head_len]),
            serde_json::to_string(&messages[messages.len() - tail_len..]),
        ) else {
            // 能反序列化就该能序列化；真出错时退回按字符切，而不是把这一段
            // 静默换成空串——空串在模型眼里是「这段对话是空的」。
            return Self::cut_head_chars(&text, budget_tokens);
        };
        let elided: usize = messages[head_len..messages.len() - tail_len]
            .iter()
            .map(cost)
            .sum();
        let elided_len = messages.len() - head_len - tail_len;
        (
            format!(
                "{head}\n\n[{elided_len} of {} messages (~{elided} tokens) omitted from the \
                 middle of this conversation; the ends are shown, and the archive holds it in \
                 full]\n\n{tail}",
                messages.len()
            ),
            PayloadOutcome::Elided,
        )
    }

    /// 解析不出消息数组时的兜底：从头按字符数切，并说明切了多少。
    ///
    /// 这一支的界数的是**字符**不是估算 token（理由见上面调用处的注释），
    /// 所以它截与不截只报 [`PayloadOutcome::CharCut`] 或 [`PayloadOutcome::Verbatim`]，
    /// 不与消息数组那条路的两种「超界」混为一谈。
    fn cut_head_chars(text: &str, budget: usize) -> (String, PayloadOutcome) {
        let total = text.chars().count();
        if total <= budget {
            return (text.to_string(), PayloadOutcome::Verbatim);
        }
        let head: String = text.chars().take(budget).collect();
        (
            format!("{head}\n\n[{budget} of {total} characters of an unrecognized payload shown]"),
            PayloadOutcome::CharCut,
        )
    }

    fn build_schema_prompt(
        source: &RawSource,
        input_budget_tokens: usize,
    ) -> (String, PayloadOutcome) {
        Self::prompt(
            &format!("{} {}", Self::SCHEMA_TASK, Self::IMPORTANCE_TASK),
            source,
            input_budget_tokens,
        )
    }

    fn build_summary_prompt(
        source: &RawSource,
        input_budget_tokens: usize,
    ) -> (String, PayloadOutcome) {
        Self::prompt(
            &format!("{} {}", Self::SUMMARY_TASK, Self::IMPORTANCE_TASK),
            source,
            input_budget_tokens,
        )
    }

    /// One prompt carrying both tasks, so one call can answer both. The two
    /// single-layer prompts are what a caller falls back to when only one layer
    /// is still missing; this is what a caller with neither missing uses.
    fn build_combined_prompt(
        source: &RawSource,
        input_budget_tokens: usize,
    ) -> (String, PayloadOutcome) {
        Self::prompt(
            &format!(
                "{} {}\n\n{} {}",
                Self::SCHEMA_TASK,
                Self::IMPORTANCE_TASK,
                Self::SUMMARY_TASK,
                Self::IMPORTANCE_TASK
            ),
            source,
            input_budget_tokens,
        )
    }

    /// Turn a summary extraction into the store entry, embedding the text when
    /// this host has an embedder. Shared by the summary-only call and the
    /// combined call for the same reason as [`schema_entries`].
    async fn summary_entry(
        &self,
        source: &RawSource,
        extraction: SummaryExtraction,
    ) -> SFResult<SummaryEntry> {
        let source_ref = SourceRef::new(format!("memory://{}", source.id), "llm/v1");
        summary_entry(
            self.embedder.as_ref(),
            &source.namespace,
            source_ref,
            extraction,
        )
        .await
    }
}

/// Turn a schema extraction into store entries. The schema-only call and
/// the combined call both land here, so a merged call cannot produce
/// different ids or importance for the same model output.
///
/// The namespace and the source reference are the caller's, not derived
/// here: a judgment that arrives through [`crate::JudgedEntryWriter`] comes
/// from a different judge and must say so in the rows it produces.
pub(crate) fn schema_entries(
    namespace: &str,
    source_ref: SourceRef,
    extraction: SchemaExtraction,
) -> Vec<SchemaEntry> {
    let mut entries = Vec::new();

    for entity in extraction.entities {
        let key = entity.name.to_lowercase().replace(' ', "_");
        let importance = cog_core::importance_from_rating(entity.importance);
        record(
            &mut entries,
            SchemaEntry::identified(
                namespace,
                SchemaKind::Entity,
                entity.name,
                key,
                source_ref.clone(),
            )
            .with_properties(serde_json::to_value(entity.properties).unwrap_or_default())
            .with_importance(importance),
        );
    }

    for relation in extraction.relations {
        let key = format!(
            "{}_to_{}",
            relation.source.to_lowercase().replace(' ', "_"),
            relation.target.to_lowercase().replace(' ', "_")
        );
        let importance = cog_core::importance_from_rating(relation.importance);
        record(
            &mut entries,
            SchemaEntry::identified(
                namespace,
                SchemaKind::Relation,
                format!("{} -> {}", relation.source, relation.target),
                key,
                source_ref.clone(),
            )
            .with_properties(serde_json::json!({
                "relation_type": relation.relation_type,
                "from": relation.source,
                "to": relation.target,
            }))
            .with_importance(importance),
        );
    }

    for event in extraction.events {
        let key = event.name.to_lowercase().replace(' ', "_");
        let mut props = serde_json::json!({
            "participants": event.participants,
        });
        if let Some(ts) = event.timestamp {
            props["timestamp"] = serde_json::Value::String(ts);
        }
        let importance = cog_core::importance_from_rating(event.importance);
        record(
            &mut entries,
            SchemaEntry::identified(
                namespace,
                SchemaKind::Event,
                event.name,
                key,
                source_ref.clone(),
            )
            .with_properties(props)
            .with_importance(importance),
        );
    }

    entries
}

/// Build the store entry for a summary extraction.
///
/// The embedder, namespace and source reference are the caller's: an entry
/// written by a judge that is not this extractor has to be attributed to that
/// judge, and a host without a vector layer stores the text without one rather
/// than refusing the write.
pub(crate) async fn summary_entry(
    embedder: Option<&Arc<dyn cog_core::EmbeddingProvider>>,
    namespace: &str,
    source_ref: SourceRef,
    extraction: SummaryExtraction,
) -> SFResult<SummaryEntry> {
    // An embedder that answers with nothing is a fault, not an absence: only
    // a missing embedder means "this host has no vector layer". Collapsing
    // the two would hide a broken embedder behind the same silent state.
    let embedding = match embedder {
        Some(embedder) => embedder
            .embed(vec![extraction.text.clone()])
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| cog_core::SFError::Validation("embedder returned no vector".into()))?,
        None => Vec::new(),
    };
    let embedding_model = if embedding.is_empty() {
        NO_EMBEDDING_MODEL
    } else {
        "llm/v1"
    };
    let id = source_ref
        .raw_uri
        .rsplit('/')
        .next()
        .unwrap_or("judged")
        .to_string();

    let importance = cog_core::importance_from_rating(extraction.importance);
    Ok(SummaryEntry::new(
        format!("summary-{id}"),
        namespace,
        extraction.text,
        embedding,
        embedding_model,
        source_ref,
    )
    .with_importance(importance))
}

/// The JSON object inside an answer.
///
/// An employee answers in the loop's own envelope (`{"result": "<text>"}`),
/// and the text is a chat reply, not a typed value: fences are common, and so
/// is one sentence before the object. Both are read through, because the
/// alternative is paying for an answer and then throwing it away over its
/// packaging. What is *not* forgiven is a reply with no object in it at all --
/// that one is reported, so a pass that produced nothing does not look like a
/// pass that found nothing worth keeping.
fn answer_body(answer: &serde_json::Value) -> SFResult<serde_json::Value> {
    cog_core::contract::work_item::answer_object(answer).ok_or_else(|| {
        SFError::Validation(
            "the answer carried no JSON object, so this transcript was not judged".into(),
        )
    })
}

#[async_trait]
impl MemoryExtractor for AgentMemoryExtractor {
    async fn extract_schema(&self, source: &RawSource) -> SFResult<Vec<SchemaEntry>> {
        let (prompt, outcome) = Self::build_schema_prompt(source, self.input_budget_tokens);
        note_payload_outcome(outcome);
        let extraction: SchemaExtraction = self.judged("schema", &prompt).await?;

        Ok(schema_entries(
            &source.namespace,
            SourceRef::new(format!("memory://{}", source.id), "llm/v1"),
            extraction,
        ))
    }

    async fn generate_summary(&self, source: &RawSource) -> SFResult<SummaryEntry> {
        let (prompt, outcome) = Self::build_summary_prompt(source, self.input_budget_tokens);
        note_payload_outcome(outcome);
        let extraction: SummaryExtraction = self.judged("summary", &prompt).await?;

        self.summary_entry(source, extraction).await
    }

    /// Both layers from one call. The source is a conversation transcript, so
    /// it dominates the prompt: asking for the layers in two calls sends all of
    /// it twice and pays for it twice. The two single-layer methods stay for
    /// the case where only one layer is still missing.
    async fn extract_all(&self, source: &RawSource) -> SFResult<(Vec<SchemaEntry>, SummaryEntry)> {
        let (prompt, outcome) = Self::build_combined_prompt(source, self.input_budget_tokens);
        note_payload_outcome(outcome);
        let extraction: CombinedExtraction = self.judged("combined", &prompt).await?;

        let (schema, summary) = extraction.split();
        let entries = schema_entries(
            &source.namespace,
            SourceRef::new(format!("memory://{}", source.id), "llm/v1"),
            schema,
        );
        let summary = self.summary_entry(source, summary).await?;
        Ok((entries, summary))
    }
}

#[cfg(test)]
mod timing_tests {
    use super::*;
    use cog_core::MetricsBackend as _;
    use std::sync::Arc;

    /// 抽取这一步的耗时写进与记忆后端同一个直方图，标签是 `extract`。
    ///
    /// 批大小与并发要由这条读数的 p95 导出；没有这次改动，`record_latency` 不存在，
    /// `operation="extract"` 的这一格永远缺席——而「缺席」在读数面上与「一次都没跑」
    /// 同形。
    #[tokio::test]
    async fn an_extraction_is_timed_into_the_memory_operation_histogram() {
        let metrics = Arc::new(cog_test_support::MemoryMetricsBackend::new());
        let runner = OrchestratorWorkItems::new(Arc::new(cog_test_support::TaskGraphStub::empty()))
            .with_metrics(metrics.clone());
        let before = chrono::Utc::now() - chrono::Duration::seconds(1);
        runner
            .record_latency(std::time::Instant::now(), false)
            .await;
        let after = chrono::Utc::now() + chrono::Duration::seconds(1);
        let samples = metrics
            .query_histogram_range("memory_operation_latency_ms", before, after)
            .await
            .expect("the histogram answers");
        assert!(
            samples
                .iter()
                .any(|sample| sample.labels.get("operation").map(String::as_str) == Some("extract")),
            "没有一条 operation=extract 的耗时样本：{samples:?}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cog_core::{MemoryBackend, MemoryExtractor};

    fn raw(id: &str, body: &str) -> RawSource {
        RawSource::new(id, "default", "text/plain", body.as_bytes().to_vec())
    }

    /// 抽取是一件活，交出去一次就是"这段 payload 被发了几遍"。这个假执行者
    /// 同时记下每次收到的单据全文，供断言 payload 出现次数用。
    struct ScriptedRunner {
        answer: String,
        calls: std::sync::atomic::AtomicUsize,
        prompts: std::sync::Mutex<Vec<String>>,
        tasks: std::sync::Mutex<Vec<Task>>,
    }

    impl ScriptedRunner {
        fn new(answer: &str) -> Self {
            Self {
                answer: answer.to_string(),
                calls: std::sync::atomic::AtomicUsize::new(0),
                prompts: std::sync::Mutex::new(Vec::new()),
                tasks: std::sync::Mutex::new(Vec::new()),
            }
        }

        fn calls(&self) -> usize {
            self.calls.load(std::sync::atomic::Ordering::SeqCst)
        }

        fn prompts(&self) -> Vec<String> {
            self.prompts.lock().unwrap().clone()
        }

        fn tasks(&self) -> Vec<Task> {
            self.tasks.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl WorkItemRunner for ScriptedRunner {
        async fn answer(&self, task: Task) -> SFResult<serde_json::Value> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.prompts
                .lock()
                .unwrap()
                .push(serde_json::to_string(&task.input).unwrap());
            self.tasks.lock().unwrap().push(task);
            // 员工回答的封装形态：正文在 `result` 里，是人类可读的文本。
            Ok(serde_json::json!({ "result": self.answer }))
        }
    }

    /// The schema half alone, as the schema-only call would answer it.
    const SCHEMA_ANSWER: &str = r#"{
        "entities": [
            {"name": "gateway", "kind": "service", "properties": {"tier": "edge"}, "importance": 9}
        ],
        "relations": [
            {"source": "gateway", "target": "cluster", "relation_type": "routes_to", "importance": 7}
        ],
        "events": [
            {"name": "deploy finished", "participants": ["gateway"], "importance": 8}
        ]
    }"#;

    /// Both halves in one answer, as the merged call asks for them.
    const COMBINED_ANSWER: &str = r#"{
        "entities": [
            {"name": "gateway", "kind": "service", "properties": {"tier": "edge"}, "importance": 9}
        ],
        "relations": [
            {"source": "gateway", "target": "cluster", "relation_type": "routes_to", "importance": 7}
        ],
        "events": [
            {"name": "deploy finished", "participants": ["gateway"], "importance": 8}
        ],
        "summary": {
            "text": "The gateway routed a deploy to the cluster.",
            "importance": 6
        }
    }"#;

    /// 一段对话就是抽取调用的 payload，token 大头在它上面。分层调用把同一段
    /// payload 发两遍、按两遍计费；合并之后两层必须来自同一次请求。
    #[tokio::test]
    async fn both_layers_come_from_one_call() {
        let provider = Arc::new(ScriptedRunner::new(COMBINED_ANSWER));
        let extractor = AgentMemoryExtractor::new(provider.clone());

        let (schema, summary) = extractor
            .extract_all(&raw("raw-a", "gateway routed a deploy to the cluster"))
            .await
            .unwrap();

        assert_eq!(
            provider.calls(),
            1,
            "the source must be sent once, not once per layer"
        );
        // 那一次请求必须是合并提示词，否则"省一半"就退化成只问了其中一层。
        let sent = provider.prompts();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].contains(AgentMemoryExtractor::SCHEMA_TASK));
        assert!(sent[0].contains(AgentMemoryExtractor::SUMMARY_TASK));
        assert_eq!(
            schema.len(),
            3,
            "all three schema kinds survived: {schema:?}"
        );
        assert_eq!(summary.text, "The gateway routed a deploy to the cluster.");
        assert_eq!(summary.importance, cog_core::importance_from_rating(6));
    }

    /// 判定是交出去的一件活，不是一个场景自己叫的模型。
    ///
    /// 这条钉的是形状：种类必须是 `platform_agent_task`，做法与答案的 schema
    /// 必须在单据的契约里，材料必须在请求那一格。三者任一搬走，接活的就从一个
    /// 通用员工退化成一段写死在这个场景里的调用——而账面上会重新出现一个
    /// 不是人的名字。
    #[tokio::test]
    async fn the_judgment_travels_as_a_work_item() {
        let runner = Arc::new(ScriptedRunner::new(COMBINED_ANSWER));
        let extractor = AgentMemoryExtractor::new(runner.clone());

        extractor
            .extract_schema(&raw("raw-a", "gateway routed a deploy"))
            .await
            .unwrap();

        let tasks = runner.tasks();
        assert_eq!(tasks.len(), 1);
        let task = &tasks[0];
        assert_eq!(
            task.task_type,
            cog_core::TaskType::Custom(cog_core::contract::work_item::PLATFORM_AGENT_TASK.into()),
            "抽取不是一件 platform_agent_task：接活的会不是一个通用员工"
        );
        assert_eq!(
            task.action_planner_meta.as_ref().map(|m| m.verified),
            Some(true),
            "单据没被判过，分解侧会把它当目标重新拆一遍，材料就未必还能到员工手上"
        );

        // 场地标签是工作台那一栏的唯一来源：漏了它，memory 的待做数与写回量
        // 会落进「没有场地」那一堆，读的人看不出这一栏今天在不在动。
        assert_eq!(task.venue.as_deref(), Some("memory"));
        let contract = task.input[cog_core::contract::prompt::PROMPT_CONTRACT_KEY]
            .as_str()
            .expect("the item carries its contract");
        assert!(
            contract.contains("JSON Schema"),
            "契约没把答案的 schema 说出来，员工不知道要回什么形状：{contract}"
        );
        let material = task.input["task"]
            .as_str()
            .expect("the item carries the request");
        assert!(material.contains("gateway routed a deploy"));
        assert!(material.contains(AgentMemoryExtractor::SCHEMA_TASK));
    }

    /// 员工的回答是聊天文本，不是类型化的值：围栏与一句前缀都读得过去。
    #[test]
    fn an_answer_wrapped_in_a_fence_is_read_through() {
        let answer = serde_json::json!({
            "result": "Here is the judgment:\n```json\n{\"entities\": []}\n```"
        });
        assert_eq!(
            answer_body(&answer).unwrap(),
            serde_json::json!({"entities": []})
        );
    }

    /// 回答里根本没有对象时不许读成「这份材料没什么值得记的」：一个是没判，
    /// 一个是判了没有，落库的后果完全不同。
    #[test]
    fn an_answer_with_no_object_is_an_error_not_an_empty_judgment() {
        let answer = serde_json::json!({ "result": "nothing worth keeping" });
        assert!(answer_body(&answer).is_err());
    }

    /// 同一段正文会以不同的 raw id 到达：同一次任务被跑了几遍，每遍的
    /// AgentEnd 时间戳不同，于是 raw id 不同、而提示词逐字节相同。按 raw id
    /// 去重看不见它们，提示词里也没有 id，所以每一份都曾是一次整段重抽。
    /// 这条钉住的是「同一段正文只问一次」，同时钉住「复用答案不等于复用条目」：
    /// 第二份的条目仍归它自己的 raw id。
    #[tokio::test]
    async fn the_same_transcript_is_extracted_once() {
        let provider = Arc::new(ScriptedRunner::new(COMBINED_ANSWER));
        let extractor = AgentMemoryExtractor::new(provider.clone());
        let body = "gateway routed a deploy to the cluster";

        let first = extractor.extract_all(&raw("raw-a", body)).await.unwrap();
        let second = extractor.extract_all(&raw("raw-b", body)).await.unwrap();

        assert_eq!(
            provider.calls(),
            1,
            "one transcript reaching two raw ids must cost one call, not two"
        );
        assert_eq!(first.1.id, "summary-raw-a");
        assert_eq!(
            second.1.id, "summary-raw-b",
            "the reused answer must still be stored under the source that asked"
        );

        // 不同的正文仍然各自去问：这条不是「一律只问一次」。
        extractor
            .extract_all(&raw("raw-c", "a different transcript"))
            .await
            .unwrap();
        assert_eq!(provider.calls(), 2);
    }

    /// 模型在 `properties` 里写的就是它手上内容的形状：名单是数组、计数是
    /// 数、判定是布尔。只收字符串的 schema 会把这些答案整份判为不合格，而
    /// 抽取一方唯一的补救是把**同一段提示词**再发一遍——输入还能靠前缀缓存
    /// 付便宜价，输出是全新的，一次重发就是几千 token 的重复抽取。这条测试
    /// 钉住的是「模型这样写也算合格」，因为那正是它实际写出来的东西。
    #[tokio::test]
    async fn properties_the_model_actually_writes_are_not_a_reason_to_resend_the_prompt() {
        const ANSWER: &str = r#"{
            "entities": [
                {"name": "roundtable", "kind": "process",
                 "properties": {"participants": ["Planner", "Generator"], "rounds": 3, "converged": false},
                 "importance": 8}
            ],
            "relations": [],
            "events": [],
            "summary": {"text": "The roundtable converged after three rounds.", "importance": 5}
        }"#;
        let provider = Arc::new(ScriptedRunner::new(ANSWER));
        let extractor = AgentMemoryExtractor::new(provider.clone());

        let (entries, _) = extractor
            .extract_all(&raw("raw-shapes", "roundtable converged"))
            .await
            .unwrap();

        assert_eq!(
            provider.calls(),
            1,
            "an answer the model did write must not be sent back for a rewrite"
        );
        let entity = entries
            .iter()
            .find(|e| e.kind == SchemaKind::Entity)
            .expect("the entity survived");
        assert_eq!(
            entity.properties["participants"],
            serde_json::json!(["Planner", "Generator"])
        );
        assert_eq!(entity.properties["rounds"], serde_json::json!(3));
        assert_eq!(entity.properties["converged"], serde_json::json!(false));
    }

    /// 合并本身不许把 payload 塞两遍——那正是这次要消掉的那笔开销；也不许
    /// 用"少发点"的名义丢掉一层。
    #[tokio::test]
    async fn the_merged_prompt_carries_the_payload_once() {
        const SENTINEL: &str = "SENTINEL-4682f1";
        let (prompt, _) = AgentMemoryExtractor::build_combined_prompt(
            &raw("raw-a", SENTINEL),
            crate::config::DEFAULT_EXTRACTION_INPUT_BUDGET_TOKENS,
        );

        assert_eq!(
            prompt.matches(SENTINEL).count(),
            1,
            "the payload must appear exactly once: {prompt}"
        );
        assert!(prompt.contains(AgentMemoryExtractor::SCHEMA_TASK));
        assert!(prompt.contains(AgentMemoryExtractor::SUMMARY_TASK));
    }

    /// 一份 transcript 的 raw：真链路上 `build_raw` 发出去的就是这个形状。
    fn transcript(turns: &[&str]) -> RawSource {
        let messages: Vec<cog_core::Message> =
            turns.iter().map(|t| cog_core::Message::user(*t)).collect();
        RawSource::new(
            "raw-budget",
            "default",
            "conversation/transcript",
            serde_json::to_vec(&messages).unwrap(),
        )
    }

    /// 装得下就原样发：换一种序列化写法发出去，等于白花两次转义的差，
    /// 而抽取器读的是同一份对话。
    #[test]
    fn a_transcript_within_budget_is_sent_verbatim() {
        let source = transcript(&["alpha one", "beta two"]);
        let (prompt, outcome) = AgentMemoryExtractor::build_combined_prompt(&source, 64_000);
        let payload = String::from_utf8(source.payload.clone()).unwrap();

        assert_eq!(
            outcome,
            PayloadOutcome::Verbatim,
            "a payload under the budget is not something the budget did anything to"
        );
        assert!(
            prompt.contains(&payload),
            "the payload must reach the model byte for byte: {prompt}"
        );
    }

    /// 超预算时留头留尾、省中间：开头是任务、结尾是结论，中间那几轮最可省。
    /// 省掉的条数写在文本里——"少了一段"与"本来就短"必须长得不一样。
    #[test]
    fn an_over_budget_transcript_keeps_both_ends_and_names_what_it_dropped() {
        let source = transcript(&[
            "alpha zero",
            "alpha one",
            "alpha two",
            "alpha three",
            "alpha four",
        ]);
        // 每条两个英文词（8 token），预算 24 = 头尾各一条。
        let (prompt, outcome) = AgentMemoryExtractor::build_combined_prompt(&source, 24);

        assert_eq!(
            outcome,
            PayloadOutcome::Elided,
            "the middle was dropped, so the budget reached this payload"
        );
        assert!(
            prompt.contains("alpha zero"),
            "the opening turn is kept: {prompt}"
        );
        assert!(
            prompt.contains("alpha four"),
            "the closing turn is kept: {prompt}"
        );
        assert!(
            !prompt.contains("alpha two"),
            "a middle turn must not be sent: {prompt}"
        );
        assert!(
            prompt.contains("3 of 5 messages"),
            "the elision states how many turns are missing: {prompt}"
        );
    }

    /// 单条消息就超过预算时宁可略过预算也不发假的空对话：整段换成一句
    /// "已省略"之后，抽取器会照着空对话编出一份看起来正常的记忆。
    #[test]
    fn a_single_message_over_budget_is_still_sent_whole() {
        let long = "alpha ".repeat(200);
        let source = transcript(&[&long]);
        let (prompt, outcome) = AgentMemoryExtractor::build_combined_prompt(&source, 8);

        // 超界但省不下任何一条整消息：报成这一支，而不是报成"没超界"。
        // 前者是"界在这里管不住"，后者是"界管住了"，调预算时是两件事。
        assert_eq!(outcome, PayloadOutcome::Unsplittable);
        assert!(prompt.contains(&long), "the only turn is still there");
        assert!(
            !prompt.contains("omitted from the middle"),
            "nothing was elided, so no elision marker: {prompt}"
        );
    }

    /// 解析不出消息数组的载荷按字符切，与估算无关：估算对这一份能给价（无空白
    /// 的整块按长度定价），但这条路量的是**字符**的硬界，换上估算就不是同一条界了。
    #[test]
    fn an_unparsable_payload_is_cut_by_characters_not_by_estimate() {
        // 用一个不会出现在提示词正文里的字符：任务说明里本来就有几个 `x`
        // （Extract / extracted / text），按它数会把提示词自己的字算进来。
        let blob = "~".repeat(2_000);
        let source = raw("raw-not-a-transcript", &blob);
        assert!(
            cog_core::estimate_tokens(&blob) > 50,
            "这一份按估算早就超预算了，所以下面量的是字符界不是估算界"
        );

        let (prompt, outcome) = AgentMemoryExtractor::build_combined_prompt(&source, 50);
        assert_eq!(outcome, PayloadOutcome::CharCut);
        assert_eq!(prompt.matches('~').count(), 50);
        assert!(prompt.contains("unrecognized payload"), "{prompt}");
    }

    /// 一条短得装得下的、但根本解析不成消息数组的载荷：走的是同一条兜底路，
    /// 却什么都没切掉。它必须报成"原样发出"——把"解析不了"直接当成"截过"
    /// 会让这个计数再也分不出"界在起作用"与"这份 raw 不是我们写的"。
    #[test]
    fn an_unparsable_payload_that_fits_is_not_counted_as_cut() {
        let source = raw("raw-not-a-transcript", "~short blob~");
        let (_, outcome) = AgentMemoryExtractor::build_combined_prompt(&source, 50);

        assert_eq!(outcome, PayloadOutcome::Verbatim);
    }

    /// 界为 0 表示不设界，不是"界等于零"：正文整段发出，报成原样。
    #[test]
    fn a_zero_budget_sends_the_whole_payload() {
        let long = "alpha ".repeat(200);
        let source = transcript(&[&long]);
        let (prompt, outcome) = AgentMemoryExtractor::build_combined_prompt(&source, 0);

        assert_eq!(outcome, PayloadOutcome::Verbatim);
        assert!(prompt.contains(&long));
    }

    /// 合并只许省调用，不许改落库的内容：同一份模型输出，分层走与合并走
    /// 必须产出同样的 id、kind 与 importance，否则"优化"会静默改掉记忆。
    #[tokio::test]
    async fn the_merged_call_stores_what_the_layered_call_stores() {
        let layered = AgentMemoryExtractor::new(Arc::new(ScriptedRunner::new(SCHEMA_ANSWER)));
        let merged = AgentMemoryExtractor::new(Arc::new(ScriptedRunner::new(COMBINED_ANSWER)));
        let source = raw("raw-a", "gateway routed a deploy to the cluster");

        let mut alone = layered.extract_schema(&source).await.unwrap();
        let (mut together, _) = merged.extract_all(&source).await.unwrap();

        let shape = |entries: &mut Vec<SchemaEntry>| {
            entries.sort_by(|a, b| a.id.cmp(&b.id));
            entries
                .iter()
                .map(|e| (e.id.clone(), e.kind, e.importance))
                .collect::<Vec<_>>()
        };
        assert_eq!(shape(&mut alone), shape(&mut together));
    }

    /// 抽取器报错时两层一起失败（一次调用只有一个结局）。这不是缺陷，是合并
    /// 的代价：调用失败后什么都没落库，重驱动会把两层一起补上。
    #[tokio::test]
    async fn a_failed_merged_call_stores_nothing() {
        let provider = Arc::new(ScriptedRunner::new("{\"entities\": []}"));
        let extractor = AgentMemoryExtractor::new(provider.clone());

        assert!(extractor
            .extract_all(&raw("raw-a", "gateway routed a deploy"))
            .await
            .is_err());
        assert_eq!(provider.calls(), 1);
    }

    /// The rule path's importance is a rating on the shared scale, not a bare
    /// float. Asserting the arithmetic (`importance * max` is a whole rating)
    /// rather than the four numbers themselves pins the property that matters:
    /// these entries sort against entries a model rated, and a later edit that
    /// reached for a hand-picked float would have to leave the scale to do it.
    #[tokio::test]
    async fn the_rule_path_places_importance_on_the_shared_scale() {
        let extractor = RuleBasedExtractor::new();
        let entries = extractor
            .extract_schema(&raw(
                "raw-scale",
                "@entity: gateway\n@relation: gateway -> cluster\n@event: deploy finished\n",
            ))
            .await
            .unwrap();

        let max = cog_core::IMPORTANCE_RATING_MAX as f32;
        for entry in &entries {
            let rating = entry.importance * max;
            assert!(
                (rating - rating.round()).abs() < f32::EPSILON,
                "{:?} importance {} is not on the rating scale",
                entry.kind,
                entry.importance
            );
        }

        // The prior only has to be a prior; asserting the relative order keeps
        // it from silently flattening, which is what a hand-edit to `0.5` for
        // every kind would do.
        let importance_of = |kind: SchemaKind| {
            entries
                .iter()
                .find(|e| e.kind == kind)
                .map(|e| e.importance)
                .expect("kind present in the fixture")
        };
        assert!(
            importance_of(SchemaKind::Event) > importance_of(SchemaKind::Relation)
                && importance_of(SchemaKind::Relation) > importance_of(SchemaKind::Entity),
            "the prior must keep its order: {:?}",
            entries
                .iter()
                .map(|e| (e.kind, e.importance))
                .collect::<Vec<_>>()
        );
    }

    /// Two raws carrying the same `@entity:` line are one entity observed
    /// twice. An id scoped to the raw that produced it would make them two
    /// rows holding one fact, and the row count would then measure ingestion
    /// volume instead of knowledge.
    #[tokio::test]
    async fn one_entity_reported_by_two_sources_is_one_row() {
        let extractor = RuleBasedExtractor::new();
        let first = extractor
            .extract_schema(&raw("raw-a", "@entity: security gateway\n"))
            .await
            .unwrap();
        let second = extractor
            .extract_schema(&raw("raw-b", "@entity: security gateway\n"))
            .await
            .unwrap();

        assert_eq!(first.len(), 1);
        assert_eq!(second.len(), 1);
        assert_eq!(
            first[0].id, second[0].id,
            "the same fact from two sources must be one identity"
        );

        let backend = crate::MemoryMemoryBackend::new();
        backend.store_schema("default", &first[0]).await.unwrap();
        backend.store_schema("default", &second[0]).await.unwrap();

        let rows = backend.list_schema("default").await.unwrap();
        assert_eq!(rows.len(), 1, "one fact, one row");
        assert_eq!(rows[0].occurrences, 2, "both observations must be counted");
        assert!(
            rows[0].observed_from("memory://raw-a") && rows[0].observed_from("memory://raw-b"),
            "both sources must stay readable as origins: {:?}",
            rows[0].observed_by
        );

        // Each source's own query still finds the shared row, which is what
        // keeps the reconciliation pass from re-extracting it forever.
        assert_eq!(
            backend
                .schema_for_raw("default", "raw-a")
                .await
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            backend
                .schema_for_raw("default", "raw-b")
                .await
                .unwrap()
                .len(),
            1
        );

        // Forgetting one origin must not erase the other's fact.
        backend.forget("default", "raw-a").await.unwrap();
        let rows = backend.list_schema("default").await.unwrap();
        assert_eq!(rows.len(), 1, "the fact outlives the source it came from");
        assert_eq!(rows[0].observed_by, vec!["memory://raw-b".to_string()]);
        assert_eq!(
            backend
                .schema_for_raw("default", "raw-a")
                .await
                .unwrap()
                .len(),
            0
        );

        // The last origin gone leaves nothing behind.
        backend.forget("default", "raw-b").await.unwrap();
        assert!(backend.list_schema("default").await.unwrap().is_empty());
    }

    /// Repeated mentions inside one raw are counts, not rows: the store would
    /// collapse them onto one identity anyway, and the count is the part the
    /// store cannot recover once the pass is over.
    #[tokio::test]
    async fn repeated_mentions_in_one_raw_become_an_occurrence_count() {
        let extractor = RuleBasedExtractor::new();
        let entries = extractor
            .extract_schema(&raw(
                "raw-a",
                "@event: deploy\n@event: deploy\n@event: rollback\n",
            ))
            .await
            .unwrap();

        assert_eq!(entries.len(), 2, "two facts, not three rows: {entries:?}");
        let deploy = entries
            .iter()
            .find(|e| e.key == "deploy")
            .expect("deploy event");
        assert_eq!(deploy.occurrences, 2);

        // Re-extracting the same raw is the same observation seen again, so
        // the count must not inflate.
        let backend = crate::MemoryMemoryBackend::new();
        for entry in &entries {
            backend.store_schema("default", entry).await.unwrap();
        }
        for entry in &entries {
            backend.store_schema("default", entry).await.unwrap();
        }
        let rows = backend.list_schema("default").await.unwrap();
        let deploy = rows.iter().find(|e| e.key == "deploy").expect("deploy row");
        assert_eq!(
            deploy.occurrences, 2,
            "a re-extraction is not a new sighting"
        );
    }

    /// Without an embedder there is no vector to store. A run of zeros would
    /// claim otherwise: every summary would carry a well-formed vector that
    /// scores 0.0 against every query, and the index would answer searches with
    /// arbitrary ties instead of with an empty set.
    #[tokio::test]
    async fn rule_based_summaries_carry_no_embedding() {
        let extractor = RuleBasedExtractor::new();
        let summary = extractor
            .generate_summary(&raw("raw-a", "some text"))
            .await
            .unwrap();

        assert!(
            summary.embedding.is_empty(),
            "a summary with no vector must store no vector, not zeros"
        );
        assert_eq!(summary.embedding_model, NO_EMBEDDING_MODEL);
    }

    /// Re-extracting the same raw must produce the same ids, so the store's
    /// upsert updates in place instead of appending a second copy.
    #[tokio::test]
    async fn rule_based_schema_ids_are_stable_across_extraction() {
        let extractor = RuleBasedExtractor::new();
        let source = raw(
            "raw-a",
            "@entity: alpha\n@relation: alpha->beta\n@event: deploy\n",
        );
        let once = extractor.extract_schema(&source).await.unwrap();
        let twice = extractor.extract_schema(&source).await.unwrap();

        let ids = |v: &[SchemaEntry]| v.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&once), ids(&twice));
        assert_eq!(once.len(), 3);
    }

    /// 网关的写入路由消费的是 `IngestionPipeline`，与事件总线那条是两个入口：
    /// 同一份载荷从哪条路进来，与它是什么数据无关，所以只守一条等于只守一半。
    /// 拒收要回错误而不是空的层——空的 schema 加一条空洞的 summary 落进层里，
    /// 与「这条记忆抽出来就是空的」同形。
    #[tokio::test]
    async fn the_ingest_pipeline_refuses_benchmark_data_before_the_extractor() {
        let source = RawSource::new(
            "hle-1",
            "benchmark",
            "text/plain",
            b"@entity: alpha\n".to_vec(),
        );

        let configured = IngestionPipeline::new(RuleBasedExtractor::new()).with_isolation(
            crate::isolation::BenchmarkIsolation::new(vec!["benchmark".into()], Vec::new()),
        );
        let err = configured
            .ingest(&source)
            .await
            .expect_err("benchmark data must not be extracted");
        assert!(
            err.to_string().contains("benchmark data is excluded"),
            "the refusal must name what happened, got {err}"
        );

        // 同一份 raw、没挂排除面：照常抽。少了这一半，把整条管道关掉的缺陷
        // 会被上面那条断言放过。
        let unconfigured = IngestionPipeline::new(RuleBasedExtractor::new());
        let (schema, summary) = unconfigured.ingest(&source).await.expect("ordinary path");
        assert!(!schema.is_empty());
        assert_eq!(summary.namespace, "benchmark");
    }
}
