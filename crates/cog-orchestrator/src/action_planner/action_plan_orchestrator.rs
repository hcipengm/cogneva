use chrono::{DateTime, Utc};
use cog_core::{
    ActionPlan, AtomicTask, DecompositionPattern, EmbeddingProvider, ObjectBackend, SFError,
    SFResult, Skill, SkillRegistry, Task, TaskExecutor, TaskStatus, TaskType, VectorBackend,
};
use std::collections::HashSet;
use std::sync::Arc;

// ---------------------------------------------------------------------------
// Pattern DB internal entry
// ---------------------------------------------------------------------------

/// Wrapper around a [`DecompositionPattern`] with metadata used for outcome
/// tracking, eviction, and (Jaccard-token) semantic similarity ranking.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PatternEntry {
    pub pattern: DecompositionPattern,
    pub created_at: DateTime<Utc>,
    pub last_used: DateTime<Utc>,
    /// Total times this pattern was associated with an action plan run.
    pub runs: u32,
    /// Number of those runs that succeeded.
    pub successes: u32,
}

impl PatternEntry {
    fn new(pattern: DecompositionPattern) -> Self {
        let now = Utc::now();
        Self {
            pattern,
            created_at: now,
            last_used: now,
            runs: 0,
            successes: 0,
        }
    }
}

/// Default maximum pattern DB size before LRU/score-based eviction kicks in.
// cap: fixed — 淘汰策略的触发点，不是数据库容量：界的是「什么时候开始丢最不值的那条模式」，值随实际使用量再调
// keep: 删掉后模式库在淘汰之前无界增长，最不值的那条一直占着位置；由「什么时候开始丢最不值的那条模式」兜住
pub const DEFAULT_MAX_PATTERN_DB_SIZE: usize = 256;
/// Default maximum age (in days) for pattern DB entries before they are
/// expired even if the size cap has not been reached.
// cap: fixed — 单条模式的最长寿命：过期的模式是没人再验证过的经验，认它等于让一个旧结论一直生效
// keep: 删掉后旧结论永远生效，没人再验证过的经验一直参与决策；由「过期的模式是没人再验证过的经验」兜住
pub const DEFAULT_MAX_PATTERN_AGE_DAYS: i64 = 30;

/// 同一道目标的分解答案复用多久（秒）。
// cap: fixed — 复用窗口。比实测的重投节拍（约 120 秒）宽出数倍，否则省不下来；
// keep: 删掉后复用窗口没有长度，要么不省、要么把过时的回答一直发给别处；由「比实测重投节拍宽出数倍」兜住
// 又不能长到「计划该重做了还拿旧答案」，所以它是一个有限窗口而不是永久缓存。
pub const DEFAULT_ANSWER_REUSE_TTL_SECS: u64 = 600;

/// 同一道目标在窗口内只问一次模型。
///
/// 重投是常态，而每一次重投过去都要完整问一遍模型。
/// 这一条目标 90 分钟内被分解 54 次，单次 45 KB prompt、17K token —— 实测
/// 2026-11-05 网关账，不是规格；每次回来都是一份非空计划，两份之间只差
/// 模型自己的措辞。目标身份本来就是稳定的
/// （[`ActionPlanOrchestrator::decompose_task_id`]），所以两次重投问的是同一个问题；
/// 上一份非空答案只要还在窗口内，就直接用它。
///
/// 并发的同一身份也只放一个进去问，后到者等前者：重投与真实并发叠在一起时，
/// 两个 worker 会在同一秒里问同一件事。
#[derive(Debug)]
struct AnswerReuse {
    ttl: std::time::Duration,
    /// 身份 → （产出时刻，答案）。
    answers:
        tokio::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, ActionPlan)>>,
    /// 身份 → 提问权。只有准备去问的一方持有这个 `Arc` 之外的那把锁；
    /// 表里留着它只为让同时到的第二方拿到同一把锁。
    in_flight: tokio::sync::Mutex<std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl AnswerReuse {
    fn new(ttl_secs: u64) -> Self {
        Self {
            ttl: std::time::Duration::from_secs(ttl_secs),
            answers: tokio::sync::Mutex::new(std::collections::HashMap::new()),
            in_flight: tokio::sync::Mutex::new(std::collections::HashMap::new()),
        }
    }

    /// 窗口内的答案。过期的在这里顺手清掉：缓存只在这条路径上被读写，
    /// 另起一个清扫任务反而要多一条没人看的循环。
    async fn get(&self, key: &str) -> Option<ActionPlan> {
        if self.ttl.is_zero() {
            return None;
        }
        let mut answers = self.answers.lock().await;
        answers.retain(|_, (at, _)| at.elapsed() < self.ttl);
        answers.get(key).map(|(_, plan)| plan.clone())
    }

    async fn put(&self, key: &str, plan: &ActionPlan) {
        self.answers
            .lock()
            .await
            .insert(key.to_string(), (std::time::Instant::now(), plan.clone()));
    }

    /// 这个身份的提问权。表里没人持有（只剩表自己那一份引用）时顺手删掉，
    /// 否则目标 id 一天一个地攒下去，这张表只增不减。
    async fn gate(&self, key: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut in_flight = self.in_flight.lock().await;
        in_flight.retain(|_, gate| Arc::strong_count(gate) > 1);
        in_flight
            .entry(key.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }
}

/// ActionPlanOrchestrator implements Stage 1 decomposition logic:
/// semantic goal decomposition, boundary detection, dependency inference,
/// DAG validation, and a feedback loop with pattern DB self-enhancement.
pub struct ActionPlanOrchestrator {
    task_executor: Option<Arc<dyn TaskExecutor>>,
    dag_executor: Option<Arc<dyn cog_core::DagExecutor>>,
    pattern_db: tokio::sync::RwLock<Vec<PatternEntry>>,
    max_feedback_rounds: u32,
    max_pattern_db_size: usize,
    max_pattern_age_days: i64,
    object_backend: Option<Arc<dyn ObjectBackend>>,
    pattern_db_key: String,
    vector_backend: Option<Arc<dyn VectorBackend>>,
    vector_collection: String,
    embedder: Option<Arc<dyn EmbeddingProvider>>,
    /// Decomposition attempts per goal delivery before an empty result is
    /// treated as a hard failure (clamped to >= 1).
    decomposition_max_attempts: u32,
    /// Optional persistent alert port for decomposition failures. Attached
    /// after plugin init (the store is published by another plugin).
    alert_sink: tokio::sync::RwLock<Option<Arc<dyn cog_core::PersistentAlertSink>>>,
    /// 和 `dag_executor` 同一个存储后端：分解产出的计划基线写在任务行的旁边，
    /// 两个库分开就不是「这条任务的计划」了。
    state_backend: Option<Arc<dyn cog_core::StateBackend>>,
    /// 计划基线所属的 workspace，与任务行的 `workspace_id` 同一来源。
    workspace_id: String,
    /// 池自己的判词。分解就是一次 LLM 调用，池宣布没有成员能服务时那一次调用
    /// 不可能成功；判据与准入读同一个快照，不另立一套「还能不能花」的算法。
    /// 迟挂（插件之间 init 顺序不定），所以挂在 `OnceCell` 上而不是构造参数。
    pool_source: tokio::sync::OnceCell<Arc<dyn cog_core::LlmPoolStatusSource>>,
    /// 同一道目标的重投在窗口内复用上一份非空分解答案，见 [`AnswerReuse`]。
    answers: AnswerReuse,
}

impl std::fmt::Debug for ActionPlanOrchestrator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActionPlanOrchestrator")
            .field(
                "pattern_db_len",
                &self.pattern_db.try_read().map(|g| g.len()).unwrap_or(0),
            )
            .field("max_feedback_rounds", &self.max_feedback_rounds)
            .field("max_pattern_db_size", &self.max_pattern_db_size)
            .field("max_pattern_age_days", &self.max_pattern_age_days)
            .field("has_object_backend", &self.object_backend.is_some())
            .field("pattern_db_key", &self.pattern_db_key)
            .field("has_vector_backend", &self.vector_backend.is_some())
            .field("vector_collection", &self.vector_collection)
            .field("has_embedder", &self.embedder.is_some())
            .field("has_task_executor", &self.task_executor.is_some())
            .field("has_dag_executor", &self.dag_executor.is_some())
            .finish_non_exhaustive()
    }
}

impl Default for ActionPlanOrchestrator {
    fn default() -> Self {
        Self::new()
    }
}

impl ActionPlanOrchestrator {
    pub fn new() -> Self {
        Self {
            task_executor: None,
            dag_executor: None,
            pattern_db: tokio::sync::RwLock::new(Vec::new()),
            max_feedback_rounds: 2,
            max_pattern_db_size: DEFAULT_MAX_PATTERN_DB_SIZE,
            max_pattern_age_days: DEFAULT_MAX_PATTERN_AGE_DAYS,
            object_backend: None,
            pattern_db_key: "patterns/pattern_db.json".into(),
            vector_backend: None,
            vector_collection: "patterns".into(),
            embedder: None,
            decomposition_max_attempts: 2,
            alert_sink: tokio::sync::RwLock::new(None),
            state_backend: None,
            workspace_id: "default".into(),
            pool_source: tokio::sync::OnceCell::new(),
            answers: AnswerReuse::new(DEFAULT_ANSWER_REUSE_TTL_SECS),
        }
    }

    /// 改分解答案的复用窗口（秒）。0 不复用。
    pub fn with_answer_reuse_ttl_secs(mut self, secs: u64) -> Self {
        self.answers = AnswerReuse::new(secs);
        self
    }

    /// Attach the pool's own verdict after construction.
    ///
    /// Deferred rather than a constructor argument because the publisher and
    /// this plugin both publish during init and neither is guaranteed to go
    /// first; `start()` runs after every `init()`.
    pub fn attach_pool_status_source(&self, source: Arc<dyn cog_core::LlmPoolStatusSource>) {
        if self.pool_source.set(source).is_err() {
            tracing::warn!("LLM pool status source already attached to the action planner");
        }
    }

    /// 把计划基线和任务行写进同一个后端。
    ///
    /// `workspace_id` 必须与这些任务所在的那张任务表一致：基线的主键是
    /// `(workspace_id, task_id)`，按另一个 workspace 读就一条也对不上，
    /// 而读出来的样子与「这些任务从来没排过期」一模一样。
    pub fn with_plan_store(
        mut self,
        backend: Arc<dyn cog_core::StateBackend>,
        workspace_id: impl Into<String>,
    ) -> Self {
        self.state_backend = Some(backend);
        self.workspace_id = workspace_id.into();
        self
    }

    pub fn with_patterns(mut self, patterns: Vec<DecompositionPattern>) -> Self {
        self.pattern_db =
            tokio::sync::RwLock::new(patterns.into_iter().map(PatternEntry::new).collect());
        self
    }

    /// Override the maximum number of patterns retained in the DB. When the DB
    /// grows beyond this size, the lowest-scoring (and least-recently-used)
    /// entries are evicted by `evict_expired_patterns`.
    pub fn with_max_pattern_db_size(mut self, size: usize) -> Self {
        self.max_pattern_db_size = size.max(1);
        self
    }

    /// Override the maximum age (in days) of pattern entries. Older entries are
    /// dropped during `evict_expired_patterns`.
    pub fn with_max_pattern_age_days(mut self, days: i64) -> Self {
        self.max_pattern_age_days = days.max(1);
        self
    }

    /// Attach an [`ObjectBackend`] for pattern-db persistence.
    pub fn with_object_backend(mut self, backend: Arc<dyn ObjectBackend>) -> Self {
        self.object_backend = Some(backend);
        self
    }

    /// Override the object-storage key used for pattern-db persistence.
    /// Defaults to `"pattern_db.json"`.
    pub fn with_pattern_db_key(mut self, key: impl Into<String>) -> Self {
        self.pattern_db_key = key.into();
        self
    }

    /// Attach a [`VectorBackend`] for semantic pattern retrieval.
    pub fn with_vector_backend(mut self, backend: Arc<dyn VectorBackend>) -> Self {
        self.vector_backend = Some(backend);
        self
    }

    /// Override the Qdrant collection name used for vector indexing.
    /// Defaults to `"patterns"`.
    pub fn with_vector_collection(mut self, name: impl Into<String>) -> Self {
        self.vector_collection = name.into();
        self
    }

    /// Attach an [`EmbeddingProvider`] for BGE-M3 semantic similarity.
    /// When set, token-level Jaccard becomes a fallback rather than the
    /// primary signal.
    pub fn with_embedder(mut self, embedder: Arc<dyn EmbeddingProvider>) -> Self {
        self.embedder = Some(embedder);
        self
    }

    /// Attach a [`TaskExecutor`] for collaboration-based goal decomposition.
    pub fn with_task_executor(mut self, executor: Arc<dyn TaskExecutor>) -> Self {
        self.task_executor = Some(executor);
        self
    }

    /// Attach a [`cog_core::DagExecutor`] so that decomposed atomic tasks are
    /// dynamically injected into the runtime DAG instead of returned as a
    /// static [`ActionPlan`].
    pub fn with_dag_executor(mut self, dag: Arc<dyn cog_core::DagExecutor>) -> Self {
        self.dag_executor = Some(dag);
        self
    }

    /// Configure how many times decomposition is retried within one goal
    /// delivery when it returns zero atomic tasks.
    pub fn with_decomposition_max_attempts(mut self, attempts: u32) -> Self {
        self.decomposition_max_attempts = attempts.max(1);
        self
    }

    /// Attach the persistent alert port. Used by plugin wiring after init,
    /// once the storage plugin has published the sink.
    pub async fn attach_alert_sink(&self, sink: Arc<dyn cog_core::PersistentAlertSink>) {
        *self.alert_sink.write().await = Some(sink);
    }

    async fn alert_sink(&self) -> Option<Arc<dyn cog_core::PersistentAlertSink>> {
        self.alert_sink.read().await.clone()
    }

    pub async fn pattern_db(&self) -> Vec<PatternEntry> {
        self.pattern_db.read().await.clone()
    }

    /// Load patterns from the attached [`ObjectBackend`] (if any).
    /// On success the in-memory `pattern_db` is replaced with the persisted
    /// snapshot.  On failure a warning is logged and the current memory state
    /// is left untouched (zero-shot start).
    /// When a [`VectorBackend`] is configured, all patterns that carry an
    /// embedding are upserted into the vector collection after loading.
    pub async fn load_patterns(&self) {
        let Some(ref backend) = self.object_backend else {
            return;
        };
        match backend.get(&self.pattern_db_key).await {
            Ok(Some(data)) => match serde_json::from_slice::<Vec<PatternEntry>>(&data) {
                Ok(entries) => {
                    tracing::info!(
                        "Loaded {} patterns from object backend (key: {})",
                        entries.len(),
                        self.pattern_db_key
                    );
                    *self.pattern_db.write().await = entries;
                }
                Err(e) => {
                    tracing::warn!(
                        "Failed to deserialize pattern db from object backend: {}",
                        e
                    );
                }
            },
            Ok(None) => {
                tracing::info!(
                    "No persisted pattern db found at key '{}'; starting zero-shot.",
                    self.pattern_db_key
                );
            }
            Err(e) => {
                tracing::warn!("Failed to load pattern db from object backend: {}", e);
            }
        }

        // Sync loaded patterns to vector backend (best-effort).
        if self.vector_backend.is_some() {
            self.sync_all_patterns_to_vector_backend().await;
        }
    }

    /// Upsert a single pattern into the vector backend.
    /// The point id is derived from the pattern's `goal_summary` (blake3 hash)
    /// so that re-upserts are idempotent.  If the pattern has no embedding
    /// the operation is skipped — a zero-vector would be meaningless for
    /// cosine search.
    async fn sync_pattern_to_vector_backend(&self, entry: &PatternEntry) {
        let Some(ref vb) = self.vector_backend else {
            return;
        };
        let Some(ref embed) = entry.pattern.goal_embedding else {
            return;
        };
        if embed.is_empty() {
            return;
        }

        let _point_id = blake3::hash(entry.pattern.goal_summary.as_bytes())
            .to_hex()
            .to_string();
        let metadata = serde_json::json!({
            "goal_summary": entry.pattern.goal_summary,
            "success_score": entry.pattern.success_score,
        });

        // Ensure collection exists (idempotent).
        let _ = vb
            .create_collection(&self.vector_collection, embed.len())
            .await;

        if let Err(e) = vb
            .insert(&self.vector_collection, vec![embed.clone()], vec![metadata])
            .await
        {
            tracing::warn!(
                "Failed to upsert pattern '{}' to vector backend: {}",
                entry.pattern.goal_summary,
                e
            );
        }
    }

    /// Bulk-sync all in-memory patterns that have embeddings to the vector
    /// backend.  Called after `load_patterns` and before `save_patterns`.
    async fn sync_all_patterns_to_vector_backend(&self) {
        let Some(ref vb) = self.vector_backend else {
            return;
        };

        let mut vectors = Vec::new();
        let mut metadata = Vec::new();
        let mut ids = Vec::new();

        let db = self.pattern_db.read().await;
        for entry in db.iter() {
            if let Some(ref embed) = entry.pattern.goal_embedding {
                if !embed.is_empty() {
                    vectors.push(embed.clone());
                    metadata.push(serde_json::json!({
                        "goal_summary": entry.pattern.goal_summary,
                        "success_score": entry.pattern.success_score,
                    }));
                    ids.push(
                        blake3::hash(entry.pattern.goal_summary.as_bytes())
                            .to_hex()
                            .to_string(),
                    );
                }
            }
        }

        drop(db);
        if vectors.is_empty() {
            return;
        }

        // Ensure collection exists.
        if let Some(first) = vectors.first() {
            let _ = vb
                .create_collection(&self.vector_collection, first.len())
                .await;
        }

        // Qdrant insert returns new ids; we ignore them because we use
        // deterministic ids via goal_summary hash.
        if let Err(e) = vb.insert(&self.vector_collection, vectors, metadata).await {
            tracing::warn!(
                "Failed to bulk-sync {} patterns to vector backend: {}",
                ids.len(),
                e
            );
        } else {
            tracing::info!(
                "Synced {} patterns to vector collection '{}'",
                ids.len(),
                self.vector_collection
            );
        }
    }

    /// Save the current in-memory pattern DB to the attached [`ObjectBackend`].
    /// Failures are logged but do not propagate — persistence is best-effort.
    pub async fn save_patterns(&self) {
        let Some(ref backend) = self.object_backend else {
            return;
        };
        let db = self.pattern_db.read().await;
        match serde_json::to_vec(&*db) {
            Ok(data) => {
                let len = db.len();
                drop(db);
                if let Err(e) = backend.put(&self.pattern_db_key, &data).await {
                    tracing::warn!("Failed to save pattern db to object backend: {}", e);
                } else {
                    tracing::debug!(
                        "Saved {} patterns to object backend (key: {})",
                        len,
                        self.pattern_db_key
                    );
                }
            }
            Err(e) => {
                tracing::warn!("Failed to serialize pattern db: {}", e);
            }
        }
    }

    /// Inject seed patterns from an external JSON file.
    /// The file must contain a JSON array of [`DecompositionPattern`] objects.
    /// Patterns are appended to the current in-memory DB (deduplication is left
    /// to the normal `enhance_pattern_db` flow).
    /// Returns the number of patterns injected, or an error if the file could
    /// not be read or parsed.
    pub async fn inject_patterns_from_file(&self, path: &std::path::Path) -> SFResult<usize> {
        let data = tokio::fs::read(path)
            .await
            .map_err(|e| SFError::Validation(format!("failed to read pattern file: {e}")))?;
        let patterns: Vec<DecompositionPattern> = serde_json::from_slice(&data)
            .map_err(|e| SFError::Validation(format!("invalid pattern file JSON: {e}")))?;
        let count = patterns.len();
        self.pattern_db
            .write()
            .await
            .extend(patterns.into_iter().map(PatternEntry::new));
        tracing::info!("Injected {} seed patterns from {}", count, path.display());
        self.save_patterns().await;
        Ok(count)
    }

    /// Convert an [`AtomicTask`] into a [`Task`] suitable for injection into
    /// [`DagExecutor`].
    ///
    /// The role ids the registry seeds are lower-case (`planner`,
    /// `generator`, …), while the built-in [`TaskType`] variants are spelled
    /// capitalized. Match case-insensitively so a role id binds to its built-in
    /// type instead of degrading to `Custom("planner")` — the two only look
    /// alike where the type is rendered back to a string, and the binding is
    /// lost everywhere a real `TaskType` is read. An id that names no role
    /// stays `Custom(<id>)`, which is what a generic executor type wants.
    ///
    /// The id is the planner's answer to "which kind of hand", picked out of
    /// the executor table it was handed in `task_input.executors`; this is where
    /// that answer becomes the `TaskType` the pipeline routes on. The four names
    /// below are the built-in kinds, and an id that matches none of them is not
    /// a lookup failure — `Custom(<id>)` is a hand the registry does not have to
    /// know about.
    /// 把一份分解的 id 收进承载它的那道目标的作用域里。
    ///
    /// 只改 id，以及每一个指着 id 的字段：父子关系、前后依赖、计划图上的边。它们
    /// 在作用域内外是同一张图，改一半就会让新 id 指着一条不存在的任务——那种计划
    /// 入图之后照样跑，只是谁也等不到谁。
    ///
    /// 分隔符用 `/`：任务 id 里已经出现 `:`（SOP 的 `release-checks:build`）与 `-`，
    /// 再拿它们做层级标记会与那些 id 自己的拼写撞上，而这一层只是作用域，不该被
    /// 读成名字的一部分之外的任何含义。
    fn scope_plan(plan: ActionPlan, scope: &str) -> ActionPlan {
        let scoped = |id: &str| format!("{scope}/{id}");
        let tasks = plan
            .tasks
            .into_iter()
            .map(|mut at| {
                at.id = scoped(&at.id);
                at.parent_id = at.parent_id.as_deref().map(scoped);
                at.blocked_by = at.blocked_by.iter().map(|dep| scoped(dep)).collect();
                at.blocks = at.blocks.iter().map(|next| scoped(next)).collect();
                at
            })
            .collect();
        let edges = plan
            .edges
            .iter()
            .map(|(from, to)| (scoped(from), scoped(to)))
            .collect();
        ActionPlan {
            tasks,
            edges,
            ..plan
        }
    }

    fn atomic_task_to_task(at: &AtomicTask) -> Task {
        let task_type = match at.skill_id.as_deref() {
            Some(id) if id.eq_ignore_ascii_case(cog_core::roles::PLANNER) => TaskType::Planner,
            Some(id) if id.eq_ignore_ascii_case(cog_core::roles::GENERATOR) => TaskType::Generator,
            Some(id) if id.eq_ignore_ascii_case(cog_core::roles::EVALUATOR) => TaskType::Evaluator,
            Some(id) if id.eq_ignore_ascii_case("reviewer") => TaskType::Reviewer,
            Some(other) => TaskType::Custom(other.to_string()),
            None => TaskType::Custom("unknown".to_string()),
        };
        let mut task = Task::new(at.id.clone(), task_type, at.input.clone());
        task.terminal = at.terminal.clone();
        task.now = at.now.clone();
        task.gap = at.gap.clone();
        task.blocked_by = at.blocked_by.clone();
        task.blocks = at.blocks.clone();
        // The planner's item cells are the only source of `terminal`; an
        // acceptance list is a fallback for packages that have no item yet,
        // never a second writer that can overwrite the terminal the planner
        // wrote. Acceptance stays on the package for WBS and display.
        if task.terminal.trim().is_empty() {
            task.terminal = at.acceptance.clone().join("\n");
        }
        task
    }

    /// 从分解给出的估算推出每条子任务的计划起止。
    ///
    /// 只用分解已经给过的两个数：`blocked_by`（谁等谁）与 `estimated_seconds`
    /// （干多久）。这里再估一次就会变成第二个估算器，两个估算器给出的预算迟早
    /// 对不上，而挣值整个建立在「计划就是这一个数」上。
    ///
    /// 一个任务从「它等的所有任务都结束」起算，没有一个依赖在这一批里就按此刻起算：
    /// 这一批之外的依赖要么已经结束（结束时刻不晚于此刻），要么根本没在图里，
    /// 两种情况下「此刻」都是不早于它结束的时间。
    ///
    /// 没有 token 估算的任务不落基线。0 不是「花不了什么」，是「没说花多少」，
    /// 写成 0 会让挣值把它算成免费；不落行则读面说它未排期，那才是实话。
    /// 有 token 估算但没有时长估算的落行，止期留空——时长未知不等于零时长。
    fn plan_baselines(
        workspace_id: &str,
        tasks: &[AtomicTask],
        baseline_rev: &str,
        now: DateTime<Utc>,
    ) -> Vec<cog_core::TaskPlan> {
        use std::collections::HashMap;

        let index: HashMap<&str, usize> = tasks
            .iter()
            .enumerate()
            .map(|(i, at)| (at.id.as_str(), i))
            .collect();
        // 每个下标的 (起, 止)，算过就存下来：一个被多个下游依赖的任务只该按
        // 自己的时长算一次；环按此刻断开——图本身会拒环，这条递推只求不死循环。
        let mut spans: Vec<Option<(DateTime<Utc>, DateTime<Utc>)>> = vec![None; tasks.len()];
        let mut on_stack: Vec<bool> = vec![false; tasks.len()];

        fn span_of(
            i: usize,
            tasks: &[AtomicTask],
            index: &HashMap<&str, usize>,
            spans: &mut Vec<Option<(DateTime<Utc>, DateTime<Utc>)>>,
            on_stack: &mut Vec<bool>,
            now: DateTime<Utc>,
        ) -> (DateTime<Utc>, DateTime<Utc>) {
            if let Some(span) = spans[i] {
                return span;
            }
            if on_stack[i] {
                return (now, now);
            }
            on_stack[i] = true;
            let mut start = now;
            for dep in &tasks[i].blocked_by {
                let dep_end = match index.get(dep.as_str()) {
                    Some(&j) => span_of(j, tasks, index, spans, on_stack, now).1,
                    None => now,
                };
                start = start.max(dep_end);
            }
            on_stack[i] = false;
            let end = start + chrono::Duration::seconds(tasks[i].estimated_seconds as i64);
            spans[i] = Some((start, end));
            (start, end)
        }

        let mut out = Vec::new();
        for i in 0..tasks.len() {
            let at = &tasks[i];
            if at.estimated_tokens == 0 {
                continue;
            }
            let (start, end) = span_of(i, tasks, &index, &mut spans, &mut on_stack, now);
            out.push(cog_core::TaskPlan {
                workspace_id: workspace_id.to_string(),
                task_id: at.id.clone(),
                planned_start: Some(start),
                planned_end: if at.estimated_seconds == 0 {
                    None
                } else {
                    Some(end)
                },
                budget_tokens: at.estimated_tokens,
                baseline_rev: baseline_rev.to_string(),
                updated_at: now,
            });
        }
        out
    }

    /// 这一行是不是一句话就说清了「跑什么、怎样算完」。
    ///
    /// 两个判据都读提交方自己写下的字段，不读目标文本、不做措辞判断：同一种行
    /// 换一套说法不该换一条路，而措辞是唯一会让它换路的东西。
    ///
    /// `task_kind` 是提交方给这个执行器起的名字。有它，说明这道活的种类是**被
    /// 声明过的**，不需要模型再从目标文本里猜一遍。
    ///
    /// `acceptance` 是提交方自己写的「怎样算完」。缺了它直通也跑不起来：派发器只
    /// 开工「说了怎样算完」的行，放行一条没有判据的行等于把它吊在原地，比分解更糟。
    fn states_its_own_work(task: &Task) -> bool {
        if task.is_chat_intent_batch() {
            // The batch carries a triage+planning request whose answers are the
            // sub-tasks it files; it cannot be injected as a single executable
            // row, or the planner's sub-tasks never reach the graph.
            return false;
        }
        task.is_executable
            && task.states_how_it_ends()
            && task
                .input
                .get(cog_core::INPUT_TASK_KIND)
                .and_then(|v| v.as_str())
                .is_some_and(|kind| !kind.trim().is_empty())
    }

    /// 一条行自己带着待办三格时，它的终态就是它的验收标准。
    ///
    /// 「按定义整段做、判据按 items 判」在入口上的落地：调用方或员工已经知道
    /// 拆法时，每件活自带 `terminal / now / gap`。没有这一格，行读起来像「只说
    /// 了要做什么」，会被送去再分解一遍，而分解出来的子任务拿不到这三格。
    fn fill_acceptance_from_task_cells(tasks: &mut [Task]) {
        for task in tasks {
            if task.states_how_it_ends() {
                continue;
            }
            let Some(terminal) = task
                .cells()
                .map(|item| item.terminal)
                .map(|terminal| terminal.trim().to_string())
                .filter(|terminal| !terminal.is_empty())
            else {
                continue;
            };
            task.terminal = terminal;
        }
    }

    /// 那一行的状态，读失败时说明读失败。
    ///
    /// 日志里的 `status: None` 有两种来源：图里没有这一行，和这一行读不出来。
    /// 读的人只有这一个字段可看，两种来源印成同一个值，这一面就在替一次没发生的
    /// 读作答。读走带报错的那条，失败连同原因一起印出来。
    async fn held_status(dag: &dyn cog_core::DagExecutor, task_id: &str) -> String {
        match dag.get_task_checked(task_id).await {
            Ok(Some(row)) => format!("{:?}", row.status),
            Ok(None) => "absent".to_string(),
            Err(e) => format!("unreadable: {e}"),
        }
    }

    /// 这一批新入图的占位，哪些在图里找不到挂上来的子任务。
    ///
    /// 读不到子任务时不判：父子关系只在这一读里，读不到与「没挂上」同形，而
    /// 按「没挂上」处理会把一条健康的行删除再改写 Failed——不可逆，孤儿收口
    /// 按停摆阈值再看一遍是代价小得多的那一支。读不到占位的那一行同样跳过。
    async fn stranded_placeholders(
        dag: &dyn cog_core::DagExecutor,
        event_id: &str,
        child_ids: &[String],
        placeholder_ids: &[String],
        queued: &[String],
    ) -> Vec<Task> {
        let mut parented: HashSet<String> = HashSet::new();
        for child_id in child_ids {
            match dag.get_task_checked(child_id).await {
                Ok(Some(child)) => {
                    if let Some(parent) = child.parent_task_id {
                        parented.insert(parent);
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    tracing::warn!(
                        event_id = %event_id,
                        task_id = %child_id,
                        error = %e,
                        "cannot read a child of this decomposition; no placeholder is judged stranded this pass"
                    );
                    return Vec::new();
                }
            }
        }
        let mut stranded: Vec<Task> = Vec::new();
        for pid in placeholder_ids.iter().filter(|pid| queued.contains(*pid)) {
            if parented.contains(pid) {
                continue;
            }
            match dag.get_task_checked(pid).await {
                Ok(Some(row)) => stranded.push(row),
                Ok(None) => {}
                Err(e) => tracing::warn!(
                    event_id = %event_id,
                    placeholder = %pid,
                    error = %e,
                    "cannot read a placeholder that may be stranded; it is left for the orphan reconciler"
                ),
            }
        }
        stranded
    }

    /// High-level entry point: process a goal with optional pre-existing tasks,
    /// in this order:
    ///
    /// 1. All self-evolution rows — the submission is the plan; into the
    ///    [`cog_core::DagExecutor`] as written.
    /// 2. Every executable row states its own work (`task_kind` + `acceptance`) —
    ///    the same fixed-program answer, zero tokens.
    /// 3. All rows carry `action_planner_meta.verified` — straight in.
    /// 4. Otherwise decompose via collaboration (`TaskExecutor`), which covers
    ///    both an empty submission and rows that only state an intent.
    ///
    /// 定批里的可执行任务原样直接注入；没有分解元任务，也不再补 goal 占位行。
    ///
    /// Returns the ids this call actually added to the DagExecutor; an id the
    /// graph already held is an idempotent no-op and is not among them.
    pub async fn process_goal_impl(
        &self,
        goal: &str,
        tasks: Vec<Task>,
        _skill_registry: &SkillRegistry,
    ) -> SFResult<Vec<String>> {
        // 行自己带着待办三格时，先把终态抄成验收标准：它说的是「这一类活是什么
        // ＋这条怎样算完」，正是「说清了自己要做什么」的形状，只是判据写在待办
        // 三格里。不先抄，这一行会被读成「只说了要做什么」而送去再分解一遍，
        // 分解出来的子任务又拿不到这三格。
        let mut tasks = tasks;
        Self::fill_acceptance_from_task_cells(&mut tasks);
        let mut batch: Vec<Task> = tasks.into_iter().filter(|t| t.is_executable).collect();
        if batch.is_empty() {
            return Err(SFError::Validation(
                "a submission must carry at least one executable task; there is no decomposition meta-task"
                    .into(),
            ));
        }
        let event_id = batch
            .first()
            .and_then(|t| t.event_id.clone())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let now = Utc::now();
        for task in &mut batch {
            task.event_id = Some(event_id.clone());
            if task.action_planner_meta.is_none() {
                task.action_planner_meta = Some(cog_core::ActionPlannerMeta {
                    verified: true,
                    version: None,
                    note: None,
                    source: Some(cog_core::ActionPlannerSource::UserProvided),
                    confidence: None,
                    timestamp: Some(now),
                });
            }
        }
        let requested: Vec<String> = batch.iter().map(|t| t.id.clone()).collect();
        let Some(dag) = self.dag_executor.as_deref() else {
            tracing::warn!("process_goal_impl called without DagExecutor; nothing scheduled");
            return Ok(Vec::new());
        };
        let queued = dag.add_tasks_batch(batch).await?;
        for held in requested.iter().filter(|id| !queued.contains(id)) {
            let status = Self::held_status(dag, held).await;
            tracing::warn!(
                task_id = %held,
                status = %status,
                "submitted task held by an existing task; nothing was queued"
            );
        }
        tracing::info!(
            goal = %goal,
            task_count = queued.len(),
            "batch injected directly; no decomposition"
        );
        return Ok(queued);
    }

    /// Drive a decomposition alert through the persistent alert port when
    /// one is attached; degrade to error logging otherwise so the condition
    /// stays visible even without the observability plugin.
    ///
    /// 判词要落的每一格都取自**同一行**：谁、哪一面、这一行原本要做成什么，
    /// 分开传就允许调用方把三样凑成一行在图上从没同时成立过的样子。
    async fn fire_decomposition_alert(
        &self,
        rule: &str,
        event_id: &str,
        row: Option<&Task>,
        attempts: u32,
        reason: &str,
    ) {
        let task_id = row.map(|t| t.id.as_str());
        let task_part = task_id.unwrap_or("-");
        let dedup_key = format!("{rule}:{event_id}:{task_part}");
        let message = format!(
            "goal {event_id} task {task_part}: {reason}; self-discovery will re-drive the work via a new intent"
        );
        let mut labels = serde_json::json!({
            "event_id": event_id,
            "parent_task_id": task_id,
            "attempts": attempts,
            "source": "action_planner",
            "task_goal": cog_core::bounded_task_goal(
                row.map(|t| &t.input),
                cog_core::ALERT_LABEL_VALUE_MAX_CHARS,
            ),
        });
        // 服务哪一面随行落进告警行。归属读数按行问「这一行带没带面、那个面有没有
        // 人」——没有这一格，一条分解判退就只能读成 `no_face`，谁也说不清该谁动，
        // 而判退恰恰是「这件事要有人接」的那一类。目标行没指定面时不写这一格：
        // 空字符串会被读成一个名叫「空」的面，那比缺席更糟。
        if let Some(face) = row
            .and_then(|t| t.face_id.as_deref())
            .map(str::trim)
            .filter(|f| !f.is_empty())
        {
            labels[cog_core::ALERT_FACE_LABEL] = serde_json::json!(face);
        }
        if let Some(sink) = self.alert_sink().await {
            let draft = cog_core::PersistentAlertDraft {
                rule: rule.to_string(),
                dedup_key: dedup_key.clone(),
                severity: cog_core::AlertSeverity::Warning.as_str().to_string(),
                message: message.clone(),
                labels,
            };
            if let Err(e) = sink.set_persistent_alert(true, &draft).await {
                tracing::error!(rule, dedup_key = %dedup_key, error = %e, "failed to persist decomposition alert");
            }
        } else {
            tracing::error!(rule, dedup_key = %dedup_key, labels = %labels, "{message} (no persistent alert sink attached)");
        }
    }

    /// 分解成功的那一刻，把这个目标名下还开着的判退行关掉。
    ///
    /// 告警是「这件事此刻坏着」的断言，不是日记。判退时写了一行，重分解成功说明它
    /// 已经不成立了——但没有任何一步会回头关它，于是这一行一直 firing，读到的人只会
    /// 看见「还在坏」。2026-11-02 实测：两行 `decomposition_wbs` 停在前一晚，目标那
    /// 时早已不在这条路上。
    ///
    /// 三条判退规则共用这一个出口：当时写的是哪一条不重要，成立与否由同一件事回答
    /// ——这个目标这一次分解成了。只碰这一族：同一个目标名下还有别的规则在跑（重试
    /// 耗尽、执行失败），那些条件与分解成不成无关，替它们答「不成立了」就是撒谎。
    async fn resolve_decomposition_alerts(&self, event_id: &str) {
        let Some(sink) = self.alert_sink().await else {
            return;
        };
        for rule in [
            cog_core::ALERT_RULE_DECOMPOSITION_EMPTY,
            cog_core::ALERT_RULE_DECOMPOSITION_SINK_COUNT,
            cog_core::ALERT_RULE_DECOMPOSITION_WBS,
            cog_core::ALERT_RULE_DECOMPOSITION_ORPHANED,
        ] {
            // dedup_key 是 `{rule}:{event_id}:{task_id}`，三段都按原样拼出来再比前缀：
            // 只比 `event_id` 会连别的规则的行一起关掉，只比规则会把别的目标关掉。
            let ours = format!("{rule}:{event_id}:");
            for row in sink.list_active_persistent_alerts(rule, 200).await {
                if !row.dedup_key.starts_with(&ours) {
                    continue;
                }
                let draft = cog_core::PersistentAlertDraft {
                    rule: row.rule,
                    dedup_key: row.dedup_key,
                    severity: row.severity,
                    message: row.message,
                    labels: row.labels,
                };
                if let Err(e) = sink.set_persistent_alert(false, &draft).await {
                    tracing::warn!(
                        event_id,
                        dedup_key = %draft.dedup_key,
                        error = %e,
                        "failed to resolve a decomposition alert after a successful plan"
                    );
                }
            }
        }
    }

    /// 这份提交判退：把判词写进一条持久告警，原始行做成 Failed 的非可执行占位。
    ///
    /// 这是分解失败的**唯一**出口——「一点也没产出」与「产出里没有唯一的收口任务」都要
    /// 落同样的东西，分成两份写就是两份判据，迟早只改其中一份。判退不是猜一条顶上：
    /// 原始行判 Failed 会让读者（含轮询的调用方）看到失败本身，而不是一个永远 Pending 的
    /// 占位。
    ///
    /// 没有 DagExecutor 时判词只有日志与告警能落，返回空表而不是谎报已记录的行 id。
    async fn fail_submission(
        &self,
        rule: &str,
        event_id: &str,
        attempts: u32,
        tasks: Vec<Task>,
        reason: String,
    ) -> SFResult<Vec<String>> {
        tracing::error!(rule = %rule, event_id = %event_id, "{reason}");
        self.fire_decomposition_alert(rule, event_id, tasks.first(), attempts, &reason)
            .await;
        let Some(ref dag) = self.dag_executor else {
            // No DagExecutor: the verdict was logged and alerted but recorded
            // nowhere, so there is no id to report as recorded.
            return Ok(Vec::new());
        };
        let now = Utc::now();
        let mut failed_ids = Vec::new();
        let mut failed_rows = Vec::with_capacity(tasks.len());
        for mut original in tasks {
            original.event_id = Some(event_id.to_string());
            original.is_executable = false;
            original.status = cog_core::TaskStatus::Failed;
            original.error = Some(reason.clone());
            original.updated_at = now;
            failed_ids.push(original.id.clone());
            failed_rows.push(original);
        }
        // Batch injection is idempotent: redelivery after a partial
        // write skips rows that already landed instead of erroring.
        let queued = dag.add_tasks_batch(failed_rows).await?;
        for held in failed_ids.iter().filter(|id| !queued.contains(id)) {
            let status = Self::held_status(dag.as_ref(), held).await;
            tracing::warn!(
                task_id = %held,
                status = %status,
                "failed-outcome row held by an existing task; the verdict was not recorded"
            );
        }
        Ok(queued)
    }

    /// Retrieve top-k patterns from the pattern DB using semantic similarity.
    /// Similarity is computed as a weighted combination of:
    /// 1. **Embedding cosine similarity** (primary) when an [`EmbeddingProvider`]
    ///    is configured or a precomputed `goal_embedding` is supplied.
    /// 2. **Token-level Jaccard similarity** (fallback) when no embedding is
    ///    available.
    /// 3. **Historical success score** of the pattern, accounting for 30% of
    ///    the score. This biases retrieval toward patterns that have produced
    ///    successful outcomes in past runs.
    ///
    /// Patterns are returned sorted by similarity descending. Only patterns
    ///
    /// with non-zero similarity are returned; if every pattern is unrelated
    ///
    /// the function falls back to the most recent entries.
    pub async fn retrieve_patterns(&self, goal: &str, top_k: usize) -> Vec<PatternEntry> {
        let db = self.pattern_db.read().await;
        if db.is_empty() || top_k == 0 {
            return Vec::new();
        }
        drop(db);
        // If an embedder is available, compute the goal embedding on-the-fly.
        let goal_embedding = match self.embedder.as_ref() {
            Some(emb) => match emb.embed(vec![goal.to_string()]).await {
                Ok(mut v) if !v.is_empty() && !v[0].is_empty() => Some(v.remove(0)),
                Ok(_) | Err(_) => None,
            },
            None => None,
        };
        self.retrieve_patterns_with_embedding(goal, goal_embedding.as_deref(), top_k)
            .await
    }

    /// Variant of [`Self::retrieve_patterns`] that accepts a precomputed
    /// embedding for the goal. When provided, embedding cosine similarity is
    /// the primary semantic signal (90%); Jaccard token similarity is used as
    /// a lightweight fallback (10%) only when the pattern lacks an embedding.
    pub async fn retrieve_patterns_with_embedding(
        &self,
        goal: &str,
        goal_embedding: Option<&[f32]>,
        top_k: usize,
    ) -> Vec<PatternEntry> {
        let db = self.pattern_db.read().await;
        if db.is_empty() || top_k == 0 {
            return Vec::new();
        }
        let goal_tokens = tokenize(goal);

        let mut scored: Vec<(f64, f64, usize, PatternEntry)> = db
            .iter()
            .enumerate()
            .map(|(i, entry)| {
                let pattern_tokens = tokenize(&entry.pattern.goal_summary);
                let token_sim = jaccard_similarity(&goal_tokens, &pattern_tokens);

                // Embedding is the primary signal; Jaccard is a fallback.
                let embed_sim = match (goal_embedding, entry.pattern.goal_embedding.as_deref()) {
                    (Some(g), Some(p)) if !g.is_empty() && !p.is_empty() => {
                        Some(cosine_similarity(g, p))
                    }
                    _ => None,
                };

                let semantic = match embed_sim {
                    Some(e) => 0.9 * e + 0.1 * token_sim,
                    None => token_sim,
                };
                let success = entry.pattern.success_score.clamp(0.0, 1.0) as f64;
                let score = semantic * 0.7 + success * 0.3;
                (score, semantic, i, entry.clone())
            })
            .collect();

        // Sort by score desc; ties broken by recency (most recent last_used wins).
        scored.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.3.last_used.cmp(&a.3.last_used))
        });

        // If *all* scored entries have zero semantic similarity (no token/embedding
        // overlap with anything), fall back to chronological recency.
        let any_semantic_match = scored.iter().any(|s| s.1 > 0.0);
        if !any_semantic_match {
            return db.iter().rev().take(top_k).cloned().collect();
        }

        scored
            .into_iter()
            .filter(|(score, _, _, _)| *score > 0.0)
            .take(top_k)
            .map(|(_, _, _, entry)| entry)
            .collect()
    }

    /// Hybrid retrieval: vector backend recall + in-memory re-ranking.
    /// When a [`VectorBackend`] is configured and `goal_embedding` is provided,
    /// the vector store is queried for the top-`2*k` most similar vectors.
    /// The returned metadata (`goal_summary`) is used to look up the full
    /// [`PatternEntry`] in memory, and the final ranking blends the vector
    /// cosine score with the pattern's historical `success_score`.
    /// If the vector backend is unavailable, the embedding is missing, or the
    /// vector search returns no mappable results, the call transparently falls
    /// back to [`Self::retrieve_patterns_with_embedding`].
    pub async fn retrieve_patterns_hybrid(
        &self,
        goal: &str,
        goal_embedding: Option<&[f32]>,
        top_k: usize,
    ) -> Vec<PatternEntry> {
        let db = self.pattern_db.read().await;
        if db.is_empty() || top_k == 0 {
            return Vec::new();
        }
        drop(db);

        // If no precomputed embedding is supplied but an embedder is available,
        // compute it on-the-fly so the vector path can be used.
        let computed_embedding = match (goal_embedding, self.embedder.as_ref()) {
            (None, Some(emb)) => match emb.embed(vec![goal.to_string()]).await {
                Ok(mut v) if !v.is_empty() && !v[0].is_empty() => Some(v.remove(0)),
                Ok(_) | Err(_) => None,
            },
            _ => None,
        };
        let goal_embedding = goal_embedding.or(computed_embedding.as_deref());

        if let (Some(ref vb), Some(embed)) = (&self.vector_backend, goal_embedding) {
            if !embed.is_empty() {
                match vb.search(&self.vector_collection, embed, top_k * 2).await {
                    Ok(results) => {
                        let db = self.pattern_db.read().await;
                        let mut scored: Vec<(f64, PatternEntry)> = Vec::new();
                        for vsr in results {
                            if let Some(gs) =
                                vsr.metadata.get("goal_summary").and_then(|v| v.as_str())
                            {
                                if let Some(entry) =
                                    db.iter().find(|e| e.pattern.goal_summary == gs)
                                {
                                    let semantic = vsr.score as f64;
                                    let success =
                                        entry.pattern.success_score.clamp(0.0, 1.0) as f64;
                                    let score = semantic * 0.7 + success * 0.3;
                                    scored.push((score, entry.clone()));
                                }
                            }
                        }
                        drop(db);
                        scored.sort_by(|a, b| {
                            b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal)
                        });
                        scored.truncate(top_k);
                        if !scored.is_empty() {
                            return scored.into_iter().map(|(_, e)| e).collect();
                        }
                    }
                    Err(e) => {
                        tracing::warn!(
                            "Vector backend search failed: {}, falling back to memory",
                            e
                        );
                    }
                }
            }
        }

        self.retrieve_patterns_with_embedding(goal, goal_embedding, top_k)
            .await
    }

    fn validate_task_ids(&self, tasks: &[AtomicTask]) -> SFResult<()> {
        let ids: std::collections::HashSet<String> = tasks.iter().map(|t| t.id.clone()).collect();
        if ids.len() != tasks.len() {
            return Err(SFError::Validation("duplicate task ids detected".into()));
        }
        for task in tasks {
            for dep in &task.blocked_by {
                if !ids.contains(dep) {
                    return Err(SFError::Validation(format!(
                        "task '{}' references unknown dependency '{}'",
                        task.id, dep
                    )));
                }
            }
        }
        Ok(())
    }

    /// 这份分解里承载答案的任务 id：没有任何一条别的任务把「等它」写进 `blocked_by`
    /// 的那些。
    ///
    /// 判据取的是执行器真正据以定序的那个字段。`validate_dag` 判的出口是另一张图
    /// （计划图的 edges）上的结点，那张图运行时没人读——照它写会点到一张没人执行的
    /// 图上的结点，而且看不出错。
    ///
    /// 只看这一次分解给出的任务：全体任务里按「谁没有下游」重算，会把别的目标的行、
    /// 单独提交的行一起算成汇点。
    fn sinks_of(tasks: &[AtomicTask]) -> Vec<String> {
        let waited_on: std::collections::HashSet<&str> = tasks
            .iter()
            .flat_map(|t| t.blocked_by.iter().map(String::as_str))
            .collect();
        tasks
            .iter()
            .map(|t| t.id.as_str())
            .filter(|id| !waited_on.contains(id))
            .map(str::to_string)
            .collect()
    }

    /// 占位行的终态什么时候能写下：同一 parent 的子任务全部走到终态那一刻。
    ///
    /// 占位行自己不执行，谁也不会按它跑出一个结果来，所以它的终态只能从子任务那边
    /// 推出来。认领关系只看声明：子任务是 `parent_task_id` 指向本行的那几条——分解
    /// 一次性写下这个指针，读面据此才有一棵树；按「谁等着谁」全局重算会把这个指针
    /// 要替掉的那种算法请回来，别的目标的行、单独提交的行都会被算成本行的子任务。
    ///
    /// 三件不写的情形，各有各的理由：本行已落终态（写下的判词不被覆盖，级联取消正是
    /// 从这条走的）；`rows` 里没有一条认领本行（没有子任务的占位行归孤儿对账器，这里
    /// 不下结论）；还有子任务没走完（占位行跟着等）。
    ///
    /// 全走完时，只有全部 `Completed` 才算答案交出来了。一条 `Failed` 或 `Cancelled`
    /// 就是 `Failed`：被取消的子任务同样没有交出答案，不因为没人失败就把目标记成成功。
    pub fn goal_outcome_after_child(parent: &Task, rows: &[Task]) -> Option<TaskStatus> {
        if parent.status.is_terminal() {
            return None;
        }
        let mut any_child = false;
        let mut all_completed = true;
        for row in rows
            .iter()
            .filter(|row| row.id != parent.id)
            .filter(|row| row.parent_task_id.as_deref() == Some(parent.id.as_str()))
        {
            any_child = true;
            if !row.status.is_terminal() {
                return None;
            }
            all_completed &= row.status == TaskStatus::Completed;
        }
        if !any_child {
            return None;
        }
        Some(if all_completed {
            TaskStatus::Completed
        } else {
            TaskStatus::Failed
        })
    }

    /// Append a new pattern to the DB and apply expiration/eviction.
    /// Async because real-world implementations may persist the pattern to a
    /// vector store, embedding service, or external DB. The current in-memory
    /// implementation is sync at heart but uses an `async fn` so callers can
    /// yield between mutations and to keep the API stable for future backends.
    /// On insertion the new pattern starts with `runs = 0`, `successes = 0`
    /// and a default `success_score` of `1.0` (optimistic). Real outcomes
    /// must be reported via [`Self::record_outcome`] to refine this score.
    async fn enhance_pattern_db(&self, goal: &str, tasks: &[AtomicTask], _skills: &[&Skill]) {
        // If the goal already corresponds to a known pattern (high similarity),
        // just refresh `last_used` rather than inserting a duplicate.
        let mut update_idx: Option<usize> = None;

        // Primary path: embedding cosine similarity (BGE-M3).
        let db = self.pattern_db.read().await;
        if let Some(ref emb) = self.embedder {
            let texts: Vec<String> = std::iter::once(goal.to_string())
                .chain(db.iter().map(|e| e.pattern.goal_summary.clone()))
                .collect();
            if let Ok(vectors) = emb.embed(texts).await {
                if let Some(goal_vec) = vectors.first() {
                    let mut best_sim = 0.0_f64;
                    for (i, entry_vec) in vectors.iter().skip(1).enumerate() {
                        let sim = cosine_similarity(goal_vec, entry_vec);
                        if sim > best_sim {
                            best_sim = sim;
                            // Embedding cosine threshold is lower than Jaccard
                            // because cosine on BGE-M3 is a stricter metric.
                            if sim >= 0.75 {
                                update_idx = Some(i);
                                break;
                            }
                        }
                    }
                }
            }
        }

        // Fallback: token-level Jaccard.
        if update_idx.is_none() {
            let goal_tokens = tokenize(goal);
            for (i, entry) in db.iter().enumerate() {
                let entry_tokens = tokenize(&entry.pattern.goal_summary);
                let sim = jaccard_similarity(&goal_tokens, &entry_tokens);
                if sim >= 0.85 {
                    update_idx = Some(i);
                    break;
                }
            }
        }
        drop(db);

        if let Some(idx) = update_idx {
            let entry_clone = {
                let mut db = self.pattern_db.write().await;
                db[idx].last_used = Utc::now();
                // Refresh the decomposition tree with the most recent decomposition,
                // since downstream fields (like skill_set) may have evolved.
                db[idx].pattern.decomposition_tree =
                    serde_json::to_value(tasks).unwrap_or(serde_json::Value::Array(vec![]));
                db[idx].pattern.skill_set =
                    tasks.iter().filter_map(|t| t.skill_id.clone()).collect();
                db[idx].clone()
            };
            // Re-sync to vector backend so metadata (e.g. skill_set) stays fresh.
            self.sync_pattern_to_vector_backend(&entry_clone).await;
            self.save_patterns().await;
            return;
        }

        let pattern = DecompositionPattern {
            goal_summary: goal.to_string(),
            goal_embedding: None,
            decomposition_tree: serde_json::to_value(tasks)
                .unwrap_or(serde_json::Value::Array(vec![])),
            skill_set: tasks.iter().filter_map(|t| t.skill_id.clone()).collect(),
            success_score: 1.0,
        };
        let entry = PatternEntry::new(pattern);
        self.sync_pattern_to_vector_backend(&entry).await;
        {
            let mut db = self.pattern_db.write().await;
            db.push(entry);
        }

        self.evict_expired_patterns().await;
        self.save_patterns().await;
    }

    /// Update outcome statistics for the pattern most similar to `goal`.
    /// `success` should be `true` when the action plan executed successfully
    /// (e.g. all atomic tasks completed with no errors), `false` otherwise.
    /// The matching pattern's `success_score` is recomputed as the running
    /// `successes / runs` ratio.
    /// Returns `Some(index)` of the updated pattern, or `None` if the DB is
    /// empty or no pattern was within the minimum similarity threshold.
    pub async fn record_outcome(&self, goal: &str, success: bool) -> Option<usize> {
        let db = self.pattern_db.read().await;
        if db.is_empty() {
            return None;
        }

        // Primary path: embedding cosine similarity (BGE-M3).
        let mut best: Option<(f64, usize)> = None;
        if let Some(ref emb) = self.embedder {
            let texts: Vec<String> = std::iter::once(goal.to_string())
                .chain(db.iter().map(|e| e.pattern.goal_summary.clone()))
                .collect();
            if let Ok(vectors) = emb.embed(texts).await {
                if let Some(goal_vec) = vectors.first() {
                    for (i, entry_vec) in vectors.iter().skip(1).enumerate() {
                        let sim = cosine_similarity(goal_vec, entry_vec);
                        match best {
                            Some((b_sim, _)) if sim <= b_sim => continue,
                            _ => best = Some((sim, i)),
                        }
                    }
                }
            }
        }

        // Fallback: token-level Jaccard.
        if best.is_none() {
            let goal_tokens = tokenize(goal);
            for (i, entry) in db.iter().enumerate() {
                let p_tokens = tokenize(&entry.pattern.goal_summary);
                let sim = jaccard_similarity(&goal_tokens, &p_tokens);
                match best {
                    Some((b_sim, _)) if sim <= b_sim => continue,
                    _ => best = Some((sim, i)),
                }
            }
        }
        drop(db);

        // Require a minimum similarity to avoid attributing outcomes to
        // unrelated patterns. The threshold is intentionally low (0.1) so a
        // few shared content words are enough.
        let (sim, idx) = best?;
        if sim < 0.1 {
            return None;
        }

        let entry_clone = {
            let mut db = self.pattern_db.write().await;
            let entry = &mut db[idx];
            entry.runs = entry.runs.saturating_add(1);
            if success {
                entry.successes = entry.successes.saturating_add(1);
            }
            entry.last_used = Utc::now();
            if entry.runs > 0 {
                entry.pattern.success_score = entry.successes as f32 / entry.runs as f32;
            }
            entry.clone()
        };
        // Re-sync updated score to vector backend metadata (best-effort).
        self.sync_pattern_to_vector_backend(&entry_clone).await;
        self.save_patterns().await;
        Some(idx)
    }

    /// Evict pattern entries that exceed [`Self::max_pattern_age_days`] or
    /// drive the DB above [`Self::max_pattern_db_size`].
    /// Eviction order:
    ///   1. Drop entries older than the max age.
    ///   2. If still over capacity, sort by `(success_score desc, last_used desc)`
    ///      and truncate to capacity.
    async fn evict_expired_patterns(&self) {
        let mut db = self.pattern_db.write().await;
        let now = Utc::now();
        let max_age = chrono::Duration::days(self.max_pattern_age_days);
        db.retain(|entry| now.signed_duration_since(entry.created_at) < max_age);

        if db.len() > self.max_pattern_db_size {
            db.sort_by(|a, b| {
                b.pattern
                    .success_score
                    .partial_cmp(&a.pattern.success_score)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| b.last_used.cmp(&a.last_used))
            });
            db.truncate(self.max_pattern_db_size);
        }
    }
}

// ---------------------------------------------------------------------------
// Similarity helpers
// ---------------------------------------------------------------------------

/// Lowercase, strip punctuation, and drop very short / common words.
fn tokenize(text: &str) -> HashSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter_map(|word| {
            let lower = word.trim().to_ascii_lowercase();
            if lower.len() <= 2 || is_stop_word(&lower) {
                None
            } else {
                Some(lower)
            }
        })
        .collect()
}

fn is_stop_word(w: &str) -> bool {
    matches!(
        w,
        "the"
            | "and"
            | "for"
            | "with"
            | "from"
            | "into"
            | "that"
            | "this"
            | "these"
            | "those"
            | "have"
            | "has"
            | "had"
            | "are"
            | "was"
            | "were"
            | "you"
            | "our"
            | "their"
            | "his"
            | "her"
    )
}

/// Jaccard similarity = |A ∩ B| / |A ∪ B| over token sets.
fn jaccard_similarity(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 0.0;
    }
    let intersection = a.intersection(b).count();
    let union = a.union(b).count();
    if union == 0 {
        0.0
    } else {
        intersection as f64 / union as f64
    }
}

/// Cosine similarity over two equally-sized embedding vectors.
/// Returns 0.0 if either side is empty or length-mismatched.
fn cosine_similarity(a: &[f32], b: &[f32]) -> f64 {
    if a.is_empty() || b.is_empty() || a.len() != b.len() {
        return 0.0;
    }
    let mut dot = 0.0_f64;
    let mut na = 0.0_f64;
    let mut nb = 0.0_f64;
    for (x, y) in a.iter().zip(b.iter()) {
        let xf = *x as f64;
        let yf = *y as f64;
        dot += xf * yf;
        na += xf * xf;
        nb += yf * yf;
    }
    if na == 0.0 || nb == 0.0 {
        0.0
    } else {
        (dot / (na.sqrt() * nb.sqrt())).clamp(-1.0, 1.0)
    }
}

impl ActionPlanOrchestrator {
    /// Parse a JSON string containing an array of `AtomicTask` objects under
    /// the `"tasks"` key.
    pub fn parse_tasks_from_json(&self, json: &str) -> SFResult<Vec<AtomicTask>> {
        let wrapper: serde_json::Value =
            serde_json::from_str(json).map_err(SFError::Serialization)?;
        let tasks_arr = wrapper
            .get("tasks")
            .and_then(|v| v.as_array())
            .ok_or_else(|| SFError::Validation("Missing 'tasks' array".into()))?;
        tasks_arr
            .iter()
            .map(|v| {
                serde_json::from_value::<AtomicTask>(v.clone()).map_err(SFError::Serialization)
            })
            .collect()
    }
}

#[async_trait::async_trait]
impl cog_core::ActionPlanner for ActionPlanOrchestrator {
    async fn process_goal(
        &self,
        goal: &str,
        tasks: Vec<cog_core::Task>,
        skill_registry: &cog_core::SkillRegistry,
    ) -> cog_core::SFResult<Vec<String>> {
        self.process_goal_impl(goal, tasks, skill_registry).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cog_core::{TaskResult, TaskResultMetadata};

    fn hint_task(id: &str) -> Task {
        Task::new(id, TaskType::Custom("fix".into()), serde_json::json!({}))
    }

    /// 一道目标分解出的子任务在图上叫什么：承载它的那一行给出作用域。
    ///
    /// 分解只保证 id 在自己这一份计划里唯一，图要的是全局唯一，所以入图时 id 被
    /// 收进目标行的作用域里。测试照着写，才是在读图上真有的那个 id。
    fn scoped(goal_row: &str, id: &str) -> String {
        format!("{goal_row}/{id}")
    }

    /// Mock [`TaskExecutor`] that returns a fixed list of [`AtomicTask`]s.
    struct MockTaskExecutor {
        atomic_tasks: Vec<AtomicTask>,
    }

    #[async_trait::async_trait]
    impl TaskExecutor for MockTaskExecutor {
        fn supports(&self, _task_type: &TaskType) -> bool {
            true
        }

        async fn execute(&self, _task: &Task) -> SFResult<TaskResult> {
            Ok(TaskResult {
                success: true,
                output: serde_json::json!({ "atomic_tasks": self.atomic_tasks }),
                metadata: TaskResultMetadata::new("mock").with_score(0.85),
            })
        }
    }

    fn make_mock_executor() -> Arc<dyn TaskExecutor> {
        let task = AtomicTask {
            id: "t1".into(),
            name: "Task 1".into(),
            skill_id: Some("s1".into()),
            description: None,
            estimated_tokens: 10_000,
            skill_gap: false,
            blocked_by: vec![],
            blocks: vec![],
            input: serde_json::json!({}),
            terminal: String::new(),
            now: String::new(),
            gap: String::new(),
            output_entities: vec![],
            estimated_seconds: 600,
            parent_id: None,
            // 工作包要带验收标准，分解门才会放行：这条夹具走的是同一条入图路径。
            acceptance: vec!["有产出".into()],
        };
        Arc::new(MockTaskExecutor {
            atomic_tasks: vec![task],
        })
    }

    /// Mock LLM provider that returns a queue of canned responses for
    /// collaboration-based decomposition tests.
    struct MockDecompositionProvider {
        responses: std::sync::Mutex<Vec<String>>,
    }

    impl MockDecompositionProvider {
        fn new(responses: Vec<String>) -> Self {
            Self {
                responses: std::sync::Mutex::new(responses),
            }
        }

        fn pop_response(&self) -> String {
            let mut guard = self.responses.lock().unwrap();
            if guard.is_empty() {
                // Default: passing evaluation so PGE pipeline completes.
                return r#"{"score":85,"passed":true,"feedback":"ok","criteria":[]}"#.into();
            }
            guard.remove(0)
        }
    }

    #[async_trait::async_trait]
    impl cog_core::LlmClient for MockDecompositionProvider {
        async fn chat(
            &self,
            _messages: &[cog_core::Message],
            _options: &cog_core::ChatOptions,
        ) -> cog_core::SFResult<cog_core::ChatResponse> {
            let text = self.pop_response();
            Ok(cog_core::ChatResponse {
                content: vec![cog_core::ContentBlock::text(text)],
                api: "mock".into(),
                provider: "mock".into(),
                model: "mock".into(),
                response_id: None,
                usage: cog_core::Usage::default(),
                stop_reason: cog_core::StopReason::Stop,
                error_message: None,
                upstream_failure: None,
                retry_after_secs: None,
                timestamp: chrono::Utc::now(),
            })
        }

        async fn chat_stream(
            &self,
            _messages: &[cog_core::Message],
            _options: &cog_core::ChatOptions,
        ) -> cog_core::SFResult<cog_core::AssistantMessageEventStream> {
            let text = self.pop_response();
            let content = vec![cog_core::ContentBlock::text(text.clone())];
            let response = cog_core::ChatResponse {
                content: content.clone(),
                api: "mock".into(),
                provider: "mock".into(),
                model: "mock".into(),
                response_id: None,
                usage: cog_core::Usage::default(),
                stop_reason: cog_core::StopReason::Stop,
                error_message: None,
                upstream_failure: None,
                retry_after_secs: None,
                timestamp: chrono::Utc::now(),
            };
            let (stream, mut producer) = cog_core::AssistantMessageEventStream::with_capacity(10);
            let _ = producer
                .push(cog_core::AssistantMessageEvent::Start {
                    timestamp: chrono::Utc::now(),
                })
                .await;
            let _ = producer
                .push(cog_core::AssistantMessageEvent::TextEnd {
                    content_index: 0,
                    content: text,
                    timestamp: chrono::Utc::now(),
                })
                .await;
            producer.end(response);
            Ok(stream)
        }

        async fn complete_stream(
            &self,
            _prompt: &str,
            _options: &cog_core::CompleteOptions,
        ) -> cog_core::SFResult<cog_core::AssistantMessageEventStream> {
            self.chat_stream(&[], &cog_core::ChatOptions::default())
                .await
        }

        async fn health_check(&self) -> bool {
            true
        }
    }

    #[tokio::test]
    async fn test_pattern_retrieval_semantic_similarity() {
        // Semantic retrieval should rank patterns whose token set overlaps with
        // the goal above unrelated patterns, regardless of insertion order.
        let patterns = vec![
            DecompositionPattern {
                goal_summary: "build a website".into(),
                goal_embedding: None,
                decomposition_tree: serde_json::Value::Null,
                skill_set: vec!["web-dev".into()],
                success_score: 1.0,
            },
            DecompositionPattern {
                goal_summary: "deploy kubernetes cluster".into(),
                goal_embedding: None,
                decomposition_tree: serde_json::Value::Null,
                skill_set: vec!["k8s".into()],
                success_score: 0.8,
            },
        ];
        let orchestrator = ActionPlanOrchestrator::new().with_patterns(patterns);

        // "build a nice website" shares "build" + "website" with the first
        // pattern, but nothing meaningful with the second → first pattern wins.
        let retrieved = orchestrator
            .retrieve_patterns("build a nice website", 1)
            .await;
        assert_eq!(retrieved.len(), 1);
        assert_eq!(retrieved[0].pattern.goal_summary, "build a website");

        // With top_k=2 we get both, semantically-related first.
        let retrieved2 = orchestrator
            .retrieve_patterns("build a nice website", 2)
            .await;
        assert_eq!(retrieved2.len(), 2);
        assert_eq!(retrieved2[0].pattern.goal_summary, "build a website");
        assert_eq!(
            retrieved2[1].pattern.goal_summary,
            "deploy kubernetes cluster"
        );
    }

    #[tokio::test]
    async fn test_pattern_retrieval_chronological_fallback_when_no_match() {
        // When no pattern shares any meaningful tokens with the goal,
        // retrieval falls back to chronological (most-recent first).
        let patterns = vec![
            DecompositionPattern {
                goal_summary: "build a website".into(),
                goal_embedding: None,
                decomposition_tree: serde_json::Value::Null,
                skill_set: vec!["web-dev".into()],
                success_score: 1.0,
            },
            DecompositionPattern {
                goal_summary: "deploy kubernetes cluster".into(),
                goal_embedding: None,
                decomposition_tree: serde_json::Value::Null,
                skill_set: vec!["k8s".into()],
                success_score: 0.8,
            },
        ];
        let orchestrator = ActionPlanOrchestrator::new().with_patterns(patterns);

        // "xyz unrelated topic" has no token overlap with either pattern.
        let retrieved = orchestrator
            .retrieve_patterns("xyz unrelated topic", 2)
            .await;
        assert_eq!(retrieved.len(), 2);
        // Falls back to most-recent first.
        assert_eq!(
            retrieved[0].pattern.goal_summary,
            "deploy kubernetes cluster"
        );
        assert_eq!(retrieved[1].pattern.goal_summary, "build a website");
    }

    #[tokio::test]
    async fn test_retrieve_patterns_with_embedding() {
        let patterns = vec![
            DecompositionPattern {
                goal_summary: "alpha bravo charlie".into(),
                goal_embedding: Some(vec![1.0, 0.0, 0.0]),
                decomposition_tree: serde_json::Value::Null,
                skill_set: vec![],
                success_score: 0.5,
            },
            DecompositionPattern {
                goal_summary: "delta echo foxtrot".into(),
                goal_embedding: Some(vec![0.0, 1.0, 0.0]),
                decomposition_tree: serde_json::Value::Null,
                skill_set: vec![],
                success_score: 0.5,
            },
        ];
        let orchestrator = ActionPlanOrchestrator::new().with_patterns(patterns);
        // No token overlap with either pattern, but embedding vector matches
        // the second pattern → embedding cosine pushes it to the top.
        let goal_embed = vec![0.0, 1.0, 0.0];
        let retrieved = orchestrator
            .retrieve_patterns_with_embedding("xyzzy plugh", Some(&goal_embed), 1)
            .await;
        assert_eq!(retrieved.len(), 1);
        assert_eq!(retrieved[0].pattern.goal_summary, "delta echo foxtrot");
    }

    #[tokio::test]
    async fn test_record_outcome_updates_success_score() {
        let patterns = vec![DecompositionPattern {
            goal_summary: "build a website".into(),
            goal_embedding: None,
            decomposition_tree: serde_json::Value::Null,
            skill_set: vec!["web-dev".into()],
            success_score: 1.0,
        }];
        let orchestrator = ActionPlanOrchestrator::new().with_patterns(patterns);

        // 1 success
        let idx1 = orchestrator
            .record_outcome("build website fast", true)
            .await;
        assert_eq!(idx1, Some(0));
        let db = orchestrator.pattern_db().await;
        assert_eq!(db[0].runs, 1);
        assert_eq!(db[0].successes, 1);
        assert!((db[0].pattern.success_score - 1.0).abs() < f32::EPSILON);
        drop(db);

        // 1 failure → success_score becomes 0.5
        let idx2 = orchestrator.record_outcome("website builder", false).await;
        assert_eq!(idx2, Some(0));
        let db = orchestrator.pattern_db().await;
        assert_eq!(db[0].runs, 2);
        assert_eq!(db[0].successes, 1);
        assert!((db[0].pattern.success_score - 0.5).abs() < f32::EPSILON);
    }

    #[tokio::test]
    async fn test_record_outcome_skips_when_no_match() {
        let patterns = vec![DecompositionPattern {
            goal_summary: "build a website".into(),
            goal_embedding: None,
            decomposition_tree: serde_json::Value::Null,
            skill_set: vec!["web-dev".into()],
            success_score: 1.0,
        }];
        let orchestrator = ActionPlanOrchestrator::new().with_patterns(patterns);
        // Unrelated goal — no matching pattern, no update.
        let result = orchestrator
            .record_outcome("xyzzy plugh frobnicate", true)
            .await;
        assert_eq!(result, None);
        let db = orchestrator.pattern_db().await;
        assert_eq!(db[0].runs, 0);
    }

    #[test]
    fn test_jaccard_similarity_basic() {
        let a: HashSet<String> = ["hello", "world"].iter().map(|s| s.to_string()).collect();
        let b: HashSet<String> = ["world", "rust"].iter().map(|s| s.to_string()).collect();
        let sim = jaccard_similarity(&a, &b);
        // intersection = 1, union = 3 → 0.333…
        assert!((sim - 1.0 / 3.0).abs() < 1e-9);
    }

    #[test]
    fn test_jaccard_similarity_identical() {
        let a: HashSet<String> = ["alpha", "bravo"].iter().map(|s| s.to_string()).collect();
        assert!((jaccard_similarity(&a, &a) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn test_jaccard_similarity_disjoint() {
        let a: HashSet<String> = ["one", "two"].iter().map(|s| s.to_string()).collect();
        let b: HashSet<String> = ["three", "four"].iter().map(|s| s.to_string()).collect();
        assert!(jaccard_similarity(&a, &b).abs() < 1e-9);
    }

    #[test]
    fn test_cosine_similarity_basic() {
        let a = vec![1.0, 0.0, 0.0];
        let b = vec![1.0, 0.0, 0.0];
        assert!((cosine_similarity(&a, &b) - 1.0).abs() < 1e-9);

        let c = vec![0.0, 1.0, 0.0];
        assert!(cosine_similarity(&a, &c).abs() < 1e-9);
    }

    #[test]
    fn test_cosine_similarity_mismatched_lengths() {
        let a = vec![1.0, 0.0];
        let b = vec![1.0, 0.0, 0.0];
        assert_eq!(cosine_similarity(&a, &b), 0.0);
    }

    #[test]
    fn test_tokenize_filters_stop_words() {
        let tokens = tokenize("Build a Nice Website with the Latest Tech");
        assert!(tokens.contains("build"));
        assert!(tokens.contains("nice"));
        assert!(tokens.contains("website"));
        assert!(tokens.contains("latest"));
        assert!(tokens.contains("tech"));
        // Stop words and short words excluded.
        assert!(!tokens.contains("the"));
        assert!(!tokens.contains("with"));
        assert!(!tokens.contains("a"));
    }

    /// Mock [`TaskExecutor`] 会留住它收到的那个 [`Task`]，供断言载荷形状用。
    struct CapturingTaskExecutor {
        seen: std::sync::Mutex<Option<Task>>,
        atomic_tasks: Vec<AtomicTask>,
    }

    #[async_trait::async_trait]
    impl TaskExecutor for CapturingTaskExecutor {
        fn supports(&self, _task_type: &TaskType) -> bool {
            true
        }

        async fn execute(&self, task: &Task) -> SFResult<TaskResult> {
            *self.seen.lock().unwrap() = Some(task.clone());
            Ok(TaskResult {
                success: true,
                output: serde_json::json!({ "atomic_tasks": self.atomic_tasks }),
                metadata: TaskResultMetadata::new("capturing").with_score(0.85),
            })
        }
    }

    fn atomic_task(id: &str) -> AtomicTask {
        AtomicTask {
            id: id.into(),
            name: format!("Task {id}"),
            skill_id: Some("s1".into()),
            description: None,
            estimated_tokens: 10_000,
            skill_gap: false,
            blocked_by: vec![],
            blocks: vec![],
            input: serde_json::json!({}),
            terminal: String::new(),
            now: String::new(),
            gap: String::new(),
            output_entities: vec![],
            estimated_seconds: 600,
            parent_id: None,
            // 叶子工作包带验收标准：分解门会拒没有判据的叶子，夹具按合规的造。
            acceptance: vec!["有产出".into()],
        }
    }

    fn atomic_task_with_skill(id: &str, skill_id: &str) -> AtomicTask {
        AtomicTask {
            skill_id: Some(skill_id.into()),
            ..atomic_task(id)
        }
    }

    /// The role skill ids the registry seeds are lower-case, so a plan that
    /// names them must land on the built-in `TaskType`. Before the mapping
    /// matched only capitalized names this fell through to `Custom("planner")`
    /// — indistinguishable in a rendered string, but not where the type is read
    /// as a type.
    #[test]
    fn a_lower_case_seeded_role_id_maps_onto_its_builtin_task_type() {
        let cases = [
            ("planner", TaskType::Planner),
            ("generator", TaskType::Generator),
            ("evaluator", TaskType::Evaluator),
            ("reviewer", TaskType::Reviewer),
            ("Planner", TaskType::Planner),
        ];
        for (skill_id, expected) in cases {
            let task =
                ActionPlanOrchestrator::atomic_task_to_task(&atomic_task_with_skill("t", skill_id));
            assert_eq!(task.task_type, expected, "skill_id {skill_id}");
        }
    }

    /// An id that names no role must keep its `Custom` binding: the planner is
    /// free to emit a generic executor type (a tool or capability name), and
    /// that is exactly the case the built-in enum cannot cover.
    #[test]
    fn a_non_role_skill_id_stays_a_custom_type() {
        let task =
            ActionPlanOrchestrator::atomic_task_to_task(&atomic_task_with_skill("t", "web_search"));
        assert_eq!(task.task_type, TaskType::Custom("web_search".into()));
    }

    /// The planner's terminal cell is the task's terminal; an acceptance list
    /// must not overwrite it on the way into the graph.
    #[test]
    fn the_planner_item_cells_survive_conversion_to_a_task() {
        let at = AtomicTask {
            terminal: "the tree holds the terminal".into(),
            now: "the tree does not hold it yet".into(),
            gap: "the change is missing".into(),
            acceptance: vec!["a checklist item that is not the terminal".into()],
            ..atomic_task("t")
        };
        let task = ActionPlanOrchestrator::atomic_task_to_task(&at);
        assert_eq!(task.terminal, "the tree holds the terminal");
        assert_eq!(task.now, "the tree does not hold it yet");
        assert_eq!(task.gap, "the change is missing");

        // Packages without an item still fall back to their acceptance text.
        let legacy = AtomicTask {
            acceptance: vec!["only acceptance".into()],
            ..atomic_task("legacy")
        };
        let converted = ActionPlanOrchestrator::atomic_task_to_task(&legacy);
        assert_eq!(converted.terminal, "only acceptance");
    }

    /// TaskExecutor that replies a scripted sequence of atomic-task lists,
    /// repeating the final entry once the queue is drained.
    struct ScriptedAtomicExecutor {
        replies: std::sync::Mutex<Vec<Vec<AtomicTask>>>,
    }

    #[async_trait::async_trait]
    impl TaskExecutor for ScriptedAtomicExecutor {
        fn supports(&self, _task_type: &TaskType) -> bool {
            true
        }

        async fn execute(&self, _task: &Task) -> SFResult<TaskResult> {
            let mut guard = self.replies.lock().unwrap();
            let atomic_tasks = if guard.len() > 1 {
                guard.remove(0)
            } else {
                guard.first().cloned().unwrap_or_default()
            };
            Ok(TaskResult {
                success: true,
                output: serde_json::json!({ "atomic_tasks": atomic_tasks }),
                metadata: TaskResultMetadata::new("mock").with_score(0.85),
            })
        }
    }

    /// 只记计划基线的最小 [`cog_core::StateBackend`]：这个测试要问的是「分解有没有
    /// 把预算写进基线」，其余方法一律返回空。
    #[derive(Default)]
    struct PlanRecorder {
        plans: std::sync::Mutex<Vec<cog_core::TaskPlan>>,
        fail_writes: bool,
        /// 这一类活跑完时最多用了多久（空表示后端还没量出样本）。
        kind_records: Vec<cog_core::TaskKindRecord>,
    }

    /// 只数「分解有没有真的发出这一次调用」的执行器。
    #[derive(Default)]
    struct CountingExecutor {
        calls: std::sync::atomic::AtomicUsize,
    }

    #[async_trait::async_trait]
    impl TaskExecutor for CountingExecutor {
        fn supports(&self, _task_type: &TaskType) -> bool {
            true
        }

        async fn execute(&self, _task: &Task) -> SFResult<TaskResult> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(TaskResult {
                success: true,
                output: serde_json::json!({ "atomic_tasks": [] }),
                metadata: TaskResultMetadata::new("counting").with_score(0.9),
            })
        }
    }

    /// 数次数、并回一份**非空**计划的执行器。
    ///
    /// [`CountingExecutor`] 回的是空列表，而空分解不进复用缓存（那是要重试的失败，
    /// 不是答案），所以问「同一个问题问了几遍」必须用一份能过结构门的计划。
    #[derive(Default)]
    struct CountingPlanExecutor {
        calls: std::sync::atomic::AtomicUsize,
    }

    #[async_trait::async_trait]
    impl TaskExecutor for CountingPlanExecutor {
        fn supports(&self, _task_type: &TaskType) -> bool {
            true
        }

        async fn execute(&self, _task: &Task) -> SFResult<TaskResult> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(TaskResult {
                success: true,
                output: serde_json::json!({ "atomic_tasks": vec![atomic_task("t1")] }),
                metadata: TaskResultMetadata::new("counting-plan").with_score(0.9),
            })
        }
    }

    struct FixedPoolStatus(Option<cog_core::LlmPoolStatus>);

    #[async_trait::async_trait]
    impl cog_core::LlmPoolStatusSource for FixedPoolStatus {
        async fn status(&self) -> Option<cog_core::LlmPoolStatus> {
            self.0.clone()
        }
    }

    /// 子任务读不到时不判占位是孤儿：父子关系只在这一读里，读不到与「没挂上」同形，
    /// 而按「没挂上」处理要把一条健康的行删掉再改写 Failed——不可逆。
    #[tokio::test]
    async fn a_placeholder_is_not_judged_stranded_when_a_child_cannot_be_read() {
        let inner = Arc::new(crate::DagExecutor::new("ws-unreadable-child".to_string()));
        let dag: Arc<dyn cog_core::DagExecutor> = inner.clone();

        let mut child = hint_task("goal/child-1");
        child.parent_task_id = Some("goal".to_string());
        dag.add_task(child).await.expect("the child lands");
        dag.add_task(hint_task("goal"))
            .await
            .expect("the placeholder lands");

        inner.fail_task_reads_of("goal/child-1");
        let stranded = ActionPlanOrchestrator::stranded_placeholders(
            &*dag,
            "goal",
            &["goal/child-1".to_string()],
            &["goal".to_string()],
            &["goal".to_string()],
        )
        .await;
        assert!(
            stranded.is_empty(),
            "a child nobody could read is not a childless placeholder"
        );
    }

    /// 读不到占位本身时同样跳过这一趟，并说出跳过的是哪一条。
    ///
    /// 这一支返回的仍然是空表，与「它确实挂上了子任务」同形，屏幕上那一行是唯一
    /// 能分开两者的地方。
    #[tokio::test]
    async fn a_placeholder_that_cannot_be_read_is_left_for_the_reconciler() {
        let warns = crate::test_support::warn_text();
        let inner = Arc::new(crate::DagExecutor::new(
            "ws-unreadable-placeholder".to_string(),
        ));
        let dag: Arc<dyn cog_core::DagExecutor> = inner.clone();
        dag.add_task(hint_task("goal"))
            .await
            .expect("the placeholder lands");

        inner.fail_task_reads_of("goal");
        let stranded = ActionPlanOrchestrator::stranded_placeholders(
            &*dag,
            "goal",
            &[],
            &["goal".to_string()],
            &["goal".to_string()],
        )
        .await;
        assert!(stranded.is_empty());
        assert!(
            warns.any("cannot read a placeholder that may be stranded"),
            "读不到要占屏幕一行；否则这一趟与「它挂了子任务」逐字同形"
        );
    }

    /// 入图时被同一 id 顶掉的那一行，日志里要说出「读不到」而不是 `None`。
    #[tokio::test]
    async fn a_held_row_whose_state_cannot_be_read_says_so_in_the_log() {
        let warns = crate::test_support::warn_text();
        let inner = Arc::new(crate::DagExecutor::new("ws-unreadable-held".to_string()));
        let dag: Arc<dyn cog_core::DagExecutor> = inner.clone();
        dag.add_task(hint_task("probe-1"))
            .await
            .expect("the held row lands");

        let executor = Arc::new(CountingPlanExecutor::default());
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(executor)
            .with_dag_executor(dag);
        let registry = SkillRegistry::new();

        let mut probe = hint_task("probe-1");
        probe.is_executable = true;
        probe.add_how_it_ends("探针跑完并带回一条可判的结局");
        probe.input["task_kind"] = serde_json::json!("capability_discovery");

        inner.fail_task_reads_of("probe-1");
        let ids = planner
            .process_goal_impl("run the probe as written", vec![probe], &registry)
            .await
            .expect("a held row is an idempotent no-op, not a refusal");
        assert!(
            ids.is_empty(),
            "nothing was queued: the id was already held"
        );
        assert!(
            warns.any("unreadable"),
            "the log line must say the row could not be read, not that no row exists"
        );
    }

    #[async_trait::async_trait]
    impl cog_core::StateBackend for PlanRecorder {
        async fn get_agent_state(&self, _agent_id: &str) -> SFResult<Option<cog_core::AgentState>> {
            Ok(None)
        }
        async fn set_agent_state(
            &self,
            _agent_id: &str,
            _state: &cog_core::AgentState,
        ) -> SFResult<()> {
            Ok(())
        }
        async fn cas_agent_state(
            &self,
            _agent_id: &str,
            _expected: &cog_core::AgentState,
            _new: &cog_core::AgentState,
        ) -> SFResult<bool> {
            Ok(true)
        }
        async fn save_task_plan(&self, plan: &cog_core::TaskPlan) -> SFResult<()> {
            if self.fail_writes {
                return Err(SFError::Database("plan store down".into()));
            }
            self.plans.lock().unwrap().push(plan.clone());
            Ok(())
        }
        async fn task_plans(&self, _workspace_id: &str) -> SFResult<Vec<cog_core::TaskPlan>> {
            Ok(self.plans.lock().unwrap().clone())
        }
        async fn task_kind_records(
            &self,
            _workspace_id: &str,
            _min_samples: u64,
        ) -> SFResult<Vec<cog_core::TaskKindRecord>> {
            Ok(self.kind_records.clone())
        }
        async fn get_checkpoint(
            &self,
            _task_id: &str,
        ) -> SFResult<Option<cog_core::TaskCheckpoint>> {
            Ok(None)
        }
        async fn save_checkpoint(&self, _c: &cog_core::TaskCheckpoint) -> SFResult<()> {
            Ok(())
        }
        async fn append_event(&self, _task_id: &str, _event: &cog_core::Event) -> SFResult<u64> {
            Ok(0)
        }
        async fn get_events(
            &self,
            _task_id: &str,
            _offset: u64,
            _limit: usize,
        ) -> SFResult<Vec<cog_core::Event>> {
            Ok(Vec::new())
        }
        async fn get_board(&self, _task_id: &str) -> SFResult<Option<cog_core::ContextBoard>> {
            Ok(None)
        }
        async fn set_board_field(
            &self,
            _task_id: &str,
            _field: &str,
            _value: &str,
        ) -> SFResult<()> {
            Ok(())
        }
        async fn delete_checkpoint(&self, _task_id: &str) -> SFResult<()> {
            Ok(())
        }
        async fn delete_board(&self, _task_id: &str) -> SFResult<()> {
            Ok(())
        }
        async fn remove_board_field(&self, _task_id: &str, _field: &str) -> SFResult<()> {
            Ok(())
        }
    }

    /// 同 `ScriptedAtomicExecutor`，但记下每次被交进来的规划任务（id + input），
    /// 好断言「哪些行被当成了 planner 的 hint、分解 id 用了什么身份」。
    #[derive(Default)]
    struct RecordingAtomicExecutor {
        replies: std::sync::Mutex<Vec<Vec<AtomicTask>>>,
        seen: std::sync::Mutex<Vec<(String, serde_json::Value)>>,
    }

    #[async_trait::async_trait]
    impl TaskExecutor for RecordingAtomicExecutor {
        fn supports(&self, _task_type: &TaskType) -> bool {
            true
        }

        async fn execute(&self, task: &Task) -> SFResult<TaskResult> {
            self.seen
                .lock()
                .unwrap()
                .push((task.id.clone(), task.input.clone()));
            let mut guard = self.replies.lock().unwrap();
            let atomic_tasks = if guard.len() > 1 {
                guard.remove(0)
            } else {
                guard.first().cloned().unwrap_or_default()
            };
            Ok(TaskResult {
                success: true,
                output: serde_json::json!({ "atomic_tasks": atomic_tasks }),
                metadata: TaskResultMetadata::new("mock").with_score(0.85),
            })
        }
    }

    #[derive(Default)]
    struct RecordingAlertSink {
        calls: std::sync::Mutex<Vec<(bool, String, String)>>,
        drafts: std::sync::Mutex<Vec<cog_core::PersistentAlertDraft>>,
        /// 预先摆在表里的开着的行。`list_active_persistent_alerts` 读它——分解成功
        /// 之后要关掉的那些判退行，只有从这一格才看得见。
        open: std::sync::Mutex<Vec<cog_core::PersistedAlert>>,
    }

    #[async_trait::async_trait]
    impl cog_core::PersistentAlertSink for RecordingAlertSink {
        async fn set_persistent_alert(
            &self,
            condition: bool,
            draft: &cog_core::PersistentAlertDraft,
        ) -> Result<cog_core::AlertTransition, String> {
            self.calls.lock().unwrap().push((
                condition,
                draft.rule.clone(),
                draft.dedup_key.clone(),
            ));
            self.drafts.lock().unwrap().push(draft.clone());
            Ok(if condition {
                cog_core::AlertTransition::Fired
            } else {
                cog_core::AlertTransition::Resolved
            })
        }

        async fn firing_key_for_rule(&self, _rule: &str) -> Result<Option<String>, String> {
            Ok(None)
        }

        async fn list_active_persistent_alerts(
            &self,
            _rule_prefix: &str,
            _limit: i64,
        ) -> Vec<cog_core::PersistedAlert> {
            // 故意不按前缀过滤：真实的 store 会过滤，但一个只会照做的前缀证明不了
            // 调用方自己有没有把「这一行是不是我的」判对——它把自己的判据当成
            // 了调用方的判据。这里把全部行递过去，关谁不关谁全靠被测的那段代码。
            self.open.lock().unwrap().clone()
        }
    }

    /// `sinks_of` 读的是执行器真正据以定序的那个字段，且只看这一次分解给出的任务。
    #[test]
    fn sinks_are_the_tasks_nothing_waits_on() {
        let mut second = atomic_task("b");
        second.blocked_by = vec!["a".into()];
        assert_eq!(
            ActionPlanOrchestrator::sinks_of(&[atomic_task("a"), second.clone()]),
            vec!["b".to_string()]
        );
        // 单任务：它自己就是收口的那一条。
        assert_eq!(
            ActionPlanOrchestrator::sinks_of(&[atomic_task("solo")]),
            vec!["solo".to_string()]
        );
        // 两条互不等待的 → 两个汇点，调用方按「不是恰好一个」判退。
        assert_eq!(
            ActionPlanOrchestrator::sinks_of(&[atomic_task("a"), atomic_task("b")]),
            vec!["a".to_string(), "b".to_string()]
        );
        // 每条都在等另一条：一个汇点都没有。执行图上的环由注入那一刻兜住，这里只
        // 说「承载答案的那一条」在这份分解里不存在。
        let mut ring_a = atomic_task("a");
        ring_a.blocked_by = vec!["b".into()];
        assert!(ActionPlanOrchestrator::sinks_of(&[ring_a, second]).is_empty());
    }

    /// 占位行名下的一行：判据只读两个字段——父指针与状态。
    fn child_row(parent: &str, id: &str, status: TaskStatus) -> Task {
        let mut row = hint_task(id);
        row.parent_task_id = Some(parent.to_string());
        row.status = status;
        row
    }

    /// 有一条子任务还没走完：占位行留在原地，这一刻什么都不写。
    ///
    /// 写成提前判 Completed 的形状，就是把「等它跑完」读成「它跑完了」——占位行会在
    /// 子任务还排着队的时候宣布答案已经交出来。
    #[test]
    fn pending_child_keeps_the_placeholder_open() {
        let parent = hint_task("goal-row");
        let rows = vec![
            child_row("goal-row", "a", TaskStatus::Completed),
            child_row("goal-row", "b", TaskStatus::Pending),
            child_row("goal-row", "c", TaskStatus::Completed),
        ];
        assert_eq!(
            ActionPlanOrchestrator::goal_outcome_after_child(&parent, &rows),
            None
        );
    }

    /// 全部走完且全部跑成：答案交出来了。
    #[test]
    fn all_children_completed_completes_the_placeholder() {
        let parent = hint_task("goal-row");
        let rows = vec![
            child_row("goal-row", "a", TaskStatus::Completed),
            child_row("goal-row", "b", TaskStatus::Completed),
        ];
        assert_eq!(
            ActionPlanOrchestrator::goal_outcome_after_child(&parent, &rows),
            Some(TaskStatus::Completed)
        );
    }

    /// 有一条判死：目标没有答案可抄，推成 Failed。
    #[test]
    fn one_failed_child_fails_the_placeholder() {
        let parent = hint_task("goal-row");
        let rows = vec![
            child_row("goal-row", "a", TaskStatus::Completed),
            child_row("goal-row", "b", TaskStatus::Failed),
            child_row("goal-row", "c", TaskStatus::Completed),
        ];
        assert_eq!(
            ActionPlanOrchestrator::goal_outcome_after_child(&parent, &rows),
            Some(TaskStatus::Failed)
        );
    }

    /// 被取消的子任务同样没有交出答案：没人失败不等于目标做成了。
    #[test]
    fn a_cancelled_child_counts_as_not_delivered() {
        let parent = hint_task("goal-row");
        let rows = vec![
            child_row("goal-row", "a", TaskStatus::Cancelled),
            child_row("goal-row", "b", TaskStatus::Completed),
        ];
        assert_eq!(
            ActionPlanOrchestrator::goal_outcome_after_child(&parent, &rows),
            Some(TaskStatus::Failed)
        );
    }

    /// 别的 parent 的行还没走完，不该把这一行的答案扣在这里。
    #[test]
    fn children_of_another_parent_are_ignored() {
        let parent = hint_task("goal-row");
        let rows = vec![
            child_row("goal-row", "a", TaskStatus::Completed),
            child_row("goal-row", "b", TaskStatus::Completed),
            child_row("other-goal", "c", TaskStatus::Pending),
        ];
        assert_eq!(
            ActionPlanOrchestrator::goal_outcome_after_child(&parent, &rows),
            Some(TaskStatus::Completed)
        );
    }

    /// 没有子任务的占位行归孤儿对账器，这里不下结论——空组不是「全做完了」。
    #[test]
    fn a_placeholder_with_no_children_is_not_decided() {
        let parent = hint_task("goal-row");
        assert_eq!(
            ActionPlanOrchestrator::goal_outcome_after_child(&parent, &[]),
            None
        );
        // `rows` 里有它自己那一行、也有与它无关的行，仍然没有一条认领它做 parent。
        let rows = vec![hint_task("goal-row"), hint_task("somewhere-else")];
        assert_eq!(
            ActionPlanOrchestrator::goal_outcome_after_child(&parent, &rows),
            None
        );
    }

    /// 已经写下的判词不被覆盖：级联取消落在这一条上，子任务事后跑成什么样都不再改写它。
    #[test]
    fn an_already_terminal_placeholder_is_not_overwritten() {
        let rows = vec![
            child_row("goal-row", "a", TaskStatus::Completed),
            child_row("goal-row", "b", TaskStatus::Completed),
        ];
        for written in [
            TaskStatus::Failed,
            TaskStatus::Cancelled,
            TaskStatus::Completed,
        ] {
            let mut parent = hint_task("goal-row");
            parent.status = written;
            assert_eq!(
                ActionPlanOrchestrator::goal_outcome_after_child(&parent, &rows),
                None,
                "占位行已经写着 {written:?}，不重写"
            );
        }
    }

    #[tokio::test]
    async fn evolution_marker_task_skips_decomposition_and_stays_executable() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-evolution-route".to_string()));
        // Decomposition would hand back a child. Routing the marked task
        // through decomposition is exactly the defect this guards: the child
        // carries no marker, so it generates narrative output instead of a
        // change and the intent never reaches the landing channel.
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(Arc::new(ScriptedAtomicExecutor {
                replies: std::sync::Mutex::new(vec![vec![atomic_task("child-should-not-exist")]]),
            }))
            .with_dag_executor(dag.clone());

        let registry = SkillRegistry::new();
        let marked = Task::new(
            "github-issue-10",
            TaskType::Custom("platform_issue_fix".into()),
            serde_json::json!({"goal": "fix it", "evolution_mode": "generate_change"}),
        );
        let ids = planner
            .process_goal_impl("fix it", vec![marked], &registry)
            .await
            .unwrap();

        assert_eq!(ids, vec!["github-issue-10".to_string()]);
        assert!(dag.get_task("child-should-not-exist").await.is_none());
        let stored = dag.get_task("github-issue-10").await.unwrap();
        assert!(stored.is_executable);
        assert_eq!(stored.status, cog_core::TaskStatus::Pending);
        // 自我进化任务不领一个时长预算：计划器不再往行上写一个秒数当墙。
        assert_eq!(
            stored.declared_duration_seconds,
            Task::new("probe", TaskType::DagNode, serde_json::json!({})).declared_duration_seconds,
            "计划器不该覆盖任务自带的那个数：它已经不是一条可回收的界了"
        );
        assert_eq!(
            stored.input["evolution_mode"],
            serde_json::json!("generate_change")
        );
    }

    /// 计划器不给自我进化任务发一个时长预算。
    ///
    /// 它发过的每一个数都来自「跑完的活最长用了多久」，而被那道墙砍掉的那批从
    /// 来没进过那个样本——截断自己把依据喂歪。既然时长不再是任何一条判据，写
    /// 一个数上去只会让下一个读者以为它还有约束力。
    #[tokio::test]
    async fn the_planner_hands_out_no_duration_budget() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-evolution-wall".to_string()));
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(Arc::new(ScriptedAtomicExecutor {
                replies: std::sync::Mutex::new(vec![vec![atomic_task("child-should-not-exist")]]),
            }))
            .with_dag_executor(dag.clone());

        let registry = SkillRegistry::new();
        let marked = |id: &str| {
            Task::new(
                id,
                TaskType::Custom("platform_issue_fix".into()),
                serde_json::json!({"goal": "fix it", "evolution_mode": "generate_change"}),
            )
        };
        let submitted = planner
            .process_goal_impl("不领预算的那一类", vec![marked("issue-12")], &registry)
            .await
            .unwrap();
        assert_eq!(submitted, vec!["issue-12".to_string()]);
        let stored = dag.get_task("issue-12").await.unwrap();
        let born =
            Task::new("probe", TaskType::DagNode, serde_json::json!({})).declared_duration_seconds;
        assert_eq!(
            stored.declared_duration_seconds, born,
            "行上那个数只能是造这条任务的人写的，不能是计划器按一类活的历史时长猜的"
        );
    }

    /// The same intent can arrive twice — a retry after a transient failure, a
    /// re-drive, a redelivered message — and carries the same stable task id
    /// each time. Submitting the second copy used to fail the whole call with
    /// "Task already exists", which on a message-driven path means the intent
    /// is never acknowledged, so it is retried forever without ever landing.
    #[tokio::test]
    async fn resubmitting_a_self_evolution_intent_is_idempotent() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-evolution-replay".to_string()));
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(Arc::new(ScriptedAtomicExecutor {
                replies: std::sync::Mutex::new(vec![vec![atomic_task("child-should-not-exist")]]),
            }))
            .with_dag_executor(dag.clone());
        let registry = SkillRegistry::new();
        let marked = || {
            let mut t = Task::new(
                "github-issue-11",
                TaskType::Custom("platform_issue_fix".into()),
                serde_json::json!({"goal": "fix it", "evolution_mode": "generate_change"}),
            );
            // 提交方自己声明的耐心。planner 不许覆盖它：规划器手上一度有一份按
            // 种类查出来的时长预算，写进每一行，从此这一列是那一刻的快照，而不是
            // 任何一条实测。一个显眼的数就能验「这一行是谁写的」。
            t.declared_duration_seconds = 1234;
            t
        };

        let first = planner
            .process_goal_impl("fix it", vec![marked()], &registry)
            .await
            .unwrap();
        let replay = planner
            .process_goal_impl("fix it", vec![marked()], &registry)
            .await
            .expect("a resent intent must be recognized, not rejected as a duplicate");

        // The resend queues nothing, and says so. Echoing the input back would
        // read as "queued just now" for a call that changed nothing — the same
        // reading that let an abandoned intent report success.
        assert_eq!(first, vec!["github-issue-11".to_string()]);
        assert!(
            replay.is_empty(),
            "the held id is not among the queued ones"
        );
        let stored = dag.get_task("github-issue-11").await.unwrap();
        assert!(stored.is_executable);
        assert_eq!(
            stored.declared_duration_seconds, 1234,
            "planner 把提交方声明的耐心覆盖成了自己的快照"
        );
        assert_eq!(dag.get_all_tasks().await.len(), 1);
    }

    /// 一行就说清了「跑什么、怎样算完」的活，planner 的固定程序那一支直接放行。
    ///
    /// 这道测试钉的是一个结局，不是一个形状：发现环收探针的结局时按**提交时拿到
    /// 的那个 id** 去读任务行（`settle_discovery_outcomes`），分解会把这一行改写成
    /// 不可执行的目标行、把活挂到子任务上，于是那一行永远不会有结果，探针永远读作
    /// `row_missing`——库里 359 条探针至今 0 条完成就是这个形状。放行之后探针自己
    /// 就是那条会跑的行，结局才有落点。
    ///
    /// 计数执行器让这一支可见：分解会记一次调用，而这条测试要求零次。
    #[tokio::test]
    async fn a_row_that_states_its_own_work_is_not_decomposed() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-stated-work".to_string()));
        let executor = Arc::new(CountingExecutor::default());
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(executor.clone())
            .with_dag_executor(dag.clone());
        let registry = SkillRegistry::new();

        let mut probe = Task::new(
            "DSC-20261105-AAAA/t0",
            TaskType::Custom("capability_discovery".into()),
            serde_json::json!({
                "goal": "Combining read_file and write_file may yield a new composite capability.",
                "task_kind": "capability_discovery",
                "explored_key": "tool:read_file+write_file",
                "tools": ["read_file", "write_file"],
            }),
        );
        probe.add_how_it_ends("探针 `tool:read_file+write_file` 跑完并带回一条可判的结局");

        let ids = planner
            .process_goal_impl(
                "Combining read_file and write_file may yield a new composite capability.",
                vec![probe],
                &registry,
            )
            .await
            .unwrap();

        assert_eq!(
            ids,
            vec!["DSC-20261105-AAAA/t0".to_string()],
            "the probe itself reaches the graph — that is the id its outcome is read back by"
        );
        assert_eq!(
            executor.calls.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "a row that states its own work must not cost a decomposition"
        );
        let stored = dag.get_task("DSC-20261105-AAAA/t0").await.unwrap();
        assert!(
            stored.is_executable,
            "the row has to be runnable: an outcome can only be read off a row that ran"
        );
        assert!(stored.action_planner_meta.as_ref().unwrap().verified);
    }

    /// 带着待办三格的行自己就是计划：终态抄成验收标准，不再花一次分解。
    ///
    /// 这是「按定义整段做、判据按 items 判」在入口上的形状：调用方给出拆法时，
    /// 每件活自带 `terminal / now / gap`，那三格就是它说清的「怎样算完」。这条
    /// 测试同时钉住两件事——执行器一次都没被调用（没有第二次分解），以及入图的
    /// 那一行带着从三格抄来的验收标准（否则派发器不认它是说清了自己的活）。
    #[tokio::test]
    async fn a_row_that_carries_its_ledger_cell_is_taken_as_written() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-cell-row".to_string()));
        let executor = Arc::new(CountingExecutor::default());
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(executor.clone())
            .with_dag_executor(dag.clone())
            .with_decomposition_max_attempts(1);
        let registry = SkillRegistry::new();

        let mut row = Task::new(
            "goal-cell/t1",
            TaskType::Custom("work".into()),
            serde_json::json!({
                "query": "把三处收进一处",
                "task_kind": "work",
                "definition": "这一类：把三处收进一处；做完＝只剩一处。",
            }),
        );
        row.terminal = "只剩一处".into();
        row.now = "三处".into();
        row.gap = "两处".into();

        let ids = planner
            .process_goal_impl("把三处收进一处", vec![row], &registry)
            .await
            .unwrap();

        assert_eq!(ids, vec!["goal-cell/t1".to_string()]);
        assert_eq!(
            executor.calls.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "the cell already says what done means; decomposing it again costs a model call \
             and drops the cell into no child"
        );
        let stored = dag.get_task("goal-cell/t1").await.unwrap();
        assert_eq!(
            stored.how_it_ends(),
            vec!["只剩一处".to_string()],
            "the terminal has to reach the row: a dispatcher that reads acceptance would \
             otherwise treat this row as one that never said what done means"
        );
        assert!(stored.action_planner_meta.as_ref().unwrap().verified);
    }

    /// A submission that says "here is the work, already decided" must reach
    /// the graph as those rows. The test fails the direct-injection branch if
    /// the planner is consulted at all: the recording executor would hold the
    /// hints, and the graph would hold whatever decomposition returned instead
    /// of one node per submitted task.
    #[tokio::test]
    async fn a_verified_task_submission_is_injected_without_decomposition() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-verified-direct".to_string()));
        let executor = Arc::new(RecordingAtomicExecutor::default());
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(executor.clone())
            .with_dag_executor(dag.clone());
        let registry = SkillRegistry::new();

        let rows: Vec<Task> = ["t-a", "t-b"]
            .iter()
            .map(|id| {
                let mut t = hint_task(id);
                t.is_executable = true;
                t.action_planner_meta = Some(cog_core::ActionPlannerMeta {
                    verified: true,
                    version: None,
                    note: None,
                    source: Some(cog_core::ActionPlannerSource::UserProvided),
                    confidence: None,
                    timestamp: Some(Utc::now()),
                });
                t
            })
            .collect();

        let ids = planner
            .process_goal_impl("run these as given", rows, &registry)
            .await
            .unwrap();
        assert_eq!(ids, vec!["t-a".to_string(), "t-b".to_string()]);
        assert!(
            executor.seen.lock().unwrap().is_empty(),
            "a verified submission must not be handed to the planner"
        );
        assert_eq!(
            dag.get_all_tasks().await.len(),
            2,
            "one graph node per submitted task, and no decomposition nodes besides"
        );
    }

    #[tokio::test]
    async fn a_verified_task_with_goal_row_is_injected_without_decomposition() {
        let dag: Arc<dyn cog_core::DagExecutor> = Arc::new(crate::DagExecutor::new(
            "ws-verified-with-anchor".to_string(),
        ));
        let executor = Arc::new(RecordingAtomicExecutor::default());
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(executor.clone())
            .with_dag_executor(dag.clone());
        let registry = SkillRegistry::new();
        let mut task = hint_task("t-work");
        task.is_executable = true;
        task.terminal = "done".into();
        task.action_planner_meta = Some(cog_core::ActionPlannerMeta {
            verified: true,
            version: None,
            note: None,
            source: Some(cog_core::ActionPlannerSource::UserProvided),
            confidence: None,
            timestamp: Some(Utc::now()),
        });
        let rows = vec![task, Task::goal_row("goal-anchor", "do the work")];
        let ids = planner
            .process_goal_impl("do the work", rows, &registry)
            .await
            .unwrap();
        assert!(ids.contains(&"t-work".to_string()), "{ids:?}");
        assert!(
            executor.seen.lock().unwrap().is_empty(),
            "the anchor row must not make a verified batch look unverified"
        );
    }

    #[tokio::test]
    async fn test_parse_tasks_from_json() {
        let orchestrator = ActionPlanOrchestrator::new();
        let json = r#"{"tasks":[
            {"id":"t1","name":"Task 1","skill_id":"s1","description":"desc","estimated_tokens":5000,"skill_gap":false,"blocked_by":[],"output_entities":["entity1"]},
            {"id":"t2","name":"Task 2","skill_id":null,"skill_gap":true,"blocked_by":["t1"]}
        ]}"#;
        let tasks = orchestrator.parse_tasks_from_json(json).unwrap();
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].id, "t1");
        assert_eq!(tasks[1].blocked_by, vec!["t1"]);
        assert!(tasks[1].skill_gap);
    }
}
