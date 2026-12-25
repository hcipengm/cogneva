use crate::dag_executor::DECOMPOSITION_BASELINE_REV;
use chrono::{DateTime, Utc};
use cog_core::{
    infer_dependencies, validate_dag, ActionPlan, AtomicTask, DagError, DecompositionPattern,
    EmbeddingProvider, ObjectBackend, SFError, SFResult, Skill, SkillRegistry, Task, TaskExecutor,
    TaskStatus, TaskType, VectorBackend,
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
/// 重投是常态，而每一次重投过去都要完整问一遍模型。`decompose-75304847f8e9e3a5`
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

    /// 分解任务的稳定 id。
    ///
    /// 这个 id 是一条意图链全部下游状态的索引键（squad board、ralph 迭代
    /// 历史、事件主题），必须对同一意图稳定——goal 文本里嵌的易变内容
    /// （实时积压计数、run id、空白/大小写差异）一旦进 id，同一意图每轮
    /// 都会裂变成新链。身份优先级：有提示任务时取调用方已稳定的任务 id
    /// （平台 `{platform}-issue-{n}`、自信号键），否则取空白归一化后的
    /// goal 文本 hash。goal 原文只留在任务 input 里给 LLM，不进身份。
    fn decompose_task_id(goal: &str, hints: Option<&[Task]>) -> String {
        let identity = hints
            .and_then(|h| h.first())
            .map(|t| t.id.clone())
            .unwrap_or_else(|| goal.split_whitespace().collect::<Vec<_>>().join(" "));
        let digest = blake3::hash(identity.as_bytes()).to_hex();
        format!("decompose-{}", &digest[..16])
    }

    /// Main entry point: decompose a goal into an ActionPlan.
    pub async fn decompose_goal(
        &self,
        goal: &str,
        skill_registry: &SkillRegistry,
        hints: Option<&[Task]>,
    ) -> SFResult<ActionPlan> {
        let skills = skill_registry.get_all();
        if skills.is_empty() {
            // The table this feeds is the executor registry: one entry per kind
            // of hand a sub-task can be handed to. An empty table is a normal
            // state (no kinds registered), not a half-configured system, so it
            // must not block a goal — the planner then names a generic executor
            // type instead of a registered one, which `atomic_task_to_task`
            // reads the same way.
            tracing::info!("the executor registry is empty; decomposing without a registered kind");
        }

        // Step 1.1: pattern retrieval (top-3 similar cases).
        // Hybrid path: when a VectorBackend is configured we use it for semantic
        // recall and fall back to in-memory Jaccard when the vector path is
        // unavailable or the goal has no embedding.
        let pattern_refs = if self.vector_backend.is_some() {
            self.retrieve_patterns_hybrid(goal, None, 3).await
        } else {
            self.retrieve_patterns(goal, 3).await
        };
        // Convert PatternEntry references to DecompositionPattern references
        // for the LLM prompt — the metadata is internal-only.
        let patterns: Vec<&DecompositionPattern> =
            pattern_refs.iter().map(|e| &e.pattern).collect();

        // Step 1.3: Collaboration-based decomposition via injected TaskExecutor.
        let tasks = if let Some(ref executor) = self.task_executor {
            // 这里不放 mode 之类的字符串暗号：路由由 Task.is_executable 决定，
            // 提示里再写一遍既没有读方，又会让模型把"只做分解"读成一个需要它
            // 拒绝的模式，于是模型拒答而链路把拒答当成生成器没产出。
            let mut task_input = serde_json::json!({
                "goal": goal,
                // 这份清单回答的是「这道子任务交给哪类手」，不是「平台有什么能力」：
                // 每条就是执行器表里的一行，`description` 装的是它的种类（role_type）。
                // 键名与 planner 提示词里那句同名，两处一起改。
                "executors": skills.iter().map(|s| serde_json::json!({
                    "id": s.id,
                    "name": s.name,
                    "description": s.description,
                })).collect::<Vec<_>>(),
                "patterns": patterns.iter().map(|p| serde_json::json!({
                    "goal_summary": p.goal_summary,
                    "decomposition_tree": p.decomposition_tree,
                })).collect::<Vec<_>>(),
            });
            if let Some(hint_tasks) = hints {
                task_input["hints"] = serde_json::json!(hint_tasks
                    .iter()
                    .map(|t| serde_json::json!({
                        "id": t.id,
                        "type": format!("{:?}", t.task_type),
                        "input": t.input,
                        "blocked_by": t.blocked_by,
                        "priority": t.priority,
                    }))
                    .collect::<Vec<_>>());
                if hint_tasks.iter().any(Task::is_chat_intent_batch) {
                    // Keep the planner on the intent-batch contract: it must read
                    // the desk, answer `intents`, and write their triage facts.
                    task_input[cog_core::INPUT_TASK_KIND] =
                        serde_json::json!(cog_core::CHAT_INTENT_TASK_KIND);
                }
            }
            let mut task = Task::new(
                Self::decompose_task_id(goal, hints),
                TaskType::Planner,
                task_input,
            );
            // CollaborationExecutor dispatches on is_executable: false routes to
            // the decomposition path (output carries atomic_tasks); true would
            // take the atomic-execution path and never produce a task list.
            task.is_executable = false;
            match executor.execute(&task).await {
                Ok(task_result) => {
                    if !task_result.success {
                        return Err(SFError::Agent(
                            "Decomposition TaskResult.success is false".into(),
                        ));
                    }
                    let score = task_result.metadata.score.unwrap_or(0.0);
                    if score < 0.7 {
                        return Err(SFError::Agent(format!(
                            "Decomposition quality score {:.2} < 0.7 threshold",
                            score
                        )));
                    }
                    let atomic_tasks = task_result
                        .output
                        .get("atomic_tasks")
                        .and_then(|v| v.as_array())
                        .ok_or_else(|| {
                            SFError::Agent("TaskResult.output missing atomic_tasks".into())
                        })?;
                    atomic_tasks
                        .iter()
                        .map(|v| serde_json::from_value::<AtomicTask>(v.clone()))
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(|e| {
                            SFError::Agent(format!("Failed to parse atomic_tasks: {}", e))
                        })?
                }
                Err(e) => {
                    tracing::warn!("TaskExecutor decomposition failed: {}", e);
                    return Err(SFError::Agent(format!("Decomposition failed: {}", e)));
                }
            }
        } else {
            return Err(SFError::Agent(
                "TaskExecutor not configured — LLM connection required".into(),
            ));
        };

        // Step 1.4: output validation + dependency inference.
        self.validate_task_ids(&tasks)?;
        let edges = infer_dependencies(&tasks, skill_registry, &[]);

        // DAG validation (6 rules).
        match validate_dag(&tasks, &edges) {
            Ok(validation) => {
                tracing::info!(
                    "DAG validated: entry={:?}, exit={:?}, critical_path={}",
                    validation.entry_nodes,
                    validation.exit_nodes,
                    validation.critical_path_len
                );
            }
            Err(DagError::DisconnectedComponents(n)) => {
                tracing::warn!("DAG has {} disconnected components", n);
            }
            Err(e) => {
                return Err(SFError::Validation(format!("DAG validation failed: {}", e)));
            }
        }

        // Async pattern DB self-enhancement (best-effort).
        self.enhance_pattern_db(goal, &tasks, &skills).await;

        // Persist pattern DB snapshot (best-effort).
        self.save_patterns().await;

        let plan = ActionPlan {
            goal: goal.to_string(),
            tasks,
            skills: skills.into_iter().cloned().collect(),
            edges,
        };

        Ok(plan)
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
        // 分解说的那一句交给落定那一格：原样的词写进行上，读不成闭集里的词时
        // 入口会记成「读不出来」，而不是在这里换一个座位名去猜。
        if let Some(word) = at
            .delivers
            .as_deref()
            .map(str::trim)
            .filter(|w| !w.is_empty())
        {
            if let Some(fields) = task.input.as_object_mut() {
                fields.insert(
                    cog_core::types::task::INPUT_DELIVERS.to_string(),
                    serde_json::json!(word),
                );
            }
        }
        task.settle_deliverable();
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
            && (task
                .input
                .get(cog_core::INPUT_TASK_KIND)
                .and_then(|v| v.as_str())
                .is_some_and(|kind| !kind.trim().is_empty())
                // 平台自己的员工活（`PLATFORM_AGENT_TASK`）把「这是什么活」
                // 写在任务类型上，而不是再抄一个 `task_kind` 进输入：两类说法
                // 并存时，只认输入那一格会把员工活全部送去再分解一遍。
                || Self::is_platform_agent_row(task))
    }

    /// 这条行是不是平台自己的员工活（类型就是它的 kind）。
    fn is_platform_agent_row(task: &Task) -> bool {
        matches!(
            &task.task_type,
            TaskType::Custom(kind)
                if kind == cog_core::contract::work_item::PLATFORM_AGENT_TASK
        )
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
        goal_id: &str,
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
                        goal_id = %goal_id,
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
                    goal_id = %goal_id,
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
    /// 无论走哪条路，被处理的那一组行里都要有一条**承载这道目标**的行（`Task::goal_row`）：
    /// 调用方带了就用它自己的，一条都没带时在这里补一条。分解出的子任务靠它拿 `goal_id`
    /// 与父指针，唯一收口任务的声明写在它身上，判退也落在它身上。
    ///
    /// Returns the ids this call actually added to the DagExecutor; an id the
    /// graph already held is an idempotent no-op and is not among them.
    pub async fn process_goal_impl(
        &self,
        goal: &str,
        tasks: Vec<Task>,
        skill_registry: &SkillRegistry,
    ) -> SFResult<Vec<String>> {
        // 行自己带着待办三格时，先把终态抄成验收标准：它说的是「这一类活是什么
        // ＋这条怎样算完」，正是「说清了自己要做什么」的形状，只是判据写在待办
        // 三格里。不先抄，这一行会被读成「只说了要做什么」而送去再分解一遍，
        // 分解出来的子任务又拿不到这三格。
        let mut tasks = tasks;
        Self::fill_acceptance_from_task_cells(&mut tasks);

        // Self-evolution tasks are human intents that should be executed
        // atomically by the collaboration pipeline without decomposition.
        // Matching the task type alone is not enough: the platform
        // integrations opt in with the `evolution_mode` input marker while
        // keeping their own task type. Decomposing one of those drops the
        // marker into children that never generate a change.
        //
        // A row that is not work is not an intent either. Submitters group
        // their intents under an anchor -- `signal_project_root` is one: a
        // non-executable row that nothing runs and that carries no evolution
        // marker -- and reading the anchor as an intent makes every such
        // submission fail this test, so it goes to decomposition instead. That
        // costs one LLM call per filing, and the price is invisible until the
        // pool is down: from 2026-11-01 21:19 no `self-signal-alert-*` row was
        // filed at all, while `CognevaAlertUnattended` was lit and the two
        // readings should be evidence of each other. What the set has to
        // satisfy is therefore "there is work here, and every row that is work
        // is a self-evolution intent".
        let all_self_evolution = tasks.iter().any(|t| t.is_executable)
            && tasks
                .iter()
                .all(|t| !t.is_executable || t.is_self_evolution());

        if all_self_evolution {
            tracing::info!(
                goal = %goal,
                task_count = %tasks.len(),
                plan = "as_written",
                decided_by = "fixed_program",
                "the submission is the plan: every row that does work is a self-evolution \
                 intent, so the fixed program takes it as written"
            );
            let goal_id = tasks
                .first()
                .and_then(|t| t.goal_id.clone())
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            let now = Utc::now();
            let mut requested = Vec::new();
            let mut queued = Vec::new();
            if let Some(ref dag) = self.dag_executor {
                let mut batch = Vec::with_capacity(tasks.len());
                for mut task in tasks {
                    task.goal_id = Some(goal_id.clone());
                    // The anchor stays an anchor. Turning it executable would
                    // hand the scheduler a row whose only job is to be the
                    // parent pointer its siblings hang from, and nothing about
                    // the branch's own work makes that row runnable.
                    task.is_executable = task.is_executable || task.is_self_evolution();
                    // 自我进化任务不领一个时长预算。它领过的每一个都来自「跑完
                    // 的活最长用了多久」，而被这道墙砍掉的那批从来没进过那个样
                    // 本——截断自己把依据喂歪，是这道墙最贵的地方。停摆改由实测
                    // 的步间隔判（`cog_core::progress`），与时长无关。
                    task.action_planner_meta = Some(cog_core::ActionPlannerMeta {
                        verified: true,
                        version: Some("1.0.0".into()),
                        note: Some(
                            "Plan: the submission as written (self-evolution rows go straight \
                             to the collaboration executor)"
                                .into(),
                        ),
                        source: Some(cog_core::ActionPlannerSource::UserProvided),
                        confidence: None,
                        timestamp: Some(now),
                    });
                    requested.push(task.id.clone());
                    batch.push(task);
                }
                // Idempotent, like every other injection here: a caller that
                // re-submits the same intent (a retry after a transient
                // failure, a re-drive) carries the same stable task id, and
                // adding one at a time would reject it as a duplicate and
                // fail the whole submission instead of recognizing that the
                // work is already in the DAG.
                queued = dag.add_tasks_batch(batch).await?;
                // Answer with what landed, not with what was asked for. A
                // caller that gets its own input ids back cannot tell a
                // submission it just queued from one the DAG already held and
                // dropped — and the dropped one keeps reading as success right
                // up until the work is expected and never arrives. Name the
                // held ids and their state so the drop is at least attributable
                // when it is noticed downstream.
                for held in requested.iter().filter(|id| !queued.contains(id)) {
                    let status = Self::held_status(dag.as_ref(), held).await;
                    tracing::warn!(
                        task_id = %held,
                        status = %status,
                        "self-evolution submission held by an existing task; nothing was queued"
                    );
                }
            } else {
                tracing::warn!("self_evolution tasks present but no DagExecutor attached");
            }
            return Ok(queued);
        }

        // 一句话就说清了「跑什么、怎样算完」的行，不再花一次模型调用去分解。
        //
        // planner 是必经的一层，但它的实现分两支：一行说得清的，这一支就是固定
        // 程序——照原样放行，零 token；说不清的才落到模型那一支。这一支不是绕过
        // planner，它就是 planner 在这个形状上的实现。
        //
        // 实测 2026-11-05 15:10–15:36：这段时间里 planner 的调用**全部**是
        // `capability_discovery` 探针——一行 `Combining A and B may yield a new
        // composite capability`，自身已带齐 tools / strategy / prompt_variants /
        // evaluation_criteria。每一条都被模型拆成「给单个工具做能力画像 ×2 ＋
        // 综合」三条三四千字的 prompt，而这一族 359 条探针至今完成 0 条。原因不在
        // 模型拆得不好，在结局没处落：发现环收结局读的是**探针自己那一行**
        // （`settle_discovery_outcomes` 按提交时拿到的 id 读），而分解把这一行改写
        // 成不可执行的目标行、把活挂到子任务上，于是那一行永远不会有结果，那条探针
        // 永远读作 `row_missing`。直通之后一条探针就是一次生成，结局回得到发现账上，
        // 那个组合才真的退场。
        if let Some(dag) = self.dag_executor.as_deref() {
            let executable: Vec<&Task> = tasks.iter().filter(|t| t.is_executable).collect();
            if !executable.is_empty() && executable.iter().all(|t| Self::states_its_own_work(t)) {
                let now = Utc::now();
                let requested: Vec<String> = tasks.iter().map(|t| t.id.clone()).collect();
                let mut batch = Vec::with_capacity(tasks.len());
                for mut task in tasks {
                    task.action_planner_meta = Some(cog_core::ActionPlannerMeta {
                        verified: true,
                        version: Some("1.0.0".into()),
                        note: Some(
                            "Plan: the submission as written (every row states its own work)"
                                .into(),
                        ),
                        source: Some(cog_core::ActionPlannerSource::UserProvided),
                        confidence: None,
                        timestamp: Some(now),
                    });
                    batch.push(task);
                }
                tracing::info!(
                    goal = %goal,
                    task_count = %batch.len(),
                    plan = "as_written",
                    decided_by = "fixed_program",
                    "the submission is the plan: every row states its own work"
                );
                let queued = dag.add_tasks_batch(batch).await?;
                for held in requested.iter().filter(|id| !queued.contains(id)) {
                    let status = Self::held_status(dag, held).await;
                    tracing::warn!(
                        task_id = %held,
                        status = %status,
                        "stated-work submission held by an existing task; nothing was queued"
                    );
                }
                return Ok(queued);
            }
        }

        // 一条行都不给的提交（接口层与聊天入口都能这么提交）在这里补出承载这道目标的
        // 那一行：分解出的子任务要靠它拿 `goal_id` 与父指针，唯一收口任务的声明要写在
        // 它身上，判退也要有行可落。少了这一行，一次提交无论成败在读面上都不存在——
        // 成功时子任务挂在空父下、没有哪一行声明答案，失败时连判词都没有落点。
        // 它是不可执行的标记行，组 hints 时按这个键被排除，分解身份也不受影响。
        if tasks.is_empty() {
            tasks.push(cog_core::Task::goal_row(
                uuid::Uuid::new_v4().to_string(),
                goal,
            ));
        }

        let all_verified = !tasks.is_empty()
            && tasks.iter().all(|t| {
                t.action_planner_meta
                    .as_ref()
                    .map(|m| m.verified)
                    .unwrap_or(false)
            });

        // Extract or generate goal_id from the first task (Gateway sets it on all tasks).
        let goal_id = tasks
            .first()
            .and_then(|t| t.goal_id.clone())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());

        if all_verified {
            tracing::info!(
                goal = %goal,
                task_count = %tasks.len(),
                "All tasks verified by ActionPlanner; injecting directly into DagExecutor"
            );
            let requested: Vec<String> = tasks.iter().map(|t| t.id.clone()).collect();
            let queued = if let Some(ref dag) = self.dag_executor {
                let queued = dag.add_tasks_batch(tasks).await?;
                for held in requested.iter().filter(|id| !queued.contains(id)) {
                    let status = Self::held_status(dag.as_ref(), held).await;
                    tracing::warn!(
                        task_id = %held,
                        status = %status,
                        "verified submission held by an existing task; nothing was queued"
                    );
                }
                queued
            } else {
                tracing::warn!("process_goal_impl: verified tasks but no DagExecutor attached");
                Vec::new()
            };
            return Ok(queued);
        }

        // Unverified tasks: route everything through the Collaboration main flow.
        // The injected TaskExecutor (CollaborationExecutor) evaluates goal + hints
        // via Squad → RalphLoop → PGE → SelfReview and returns the final task list.
        // ActionPlanner does not perform its own LLM evaluation — it only checks
        // markers and injects the result returned by Collaboration.
        //
        // Only executable rows are hints. A non-executable row is the goal's own
        // identity/aggregation marker, not a work item to plan around: feeding it
        // to the planner would echo an idle goal row back into the prompt and —
        // because the stable decompose id rides `hints.first()` — would also
        // re-key the intent chain on a fresh per-submission id. A goal that
        // carries no executable row must decompose exactly as "no hints".
        let hint_tasks: Vec<Task> = tasks.iter().filter(|t| t.is_executable).cloned().collect();
        if !hint_tasks.is_empty() {
            tracing::info!(
                goal = %goal,
                task_count = %hint_tasks.len(),
                "Tasks present but not verified; routing to Collaboration for evaluation / decomposition"
            );
        }

        // 这条目标已经处理过了：提交方给的行 id 本身就是它的身份（按天的面补救目标、
        // 按 issue 的项目目标），而图里那一行带着 `verified` 戳，说明上一遍提交已经
        // 把这一行连同分解出的子任务一起放进去了。
        // 那之后再分解一遍不只是白花一次模型调用：这一批入图时会被整体拒掉——图里
        // 那一行已经被上一遍改写成不可执行的目标行，同一个 id 带着两份不同的内容，
        // 于是「早就排上了」在日志里读成一次失败，而这条失败按面漂移的节拍每两分钟
        // 重来一次。实测 2026-11-05：`face-gap-CI~2f~…` 三小时内被拒了一百多次，
        // 每次都在前面先付了一次完整分解。
        //
        // 判据是那一行自己的戳，不是「这个 id 存不存在」：一行先于本次提交就存在的
        // 工作（变更账派下来的活）还没被任何一遍处理过，它正等着被分解。
        //
        // 已经排上的答复是 `Ok(空)`，与「这一批都已经被别的行持有」同一条口径：
        // 调用方问的是「这次提交排上了什么」，答案是一条也没有。
        if let (Some(dag), Some(first)) = (self.dag_executor.as_deref(), tasks.first()) {
            // 读不到那一行时这一问没有答案，而两个候选答案都不便宜：按「没这一行」
            // 处理要再付一次完整分解（这一问就是为拦住它而存在的），按「已计划」
            // 处理会吞掉一次还没落下工作的提交。交回给调用方，按它自己的节拍重投。
            let held = match dag.get_task_checked(&first.id).await {
                Ok(held) => held,
                Err(e) => {
                    tracing::warn!(
                        goal = %goal,
                        task_id = %first.id,
                        error = %e,
                        "cannot read the row that says whether this goal is already planned; \
                         leaving the submission for redelivery rather than decomposing again"
                    );
                    return Err(e);
                }
            };
            if let Some(held) = held {
                let already_planned = held
                    .action_planner_meta
                    .as_ref()
                    .map(|meta| meta.verified)
                    .unwrap_or(false);
                if already_planned {
                    tracing::info!(
                        goal = %goal,
                        task_id = %first.id,
                        status = ?held.status,
                        plan = "already_in_graph",
                        "the plan is already in the graph, stamped by an earlier submission; \
                         this one adds nothing"
                    );
                    return Ok(Vec::new());
                }
            }
        }

        // An empty atomic-task result must never be treated as success:
        // persisting the originals as non-executable placeholders with zero
        // children would strand them Pending forever (they are invisible to
        // the scheduler and nothing ever fails them). LLM decomposition is
        // non-deterministic, so retry within this delivery up to the
        // configured bound; hard errors still propagate immediately for
        // stream redelivery.
        // 池宣布无人可服务时，分解这一次调用在窗口回来之前不可能成功。放它出去
        // 只是把同一个必然失败的请求再花一遍，而失败把这条目标退回队列、按队列
        // 自己的节拍重来（实测 300 秒一次，而池自报的等待是 7500 秒），于是
        // 「等窗口」被读成「一直在试」。这里按池自报的下次探测时刻拒绝，等待
        // 随错误一起交出去，由消费侧按它停车。
        //
        // 快照读不到就当没有这回事：读不到不等于关窗，这是准入面既有的口径。
        if let Some(source) = self.pool_source.get() {
            if let Some(status) = source.status().await {
                if status.unavailable {
                    let now = Utc::now().timestamp();
                    let wait = (status.next_attempt_unix > now)
                        .then(|| (status.next_attempt_unix - now) as u64);
                    return Err(SFError::upstream_refused_after(
                        cog_core::contract::llm::UpstreamFailure::RateLimited,
                        format!(
                            "LLM upstream pool unavailable: no member can serve this decomposition ({} of {} upstreams suspect)",
                            status.unavailable_upstreams.len(),
                            status.pool_size
                        ),
                        wait,
                    ));
                }
            }
        }

        let attempts = self.decomposition_max_attempts.max(1);
        let mut attempts_used = attempts;

        // 同一道目标的重投不为同一件事再花一次模型调用：身份由
        // `decompose_task_id` 给出（有提示任务时是调用方自己的稳定 id），
        // 命中窗口内的上一份非空答案就直接用它。计划里的任务 id 对同一身份
        // 是同一批，重投照样走幂等入图，不会因为复用而多排一遍工。
        let reuse_key = Self::decompose_task_id(
            goal,
            if hint_tasks.is_empty() {
                None
            } else {
                Some(&hint_tasks)
            },
        );
        let mut plan = self.answers.get(&reuse_key).await;
        if plan.is_some() {
            attempts_used = 1;
            tracing::info!(
                goal = %goal,
                identity = %reuse_key,
                "reusing the decomposition this window already answered"
            );
        } else {
            // 同时到的第二方在这里排队：前一个拿到答案后写进缓存，后一个醒来
            // 直接命中。没有这层，重投撞上真实并发时两个 worker 会同时问一遍。
            let gate = self.answers.gate(&reuse_key).await;
            let _asking = gate.lock().await;
            plan = self.answers.get(&reuse_key).await;
            if plan.is_some() {
                attempts_used = 1;
            } else {
                for attempt in 1..=attempts {
                    let candidate = if hint_tasks.is_empty() {
                        self.decompose_goal(goal, skill_registry, None).await?
                    } else {
                        self.decompose_goal(goal, skill_registry, Some(&hint_tasks))
                            .await?
                    };
                    if candidate.tasks.is_empty() {
                        tracing::warn!(
                            goal = %goal,
                            attempt,
                            max_attempts = attempts,
                            "decomposition returned zero atomic tasks"
                        );
                        continue;
                    }
                    self.answers.put(&reuse_key, &candidate).await;
                    plan = Some(candidate);
                    attempts_used = attempt;
                    break;
                }
            }
        }

        if self.dag_executor.is_none() {
            tracing::warn!(
                "process_goal_impl called without DagExecutor; returning ActionPlan without scheduling"
            );
        }

        let Some(plan) = plan else {
            // Exhausted: fail loudly instead of mummifying the originals.
            // Failed rows + a persistent alert make the dead-end visible;
            // signal watcher turns the firing alert into a fresh fix intent.
            let reason =
                format!("decomposition produced no executable tasks after {attempts} attempt(s)");
            return self
                .fail_submission(
                    cog_core::ALERT_RULE_DECOMPOSITION_EMPTY,
                    &goal_id,
                    attempts_used,
                    tasks,
                    reason,
                )
                .await;
        };

        // 分解给出的 id 只在这一次分解里唯一，而图持有的不变式是全局的：一个 id 只
        // 能命名一件活。计划面写出来的常常是 t1、t2、t3，于是第二道目标的分解在入图
        // 那一刻被整份拒掉——一个子任务都进不来，拒绝只落进部署器的一行日志里。
        // 2026-11-05 实测：外循环读到的每一条发现都停在这一步，「问过了」有读数、
        // 「交出去了」永远是 0。作用域取承载这道目标的那一行 id：它是提交方自己的
        // 稳定身份（同一个 URL 派生的同一个行、同一次重建的同一次提交），所以重投
        // 拿到的还是同一批 id，幂等不变。
        let plan = match tasks.first() {
            Some(goal_row) => Self::scope_plan(plan, &goal_row.id),
            None => plan,
        };

        // 「这道目标的答案落在哪一条上」必须由分解自己点出来，且只点一条：零条说明各片
        // 从不收口，两条以上说明没有哪一条承载答案。两种都不能挑一条顶上——挑错时读的人
        // 会把某一片的中间产物当成整道目标的答案。
        //
        // 这类分解不接重试：重试轮拿不到上一轮的判词（同一组入参再问一遍，问出来的还是
        // 同一份东西），所以直接走与「一点也没产出」相同的那条判退路，只是告警规则不同。
        let sinks = Self::sinks_of(&plan.tasks);
        if sinks.len() != 1 {
            let named = if sinks.is_empty() {
                "none".to_string()
            } else {
                sinks.join(", ")
            };
            let reason = format!(
                "decomposition named {} task(s) as the one carrying the goal's answer ({named}); \
                 it must name exactly one — when the work branches, one closing task has to \
                 combine the pieces into that answer",
                sinks.len()
            );
            return self
                .fail_submission(
                    cog_core::ALERT_RULE_DECOMPOSITION_SINK_COUNT,
                    &goal_id,
                    attempts_used,
                    tasks,
                    reason,
                )
                .await;
        }
        let sink_id = sinks.into_iter().next().expect("checked exactly one");

        // 一处结构缺陷就整份打回：父指针挂空、父子成环、工作包没有验收标准、
        // 声明的子节点不存在。这几种任务入图之后都长得像正常任务——会被调度、
        // 会跑完、会报 Completed——而它们缺的那一件（谁属于谁、怎样算做完）事后
        // 没有任何读面补得回来。与上面两条判退同一个形状：不重试、不降级，判词
        // 逐条点名是哪一片、差在哪。
        let defects = crate::wbs::check(&plan.tasks);
        if !defects.is_empty() {
            let reason = crate::wbs::summary(&defects);
            return self
                .fail_submission(
                    cog_core::ALERT_RULE_DECOMPOSITION_WBS,
                    &goal_id,
                    attempts_used,
                    tasks,
                    reason,
                )
                .await;
        }
        // 分解这一关过了：这个目标名下此前写下的判退行，条件已经不成立。
        self.resolve_decomposition_alerts(&goal_id).await;
        // 子任务在计划内部的父指针，映射到这一批的 id 上；计划没给父指针的挂在
        // 承载目标答案的那一行下面（一层）。两种都落在同一批注入里，所以父节点
        // 一定存在——这正是结构门判过的那一条。
        let plan_ids: std::collections::BTreeSet<&str> =
            plan.tasks.iter().map(|t| t.id.as_str()).collect();

        // Inject placeholders + children as ONE idempotent batch so a
        // partial write / crash is compensable on redelivery: originals are
        // non-executable hierarchy markers only when at least one child
        // exists, and duplicate rows are skipped rather than rejected.
        let mut all_injected_ids: Vec<String> = Vec::new();
        if let Some(ref dag) = self.dag_executor {
            let now = Utc::now();
            // 汇点的声明写在承载 `goal_id` 的那一行上——它也是下面每一条子任务的
            // `parent_task_id` 指向的那一行，读面正是从这一行取答案。
            let goal_row_id = tasks.first().map(|t| t.id.clone());
            // A goal that names a face hands that face to the work it is
            // decomposed into. Without this the children run outside every
            // face's reading: the face looks idle while its remediation is
            // running, and the pass would submit the same goal again tomorrow
            // with no way to see that the last one went somewhere. Ownership
            // travels with it for the same reason -- a goal submitted for one
            // unit's work must not come back as unassigned pieces every unit
            // may claim.
            // 提交人跟着同一份绑定走，理由比上面两条更硬：钱是子任务花的，而账上
            // 按人取数只能靠这一格。子任务要是丢了它，一次提交的钱就会落回「平台
            // 自己花的」，而这恰好是最容易被读成「没人该负责」的那一格。
            let goal_binding = tasks.first().map(|t| {
                (
                    t.face_id.clone(),
                    t.owner_unit.clone(),
                    t.submitted_by.clone(),
                )
            });
            // Priority travels with the work for the same reason the ownership
            // above does, and it is the one that decides *when* it runs: the
            // scheduler admits highest-priority first, so a child that fell
            // back to the default would rank behind every housekeeping row in
            // the graph even though the submission that asked for it said
            // otherwise. Clients state urgency on the goal they submit; the
            // pieces we broke it into are that same work.
            let goal_priority = tasks.first().map(|t| t.priority);
            // The ready lane travels with the work as well, and it decides more
            // than the priority above does: which queue a row publishes to is
            // this key alone. A stop-the-line goal broken into four pieces that
            // name no lane hands those pieces to the shared queue, where they
            // wait behind everything already there -- the standing the
            // submission asked for is gone at the first step, and the rows are
            // re-armed every stall window without ever starting. Measured on
            // CI-red remediation rows (2026-11-04): 11 of 11 children without a
            // lane never started, 4 of 4 with one ran.
            let goal_lane = tasks
                .first()
                .and_then(|t| t.input.get(cog_core::INPUT_READY_LANE))
                .and_then(|lane| lane.as_str())
                .map(str::to_string);
            // Ids of the original rows in submission order; every id after
            // these in `all_injected_ids` is a decomposed child.
            let placeholder_ids: Vec<String> = tasks.iter().map(|t| t.id.clone()).collect();
            let mut batch = Vec::new();
            for mut original in tasks {
                original.goal_id = Some(goal_id.clone());
                original.is_executable = false;
                if Some(&original.id) == goal_row_id.as_ref() {
                    original.sink_task_id = Some(sink_id.clone());
                }
                original.action_planner_meta = Some(cog_core::ActionPlannerMeta {
                    verified: true,
                    version: Some("1.0.0".into()),
                    note: Some("Original task preserved after decomposition".into()),
                    source: Some(cog_core::ActionPlannerSource::UserProvided),
                    confidence: None,
                    timestamp: Some(now),
                });
                all_injected_ids.push(original.id.clone());
                batch.push(original);
            }

            let source = cog_core::ActionPlannerSource::Decomposed;
            for at in &plan.tasks {
                let mut task = Self::atomic_task_to_task(at);
                task.goal_id = Some(goal_id.clone());
                if let Some(priority) = goal_priority {
                    task.priority = priority;
                }
                if let Some((face_id, owner_unit, submitted_by)) = &goal_binding {
                    task.face_id = face_id.clone();
                    task.owner_unit = owner_unit.clone();
                    task.submitted_by = submitted_by.clone();
                }
                // A child that named its own lane keeps it; one that named none
                // is standing where its goal stands, not in the default queue.
                if let Some(lane) = goal_lane.as_ref() {
                    if let serde_json::Value::Object(input) = &mut task.input {
                        input
                            .entry(cog_core::INPUT_READY_LANE.to_string())
                            .or_insert_with(|| serde_json::Value::String(lane.clone()));
                    }
                }
                task.parent_task_id = match at.parent_id.as_deref() {
                    Some(parent) if plan_ids.contains(parent) => Some(parent.to_string()),
                    // 计划内部的父指针指向批外已由结构门判退，走不到这里；没给父
                    // 指针的顶层工作包挂在目标行下面，读面才有一棵树可看。
                    _ => all_injected_ids.first().cloned(),
                };
                task.action_planner_meta = Some(cog_core::ActionPlannerMeta {
                    verified: true,
                    version: Some("1.0.0".into()),
                    note: Some(format!(
                        "Decomposed by ActionPlanner (source: {:?})",
                        source
                    )),
                    source: Some(source.clone()),
                    confidence: None,
                    timestamp: Some(now),
                });
                all_injected_ids.push(task.id.clone());
                batch.push(task);
            }
            let queued = dag.add_tasks_batch(batch).await?;
            let child_ids = &all_injected_ids[placeholder_ids.len()..];
            // 计划基线紧跟在入图之后写，而且只写真正进了图的那几条：被同 id 顶掉的
            // 子任务是别人已经排好期的活，替它重写基线就是把别人那份计划覆盖掉。
            //
            // 写失败不回滚入图——任务已经在跑了，为了一行计划把工作撤回去是更坏的
            // 结果；留一条具名告警，读面那边这些任务显示成未排期，说实话。
            if let Some(backend) = self.state_backend.as_ref() {
                let placed: Vec<&AtomicTask> = plan
                    .tasks
                    .iter()
                    .filter(|at| child_ids.contains(&at.id) && queued.contains(&at.id))
                    .collect();
                if !placed.is_empty() {
                    let baseline_rev =
                        format!("{}{}", DECOMPOSITION_BASELINE_REV, now.to_rfc3339());
                    let plans = Self::plan_baselines(
                        &self.workspace_id,
                        &placed.iter().map(|at| (*at).clone()).collect::<Vec<_>>(),
                        &baseline_rev,
                        now,
                    );
                    for plan_row in &plans {
                        if let Err(e) = backend.save_task_plan(plan_row).await {
                            tracing::warn!(
                                task_id = %plan_row.task_id,
                                workspace_id = %plan_row.workspace_id,
                                error = %e,
                                "decomposed task queued but its plan baseline was not stored; \
                                 the gantt will read it as unplanned"
                            );
                        }
                    }
                }
            }
            for held in all_injected_ids.iter().filter(|id| !queued.contains(id)) {
                let status = Self::held_status(dag.as_ref(), held).await;
                tracing::warn!(
                    task_id = %held,
                    status = %status,
                    "decomposed submission held by an existing task; nothing was queued"
                );
            }
            // Never leave a freshly committed non-executable placeholder
            // without a child. add_tasks_batch skips duplicate ids, so on a
            // re-drive / id collision the placeholder can be newly queued
            // while every child row is held: the childless-Pending state the
            // orphan reconciler only finds after the stall threshold. Check
            // real DAG state (not the returned queued list): a child that
            // was already there keeps an idempotent replay a no-op.
            let stranded = Self::stranded_placeholders(
                dag.as_ref(),
                &goal_id,
                child_ids,
                &placeholder_ids,
                &queued,
            )
            .await;
            if !stranded.is_empty() {
                let held_children: Vec<&str> = child_ids
                    .iter()
                    .filter(|id| !queued.contains(id))
                    .map(String::as_str)
                    .collect();
                let reason = format!(
                    "decomposition placeholder committed without a child present in the DAG; \
                     child rows were held as duplicates or dropped at injection [{}]",
                    held_children.join(", ")
                );
                tracing::error!(
                    goal_id = %goal_id,
                    placeholders = ?stranded.iter().map(|t| t.id.clone()).collect::<Vec<_>>(),
                    "{reason}"
                );
                // add_tasks_batch never upserts, so take the Pending row out
                // and re-add it Failed: a terminal verdict instead of a row
                // that nothing schedules and nothing fails, plus a persistent
                // alert that re-drives the work immediately rather than after
                // the orphan reconciler's stall threshold.
                let now = Utc::now();
                let mut failed_rows = Vec::with_capacity(stranded.len());
                let mut failed_ids = Vec::with_capacity(stranded.len());
                for mut row in stranded {
                    let id = row.id.clone();
                    if dag.delete_task(&id).await.is_err() {
                        // The row could not be replaced; leave it Pending for
                        // the orphan reconciler instead of dropping it entirely.
                        continue;
                    }
                    row.status = cog_core::TaskStatus::Failed;
                    row.is_executable = false;
                    row.error = Some(reason.clone());
                    row.updated_at = now;
                    failed_ids.push(id.clone());
                    self.fire_decomposition_alert(
                        cog_core::ALERT_RULE_DECOMPOSITION_ORPHANED,
                        &goal_id,
                        Some(&row),
                        attempts_used,
                        &reason,
                    )
                    .await;
                    failed_rows.push(row);
                }
                let failed_queued = dag.add_tasks_batch(failed_rows).await?;
                let mut answer: Vec<String> = queued
                    .iter()
                    .filter(|id| !failed_ids.contains(id))
                    .cloned()
                    .collect();
                answer.extend(failed_queued);
                return Ok(answer);
            }
            tracing::info!(
                goal = %goal,
                requested = %all_injected_ids.len(),
                queued = %queued.len(),
                "Goal decomposed and injected into DagExecutor"
            );
            return Ok(queued);
        }

        Ok(Vec::new())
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
        goal_id: &str,
        row: Option<&Task>,
        attempts: u32,
        reason: &str,
    ) {
        let task_id = row.map(|t| t.id.as_str());
        let task_part = task_id.unwrap_or("-");
        let dedup_key = format!("{rule}:{goal_id}:{task_part}");
        let message = format!(
            "goal {goal_id} task {task_part}: {reason}; self-discovery will re-drive the work via a new intent"
        );
        let mut labels = serde_json::json!({
            "goal_id": goal_id,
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
    async fn resolve_decomposition_alerts(&self, goal_id: &str) {
        let Some(sink) = self.alert_sink().await else {
            return;
        };
        for rule in [
            cog_core::ALERT_RULE_DECOMPOSITION_EMPTY,
            cog_core::ALERT_RULE_DECOMPOSITION_SINK_COUNT,
            cog_core::ALERT_RULE_DECOMPOSITION_WBS,
            cog_core::ALERT_RULE_DECOMPOSITION_ORPHANED,
        ] {
            // dedup_key 是 `{rule}:{goal_id}:{task_id}`，三段都按原样拼出来再比前缀：
            // 只比 `goal_id` 会连别的规则的行一起关掉，只比规则会把别的目标关掉。
            let ours = format!("{rule}:{goal_id}:");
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
                        goal_id,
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
        goal_id: &str,
        attempts: u32,
        tasks: Vec<Task>,
        reason: String,
    ) -> SFResult<Vec<String>> {
        tracing::error!(rule = %rule, goal_id = %goal_id, "{reason}");
        self.fire_decomposition_alert(rule, goal_id, tasks.first(), attempts, &reason)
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
            original.goal_id = Some(goal_id.to_string());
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

    #[test]
    fn decompose_id_prefers_caller_identity_over_goal_text() {
        let hints = vec![hint_task("github-issue-56")];
        let a = ActionPlanOrchestrator::decompose_task_id(
            "Investigate backlog: 33 tasks pending",
            Some(&hints),
        );
        let b = ActionPlanOrchestrator::decompose_task_id(
            "Investigate backlog: 41 tasks pending",
            Some(&hints),
        );
        assert_eq!(a, b);
        assert!(a.starts_with("decompose-"));
        assert_eq!(a.len(), "decompose-".len() + 16);
    }

    #[test]
    fn decompose_id_normalizes_whitespace_when_no_hints() {
        let a = ActionPlanOrchestrator::decompose_task_id("Audit this\nrepo  for defects", None);
        let b = ActionPlanOrchestrator::decompose_task_id("Audit this repo for defects", None);
        assert_eq!(a, b);
    }

    #[test]
    fn decompose_id_differs_for_different_goals() {
        let a = ActionPlanOrchestrator::decompose_task_id("Fix issue 56", None);
        let b = ActionPlanOrchestrator::decompose_task_id("Fix issue 57", None);
        assert_ne!(a, b);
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
            delivers: None,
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

    #[tokio::test]
    async fn test_pattern_db_eviction_by_size() {
        // Cap to 2; insert 4 distinct patterns; only the 2 highest-scoring
        // (or most-recent on ties) should remain.
        let _provider = Arc::new(MockDecompositionProvider::new(vec![
            r#"{"analysis":"a","specification":"s","design":"d","tasks":[{"id":"t1","name":"Task 1","task_type":"s1","input":{},"blocked_by":[]}]}"#.into(),
        ]));
        let orchestrator = ActionPlanOrchestrator::new()
            .with_task_executor(make_mock_executor())
            .with_max_pattern_db_size(2);
        let registry = SkillRegistry::from_skills(vec![Skill {
            id: "s1".into(),
            name: "s1".into(),
            description: "s1".into(),
            tools: vec![],
            complexity_score: 1,
            blocked_by: vec![],
            blocks: vec![],
        }]);
        orchestrator
            .decompose_goal("alpha task", &registry, None)
            .await
            .unwrap();
        orchestrator
            .decompose_goal("bravo task", &registry, None)
            .await
            .unwrap();
        orchestrator
            .decompose_goal("charlie task", &registry, None)
            .await
            .unwrap();
        orchestrator
            .decompose_goal("delta task", &registry, None)
            .await
            .unwrap();
        assert_eq!(orchestrator.pattern_db().await.len(), 2);
    }

    #[tokio::test]
    async fn test_pattern_db_dedup_on_high_similarity() {
        // The first decompose inserts a pattern. A second decompose for the
        // same goal should refresh that pattern rather than insert a duplicate.
        let _provider = Arc::new(MockDecompositionProvider::new(vec![
            r#"{"analysis":"a","specification":"s","design":"d","tasks":[{"id":"t1","name":"Task 1","task_type":"s1","input":{},"blocked_by":[]}]}"#.into(),
        ]));
        let orchestrator = ActionPlanOrchestrator::new().with_task_executor(make_mock_executor());
        let registry = SkillRegistry::from_skills(vec![Skill {
            id: "s1".into(),
            name: "s1".into(),
            description: "s1".into(),
            tools: vec![],
            complexity_score: 1,
            blocked_by: vec![],
            blocks: vec![],
        }]);
        orchestrator
            .decompose_goal("build a website", &registry, None)
            .await
            .unwrap();
        let initial_created = orchestrator.pattern_db().await[0].created_at;
        // Sleep to ensure last_used would advance if updated.
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        orchestrator
            .decompose_goal("build a website", &registry, None)
            .await
            .unwrap();
        let db = orchestrator.pattern_db().await;
        assert_eq!(db.len(), 1);
        // created_at unchanged, last_used advanced.
        assert_eq!(db[0].created_at, initial_created);
        assert!(db[0].last_used >= initial_created);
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

    /// 没接执行器就没有东西能分解目标——这跟表里有没有行是两件事。
    #[tokio::test]
    async fn decomposition_without_a_task_executor_errors() {
        let registry = SkillRegistry::new();
        let orchestrator = ActionPlanOrchestrator::new();
        let result = orchestrator
            .decompose_goal("do something", &registry, None)
            .await;
        assert!(result.is_err());
    }

    /// 空表是合法状态：没有登记哪类手，planner 就点一个通用执行器种类。
    #[tokio::test]
    async fn an_empty_executor_table_still_decomposes() {
        let registry = SkillRegistry::new();
        assert!(registry.get_all().is_empty());
        let orchestrator = ActionPlanOrchestrator::new().with_task_executor(make_mock_executor());
        let plan = orchestrator
            .decompose_goal("do something", &registry, None)
            .await
            .expect("an empty table must not block a goal");
        assert_eq!(plan.tasks.len(), 1);
        assert!(plan.skills.is_empty());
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

    /// 分解载荷交给 planner 的是执行器清单：键名说清「交给哪类手」，每条给的是种类。
    #[tokio::test]
    async fn the_decomposition_payload_hands_the_planner_the_executor_table() {
        let executor = Arc::new(CapturingTaskExecutor {
            seen: std::sync::Mutex::new(None),
            atomic_tasks: vec![atomic_task("t1")],
        });
        let orchestrator = ActionPlanOrchestrator::new().with_task_executor(executor.clone());
        let mut registry = SkillRegistry::new();
        registry.insert_skill_config(cog_core::SkillConfig {
            skill_id: "planner".into(),
            name: "Planner".into(),
            role_type: "planner".into(),
        });

        orchestrator
            .decompose_goal("build a website", &registry, None)
            .await
            .unwrap();

        let seen = executor
            .seen
            .lock()
            .unwrap()
            .clone()
            .expect("the executor must have been handed a task");
        let rows = seen
            .input
            .get("executors")
            .expect("the payload must name the executor table")
            .as_array()
            .expect("the executor table must render as a list");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["id"], "planner");
        assert_eq!(
            rows[0]["description"], "planner",
            "交给 planner 的是这一行的种类，不是一段能力描述"
        );
        assert!(
            seen.input.get("skills").is_none(),
            "旧键名没有读者之后不该还留在载荷里"
        );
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
            delivers: None,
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

    /// 分解说的那一句，原样走到任务行的记录上；没说就是「没人说」。
    ///
    /// 这一段是「让平台自己的生产者写声明」的第一处：计划知道每一片交什么，
    /// 让它说，而不是让派发时按 `skill_id` 反推。反推出来的形状换个座位接手就变，
    /// 正是这套改动要清掉的那种待遇。
    #[test]
    fn the_decomposition_states_what_each_package_delivers() {
        let stated = ActionPlanOrchestrator::atomic_task_to_task(&AtomicTask {
            delivers: Some("judgement".into()),
            ..atomic_task_with_skill("t", "evaluator")
        });
        assert_eq!(stated.deliverable(), cog_core::Deliverable::Judgement);
        assert_eq!(
            stated.deliverable_declaration(),
            cog_core::DeliverableDeclaration::Stated {
                conclusion: cog_core::Deliverable::Judgement,
                by: None,
                via: cog_core::StatementVia::Delivers,
            }
        );

        // 不说就不猜：座位是 evaluator 也不把交付物推成判词。
        let silent =
            ActionPlanOrchestrator::atomic_task_to_task(&atomic_task_with_skill("t", "evaluator"));
        assert_eq!(silent.deliverable(), cog_core::Deliverable::Unstated);

        // 说出来但不在闭集里：记成读不出来，不退回旧键，也不改写成一个形状。
        let misspelled = ActionPlanOrchestrator::atomic_task_to_task(&AtomicTask {
            delivers: Some("review".into()),
            ..atomic_task_with_skill("t", "evaluator")
        });
        assert!(
            matches!(
                misspelled.deliverable_declaration(),
                cog_core::DeliverableDeclaration::Unreadable { .. }
            ),
            "闭集外的词被读成了：{:?}",
            misspelled.deliverable_declaration()
        );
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

    /// 池宣布无人可服务时，分解不能把这一次调用发出去：那个请求在窗口回来之前
    /// 不可能成功，发出去只是把同一笔花销再付一遍，还把「等窗口」变成「一直在试」。
    /// 拒绝要带上池自报的下次探测时刻，否则消费侧只能按自己的节拍重来。
    #[tokio::test]
    async fn an_unavailable_pool_refuses_the_decomposition_without_spending_a_call() {
        let executor = Arc::new(CountingExecutor::default());
        let now = chrono::Utc::now().timestamp();
        let status = cog_core::LlmPoolStatus {
            unavailable: true,
            next_attempt_unix: now + 7_500,
            unavailable_upstreams: vec!["https://api.kimi.com/coding/v1|k3".into()],
            pool_size: 2,
            ..Default::default()
        };
        let planner = ActionPlanOrchestrator::new().with_task_executor(executor.clone());
        planner.attach_pool_status_source(Arc::new(FixedPoolStatus(Some(status))));

        let registry = SkillRegistry::new();
        let err = planner
            .process_goal_impl(
                "work the change backlog",
                vec![hint_task("sig-pool-1")],
                &registry,
            )
            .await
            .expect_err("a pool with no serving member must refuse before spending a call");

        assert_eq!(
            executor.calls.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "the decomposition call must not be issued into a pool that declared nothing can serve it"
        );
        assert!(
            err.upstream_failure().is_some(),
            "the refusal has to be the environment's, not the request's: {err}"
        );
        let wait = err
            .retry_after_secs()
            .expect("the pool's own next-probe time must travel with the refusal");
        assert!(
            (7_400..=7_500).contains(&wait),
            "the stated wait is the pool's clock, not a policy backoff: {wait}"
        );
    }

    /// 池健康（或读不到）时分解照常——准入面「读不到不等于关窗」的同一个口径。
    #[tokio::test]
    async fn a_serving_pool_lets_the_decomposition_through() {
        let executor = Arc::new(CountingExecutor::default());
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(executor.clone())
            .with_decomposition_max_attempts(1);
        planner.attach_pool_status_source(Arc::new(FixedPoolStatus(Some(
            cog_core::LlmPoolStatus::default(),
        ))));

        let registry = SkillRegistry::new();
        let _ = planner
            .process_goal_impl(
                "work the change backlog",
                vec![hint_task("sig-pool-2")],
                &registry,
            )
            .await;

        assert_eq!(
            executor.calls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "a healthy pool must not stop the decomposition"
        );
    }

    /// 同一道目标的重投不重复问模型：窗口内第二遍直接用上一份非空计划。
    ///
    /// `decompose-75304847f8e9e3a5` 这条目标在 90 分钟里被分解了 54 次（实测 2026-11-05），
    /// 每一次都成功返回同一件事。
    /// 重投问的是同一个问题，答案照抄上一份就够了。
    #[tokio::test]
    async fn a_redelivered_goal_reuses_the_decomposition_this_window_already_answered() {
        let executor = Arc::new(CountingPlanExecutor::default());
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(executor.clone())
            .with_decomposition_max_attempts(1);
        let registry = SkillRegistry::new();
        let asked = || executor.calls.load(std::sync::atomic::Ordering::SeqCst);

        for round in 1..=2 {
            planner
                .process_goal_impl(
                    "work the change backlog",
                    vec![hint_task("change-ledger-807967ed073dbd9b")],
                    &registry,
                )
                .await
                .expect("a decomposition with a non-empty plan must get through");
            assert_eq!(
                asked(),
                1,
                "round {round} of the same goal must not ask the model again"
            );
        }

        // 换一道目标就是另一个问题：缓存不能把别人的答案借给它。
        planner
            .process_goal_impl(
                "work the other backlog",
                vec![hint_task("change-ledger-8a8ab887fefa3933")],
                &registry,
            )
            .await
            .expect("a different goal must decompose on its own answer");
        assert_eq!(asked(), 2, "a different goal must be asked separately");
    }

    /// 复用窗口设成 0 就是不复用：关掉之后每一次都真的去问。
    #[tokio::test]
    async fn a_zero_window_means_every_delivery_asks_again() {
        let executor = Arc::new(CountingPlanExecutor::default());
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(executor.clone())
            .with_decomposition_max_attempts(1)
            .with_answer_reuse_ttl_secs(0);
        let registry = SkillRegistry::new();

        for _ in 0..2 {
            planner
                .process_goal_impl(
                    "work the change backlog",
                    vec![hint_task("change-ledger-1")],
                    &registry,
                )
                .await
                .expect("a decomposition with a non-empty plan must get through");
        }

        assert_eq!(
            executor.calls.load(std::sync::atomic::Ordering::SeqCst),
            2,
            "with the window closed each delivery has to ask again"
        );
    }

    /// 已经在图里的目标不再分解：行 id 就是它的身份，第一次提交就把那一行连同
    /// 分解出的子任务放进去了。
    ///
    /// 面漂移每两分钟把同一条补救目标再交一次。第二次起这条提交在入图时被整体
    /// 拒掉——同一个 id 带着两份不同的内容，图里那份已经被第一次提交改写成不可
    /// 执行的目标行——而拒绝之前先付了一次完整分解。2026-11-05 实测：这条路径
    /// 一天在一个面上就花了上百次分解，一次也没排上新活。
    #[tokio::test]
    async fn a_goal_whose_row_is_already_in_the_graph_is_not_decomposed_again() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-held-goal".to_string()));
        let executor = Arc::new(CountingPlanExecutor::default());
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(executor.clone())
            .with_dag_executor(dag.clone())
            .with_decomposition_max_attempts(1);
        let registry = SkillRegistry::new();
        let asked = || executor.calls.load(std::sync::atomic::Ordering::SeqCst);
        let goal = "face-gap: CI/构建/部署 drifted_binding";

        let first = planner
            .process_goal_impl(goal, vec![hint_task("face-gap-CI-1")], &registry)
            .await
            .expect("the first submission decomposes and lands");
        assert!(!first.is_empty(), "the first submission must queue work");
        assert_eq!(asked(), 1);

        let second = planner
            .process_goal_impl(goal, vec![hint_task("face-gap-CI-1")], &registry)
            .await
            .expect("a goal already in the graph is a no-op, not a refusal");
        assert!(
            second.is_empty(),
            "nothing new is queued when the goal is already held"
        );
        assert_eq!(
            asked(),
            1,
            "the graph already holds this goal; do not ask the model again"
        );
        assert!(
            dag.get_task("face-gap-CI-1").await.is_some(),
            "the held row stays the row the first submission wrote"
        );
    }

    /// 读不到那一行时，这一问没有答案：不能按「没这一行」去分解。
    ///
    /// 上一笔的判据只防住了「已经在图里」那一支；读口一坏，同一条面漂移目标每次
    /// 重投都会先付一次完整分解——而这一问本来就是为拦住这笔开销加的。
    #[tokio::test]
    async fn a_goal_whose_row_cannot_be_read_is_not_decomposed_again() {
        let inner = Arc::new(crate::DagExecutor::new("ws-unreadable-goal".to_string()));
        let dag: Arc<dyn cog_core::DagExecutor> = inner.clone();
        let executor = Arc::new(CountingPlanExecutor::default());
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(executor.clone())
            .with_dag_executor(dag)
            .with_decomposition_max_attempts(1);
        let registry = SkillRegistry::new();
        let asked = || executor.calls.load(std::sync::atomic::Ordering::SeqCst);
        let goal = "face-gap: CI/构建/部署 drifted_binding";

        planner
            .process_goal_impl(goal, vec![hint_task("face-gap-CI-1")], &registry)
            .await
            .expect("the first submission decomposes and lands");
        assert_eq!(asked(), 1);

        inner.fail_task_reads_of("face-gap-CI-1");
        let second = planner
            .process_goal_impl(goal, vec![hint_task("face-gap-CI-1")], &registry)
            .await;
        assert!(
            second.is_err(),
            "a read that did not happen must not be answered as 'not planned yet'"
        );
        assert_eq!(asked(), 1, "no second decomposition may be paid for");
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

    #[tokio::test]
    async fn empty_decomposition_fails_originals_and_fires_alert() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-empty-decomp".to_string()));
        let sink: Arc<RecordingAlertSink> = Arc::new(RecordingAlertSink::default());
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(Arc::new(ScriptedAtomicExecutor {
                replies: std::sync::Mutex::new(vec![vec![]]),
            }))
            .with_dag_executor(dag.clone())
            .with_decomposition_max_attempts(1);
        planner.attach_alert_sink(sink.clone()).await;

        let registry = SkillRegistry::new();
        let original = hint_task("sig-alert-1");
        let ids = planner
            .process_goal_impl("fix firing alert", vec![original], &registry)
            .await
            .expect("exhausted decomposition acks with failed originals");

        assert_eq!(ids, vec!["sig-alert-1".to_string()]);
        let stored = dag.get_task("sig-alert-1").await.expect("original stored");
        assert_eq!(stored.status, cog_core::TaskStatus::Failed);
        assert!(!stored.is_executable);
        assert!(stored
            .error
            .as_deref()
            .is_some_and(|e| e.contains("no executable tasks")));
        let calls = sink.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].0);
        assert_eq!(calls[0].1, cog_core::ALERT_RULE_DECOMPOSITION_EMPTY);
        assert!(calls[0].2.ends_with(":sig-alert-1"));
    }

    /// A rejected decomposition carries the face the goal serves, beside the
    /// goal it came from. Without it the alert row answers only "a goal failed
    /// to decompose" — the ownership reading labels such a row `no_face`, and
    /// nothing in the system can say which unit moves. 2026-11-02: two firing
    /// rows read `decomposition_wbs`/`no_face` for exactly this reason.
    #[tokio::test]
    async fn a_rejected_decomposition_alert_names_the_face_the_goal_serves() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-face-on-alert".to_string()));
        let sink: Arc<RecordingAlertSink> = Arc::new(RecordingAlertSink::default());
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(Arc::new(ScriptedAtomicExecutor {
                replies: std::sync::Mutex::new(vec![vec![]]),
            }))
            .with_dag_executor(dag.clone())
            .with_decomposition_max_attempts(1);
        planner.attach_alert_sink(sink.clone()).await;

        let mut original = hint_task("sig-face-1");
        original.face_id = Some("任务管理".to_string());

        let registry = SkillRegistry::new();
        planner
            .process_goal_impl("fix firing alert", vec![original], &registry)
            .await
            .expect("exhausted decomposition acks with failed originals");

        let drafts = sink.drafts.lock().unwrap();
        assert_eq!(drafts.len(), 1);
        assert_eq!(
            drafts[0].labels.get(cog_core::ALERT_FACE_LABEL),
            Some(&serde_json::json!("任务管理")),
            "labels: {}",
            drafts[0].labels
        );
    }

    /// A goal that serves no face leaves the label off entirely. An empty
    /// value would be read as a face named "", which is worse than saying the
    /// row carries none: the reader has a bucket for "no face" and none for
    /// "a face nobody declared".
    #[tokio::test]
    async fn a_rejected_decomposition_alert_leaves_the_face_off_when_there_is_none() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-face-absent".to_string()));
        let sink: Arc<RecordingAlertSink> = Arc::new(RecordingAlertSink::default());
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(Arc::new(ScriptedAtomicExecutor {
                replies: std::sync::Mutex::new(vec![vec![]]),
            }))
            .with_dag_executor(dag.clone())
            .with_decomposition_max_attempts(1);
        planner.attach_alert_sink(sink.clone()).await;

        let registry = SkillRegistry::new();
        planner
            .process_goal_impl("fix firing alert", vec![hint_task("sig-face-2")], &registry)
            .await
            .expect("exhausted decomposition acks with failed originals");

        let drafts = sink.drafts.lock().unwrap();
        assert_eq!(drafts.len(), 1);
        assert!(
            drafts[0].labels.get(cog_core::ALERT_FACE_LABEL).is_none(),
            "labels: {}",
            drafts[0].labels
        );
    }

    #[tokio::test]
    async fn an_empty_decomposition_alert_bounds_the_input_it_quotes() {
        // The label is what self-discovery inlines into the next goal, which
        // becomes the next task's input — so it may only carry an excerpt the
        // reader can see inline, never the whole input.
        let dag: Arc<dyn cog_core::DagExecutor> = Arc::new(crate::DagExecutor::new(
            "ws-empty-decomp-labels".to_string(),
        ));
        let sink: Arc<RecordingAlertSink> = Arc::new(RecordingAlertSink::default());
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(Arc::new(ScriptedAtomicExecutor {
                replies: std::sync::Mutex::new(vec![vec![]]),
            }))
            .with_dag_executor(dag.clone())
            .with_decomposition_max_attempts(1);
        planner.attach_alert_sink(sink.clone()).await;

        let registry = SkillRegistry::new();
        let mut original = hint_task("sig-alert-big");
        original.input = serde_json::json!({ "goal": "刷新接口未区分访问令牌".repeat(5000) });
        planner
            .process_goal_impl("fix firing alert", vec![original], &registry)
            .await
            .expect("exhausted decomposition acks with failed originals");

        let drafts = sink.drafts.lock().unwrap();
        let labels = &drafts
            .first()
            .expect("the empty decomposition must alert")
            .labels;
        let carried = labels["task_goal"]
            .as_str()
            .expect("the excerpt is a string");
        assert!(
            carried.chars().count() <= cog_core::ALERT_LABEL_VALUE_MAX_CHARS + 1,
            "the alert label is what the next task input embeds: {} chars",
            carried.chars().count()
        );
        assert!(carried.ends_with('…'));
        assert!(
            labels.get(crate::LABEL_ORIGINAL_INPUT).is_none(),
            "the whole input must not survive as a label"
        );
    }

    /// 分解成功时，这个目标名下还开着的判退行必须被关掉。
    ///
    /// 告警是「这件事此刻坏着」的断言，不是日记：判退写了一行之后没有任何一步会
    /// 回头关它，于是重分解成功后这一行还亮着，读到的人只会看见「还在坏」。
    /// 2026-11-02 实测两行 `decomposition_wbs` 就是这么停在前一晚的。
    ///
    /// 这一格同时钉住**不关别人的**：同一个目标名下的别的规则、别的目标名下的同一
    /// 条规则，都不许跟着一起消失。
    #[tokio::test]
    async fn a_successful_decomposition_resolves_its_own_open_verdict_rows() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-resolve-verdict".to_string()));
        let mut package = atomic_task("child-1");
        package.acceptance = vec!["接口对这条请求返回 200".into()];

        let sink: Arc<RecordingAlertSink> = Arc::new(RecordingAlertSink::default());
        let row = |rule: &str, dedup: &str| cog_core::PersistedAlert {
            rule: rule.to_string(),
            dedup_key: dedup.to_string(),
            severity: "warning".into(),
            state: "firing".into(),
            message: "m".into(),
            labels: serde_json::json!({}),
            fired_at: chrono::Utc::now(),
            last_seen_at: None,
            acknowledged_at: None,
            acknowledged_by: None,
        };
        {
            let mut open = sink.open.lock().unwrap();
            // 这一行该关：同一条规则 + 同一个目标。
            open.push(row(
                cog_core::ALERT_RULE_DECOMPOSITION_WBS,
                "decomposition_wbs:goal-resolve:goal-row",
            ));
            // 同一个目标、别的规则：分解成功与它无关。
            open.push(row(
                "retry_exhausted",
                "retry_exhausted:goal-resolve:goal-row",
            ));
            // 同一条规则、别的目标：别人的判退还在。
            open.push(row(
                cog_core::ALERT_RULE_DECOMPOSITION_WBS,
                "decomposition_wbs:goal-other:goal-row",
            ));
        }

        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(Arc::new(ScriptedAtomicExecutor {
                replies: std::sync::Mutex::new(vec![vec![package]]),
            }))
            .with_dag_executor(dag)
            .with_decomposition_max_attempts(1);
        planner.attach_alert_sink(sink.clone()).await;

        let mut goal_row = hint_task("goal-row");
        goal_row.goal_id = Some("goal-resolve".into());
        let registry = SkillRegistry::new();
        planner
            .process_goal_impl("ship it", vec![goal_row], &registry)
            .await
            .expect("这一片过得了分解门");

        let calls = sink.calls.lock().unwrap();
        let resolved: Vec<&(bool, String, String)> = calls
            .iter()
            .filter(|(condition, _, _)| !*condition)
            .collect();
        assert_eq!(
            resolved.len(),
            1,
            "只该关掉同一目标同一族的那一行：{calls:?}"
        );
        assert_eq!(
            resolved[0].2,
            "decomposition_wbs:goal-resolve:goal-row".to_string()
        );
    }

    #[tokio::test]
    async fn nonempty_decomposition_injects_placeholder_and_child_in_one_batch() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-nonempty-decomp".to_string()));
        let sink: Arc<RecordingAlertSink> = Arc::new(RecordingAlertSink::default());
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(Arc::new(ScriptedAtomicExecutor {
                replies: std::sync::Mutex::new(vec![vec![atomic_task("child-1")]]),
            }))
            .with_dag_executor(dag.clone())
            .with_decomposition_max_attempts(2);
        planner.attach_alert_sink(sink.clone()).await;

        let registry = SkillRegistry::new();
        let ids = planner
            .process_goal_impl(
                "fix firing alert",
                vec![hint_task("sig-alert-2")],
                &registry,
            )
            .await
            .unwrap();
        assert_eq!(
            ids,
            vec!["sig-alert-2".to_string(), scoped("sig-alert-2", "child-1")]
        );

        let parent = dag.get_task("sig-alert-2").await.unwrap();
        assert_eq!(parent.status, cog_core::TaskStatus::Pending);
        assert!(!parent.is_executable);
        let child = dag
            .get_task(&scoped("sig-alert-2", "child-1"))
            .await
            .unwrap();
        assert_eq!(child.status, cog_core::TaskStatus::Pending);
        assert!(child.is_executable);
        assert_eq!(child.parent_task_id.as_deref(), Some("sig-alert-2"));
        assert_eq!(child.goal_id, parent.goal_id);
        assert!(sink.calls.lock().unwrap().is_empty());
    }

    /// 停线单被拆成几件活之后，那几件活仍然站在停线上。
    ///
    /// 排在哪个就绪队列只由输入里那一格决定，别的地方都决定不了它。拆出来的子任务
    /// 丢掉这一格，就是整份工作退回共享队列，排在已经积压的几百条后面——提交时说的
    /// 「这一版比什么都该先跑」在第一步就没了，而这些行此后每过一个停摆窗被重新
    /// 排上、又从来没开始过。反例半边同样要断言：普通目标不因为有一个停线目标存在
    /// 就跟着上停线。
    #[tokio::test]
    async fn a_stop_the_line_goal_hands_its_lane_to_the_work_it_is_broken_into() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-decomp-lane".to_string()));
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(Arc::new(ScriptedAtomicExecutor {
                // 两份计划，一份给停线目标，一份给普通目标。
                replies: std::sync::Mutex::new(vec![vec![atomic_task("child-1")]; 2]),
            }))
            .with_dag_executor(dag.clone())
            .with_decomposition_max_attempts(1);
        let registry = SkillRegistry::new();

        let mut stop_the_line = hint_task("ci-red-row");
        stop_the_line.input[cog_core::INPUT_READY_LANE] =
            serde_json::json!(cog_core::READY_LANE_STOP_THE_LINE);
        for goal in [stop_the_line, hint_task("ordinary-row")] {
            let row = goal.id.clone();
            planner
                .process_goal_impl("fix the red build", vec![goal], &registry)
                .await
                .expect("这一片过得了分解门");
            let child = dag
                .get_task(&scoped(&row, "child-1"))
                .await
                .expect("拆出来的那一件活进了图");
            let lane = child.input.get(cog_core::INPUT_READY_LANE);
            if row == "ci-red-row" {
                assert_eq!(
                    lane.and_then(|lane| lane.as_str()),
                    Some(cog_core::READY_LANE_STOP_THE_LINE),
                    "停线单拆出来的活丢了停线身份，就退回共享队列排在积压后面：\
                     提交时说的优先级在第一步就没了"
                );
            } else {
                assert_eq!(
                    lane, None,
                    "普通目标拆出来的活不该自己长出一条停线：它是被另一个目标带出来的"
                );
            }
        }
    }

    /// 两份分解各自写 `t1` 时，两张单子都进得了图。
    ///
    /// 分解只保证 id 在自己这一份计划里唯一，图的不变式是「一个 id 只能命名一件
    /// 活」；同一份分解被送到两道不同的目标上时，两个 `t1` 会互相挤掉，第二份整份
    /// 被拒——2026-11-05 生产实测外循环的每一条发现都停在这一步。
    #[tokio::test]
    async fn two_goals_whose_plans_name_the_same_piece_both_reach_the_graph() {
        let plan = || {
            let mut first = atomic_task("t1");
            first.blocks = vec!["t2".into()];
            let mut second = atomic_task("t2");
            second.blocked_by = vec!["t1".into()];
            vec![first, second]
        };
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-two-goals".to_string()));
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(Arc::new(ScriptedAtomicExecutor {
                replies: std::sync::Mutex::new(vec![plan(), plan()]),
            }))
            .with_dag_executor(dag.clone())
            .with_decomposition_max_attempts(1);

        let registry = SkillRegistry::new();
        for goal_row in ["outward-a", "outward-b"] {
            if let Err(e) = planner
                .process_goal_impl("read this page", vec![hint_task(goal_row)], &registry)
                .await
            {
                panic!("{goal_row} 的分解被整份拒掉了：两份计划都写 t1 不该互相挤掉：{e:?}");
            }
        }

        let b_t2 = dag.get_task(&scoped("outward-b", "t2")).await.unwrap();
        assert_eq!(
            b_t2.blocked_by,
            vec![scoped("outward-b", "t1")],
            "依赖必须指向同一份计划里的那一件活，不能指到另一道目标的同名任务上"
        );
        let a_t1 = dag.get_task(&scoped("outward-a", "t1")).await.unwrap();
        assert_eq!(a_t1.blocks, vec![scoped("outward-a", "t2")]);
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

    /// 分解给出的唯一收口任务要写在目标行上：读面（网关视图、评测桥）据这条声明取答案。
    #[tokio::test]
    async fn the_goal_row_declares_the_one_task_carrying_the_answer() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-sink-decl".to_string()));
        let mut second = atomic_task("child-2");
        second.blocked_by = vec!["child-1".into()];
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(Arc::new(ScriptedAtomicExecutor {
                replies: std::sync::Mutex::new(vec![vec![atomic_task("child-1"), second]]),
            }))
            .with_dag_executor(dag.clone())
            .with_decomposition_max_attempts(1);

        let registry = SkillRegistry::new();
        planner
            .process_goal_impl("first do a, then b", vec![hint_task("goal-row")], &registry)
            .await
            .unwrap();

        let parent = dag.get_task("goal-row").await.unwrap();
        assert_eq!(parent.status, cog_core::TaskStatus::Pending);
        assert_eq!(
            parent.sink_task_id.as_deref(),
            Some(scoped("goal-row", "child-2").as_str()),
            "the declaration must point at the task nothing else waits on"
        );
        // 声明落在子任务的回指那一行上：读面正是从这一行取答案。
        let child = dag.get_task(&scoped("goal-row", "child-2")).await.unwrap();
        assert_eq!(child.parent_task_id.as_deref(), Some("goal-row"));
    }

    /// 分解给出的估算必须落成计划基线，且预算是同一个数。分解已经把每片的
    /// token 估算算出来了，丢掉它，甘特面就只剩「不知道什么时候做什么」。
    #[tokio::test]
    async fn a_decomposed_task_carries_its_estimate_into_the_plan_baseline() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-plan-baseline".to_string()));
        let recorder = Arc::new(PlanRecorder::default());

        let mut first = atomic_task("child-1");
        first.estimated_tokens = 12_000;
        first.estimated_seconds = 600;
        let mut second = atomic_task("child-2");
        second.estimated_tokens = 5_000;
        second.estimated_seconds = 900;
        second.blocked_by = vec!["child-1".into()];

        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(Arc::new(ScriptedAtomicExecutor {
                replies: std::sync::Mutex::new(vec![vec![first, second]]),
            }))
            .with_dag_executor(dag.clone())
            .with_plan_store(recorder.clone(), "ws-plan-baseline")
            .with_decomposition_max_attempts(1);

        let registry = SkillRegistry::new();
        planner
            .process_goal_impl("先算再写", vec![hint_task("goal-row")], &registry)
            .await
            .unwrap();

        let plans = recorder.plans.lock().unwrap().clone();
        let by_id = |id: &str| {
            plans
                .iter()
                .find(|p| p.task_id == id)
                .unwrap_or_else(|| panic!("{id} 要有基线, 实际 {plans:?}"))
                .clone()
        };
        assert_eq!(
            by_id(&scoped("goal-row", "child-1")).budget_tokens,
            12_000,
            "预算就是分解给出的 estimated_tokens，不许另估一次"
        );
        assert_eq!(by_id(&scoped("goal-row", "child-2")).budget_tokens, 5_000);
        assert_eq!(
            by_id(&scoped("goal-row", "child-1")).workspace_id,
            "ws-plan-baseline",
            "基线与任务行同一个 workspace，否则读面按 id 一条也对不上"
        );
        assert_eq!(
            by_id(&scoped("goal-row", "child-1")).baseline_rev,
            by_id(&scoped("goal-row", "child-2")).baseline_rev,
            "一次分解是一版基线"
        );
        // 这一行写的是一个**估的数**，不是谁批过的额度：`budget_tokens` 是
        // 按这一片输入的字符数猜的（现网 968 行，平均 3 426 个 token），
        // 一条生成子任务跑一遍就越过它。版本串不带这一段，就绪闸门就会拿它
        // 当硬停，越过的活从此停在队列之外——重规划已下线，没有谁再给它
        // 一个新的数。
        assert!(
            by_id(&scoped("goal-row", "child-1"))
                .baseline_rev
                .starts_with(DECOMPOSITION_BASELINE_REV),
            "分解写下的基线必须带上「这是估的」那一段：{:?}",
            by_id(&scoped("goal-row", "child-1")).baseline_rev
        );
        // 依赖决定先后：等别人的那一片不能在别人结束之前开始。
        assert!(
            by_id(&scoped("goal-row", "child-2")).planned_start.unwrap()
                >= by_id(&scoped("goal-row", "child-1")).planned_end.unwrap(),
            "child-2 等 child-1 做完才能开始"
        );
    }

    /// 没有 token 估算的任务不落基线。写一个 `budget_tokens = 0` 的基线，挣值会
    /// 把它算成「免费」；不落行，读面说它未排期，那才是实话。
    #[tokio::test]
    async fn a_task_without_an_estimate_gets_no_baseline_rather_than_a_free_one() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-no-estimate".to_string()));
        let recorder = Arc::new(PlanRecorder::default());

        let mut unestimated = atomic_task("child-x");
        unestimated.estimated_tokens = 0;
        unestimated.estimated_seconds = 0;
        unestimated.blocks = vec!["child-y".into()];
        let mut estimated = atomic_task("child-y");
        estimated.estimated_tokens = 4_000;
        estimated.estimated_seconds = 0;
        estimated.blocked_by = vec!["child-x".into()];

        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(Arc::new(ScriptedAtomicExecutor {
                replies: std::sync::Mutex::new(vec![vec![unestimated, estimated]]),
            }))
            .with_dag_executor(dag.clone())
            .with_plan_store(recorder.clone(), "ws-no-estimate")
            .with_decomposition_max_attempts(1);

        let registry = SkillRegistry::new();
        planner
            .process_goal_impl("估不了的也做", vec![hint_task("goal-row")], &registry)
            .await
            .unwrap();

        let plans = recorder.plans.lock().unwrap().clone();
        assert!(
            !plans
                .iter()
                .any(|p| p.task_id == scoped("goal-row", "child-x")),
            "没估算就没有基线：{plans:?}"
        );
        let y = plans
            .iter()
            .find(|p| p.task_id == scoped("goal-row", "child-y"))
            .expect("有估算");
        assert!(y.planned_start.is_some(), "起期是知道的");
        assert_eq!(y.planned_end, None, "时长未知不等于零时长");
    }

    /// 基线写失败不能把已经入图的任务撤回来：任务在图里跑着，为了一行计划把
    /// 工作停掉是更坏的结果。这里钉住「写失败后任务仍在图里」这一半。
    #[tokio::test]
    async fn a_plan_write_failure_does_not_take_the_queued_task_with_it() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-plan-down".to_string()));
        let recorder = Arc::new(PlanRecorder {
            plans: std::sync::Mutex::new(Vec::new()),
            fail_writes: true,
            kind_records: Vec::new(),
        });

        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(Arc::new(ScriptedAtomicExecutor {
                replies: std::sync::Mutex::new(vec![vec![atomic_task("child-1")]]),
            }))
            .with_dag_executor(dag.clone())
            .with_plan_store(recorder.clone(), "ws-plan-down")
            .with_decomposition_max_attempts(1);

        let registry = SkillRegistry::new();
        planner
            .process_goal_impl("计划库挂了也要干", vec![hint_task("goal-row")], &registry)
            .await
            .expect("plan store 写失败不该让整次提交失败");

        assert!(
            dag.get_task(&scoped("goal-row", "child-1")).await.is_some(),
            "任务已经在图里了，不因为基线没写成就消失"
        );
        assert!(recorder.plans.lock().unwrap().is_empty());
    }

    /// 提交方声明的优先级要跟着分解走：分解出来的每一片都是这道目标的一部分，
    /// 排序读的是子任务那一行，掉回默认就等于客户说了紧急、系统照样把它排到最后。
    #[tokio::test]
    async fn the_priority_a_client_declared_survives_decomposition() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-prio".to_string()));
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(Arc::new(ScriptedAtomicExecutor {
                replies: std::sync::Mutex::new(vec![vec![atomic_task("child-1")]]),
            }))
            .with_dag_executor(dag.clone())
            .with_decomposition_max_attempts(1);

        let mut hint = hint_task("goal-row");
        hint.priority = 7;
        hint.submitted_by = Some("u-7".into());
        let registry = SkillRegistry::new();
        planner
            .process_goal_impl("do this today", vec![hint], &registry)
            .await
            .unwrap();

        assert_eq!(
            dag.get_task("goal-row").await.unwrap().priority,
            7,
            "the submitted row keeps what the client declared"
        );
        assert_eq!(
            dag.get_task(&scoped("goal-row", "child-1"))
                .await
                .unwrap()
                .priority,
            7,
            "a decomposed piece is the same work, so it is claimed at the same rank"
        );
        // 钱是子任务花的，按人取数也只能靠这一格：子任务丢了提交人，一次提交的
        // 花销就会落回「平台自己花的」，而那一格读起来恰好像「没人该负责」。
        assert_eq!(
            dag.get_task(&scoped("goal-row", "child-1"))
                .await
                .unwrap()
                .submitted_by,
            Some("u-7".to_string()),
            "the person who asked for the goal is the person the pieces are spent for"
        );
    }

    /// 一条行都不带的提交（只有一句话的裸目标）也必须落下承载这道目标的那一行：
    /// 子任务靠它拿 `goal_id` 与父指针、声明写在它身上。少了它，成功时子任务挂在
    /// 空父下、没有任何一行声明答案，读的人找不到这道目标的终答。
    #[tokio::test]
    async fn a_bare_goal_gets_the_row_that_carries_its_answer() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-bare-goal".to_string()));
        let exec = Arc::new(RecordingAtomicExecutor {
            replies: std::sync::Mutex::new(vec![vec![atomic_task("child-1")]]),
            seen: std::sync::Mutex::new(Vec::new()),
        });
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(exec.clone())
            .with_dag_executor(dag.clone())
            .with_decomposition_max_attempts(1);

        let registry = SkillRegistry::new();
        let ids = planner
            .process_goal_impl("plan this for me", vec![], &registry)
            .await
            .unwrap();

        // 补出来的那一行先入图，子任务挂在它下面。
        assert_eq!(ids.len(), 2, "{ids:?}");
        let goal_row_id = ids[0].clone();
        assert_ne!(
            goal_row_id, "child-1",
            "the goal row is minted, not the child"
        );
        let row = dag.get_task(&goal_row_id).await.expect("goal row stored");
        assert!(!row.is_executable, "the goal row is a marker, not work");
        assert_eq!(row.status, cog_core::TaskStatus::Pending);
        assert_eq!(row.goal_id.as_deref(), Some(goal_row_id.as_str()));
        assert_eq!(row.input["goal"], serde_json::json!("plan this for me"));
        assert_eq!(
            row.sink_task_id.as_deref(),
            Some(scoped(&goal_row_id, "child-1").as_str()),
            "the answer's landing point must be declared on the row this goal carries"
        );
        let child = dag
            .get_task(&scoped(&goal_row_id, "child-1"))
            .await
            .unwrap();
        assert_eq!(child.parent_task_id.as_deref(), Some(goal_row_id.as_str()));
        assert_eq!(child.goal_id, row.goal_id);

        // 补出来的行不能被当成规划输入：它没有活，喂进去就会让分解回显一行空转的目标行，
        // 而且分解身份骑 `hints.first()`，会被一个每次提交都新的 id 重新定身份。
        let seen = exec.seen.lock().unwrap();
        let (decompose_id, input) = seen.last().expect("the planner ran");
        assert!(input.get("hints").is_none(), "{input}");
        assert_eq!(
            decompose_id,
            &ActionPlanOrchestrator::decompose_task_id("plan this for me", None),
            "a bare goal must decompose under the same identity as 'no hints'"
        );
    }

    /// 裸目标分解不出来时同样要留下判词：没有这一行，一次失败的提交在读面上什么都不剩，
    /// 提交方拿到的是一串 id 也好、空表也好，都看不出「这道目标判退了」。
    #[tokio::test]
    async fn a_bare_goal_that_cannot_be_decomposed_still_lands_a_failed_row() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-bare-goal-fail".to_string()));
        let sink: Arc<RecordingAlertSink> = Arc::new(RecordingAlertSink::default());
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(Arc::new(ScriptedAtomicExecutor {
                replies: std::sync::Mutex::new(vec![vec![]]),
            }))
            .with_dag_executor(dag.clone())
            .with_decomposition_max_attempts(1);
        planner.attach_alert_sink(sink.clone()).await;

        let registry = SkillRegistry::new();
        let ids = planner
            .process_goal_impl("do the impossible", vec![], &registry)
            .await
            .expect("exhausted decomposition acks with a failed goal row");

        assert_eq!(ids.len(), 1, "the goal row is the row that landed: {ids:?}");
        let row = dag.get_task(&ids[0]).await.expect("failed row stored");
        assert_eq!(row.status, cog_core::TaskStatus::Failed);
        assert!(!row.is_executable);
        assert!(row
            .error
            .as_deref()
            .is_some_and(|e| e.contains("no executable tasks")));
        assert_eq!(row.goal_id.as_deref(), Some(ids[0].as_str()));
        // 告警里的目标摘录读的是这一行的 input，所以判词要能说出是哪道目标。
        let drafts = sink.drafts.lock().unwrap();
        let labels = &drafts.first().expect("the refusal must alert").labels;
        assert!(
            labels["task_goal"]
                .as_str()
                .is_some_and(|s| s.contains("do the impossible")),
            "{labels}"
        );
    }

    /// 没有恰好一条收口任务 ⇒ 整份判退：零条（各片从不收口）与多条（没有哪一条承载
    /// 答案）都不能挑一条顶上——挑错时读的人会把某一片的中间产物当成整道目标的答案。
    #[tokio::test]
    async fn a_decomposition_without_a_single_sink_is_refused_loudly() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-no-sink".to_string()));
        let exec = Arc::new(RecordingAtomicExecutor {
            replies: std::sync::Mutex::new(vec![vec![
                atomic_task("child-1"),
                atomic_task("child-2"),
            ]]),
            seen: std::sync::Mutex::new(Vec::new()),
        });
        let sink: Arc<RecordingAlertSink> = Arc::new(RecordingAlertSink::default());
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(exec.clone())
            .with_dag_executor(dag.clone())
            .with_decomposition_max_attempts(2);
        planner.attach_alert_sink(sink.clone()).await;

        let registry = SkillRegistry::new();
        let ids = planner
            .process_goal_impl(
                "do two unrelated things",
                vec![hint_task("goal-row")],
                &registry,
            )
            .await
            .unwrap();

        // 判退：只有原始那一行落下来，一条子任务都没进图。
        assert_eq!(ids, vec!["goal-row".to_string()]);
        assert!(dag.get_task("child-1").await.is_none());
        assert!(dag.get_task("child-2").await.is_none());
        let original = dag.get_task("goal-row").await.unwrap();
        assert_eq!(original.status, cog_core::TaskStatus::Failed);
        assert!(!original.is_executable);
        assert!(original
            .error
            .as_deref()
            .is_some_and(|e| e.contains("exactly one")));
        assert_eq!(original.sink_task_id, None);

        let calls = sink.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].1, cog_core::ALERT_RULE_DECOMPOSITION_SINK_COUNT);
        // 判退不接重试：下一轮拿不到这一轮的判词，同一组入参问出来的是同一份东西，
        // 所以判退发生在取出计划之后、规划器只被问了一次。
        assert_eq!(exec.seen.lock().unwrap().len(), 1);
    }

    /// 收口唯一的分解也可能是坏的：工作包没有验收标准，它会被调度、会跑完、会报
    /// Completed，而「做完了没有」没有任何判据。这种计划必须在入图之前打回——进了
    /// 图之后它长得和正常任务一模一样，读面事后补不出判据从哪来。
    #[tokio::test]
    async fn a_work_package_without_acceptance_never_enters_the_graph() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-wbs-acceptance".to_string()));
        let mut parent = atomic_task("child-1");
        parent.blocks = vec!["child-2".into()];
        let mut leaf = atomic_task("child-2");
        leaf.blocked_by = vec!["child-1".into()];
        leaf.acceptance.clear();
        let exec = Arc::new(RecordingAtomicExecutor {
            replies: std::sync::Mutex::new(vec![vec![parent, leaf]]),
            seen: std::sync::Mutex::new(Vec::new()),
        });
        let sink: Arc<RecordingAlertSink> = Arc::new(RecordingAlertSink::default());
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(exec.clone())
            .with_dag_executor(dag.clone())
            .with_decomposition_max_attempts(2);
        planner.attach_alert_sink(sink.clone()).await;

        let registry = SkillRegistry::new();
        let ids = planner
            .process_goal_impl("do one thing well", vec![hint_task("goal-row")], &registry)
            .await
            .unwrap();

        // 判退：没有降级放行，两片都没进图，只有目标行落下来。
        assert_eq!(ids, vec!["goal-row".to_string()]);
        assert!(dag.get_task("child-1").await.is_none());
        assert!(dag.get_task("child-2").await.is_none());

        let original = dag.get_task("goal-row").await.unwrap();
        assert_eq!(original.status, cog_core::TaskStatus::Failed);
        assert!(!original.is_executable);
        let error = original.error.as_deref().expect("判词要落下来");
        assert!(error.contains("wbs_violation"), "{error}");
        assert!(
            error.contains("child-2"),
            "判词要点名是哪一片没有判据：{error}"
        );
        assert!(
            !error.contains("child-1"),
            "有人挂在它下面的是汇总节点，不该被要求自己写判据：{error}"
        );

        let calls = sink.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].1, cog_core::ALERT_RULE_DECOMPOSITION_WBS);
        // 与另外两条分解判退同一形状：不重试，同一组入参问出来的是同一份东西。
        assert_eq!(exec.seen.lock().unwrap().len(), 1);
    }

    /// 有验收标准、没 token 估算的工作包：它过得了分解门，却落不了一行计划基线
    /// （基线要一个预算，没有预算就没有基线行）。验收标准若挂在基线行上，它在
    /// 入图那一刻就丢了，而重规划正是要从这里读「原来那一片承诺过什么」。
    /// 所以它跟着任务行走——任务行一定在，基线行不一定。
    #[tokio::test]
    async fn acceptance_survives_on_a_package_that_has_no_baseline_row() {
        let dag: Arc<dyn cog_core::DagExecutor> = Arc::new(crate::DagExecutor::new(
            "ws-acceptance-no-baseline".to_string(),
        ));
        let recorder = Arc::new(PlanRecorder::default());
        let mut package = atomic_task("child-1");
        package.estimated_tokens = 0;
        package.estimated_seconds = 0;
        package.acceptance = vec!["接口对这条请求返回 200".into()];

        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(Arc::new(ScriptedAtomicExecutor {
                replies: std::sync::Mutex::new(vec![vec![package]]),
            }))
            .with_dag_executor(dag.clone())
            .with_plan_store(recorder.clone(), "ws-acceptance-no-baseline")
            .with_decomposition_max_attempts(1);

        let registry = SkillRegistry::new();
        let ids = planner
            .process_goal_impl("ship it", vec![hint_task("goal-row")], &registry)
            .await
            .expect("没估算的工作包过得了门");

        assert!(ids.contains(&scoped("goal-row", "child-1")), "{ids:?}");
        let row = dag
            .get_task(&scoped("goal-row", "child-1"))
            .await
            .expect("工作包入图了");
        assert_eq!(
            row.how_it_ends(),
            vec!["接口对这条请求返回 200".to_string()],
            "验收标准必须跟着任务行走：这张图上没有别的行记得它"
        );
        assert!(
            recorder.plans.lock().unwrap().is_empty(),
            "没有预算就没有基线行，这正是载体不能选基线的那条理由"
        );
    }

    /// 父指针指向批外的那一片，进图之后不会被任何汇总看见：它照常跑、照常报
    /// Completed，而树上的位置是空的。判词要说出它指向的是谁。
    #[tokio::test]
    async fn a_parent_pointer_outside_the_plan_is_refused_with_the_orphan_named() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-wbs-orphan".to_string()));
        let mut parent = atomic_task("child-1");
        parent.blocks = vec!["child-2".into()];
        let mut orphan = atomic_task("child-2");
        orphan.blocked_by = vec!["child-1".into()];
        orphan.parent_id = Some("ghost-parent".into());
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(Arc::new(RecordingAtomicExecutor {
                replies: std::sync::Mutex::new(vec![vec![parent, orphan]]),
                seen: std::sync::Mutex::new(Vec::new()),
            }))
            .with_dag_executor(dag.clone())
            .with_decomposition_max_attempts(1);

        let registry = SkillRegistry::new();
        let ids = planner
            .process_goal_impl("reparent this", vec![hint_task("goal-row")], &registry)
            .await
            .unwrap();

        assert_eq!(ids, vec!["goal-row".to_string()]);
        assert!(dag.get_task("child-2").await.is_none());
        let original = dag.get_task("goal-row").await.unwrap();
        assert_eq!(original.status, cog_core::TaskStatus::Failed);
        let error = original.error.as_deref().expect("判词要落下来");
        assert!(error.contains("wbs_orphan"), "{error}");
        assert!(error.contains("child-2"), "{error}");
        assert!(
            error.contains("ghost-parent"),
            "要点出挂到哪儿去了：{error}"
        );
    }

    /// A chat/A2A/outward intent batch must be decomposed so the planner's
    /// sub-tasks (the work each message asked for) actually enter the graph;
    /// and the planner call must stay on the intent-batch contract so it writes
    /// the per-message triage facts.
    #[tokio::test]
    async fn an_intent_batch_is_decomposed_and_keeps_the_intent_contract() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-chat-intents".to_string()));
        let executor = Arc::new(RecordingAtomicExecutor {
            replies: std::sync::Mutex::new(vec![vec![atomic_task("child-1")]]),
            seen: std::sync::Mutex::new(Vec::new()),
        });
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(executor.clone())
            .with_dag_executor(dag.clone())
            .with_decomposition_max_attempts(1);
        let mut batch = Task::new(
            "self-signal-chat-intent-1",
            TaskType::Custom(cog_core::CHAT_INTENT_TASK_KIND.into()),
            serde_json::json!({
                "goal": "Take up arrived messages",
                "task_kind": cog_core::CHAT_INTENT_TASK_KIND,
                "signal": {"kind": cog_core::CHAT_INTENT_TASK_KIND, "intents": []},
            }),
        );
        batch.terminal = "every arrival has a disposition".into();
        let registry = SkillRegistry::new();
        planner
            .process_goal_impl("Take up arrived messages", vec![batch], &registry)
            .await
            .unwrap();
        {
            let seen = executor.seen.lock().unwrap();
            assert_eq!(
                seen.len(),
                1,
                "the batch must reach the planner instead of being injected as written"
            );
            assert_eq!(
                seen[0]
                    .1
                    .get(cog_core::INPUT_TASK_KIND)
                    .and_then(|v| v.as_str()),
                Some(cog_core::CHAT_INTENT_TASK_KIND),
                "the planner must keep the intent-batch contract so it writes triage facts"
            );
        }
        assert!(dag
            .get_task("self-signal-chat-intent-1/child-1")
            .await
            .is_some());
    }

    /// 合规的分解：计划内部的父子关系原样映射到任务图上。以前所有子任务一律挂在
    /// 目标行下面，于是三层计划在图里被压平成一棵扇——读面看不出谁属于谁，
    /// 汇总节点的完成也汇不上来。
    #[tokio::test]
    async fn a_plans_internal_hierarchy_survives_into_the_task_graph() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-wbs-map".to_string()));
        let mut parent = atomic_task("child-1");
        parent.blocks = vec!["child-2".into()];
        let mut leaf = atomic_task("child-2");
        leaf.blocked_by = vec!["child-1".into()];
        leaf.parent_id = Some("child-1".into());
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(Arc::new(RecordingAtomicExecutor {
                replies: std::sync::Mutex::new(vec![vec![parent, leaf]]),
                seen: std::sync::Mutex::new(Vec::new()),
            }))
            .with_dag_executor(dag.clone())
            .with_decomposition_max_attempts(1);

        let registry = SkillRegistry::new();
        planner
            .process_goal_impl("keep the tree", vec![hint_task("goal-row")], &registry)
            .await
            .unwrap();

        let leaf_row = dag
            .get_task(&scoped("goal-row", "child-2"))
            .await
            .expect("leaf injected");
        assert_eq!(
            leaf_row.parent_task_id.as_deref(),
            Some(scoped("goal-row", "child-1").as_str())
        );
        // 计划没给父指针的顶层工作包挂在目标行下面，读面才只有一个根。
        let parent_row = dag
            .get_task(&scoped("goal-row", "child-1"))
            .await
            .expect("parent injected");
        assert_eq!(parent_row.parent_task_id.as_deref(), Some("goal-row"));
    }

    /// 非可执行的 goal 行不是 hint：它只是这次目标的标记，不该进规划输入。
    /// 若它当 hint 进去，除了让模型看到一个空转的 goal 行，还会因为分解 id 骑
    /// `hints.first()` 而被一个每次提交都新的 id 重新定身份——同一意图裂成新链。
    #[tokio::test]
    async fn a_non_executable_row_is_not_a_planner_hint() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-goal-row-hint".to_string()));
        let exec = Arc::new(RecordingAtomicExecutor {
            replies: std::sync::Mutex::new(vec![vec![atomic_task("child-1")]]),
            seen: std::sync::Mutex::new(Vec::new()),
        });
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(exec.clone())
            .with_dag_executor(dag.clone())
            .with_decomposition_max_attempts(1);

        let registry = SkillRegistry::new();
        let mut goal_row = hint_task("goal-row-1");
        goal_row.is_executable = false;
        planner
            .process_goal_impl("plan this for me", vec![goal_row], &registry)
            .await
            .expect("decomposes");

        // 该行仍要被存成占位（既有行为不变），只是不进 hints。
        let stored = dag.get_task("goal-row-1").await.unwrap();
        assert!(!stored.is_executable);
        assert_eq!(stored.status, cog_core::TaskStatus::Pending);

        let seen = exec.seen.lock().unwrap();
        let (decompose_id, input) = seen.last().expect("the planner ran");
        assert!(
            input.get("hints").is_none(),
            "a non-executable goal row is a marker, not a work item to plan around: {input}"
        );
        // 身份必须与「无 hints」逐字一致，否则同一意图每提交一次就换一条链。
        assert_eq!(
            decompose_id,
            &ActionPlanOrchestrator::decompose_task_id("plan this for me", None),
            "the goal row must not re-key the decompose identity"
        );
    }

    /// 反向对照：真正可执行的行仍要作为 hint 进规划输入，且分解 id 取它的稳定 id。
    /// 少了这一条，上面那个断言对一个「hints 永远为空」的实现也会绿。
    #[tokio::test]
    async fn an_executable_row_still_reaches_the_planner_as_a_hint() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-goal-row-hint-pos".to_string()));
        let exec = Arc::new(RecordingAtomicExecutor {
            replies: std::sync::Mutex::new(vec![vec![atomic_task("child-1")]]),
            seen: std::sync::Mutex::new(Vec::new()),
        });
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(exec.clone())
            .with_dag_executor(dag.clone())
            .with_decomposition_max_attempts(1);

        let registry = SkillRegistry::new();
        let hint = hint_task("issue-77");
        planner
            .process_goal_impl("fix it", vec![hint.clone()], &registry)
            .await
            .expect("decomposes");

        let seen = exec.seen.lock().unwrap();
        let (decompose_id, input) = seen.last().expect("the planner ran");
        let hints = input
            .get("hints")
            .and_then(|h| h.as_array())
            .expect("an executable row is a hint");
        assert_eq!(hints.len(), 1);
        assert_eq!(hints[0]["id"], "issue-77");
        assert_eq!(
            decompose_id,
            &ActionPlanOrchestrator::decompose_task_id("fix it", Some(std::slice::from_ref(&hint))),
        );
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

    /// A filing that brings its own anchor is still a filing.
    ///
    /// The signal watcher submits every intent as two rows: a non-executable
    /// project anchor and the self-evolution leaf that hangs under it. The
    /// anchor carries no evolution marker because it is not an intent — it is
    /// the parent pointer — so a test that asks "is every row an intent"
    /// answers no, and the submission is decomposed instead. Decomposition is
    /// an LLM call, which means filing an alert costs one, which means no
    /// alert is filed while the pool is down. That is not a hypothesis: from
    /// 2026-11-01 21:19 the graph took no `self-signal-alert-*` row at all
    /// while the pool was unavailable and `CognevaAlertUnattended` was lit, so
    /// "the machine attends the alerts" and "nothing attends the alerts" were
    /// the same reading for two days.
    ///
    /// The recording executor makes the branch visible: a decomposition would
    /// put `child-from-decomposition` into the graph, and this test says the
    /// graph holds the two submitted rows and nothing else.
    #[tokio::test]
    async fn a_submission_carrying_its_anchor_is_not_decomposed() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-anchor-with-leaf".to_string()));
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(Arc::new(ScriptedAtomicExecutor {
                replies: std::sync::Mutex::new(vec![vec![atomic_task("child-from-decomposition")]]),
            }))
            .with_dag_executor(dag.clone());
        let registry = SkillRegistry::new();

        let mut anchor = Task::new(
            "signal-project-root:alert/r",
            TaskType::Custom("signal_project".into()),
            serde_json::json!({"goal": "signals filed under signal:alert/r", "task_kind": "signal_project"}),
        );
        anchor.goal_id = Some("signal:alert/r".to_string());
        anchor.is_executable = false;
        let mut leaf = Task::new(
            "self-signal-alert-abc",
            TaskType::Custom("self_signal".into()),
            serde_json::json!({
                "goal": "fix the firing alert",
                "task_kind": "self_signal",
                "evolution_mode": "generate_change",
            }),
        );
        // 提交方声明的耐心，planner 不许改写（见自进化那条测试）。
        leaf.declared_duration_seconds = 1234;

        let ids = planner
            .process_goal_impl("fix the firing alert", vec![anchor, leaf], &registry)
            .await
            .unwrap();

        assert_eq!(
            ids,
            vec![
                "signal-project-root:alert/r".to_string(),
                "self-signal-alert-abc".to_string()
            ],
            "both submitted rows reach the graph, and in the order they were given"
        );
        assert!(
            dag.get_task("child-from-decomposition").await.is_none(),
            "nothing was decomposed: the executor would have put its reply into the graph"
        );
        let stored_anchor = dag.get_task("signal-project-root:alert/r").await.unwrap();
        assert!(
            !stored_anchor.is_executable,
            "the anchor is where work hangs, not work: the scheduler must not be handed it"
        );
        let stored_leaf = dag.get_task("self-signal-alert-abc").await.unwrap();
        assert!(stored_leaf.is_executable);
        assert_eq!(
            stored_leaf.declared_duration_seconds, 1234,
            "planner 把提交方声明的耐心覆盖成了自己的快照"
        );
        assert_eq!(stored_leaf.goal_id.as_deref(), Some("signal:alert/r"));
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
            TaskType::Custom(cog_core::contract::work_item::PLATFORM_AGENT_TASK.into()),
            serde_json::json!({
                "query": "把三处收进一处",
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

    /// 对照：既没有待办三格、也没有 `task_kind` 的行仍落到模型。
    ///
    /// 这一条防的是把「员工活」这个类型读成一张免判的批文——没有判据的行照样要
    /// 由模型补出「怎样算完」，直通只会让它在派发器前面吊着。
    #[tokio::test]
    async fn a_row_without_cells_or_kind_still_goes_to_the_model() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-cell-row-bare".to_string()));
        let executor = Arc::new(CountingExecutor::default());
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(executor.clone())
            .with_dag_executor(dag.clone())
            .with_decomposition_max_attempts(1);
        let registry = SkillRegistry::new();

        let bare = Task::new(
            "goal-bare/t1",
            TaskType::Custom(cog_core::contract::work_item::PLATFORM_AGENT_TASK.into()),
            serde_json::json!({ "query": "把三处收进一处" }),
        );

        let _ = planner
            .process_goal_impl("把三处收进一处", vec![bare], &registry)
            .await;

        assert_eq!(
            executor.calls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "a row that states no criterion still needs the planner to state one"
        );
    }

    /// 判据缺一项就不放行：只声明 `task_kind`、没写「怎样算完」的行，放行之后派发器
    /// 也不开工，直通等于把它吊在原地。这一支落到模型，由模型给出判据再入图。
    #[tokio::test]
    async fn a_row_without_acceptance_still_goes_to_the_model() {
        let dag: Arc<dyn cog_core::DagExecutor> = Arc::new(crate::DagExecutor::new(
            "ws-stated-work-no-acceptance".to_string(),
        ));
        let executor = Arc::new(CountingExecutor::default());
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(executor.clone())
            .with_dag_executor(dag.clone())
            .with_decomposition_max_attempts(1);
        let registry = SkillRegistry::new();

        let bare = Task::new(
            "DSC-20261105-BBBB/t0",
            TaskType::Custom("capability_discovery".into()),
            serde_json::json!({
                "goal": "Combining read_file and write_file may yield a new composite capability.",
                "task_kind": "capability_discovery",
            }),
        );

        let _ = planner
            .process_goal_impl(
                "Combining read_file and write_file may yield a new composite capability.",
                vec![bare],
                &registry,
            )
            .await;

        assert_eq!(
            executor.calls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "without an acceptance criterion the row is not stated work; it is decomposed"
        );
    }

    #[tokio::test]
    async fn empty_decomposition_retried_within_delivery_recovers() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-retry-decomp".to_string()));
        let sink: Arc<RecordingAlertSink> = Arc::new(RecordingAlertSink::default());
        let planner = ActionPlanOrchestrator::new()
            .with_task_executor(Arc::new(ScriptedAtomicExecutor {
                replies: std::sync::Mutex::new(vec![vec![], vec![atomic_task("child-9")]]),
            }))
            .with_dag_executor(dag.clone())
            .with_decomposition_max_attempts(2);
        planner.attach_alert_sink(sink.clone()).await;

        let registry = SkillRegistry::new();
        let ids = planner
            .process_goal_impl(
                "fix firing alert",
                vec![hint_task("sig-alert-3")],
                &registry,
            )
            .await
            .unwrap();
        assert_eq!(
            ids,
            vec!["sig-alert-3".to_string(), scoped("sig-alert-3", "child-9")]
        );
        let parent = dag.get_task("sig-alert-3").await.unwrap();
        assert_eq!(parent.status, cog_core::TaskStatus::Pending);
        assert!(dag
            .get_task(&scoped("sig-alert-3", "child-9"))
            .await
            .is_some());
        assert!(sink.calls.lock().unwrap().is_empty());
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
