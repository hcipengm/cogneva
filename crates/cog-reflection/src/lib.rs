//! `cog-reflection` — Cross-session learning and self-improvement for Cogneva.
//! This crate provides the **asynchronous, cumulative, knowledge-oriented**
//! reflection layer that complements the existing *synchronous, single-run,
//! output-quality* reflection in `cog-agent` (`SelfReviewLoop`).
//! ## Architecture
//! ```text
//! detector ──→ recorder ──→ matcher ──→ promoter
//!    ↑                                     │
//!    │  (SelfReview / AgentEvent / conversation)
//!    └─────────────────────────────────────┘
//!                          (feedback loop to SkillRegistry / AgentConfig)
//! ```
//!
//! ## Phase Roadmap
//! | Phase | Modules | Description |
//! |-------|---------|-------------|
//! | **1** | `types`, `detector`, `recorder` | Core data model, keyword-based detection, in-memory persistence |
//! | **2** | `matcher`, `promoter` | Pattern matching, vector similarity, auto-promotion to SkillRegistry |
//! | **3** | `reviewer` | Periodic review scheduling |
//! ## Integration Points
//! - **`cog-agent`** — `HookEngine` triggers `detector` on `AgentEvent::SelfReview` and `AgentEvent::TaskStatusChange`.
//! - **`cog-memory`** — `MemoryBackendRecorder` archives learnings into the three-layer memory system.
//! - **`cog-core`** — `SkillRegistry` receives promoted `SkillConfig` entries.

/// 反思条目在记忆后端里的命名空间。写入与补齐扫的是同一份归档，两处各写一个
/// 字面量迟早会分叉，而分叉的表现是补齐循环扫到空集合、报「没有孤儿」——正是
/// 它要防的那种静默假阴性。
pub const REFLECTION_NAMESPACE: &str = "reflection";

/// 自我评审循环的间隔：1 小时。
///
/// 评审读的是这一小时的产出与记忆，比它更密只会把同一批证据再读一遍；更长
/// 则让一次跑偏的产出等到下一轮才被看见。这是 `SelfEvolution` 引擎的节拍，
/// 与「一轮评审能跑多久」无关。
// cap: fixed — 引擎节拍，决定一次跑偏的产出多晚被看见，与「一轮评审能跑多久」无关
// keep: 删掉后引擎没有节拍，一次跑偏的产出不知道多晚才被看见；由「与一轮评审能跑多久无关的引擎节拍」兜住
pub const SELF_REVIEW_INTERVAL: std::time::Duration = std::time::Duration::from_secs(3600);

// 整份替换一份文件的规则与网关、主线共用一份实现，见 `cog_core::atomic_write`。
pub use cog_core::atomic_write;
pub mod auto_promoter;
pub mod baseline_port;
pub mod capacity_vector;
pub mod cell_reuse;
// The readings and the rules of the shared build cache live in cog-core: two
// processes measure one and drop bytes from it (this deployment's builder and
// the sandbox executor), and neither may depend on the other. See the module
// docs for the one thing they do not share, the fact that says a build is
// running.
pub use cog_core::build_cache_readings;
pub use cog_core::build_cache_reclaim;
pub mod build_gate;
pub mod build_rss_peak;
pub mod buildah_store;
pub mod change_execution;
pub mod change_pipeline;
pub mod change_rework;
pub(crate) mod cmd_timeout;
pub mod command_absences;
pub mod config_reachability;
pub use command_absences::{serves_two_absences, TwoAbsences};
pub mod config;
pub mod crew;
pub mod criteria_face;
mod deployment_image;
pub mod detector;
pub mod diff_fidelity;
pub mod discovery;
pub mod discovery_outcome_readings;
pub mod effectiveness;
pub mod eval_harness;
pub mod evolution;
pub mod evolution_admin;
pub mod evolution_build_readings;
pub mod evolution_deployer;
pub mod evolution_flight_readings;
pub mod evolution_queue_readings;
pub mod fault_classifier;
pub mod firecracker;
pub mod flywheel;
pub mod full_gate_verdict;
pub mod gitops_publisher;
pub mod gitops_puller;
pub mod governance_drift;
pub mod image_rollout;
pub mod learning_recurrence_readings;
pub mod live_revision;
pub mod mainline_deployer;
pub mod mainline_rollout;
pub mod matcher;
pub mod meta_learning;
pub mod observability_stack;
pub mod pending_promotions;
pub mod policy_evolution;
pub mod policy_store;
pub(crate) mod project_kind;
pub mod promoter;
pub mod promotion_eval;
pub mod promotion_gate;
pub mod promotion_switch;
pub(crate) mod promotion_tag;
pub mod promotion_trend;
pub mod recorder;
pub mod registry_endpoint;
pub mod registry_footprint;
pub mod registry_sites;
pub mod reviewer;
pub mod rollout_cadence;
pub mod rollout_resources;
pub mod runtime_assets;
pub mod sandbox;
pub mod signal_readings;
pub mod signal_watcher;
pub mod site_image_supply;
pub mod squad;
pub mod store_readouts;
pub mod types;
pub mod verification_budget;
pub mod version_contract;
pub mod volume_capacity;
pub mod workload_resources;
pub mod workspace;

#[cfg(test)]
pub(crate) mod test_support;

pub use auto_promoter::{AutoPromoter, PromotionChannel, PromotionSource};
pub use baseline_port::{
    run_baseline_port_loop, AbsorptionStatus, BaselinePorter, PortItemResult, PortOutcome,
    PortPlan, PortPlanItem, PortReport, PortRoute, PromotedChange,
};
pub use change_pipeline::{ApplyResult, ChangePipeline};
use cog_core::{DecisionCategory, DecisionOutcome, Learning};
pub use config::{
    BaselinePortConfig, ChangeJobConfig, GenerationLimits, GitOpsConfig, MainlineDeployerConfig,
    ObservabilityStackConfig, PromotionGateConfig,
};
pub use detector::{DefaultLearningDetector, LearningDetector};
pub use discovery::DiscoveryEngine;
pub use effectiveness::SkillEffectivenessTracker;
pub use eval_harness::{
    compare, evaluate, two_proportion_z_test, BenchReport, EvalComparison, EvalOutcome,
    EvalSummary, EvalTask, EvalVerdict,
};
pub use evolution::EvolutionEngine;
pub use evolution_admin::EvolutionAdminService;
pub use evolution_deployer::{BuildArtifact, EvolutionDeployer};
/// Deterministic keyword-rule classifier, re-exported so the change executor
/// can classify environment failures without a second implementation.
pub use fault_classifier::RuleBasedFaultClassifier;
pub use firecracker::{FirecrackerSandbox, MicroVm, MicroVmOutcome};
pub use flywheel::{JsonlFileSink, LearningSink, WarehouseRecorder};
pub use gitops_publisher::GitOpsPublisher;
pub use gitops_puller::{
    parse_tag_message, run_puller_loop, GitOpsPuller, PromotionCandidate, CANARY_GATE_BLIND_RULE,
};
pub use image_rollout::ImageRollout;
pub use mainline_deployer::{
    api_resource_of, classify_doc, run_mainline_loop, run_undeliver_cli, workload_kind,
    workload_kind_of_resource, DocFate, FailureClass, MainlineDeployer, RolloutTarget,
    WorkloadKind, DELIVERABLE_MANIFEST_TREES, WORKLOAD_KINDS,
};
pub use mainline_rollout::{run_rollout_cli, RolloutExecutor, RolloutFailure, RolloutPlan};
pub use matcher::{DefaultLearningMatcher, LearningMatcher};
pub use meta_learning::{DecisionStatsSnapshot, MetaLearningEngine};
pub use observability_stack::{StackConvergence, STACK_NOT_CONVERGED_RULE};
pub use policy_evolution::{
    run_policy_evolution_loop, PolicyEvolutionConfig, PolicyEvolutionDriver, PolicyEvolutionOutcome,
};
pub use policy_store::{
    ArtifactEvolution, PolicyArtifact, PolicyCandidate, PolicyProposal, PolicyStore,
};
pub use promoter::{DefaultLearningPromoter, LearningPromoter};
pub use promotion_gate::{classify, count_diff_lines, GateVerdict};
pub use promotion_switch::PromotionSwitch;
pub use promotion_trend::PromotionTrendReporter;
pub use recorder::{InMemoryRecorder, LearningRecorder, MemoryBackendRecorder};
pub use reviewer::PeriodicReviewer;
pub use sandbox::{enforce_sandbox_boundary, BoundaryDecision, SandboxKind, SandboxSignals};
pub use signal_watcher::{spawn_signal_watcher_loop, SignalWatcherConfig};
pub use squad::DefaultSquadReflection;
pub use store_readouts::{
    decision_stats_path, policies_path, ExpectedStore, RestoreExpectation, StoreReadouts,
    DATA_SUBDIR, DECISION_STATS_FILE, META_LEARNING_POLICY, POLICIES_SUBDIR,
    RESTORE_EXPECTATION_FILE,
};
pub use types::*;

/// The words this crate calls the two code platforms by.
///
/// `CodePlatform::slug()` puts one of them in the git passthrough path segment
/// (`/git/{slug}/`), in the local upstream refs and in the labels of the
/// per-upstream readings. The gateway matches the same word when it routes that
/// path, and `cog-github` reports it as each provider's platform kind; the three
/// crates do not depend on each other, so each declares the pair under the same
/// identifiers and a gate compares the spellings.
pub const GITHUB_PLATFORM: &str = "github";

/// The word this crate calls Gitee by. See [`GITHUB_PLATFORM`].
pub const GITEE_PLATFORM: &str = "gitee";

/// The label naming how a reading ended.
///
/// Several families here carry it, and the readers that count one ending
/// select by it. The name is declared once per crate that writes it, under the
/// same identifier, and a gate compares the spellings: one edited copy
/// publishes a family under a name every existing selector reads as empty,
/// which is what "this family never ran" looks like.
pub const LABEL_OUTCOME: &str = "outcome";

/// The label naming where a reading's value came from. See [`LABEL_OUTCOME`]
/// for why the name is declared here rather than spelled at each site.
pub const LABEL_SOURCE: &str = "source";

/// 读数带上「为什么是这个值」时用的标签键。
pub const LABEL_REASON: &str = "reason";

/// 读数按「哪一份存储」归属时用的标签键。
pub const LABEL_STORE: &str = "store";

/// 读数按「哪位在问」归属时用的标签键。
pub const LABEL_ASKER: &str = "asker";

/// 读数按「哪位角色」归属时用的标签键。
pub const LABEL_ROLE: &str = "role";

/// 读数按「哪个资源」归属时用的标签键。
pub const LABEL_RESOURCE: &str = "resource";

/// 读数按「哪个代码平台」归属时用的标签键。
pub const LABEL_PLATFORM: &str = "platform";

/// 读数按「哪个数据目录」归属时用的标签键。
pub const LABEL_DATA_DIR: &str = "data_dir";

/// 读数按「哪一条条款」归属时用的标签键。
pub const LABEL_CLAUSE: &str = "clause";

/// 读数按「这一格给出什么结局」归属时用的标签键。
pub const LABEL_VERDICT: &str = "verdict";

/// 读数按「在哪一问上得出」归属时用的标签键：同一个判据一轮里被问好几次，
/// 每次的价钱不同，所以同一条判词要说出是哪一问。
pub const LABEL_ASK: &str = "ask";

/// 读数按「哪个对象」归属时用的标签键。
pub const LABEL_OBJECT: &str = "object";

/// 读数按「哪一档」归属时用的标签键。
pub const LABEL_TIER: &str = "tier";

/// 读数按「哪份工作树」归属时用的标签键。
pub const LABEL_WORKTREE: &str = "worktree";

/// 读数按「哪个现场」归属时用的标签键。
pub const LABEL_SITE: &str = "site";

/// 读数按「哪个动作」归属时用的标签键。
pub const LABEL_VERB: &str = "verb";

/// 读数按「哪个发布」归属时用的标签键。
pub const LABEL_RELEASE: &str = "release";

/// 读数按「哪个版本」归属时用的标签键。
pub const LABEL_VERSION: &str = "version";

/// 读数按「哪份清单」归属时用的标签键。
pub const LABEL_MANIFEST: &str = "manifest";

/// 读数按「哪个存储类」归属时用的标签键。卷这一面的判词要指名到该动的那一个
/// 对象上：声明扩得了而没人扩，要改的是这个类，不是那个卷。
pub const LABEL_STORAGE_CLASS: &str = "storage_class";

/// 读数按「哪个维度」归属时用的标签键。
pub const LABEL_DIMENSION: &str = "dimension";

/// Which of a family's inputs a series is about, when the family publishes one
/// series per input rather than one per reading.
///
/// Separate from [`LABEL_DIMENSION`] on purpose: a dimension is a way the host
/// is measured, and an input is a number the arithmetic is done with. On the
/// build gate the same series family carries both, and a reader that could not
/// tell which axis a row sat on would compare a cost with a ceiling.
pub const LABEL_INPUT: &str = "input";

/// 读数按「哪个槽位」归属时用的标签键。
pub const LABEL_SLOT: &str = "slot";

/// 读数按「这一格装的是什么」时用的标签键。
pub const LABEL_WHAT: &str = "what";

/// 读数按「哪个资产」归属时用的标签键。
pub const LABEL_ASSET: &str = "asset";

/// 读数按「第几拍」归属时用的标签键。
pub const LABEL_TICKS: &str = "ticks";

/// 读数按「哪个版本号」归属时用的标签键。
pub const LABEL_REV: &str = "rev";

/// 读数按「哪条工作流」归属时用的标签键。
pub const LABEL_WORKFLOW: &str = "workflow";

pub mod landing_evidence;
pub mod platform_http;
pub mod plugin;

use std::sync::Arc;

/// The recurrence key of a refused change: which criterion, and on what.
///
/// Pure, because the merging rule is the whole contract and has to be checkable
/// without a store: two refusals accumulate into one count exactly when this key
/// matches, the matcher treats an exact key match as similarity 1.0, and that
/// path does not depend on embeddings — of which this deployment has none.
///
/// The files, rather than the goal text, are what "what" means here. The goal
/// is prose, so two refusals about the same file worded differently would take
/// two counts and neither would ever mature; the file set is the same fact
/// however it was described. Sorted and deduplicated so the same set is one key
/// whichever order the diff listed it in. A refusal that never got as far as
/// naming a file keys on the criterion alone, which is what it is: generation
/// emitting artifacts nothing can read.
pub fn refusal_pattern_key(
    cause: cog_core::RejectionCause,
    files: &[std::path::PathBuf],
) -> String {
    format!("change:refused:{}:{}", cause.as_str(), named_files(files))
}

/// How much of a change's outcome evidence a learning can carry.
///
/// The record is read by a generator, not by a person, so this is a budget
/// rather than a storage limit: whatever is dropped here is a thing the next
/// attempt cannot know. The spend is what matters, not the size — see
/// `failure_digest`, which puts the diagnosis inside it. Shared by the refusal
/// path and the general outcome path so one number governs both.
// cap: fixed — 同一条数管住拒绝路径与普通结果路径，两处共用才不会被各自调宽
// keep: 删掉后拒绝路径与结果路径各写一个数，一处被调宽另一处不会跟着；由「同一条数管住两条路径」兜住
const CHANGE_EVIDENCE_BUDGET: usize = 2000;

/// The files a refusal names, spelled the one way the key and the record both
/// use them: sorted, deduplicated, comma-joined, empty when the refusal never
/// got as far as naming one.
fn named_files(files: &[std::path::PathBuf]) -> String {
    let mut named: Vec<String> = files
        .iter()
        .map(|file| file.to_string_lossy().to_string())
        .collect();
    named.sort();
    named.dedup();
    named.join(",")
}

/// What the record says the refusal was about.
///
/// A refusal that named no file says so instead of leaving the field blank: an
/// empty value reads as "no file was involved", while the fact is that nothing
/// about this artifact could be read at all — the difference between a defect
/// in one file and generation emitting something no check can parse.
fn refusal_subject(cause: cog_core::RejectionCause, files: &[std::path::PathBuf]) -> String {
    let named = named_files(files);
    if named.is_empty() {
        format!("no file named (a {} refusal)", cause.as_str())
    } else {
        named
    }
}

/// The task id a hand-off is submitted under.
///
/// Named after the refused change when there is one: the point of the id is that
/// the next attempt is findable from the artifact that was refused, and the
/// change id is what every other reading of that artifact is keyed by. A defect
/// the system noticed on its own has no change yet, so it is keyed by its
/// learning instead.
///
/// The id is stable across retries of the same requirement — the orchestrator
/// treats a re-submission of a held id as an idempotent no-op — so a trigger that
/// fires twice cannot put two attempts on one defect.
fn rework_task_id(l: &cog_core::Learning, refused_by_a_gate: bool) -> String {
    let sanitize = crate::promotion_tag::tag_safe;
    let subject = if refused_by_a_gate {
        l.related_tasks
            .first()
            .map(|id| sanitize(id))
            .unwrap_or_else(|| sanitize(&l.id))
    } else {
        sanitize(&l.id)
    };
    format!("rework-{subject}")
}

/// The surface a handed-back requirement was refused on, as the criterion names
/// it: the files the gate printed when it named any, the module when it named
/// none.
fn rework_surface(l: &cog_core::Learning, named_files: &[String]) -> String {
    if named_files.is_empty() {
        format!("{:?} 模块", l.area)
    } else {
        named_files.join("、")
    }
}

/// 同一个键两次演化触发之间至少隔多久。
///
/// 冷却挡的是「同一个键被反复触发」，不是触发本身：一次触发要花一次 LLM 调用，
/// 而同一件事在一小时里再看一遍，看到的还是同一件事。
// cap: fixed — 一小时：同一键重看的间隔；只往下调会更频繁地重看同一件事
// keep: 删掉后同一个键被反复重看，冷却消失、每拍都重问同一件事；由「同一键重看的间隔」兜住
const EVOLUTION_COOLDOWN_SECS: u64 = 3600;

/// 同一个工具错几次才建议变体。
///
/// 一次是手误，两次还可能撞上同一段输入，三次重复才是这条路本身走不通。
// cap: fixed — 三次：一次手误、两次同一个输入的重复都还说明不了路走不通
// keep: 删掉后一次手误就被读成路走不通，正常探索被拦；由「三次才说明搬不动」兜住
const TOOL_ERROR_THRESHOLD: u32 = 3;

/// 同一件事重复几次才合成一个 hook。
///
/// 与工具错误同一个数、同一个理由：合成的是一条会一直跑下去的路，比错误本身
/// 更值得等一次重复。
// cap: fixed — 三次重复才合成 hook，与工具错误阈值同一条理由
// keep: 删掉后两次重复就合成 hook，手误被固化成规则；由「与工具错误阈值同一条理由」兜住
const HOOK_RECURRENCE_THRESHOLD: u32 = 3;

/// 同一件事重复几次才生成一个代码变更。
///
/// 比 hook 多等两次：改动生产代码的代价比装一条 hook 高得多，而重复五次的
/// 那件事不会在第四、第五次之间忽然消失。
// cap: fixed — 五次：代码变更比 hook 贵，多等两次重复
// keep: 删掉后代码变更按 hook 的阈值合成，比 hook 便宜的重复被过早固化；由「代码变更更贵、多等两次」兜住
const CHANGE_RECURRENCE_THRESHOLD: u32 = 5;

/// Convenience builder that wires together all Phase-1 components.
pub struct ReflectionEngine {
    pub detector: Arc<dyn LearningDetector>,
    pub recorder: Arc<dyn LearningRecorder>,
    pub matcher: Arc<dyn LearningMatcher>,
    pub promoter: Arc<dyn LearningPromoter>,
    pub reviewer: Option<Arc<PeriodicReviewer>>,
    /// Deep self-evolution: skill effectiveness tracking.
    pub effectiveness_tracker: Option<Arc<SkillEffectivenessTracker>>,
    /// Deep self-evolution: meta-learning mode selector.
    pub meta_learning: Option<Arc<MetaLearningEngine>>,
    /// Deep self-evolution: controlled evolution engine.
    pub evolution: Option<Arc<EvolutionEngine>>,
    /// Deep self-evolution: autonomous capability discovery.
    pub discovery: Option<Arc<DiscoveryEngine>>,
    /// Where a refused change is handed back to the main flow, and what became
    /// of each hand-off.
    ///
    /// Built here rather than passed in because the orchestrator it carries
    /// cannot be consumed until `start()`, while the trigger that reads it is
    /// live from `init()`. The plugin arms the gate and fills the slot; this
    /// engine only asks it whether it may submit.
    pub rework: Arc<crate::change_rework::ChangeReworkGate>,
    /// 事件写口，由插件在装配时塞入。缺席时回流任务不带到达事实——谱系普查
    /// 会点名，不猜一个上游。
    pub events: Arc<std::sync::OnceLock<Arc<dyn cog_core::EventStore>>>,
    /// Per-trigger cooldown tracking to avoid spamming LLM calls.
    evolution_cooldowns:
        Arc<tokio::sync::Mutex<std::collections::HashMap<String, chrono::DateTime<chrono::Utc>>>>,
    /// Minimum interval between two evolution triggers of the same key.
    evolution_cooldown_secs: u64,
    /// In-memory tool-error counters (resets on restart; persistent counts come from recorder).
    tool_error_counts: Arc<tokio::sync::Mutex<std::collections::HashMap<String, u32>>>,
    /// How many repeated errors before suggesting a tool variant.
    tool_error_threshold: u32,
    /// How many recurrences before synthesizing a hook.
    hook_recurrence_threshold: u32,
    /// How many recurrences before generating a code change.
    change_recurrence_threshold: u32,
    /// Where the recurrence is reported at the moment a threshold looks at it.
    ///
    /// Read here rather than beside the decision that follows, because this is
    /// where the column is consumed: the two thresholds above are the readers
    /// `recurrence_count` has, and a reading taken anywhere else would be a
    /// second description of the same count rather than the one the thresholds
    /// act on.
    recurrence_readings: Arc<crate::learning_recurrence_readings::LearningRecurrenceReadings>,
}

impl std::fmt::Debug for ReflectionEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReflectionEngine")
            .field("detector", &"<dyn LearningDetector>")
            .field("recorder", &"<dyn LearningRecorder>")
            .field("matcher", &"<dyn LearningMatcher>")
            .field("promoter", &"<dyn LearningPromoter>")
            .field("reviewer", &self.reviewer.is_some())
            .field(
                "effectiveness_tracker",
                &self.effectiveness_tracker.is_some(),
            )
            .field("meta_learning", &self.meta_learning.is_some())
            .field("evolution", &self.evolution.is_some())
            .field("discovery", &self.discovery.is_some())
            .field("rework_owns_submission", &self.rework.owns_submission())
            .field("evolution_cooldown_secs", &self.evolution_cooldown_secs)
            .field("tool_error_threshold", &self.tool_error_threshold)
            .field("hook_recurrence_threshold", &self.hook_recurrence_threshold)
            .field(
                "change_recurrence_threshold",
                &self.change_recurrence_threshold,
            )
            .finish()
    }
}

impl ReflectionEngine {
    /// Build a Phase-1 engine with in-memory storage and default thresholds.
    pub fn new_in_memory(
        skill_registry: Arc<tokio::sync::RwLock<cog_core::SkillRegistry>>,
    ) -> Self {
        Self::in_memory(
            skill_registry,
            Arc::new(crate::learning_recurrence_readings::LearningRecurrenceReadings::new()),
        )
    }

    /// Build the in-memory engine, reporting where a learning's recurrence
    /// stands into `readings`.
    ///
    /// A second constructor rather than a parameter on `new_in_memory`: that one
    /// is the shape every test builds, and the handle is only worth reaching
    /// where someone publishes it. A deployment that falls back to this engine is
    /// exactly where the reading matters — its corpus lives and dies with the
    /// process, so the recurrence distribution is the only place the accumulation
    /// of patterns can be seen at all.
    pub fn new_in_memory_reporting(
        skill_registry: Arc<tokio::sync::RwLock<cog_core::SkillRegistry>>,
        readings: Arc<crate::learning_recurrence_readings::LearningRecurrenceReadings>,
    ) -> Self {
        Self::in_memory(skill_registry, readings)
    }

    fn in_memory(
        skill_registry: Arc<tokio::sync::RwLock<cog_core::SkillRegistry>>,
        recurrence_readings: Arc<crate::learning_recurrence_readings::LearningRecurrenceReadings>,
    ) -> Self {
        let recorder: Arc<dyn LearningRecorder> = Arc::new(InMemoryRecorder::new());
        let detector: Arc<dyn LearningDetector> = Arc::new(DefaultLearningDetector::new());
        let matcher: Arc<dyn LearningMatcher> =
            Arc::new(DefaultLearningMatcher::new(recorder.clone(), None));
        let promoter: Arc<dyn LearningPromoter> =
            Arc::new(DefaultLearningPromoter::new(skill_registry));

        Self {
            detector,
            recorder,
            matcher,
            promoter,
            reviewer: None,
            effectiveness_tracker: None,
            meta_learning: None,
            evolution: None,
            discovery: None,
            rework: Arc::new(crate::change_rework::ChangeReworkGate::new()),
            events: Arc::new(std::sync::OnceLock::new()),
            evolution_cooldowns: Arc::new(
                tokio::sync::Mutex::new(std::collections::HashMap::new()),
            ),
            evolution_cooldown_secs: EVOLUTION_COOLDOWN_SECS,
            tool_error_counts: Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new())),
            tool_error_threshold: TOOL_ERROR_THRESHOLD,
            hook_recurrence_threshold: HOOK_RECURRENCE_THRESHOLD,
            change_recurrence_threshold: CHANGE_RECURRENCE_THRESHOLD,
            recurrence_readings,
        }
    }

    /// Build a **deep self-evolution** engine with effectiveness tracking,
    /// controlled evolution, and autonomous discovery.
    /// This is the highest-tier constructor for systems that need to improve
    /// themselves across sessions.
    ///
    /// The meta-learning engine is *not* built here: it needs the durable state
    /// path, which belongs to the deployment's data volume rather than to this
    /// constructor, and a second engine built anywhere else would be a second
    /// object that records decisions nobody reads. The deployment installs the
    /// one engine through [`MetaLearningEngine::with_durable_state`].
    #[allow(clippy::too_many_arguments)]
    pub fn new_self_evolution(
        skill_registry: Arc<tokio::sync::RwLock<cog_core::SkillRegistry>>,
        work_graph: Option<cog_core::LateService<dyn cog_core::OrchestratorControl>>,
        review_interval: std::time::Duration,
        memory_backend: Arc<dyn cog_core::MemoryBackend>,
        prompt_manager: Option<Arc<dyn cog_core::PromptProvider>>,
        hook_sink: Option<tokio::sync::mpsc::UnboundedSender<serde_json::Value>>,
        tool_sink: Option<tokio::sync::mpsc::UnboundedSender<serde_json::Value>>,
        project_root: Option<std::path::PathBuf>,
        wiki: Option<cog_core::LateService<dyn cog_core::WikiBackend>>,
        change_dir: impl Into<std::path::PathBuf>,
        // The line budget the landing side enforces, read from the key that side
        // reads. Passed in rather than loaded here because a wrong config value
        // has to fail the caller's startup, and this constructor cannot return
        // an error.
        generation_limits: crate::GenerationLimits,
        // Where the recurrence at each threshold is reported. Required rather
        // than optional: the count that this reports on was unread for three
        // weeks, and a default here would make "the reading is wired" something
        // a caller can omit without noticing. The plugin publishes this handle,
        // so it has to exist before the engine does.
        recurrence_readings: Arc<crate::learning_recurrence_readings::LearningRecurrenceReadings>,
    ) -> Self {
        let recorder: Arc<dyn LearningRecorder> = Arc::new(MemoryBackendRecorder::new(
            memory_backend.clone(),
            REFLECTION_NAMESPACE,
        ));
        let detector: Arc<dyn LearningDetector> = Arc::new(DefaultLearningDetector::new());
        let matcher: Arc<dyn LearningMatcher> =
            Arc::new(DefaultLearningMatcher::new(recorder.clone(), None));
        let mut promoter = DefaultLearningPromoter::new(skill_registry.clone());
        if let Some(wiki) = wiki {
            promoter = promoter.with_wiki_late(wiki);
        }
        let promoter: Arc<dyn LearningPromoter> = Arc::new(promoter);
        let reviewer = Arc::new(PeriodicReviewer::new(
            recorder.clone(),
            matcher.clone(),
            promoter.clone(),
            review_interval,
        ));
        let effectiveness_tracker = Arc::new(SkillEffectivenessTracker::new(recorder.clone()));
        let mut evolution = EvolutionEngine::new(skill_registry.clone(), prompt_manager.clone())
            .with_change_dir(change_dir)
            .with_max_changed_lines(generation_limits.max_changed_lines);
        if let Some(graph) = work_graph {
            evolution = evolution.with_work_graph(graph);
        }
        if let Some(tx) = hook_sink {
            evolution = evolution.with_hook_sink(tx);
        }
        if let Some(tx) = tool_sink {
            evolution = evolution.with_tool_sink(tx);
        }
        if let Some(root) = project_root {
            evolution = evolution.with_project_root(root);
        }
        let evolution = Arc::new(evolution);
        let discovery = Arc::new(DiscoveryEngine::new(recorder.clone()));

        Self {
            detector,
            recorder,
            matcher,
            promoter,
            reviewer: Some(reviewer),
            effectiveness_tracker: Some(effectiveness_tracker),
            meta_learning: None,
            evolution: Some(evolution),
            discovery: Some(discovery),
            rework: Arc::new(crate::change_rework::ChangeReworkGate::new()),
            events: Arc::new(std::sync::OnceLock::new()),
            evolution_cooldowns: Arc::new(
                tokio::sync::Mutex::new(std::collections::HashMap::new()),
            ),
            evolution_cooldown_secs: EVOLUTION_COOLDOWN_SECS,
            tool_error_counts: Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new())),
            tool_error_threshold: TOOL_ERROR_THRESHOLD,
            hook_recurrence_threshold: HOOK_RECURRENCE_THRESHOLD,
            change_recurrence_threshold: CHANGE_RECURRENCE_THRESHOLD,
            recurrence_readings,
        }
    }

    /// Build a production-grade engine with all Phase-1/2/3 components.
    /// Uses [`MemoryBackendRecorder`] so that learnings and errors are persisted
    /// through the three-layer memory pipeline (raw → schema → summary).
    pub fn new_production(
        skill_registry: Arc<tokio::sync::RwLock<cog_core::SkillRegistry>>,
        review_interval: std::time::Duration,
        memory_backend: Arc<dyn cog_core::MemoryBackend>,
    ) -> Self {
        let recorder: Arc<dyn LearningRecorder> = Arc::new(MemoryBackendRecorder::new(
            memory_backend,
            REFLECTION_NAMESPACE,
        ));
        let detector: Arc<dyn LearningDetector> = Arc::new(DefaultLearningDetector::new());
        let matcher: Arc<dyn LearningMatcher> =
            Arc::new(DefaultLearningMatcher::new(recorder.clone(), None));
        let promoter: Arc<dyn LearningPromoter> =
            Arc::new(DefaultLearningPromoter::new(skill_registry.clone()));
        let reviewer = Arc::new(PeriodicReviewer::new(
            recorder.clone(),
            matcher.clone(),
            promoter.clone(),
            review_interval,
        ));
        Self {
            detector,
            recorder,
            matcher,
            promoter,
            reviewer: Some(reviewer),
            effectiveness_tracker: None,
            meta_learning: None,
            evolution: None,
            discovery: None,
            rework: Arc::new(crate::change_rework::ChangeReworkGate::new()),
            events: Arc::new(std::sync::OnceLock::new()),
            evolution_cooldowns: Arc::new(
                tokio::sync::Mutex::new(std::collections::HashMap::new()),
            ),
            evolution_cooldown_secs: EVOLUTION_COOLDOWN_SECS,
            tool_error_counts: Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new())),
            tool_error_threshold: TOOL_ERROR_THRESHOLD,
            hook_recurrence_threshold: HOOK_RECURRENCE_THRESHOLD,
            change_recurrence_threshold: CHANGE_RECURRENCE_THRESHOLD,
            // Nothing publishes this handle: this constructor builds a store,
            // not the deployment's engine. The count is still recorded, so the
            // call sites are one shape rather than two.
            recurrence_readings: Arc::new(
                crate::learning_recurrence_readings::LearningRecurrenceReadings::new(),
            ),
        }
    }

    /// Build an engine with an arbitrary recorder (e.g. custom backend).
    pub fn new_with_recorder(
        recorder: Arc<dyn LearningRecorder>,
        skill_registry: Arc<tokio::sync::RwLock<cog_core::SkillRegistry>>,
        review_interval: std::time::Duration,
    ) -> Self {
        let detector: Arc<dyn LearningDetector> = Arc::new(DefaultLearningDetector::new());
        let matcher: Arc<dyn LearningMatcher> =
            Arc::new(DefaultLearningMatcher::new(recorder.clone(), None));
        let promoter: Arc<dyn LearningPromoter> =
            Arc::new(DefaultLearningPromoter::new(skill_registry.clone()));
        let reviewer = Arc::new(PeriodicReviewer::new(
            recorder.clone(),
            matcher.clone(),
            promoter.clone(),
            review_interval,
        ));
        Self {
            detector,
            recorder,
            matcher,
            promoter,
            reviewer: Some(reviewer),
            effectiveness_tracker: None,
            meta_learning: None,
            evolution: None,
            discovery: None,
            rework: Arc::new(crate::change_rework::ChangeReworkGate::new()),
            events: Arc::new(std::sync::OnceLock::new()),
            evolution_cooldowns: Arc::new(
                tokio::sync::Mutex::new(std::collections::HashMap::new()),
            ),
            evolution_cooldown_secs: EVOLUTION_COOLDOWN_SECS,
            tool_error_counts: Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new())),
            tool_error_threshold: TOOL_ERROR_THRESHOLD,
            hook_recurrence_threshold: HOOK_RECURRENCE_THRESHOLD,
            change_recurrence_threshold: CHANGE_RECURRENCE_THRESHOLD,
            recurrence_readings: Arc::new(
                crate::learning_recurrence_readings::LearningRecurrenceReadings::new(),
            ),
        }
    }

    /// Convenience: detect + match + record in one call. The bump runs before the
    /// write on purpose — `record_learning` is the only writer of
    /// `recurrence_count` and it writes the value it is handed, so the reverse
    /// order drops the increment.
    pub async fn process_learning(&self, learning: Learning) -> cog_core::SFResult<Learning> {
        let mut learning = learning;
        self.matcher.update_recurrence(&mut learning).await?;
        self.recorder.record_learning(learning.clone()).await?;
        Ok(learning)
    }

    /// Check whether the evolution trigger keyed by `key` is still in its
    /// cooldown period.  If not, mark it as triggered now and return `true`.
    async fn check_evolution_cooldown(&self, key: &str) -> bool {
        let mut cooldowns = self.evolution_cooldowns.lock().await;
        let now = chrono::Utc::now();
        let cutoff = now - chrono::Duration::seconds(self.evolution_cooldown_secs as i64);
        cooldowns.retain(|_k, v| *v > cutoff);
        match cooldowns.get(key) {
            Some(last)
                if now.signed_duration_since(*last).num_seconds()
                    < self.evolution_cooldown_secs as i64 =>
            {
                tracing::debug!("Evolution trigger '{}' still in cooldown", key);
                false
            }
            _ => {
                cooldowns.insert(key.to_string(), now);
                true
            }
        }
    }

    /// Process an `AgentEvent` through the full pipeline:
    /// detect → record → match → (optionally) promote → evolution triggers.
    pub async fn process_event(&self, event: &cog_core::AgentEvent) -> cog_core::SFResult<()> {
        // 1. Error detection from events
        if let Some(error_entry) = self.detector.detect_error(event) {
            self.recorder.record_error(error_entry).await?;
        }

        // 2. Self-review extraction
        let learnings = self.detector.detect_from_self_review(event);
        for learning in learnings {
            // The recurrence bump is computed **before** the row is written.
            // `record_learning` is the only writer of `recurrence_count`, and it
            // writes the value it is handed: run the increment afterwards and the
            // incremented value is dropped on the floor, leaving every stored row
            // at the initial 1 however many times the pattern recurs -- which is
            // what kept `min_recurrence` from ever being reached. The matcher
            // reads the stored corpus, and `find_similar` filters out the row's
            // own id, so writing afterwards cannot make the row match itself.
            let mut l = learning;
            self.matcher.update_recurrence(&mut l).await?;
            self.recorder.record_learning(l.clone()).await?;

            // Attempt promotion immediately
            cog_core::ignore_lost!(self.promoter.promote_if_ready(&l).await);

            // Evolution triggers for mature learnings (same logic as process_context)
            self.maybe_trigger_evolution_from_learning(&l).await;
        }

        Ok(())
    }

    /// Given a mature learning, trigger synthesize_hook and, for a code defect,
    /// the hand-off to the main flow, if recurrence thresholds are crossed and
    /// cooldown allows.
    async fn maybe_trigger_evolution_from_learning(&self, l: &cog_core::Learning) {
        use crate::learning_recurrence_readings::Gate;
        // Report where the count stands, whichever way the threshold answers.
        // Sampling the crossing instead would make "the counts are climbing and
        // nothing has matured yet" indistinguishable from "nothing is being
        // counted at all", which is the reading this exists to separate.
        self.recurrence_readings
            .record(Gate::Hook, l.recurrence_count);
        if l.recurrence_count >= self.hook_recurrence_threshold {
            let hook_key = format!(
                "hook:{}:{:?}",
                l.pattern_key.as_deref().unwrap_or("unknown"),
                l.area
            );
            if self.check_evolution_cooldown(&hook_key).await {
                if let Some(ref evolution) = self.evolution {
                    let event_pattern = format!("{}: {}", l.summary, l.details);
                    let action_outcomes = vec![
                        l.suggested_action.clone(),
                        format!("Area: {:?}, Category: {:?}", l.area, l.category),
                    ];
                    tracing::info!(
                        learning_id = %l.id,
                        recurrence = l.recurrence_count,
                        "Triggering synthesize_hook for mature learning"
                    );
                    if let Err(e) = evolution
                        .synthesize_hook(&event_pattern, &action_outcomes)
                        .await
                    {
                        tracing::warn!("synthesize_hook failed: {}", e);
                    }
                }
            }
        }

        let is_code_related = matches!(l.category, cog_core::LearningCategory::Correction);
        // Two ways to be mature enough to generate for, because the two kinds of
        // record are not the same kind of thing. A self-review pattern has to be
        // seen `change_recurrence_threshold` times before it is a defect rather
        // than a coincidence. A refusal was already a verdict on one artifact
        // the system chose to submit, and its evidence was a full test run: the
        // first one is worth acting on, and holding it until the count matured
        // is how the same defect got generated, refused and generated again.
        let refused_by_a_gate = matches!(l.source, cog_core::LearningSource::ChangeRefusal);
        // The change half only: this threshold is not consulted for the other
        // categories, and reporting it for them would put counts in the change
        // gate's distribution that the change gate never saw.
        if is_code_related {
            self.recurrence_readings
                .record(Gate::Change, l.recurrence_count);
        }
        if is_code_related
            && (refused_by_a_gate || l.recurrence_count >= self.change_recurrence_threshold)
        {
            let change_key = format!(
                "change:{}:{:?}",
                l.pattern_key.as_deref().unwrap_or("unknown"),
                l.area
            );
            if self
                .the_hand_off_takes_its_turn(refused_by_a_gate, &change_key)
                .await
            {
                self.hand_off_change_rework(l, refused_by_a_gate).await;
            }
        }
    }

    /// Whether this trigger may hand the requirement back to the main flow now,
    /// or whether the same key fired too recently.
    ///
    /// The window is meant for the self-review half, and that half can afford to
    /// wait: its patterns recur, so a turn lost now is bought later by the same
    /// defect showing up again. A refusal is not that. It is one verdict on one
    /// artifact, the artifact is retired on the verdict, and the record this
    /// trigger holds is never seen again -- a turn it loses here is a
    /// requirement dropped for good, and the rule that watches for the hand-off
    /// being dead fires a day later with nothing left to point at.
    ///
    /// It is also what lets the loop run. A second attempt that fails the same
    /// way is refused with the same cause on the same files, which is the same
    /// key, so a refusal that queued behind its own predecessor would stop the
    /// regeneration exactly where it has to continue: red, repaired, and round
    /// again until the gate is green. Nothing is exposed by skipping the queue
    /// for it -- one refusal retires one artifact, so this can be entered at
    /// most once per refused change and has nothing to storm with.
    async fn the_hand_off_takes_its_turn(&self, refused_by_a_gate: bool, key: &str) -> bool {
        refused_by_a_gate || self.check_evolution_cooldown(key).await
    }

    /// Hand a code defect back to the main evolution flow as a task.
    ///
    /// The defect is generated for by the same generator every other entry point
    /// uses, not by a second one living here. What this side owns is the
    /// requirement: which files the gate named, what it said, and which criterion
    /// refused it. Those travel as data in the task payload rather than as prose
    /// in a prompt, so the next attempt is judged against the same facts by the
    /// same gate -- a second generator iterating on its own structural check is
    /// how a change gets generated, refused and generated again from the verdict
    /// text instead of from the tree.
    async fn hand_off_change_rework(&self, l: &cog_core::Learning, refused_by_a_gate: bool) {
        let orchestrator = match self.rework.submission() {
            // The requirement is not lost here: the process that owns submission
            // sees the same learning and hands it off.
            crate::change_rework::Submission::NotOwner => return,
            crate::change_rework::Submission::NoExecutor => {
                self.rework
                    .record(crate::change_rework::ChangeReworkOutcome::NoExecutor);
                tracing::warn!(
                    learning_id = %l.id,
                    "no orchestrator to hand a code defect to; the requirement has no way out"
                );
                return;
            }
            crate::change_rework::Submission::Ready(orchestrator) => orchestrator,
        };

        // The refused files are the requirement when they are known: they are
        // what the gate said was wrong, and naming them is the difference
        // between a next attempt that can find the defect and one that searches
        // a whole crate for it.
        //
        // A path refusal is the one case where that reading inverts. The files
        // it names are the ones this instance may not touch, so an attempt aimed
        // at them is refused by construction, and the requirement would spend
        // its budget re-deriving a verdict already in hand. There the names
        // travel as the surface to stay out of and the aim is the area.
        let named_files: Vec<String> = l.related_files.clone();
        let aim = if named_files.is_empty() {
            format!("on the {:?} module", l.area)
        } else if matches!(
            l.rejection_cause,
            Some(cog_core::RejectionCause::ForbiddenPath)
        ) {
            format!(
                "with the goal itself, staying out of the paths that check \
                 refused: {}",
                named_files.join(", ")
            )
        } else {
            format!("on {}", named_files.join(", "))
        };
        // The first line is the landing header, so it leads with what tells one
        // rework from another -- the module or files the refused change was
        // about -- rather than with the sentence every rework shares.
        let goal = format!(
            "Rework the change {aim}\n\nFix a defect the {} check reported, {}. Regenerate the \
             change so that it applies to the current tree and passes the gate that refused \
             the last attempt. Do not reconstruct the file from the verdict: read \
             the file as it is.\n\nEvidence:\n{}",
            l.rejection_cause
                .map(|c| c.as_str())
                .unwrap_or("change")
                .replace('_', " "),
            aim,
            l.details
        );

        // Hung on the row itself rather than left to the goal text: the goal is
        // read by the generator, this is read by whoever asks whether the
        // requirement closed. Built before the payload moves the file list.
        let acceptance = crate::change_rework::rework_acceptance(
            l.rejection_cause.map(|c| c.as_str()),
            &rework_surface(l, &named_files),
        );

        let task_id = rework_task_id(l, refused_by_a_gate);
        let mut task = cog_core::Task::new(
            task_id.clone(),
            cog_core::TaskType::Custom(crate::change_rework::REWORK_TASK_KIND.into()),
            serde_json::json!({
                "goal": goal,
                (cog_core::INPUT_EVOLUTION_MODE): cog_core::EVOLUTION_MODE_GENERATE_CHANGE,
                (cog_core::INPUT_TASK_KIND): crate::change_rework::REWORK_TASK_KIND,
                "learning_id": l.id,
                "rejection_cause": l.rejection_cause.map(|c| c.as_str()),
                // The two things the main flow needs, as fields rather than only
                // inside the goal text: the digest is what the refused run
                // actually printed, and the file list is where it printed it.
                "failure_digest": l.details,
                "named_files": named_files,
            }),
        );
        task.add_how_it_ends(acceptance);

        tracing::info!(
            learning_id = %l.id,
            task_id = %task_id,
            recurrence = l.recurrence_count,
            refused_by_a_gate,
            "Handing a code defect back to the main flow"
        );
        // 回流也是一条到达：被拒的变更要重新实现，这件事本身先落成事实，
        // 任务定义才能沿因果追回它（见 scripts/db-generation-lineage-census.py）。
        let mut arrival: Option<String> = None;
        if let Some(events) = self.events.get() {
            let event_id = events.next_event_id();
            let row = cog_core::IntentRow::new("reflection", "reflection", "", &goal, None);
            if events
                .append(cog_core::intent_received_event(&row, &event_id))
                .await
                .is_ok()
            {
                task.input["intent_id"] = serde_json::json!(event_id);
                arrival = Some(event_id);
            }
        }
        match orchestrator.submit_goal_auto(&goal, vec![task]).await {
            Ok(_) => {
                if let (Some(events), Some(arrival)) = (self.events.get(), arrival.as_ref()) {
                    for event in cog_core::intent_triaged_events(
                        std::slice::from_ref(arrival),
                        "task",
                        "refused change handed back as rework task",
                        &task_id,
                        "reflection",
                        chrono::Utc::now(),
                    ) {
                        if let Err(e) = events.append(event).await {
                            tracing::warn!(task_id = %task_id, error = %e, "rework triage fact did not land");
                            break;
                        }
                    }
                }
                self.rework
                    .record(crate::change_rework::ChangeReworkOutcome::Submitted)
            }
            Err(e) => {
                self.rework
                    .record(crate::change_rework::ChangeReworkOutcome::SubmitFailed);
                tracing::warn!(task_id = %task_id, error = %e, "rework hand-off refused by the orchestrator");
            }
        }
    }

    /// Process tool execution results for pattern detection.
    /// When a tool fails repeatedly, triggers `suggest_tool_variant` via the
    /// evolution engine so the system can autonomously improve its tooling.
    pub async fn process_tool_result(
        &self,
        tool_name: &str,
        result: &serde_json::Value,
        is_error: bool,
    ) -> cog_core::SFResult<()> {
        if let Some(error_entry) = self
            .detector
            .detect_from_tool_result(tool_name, result, is_error)
        {
            self.recorder.record_error(error_entry).await?;
        }

        if is_error {
            let mut counts = self.tool_error_counts.lock().await;
            let count = counts.entry(tool_name.to_string()).or_insert(0);
            *count += 1;
            let current = *count;
            drop(counts);

            if current >= self.tool_error_threshold {
                let cooldown_key = format!("tool:{}", tool_name);
                if self.check_evolution_cooldown(&cooldown_key).await {
                    if let Some(ref evolution) = self.evolution {
                        let error_patterns =
                            vec![serde_json::to_string(result).unwrap_or_default()];
                        tracing::info!(
                            tool = %tool_name,
                            errors = current,
                            "Triggering suggest_tool_variant for repeatedly failing tool"
                        );
                        if let Err(e) = evolution
                            .suggest_tool_variant(tool_name, &error_patterns)
                            .await
                        {
                            tracing::warn!("suggest_tool_variant failed for {}: {}", tool_name, e);
                        }
                    }
                    // Reset counter so we don't re-trigger immediately.
                    let mut counts = self.tool_error_counts.lock().await;
                    counts.remove(tool_name);
                }
            }
        } else {
            // Success: decay the error count (remove entry to prevent unbounded growth).
            let mut counts = self.tool_error_counts.lock().await;
            counts.remove(tool_name);
        }

        Ok(())
    }

    /// Process a full context window after a run completes.
    /// When learnings reach maturity (recurrence threshold), triggers
    /// `synthesize_hook` and, for code-related issues, a hand-off to the main
    /// flow's change generation.
    pub async fn process_context(&self, messages: &[cog_core::Message]) -> cog_core::SFResult<()> {
        let learnings = self.detector.detect_from_context(messages);
        for learning in learnings {
            // Bump first, write second -- same reason as `process_event`: the
            // stored row is where the count is read from, and an increment that
            // runs after the write is never stored.
            let mut l = learning;
            self.matcher.update_recurrence(&mut l).await?;
            self.recorder.record_learning(l.clone()).await?;
            cog_core::ignore_lost!(self.promoter.promote_if_ready(&l).await);
            self.maybe_trigger_evolution_from_learning(&l).await;
        }
        Ok(())
    }

    /// Start the background periodic reviewer if configured.
    pub fn start_reviewer(&self) -> Option<tokio::task::JoinHandle<()>> {
        self.reviewer.as_ref().map(|r| {
            let r = r.clone();
            tokio::spawn(async move {
                r.run().await;
            })
        })
    }

    #[cfg(test)]
    pub fn set_cooldown_secs(&mut self, secs: u64) {
        self.evolution_cooldown_secs = secs;
    }

    // ========================================================================
    // Deep Self-Evolution Integration Methods
    // ========================================================================

    /// Feed a skill usage outcome into the effectiveness tracker.
    pub async fn process_skill_outcome(
        &self,
        outcome: cog_core::SkillOutcome,
    ) -> cog_core::SFResult<()> {
        if let Some(ref tracker) = self.effectiveness_tracker {
            tracker.record_outcome(outcome).await?;
        }
        Ok(())
    }

    /// Apply effectiveness-tracker recommendations to the skill registry.
    ///
    /// `refines` is the caller saying it is the one process allowed to run the
    /// refinement branch: that one hands the judgement to an employee and writes
    /// the answer back as a skill config, so two processes doing it would each
    /// get their own answer for the same skill and overwrite one another. Every
    /// other branch is in-process state and is meant to run wherever the outcomes
    /// are recorded.
    pub async fn apply_effectiveness_actions(
        &self,
        skill_registry: Arc<tokio::sync::RwLock<cog_core::SkillRegistry>>,
        refines: bool,
    ) -> cog_core::SFResult<()> {
        if let Some(ref tracker) = self.effectiveness_tracker {
            let skill_ids = tracker.tracked_skill_ids().await;
            for sid in skill_ids {
                tracker
                    .apply_action(
                        &sid,
                        skill_registry.clone(),
                        self.evolution.clone(),
                        refines,
                    )
                    .await?;
            }
        }
        Ok(())
    }

    /// Read a finished discovery probe's outcome off the task row it completed
    /// as, and hand the verdict to the engine.
    ///
    /// The caller passes the **payload**, not a success flag: the probe is
    /// claimed by whichever executor accepts its task type, so the outcome of
    /// the run that carried it is a statement about that run. Only a verdict
    /// the producer wrote about the combination itself is a statement about the
    /// combination, and it is looked up under the key the two sides agree on
    /// (`cog_core::contract::task`). A payload that does not carry one reads as
    /// [`crate::types::DiscoveryStatus::Unmeasured`] — a reading of its own,
    /// which is what makes "no producer answers yet" countable rather than
    /// silent.
    pub async fn evaluate_discovery_result(
        &self,
        task: &crate::types::DiscoveryTask,
        result: Option<&serde_json::Value>,
    ) -> cog_core::SFResult<crate::types::DiscoveryStatus> {
        let verdict = cog_core::contract::task::DiscoveryVerdict::of(result);
        let notes = result
            .and_then(|r| r.get(cog_core::contract::task::DISCOVERY_NOTES_FIELD))
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        match self.discovery {
            Some(ref disc) => disc.evaluate_result(task, verdict, notes).await,
            // No engine means no reader for this probe's outcome, which is not
            // a verdict about it either: reporting `Inconclusive` here would
            // put a measurement that never happened into the same cell as one
            // that did and settled nothing.
            None => Ok(crate::types::DiscoveryStatus::Unmeasured),
        }
    }

    /// Record the result of a Squad run so reflection can learn from
    /// collaboration quality.
    pub async fn record_squad_result(
        &self,
        task_id: &str,
        goal: &str,
        success: bool,
        pge_mode: &str,
        score: Option<f32>,
        latency_ms: u64,
    ) -> cog_core::SFResult<()> {
        let category = if success {
            cog_core::LearningCategory::Insight
        } else {
            cog_core::LearningCategory::Correction
        };
        let priority = if success {
            cog_core::Priority::Medium
        } else {
            cog_core::Priority::High
        };
        let summary = format!(
            "Squad {} for self-evolution task {}",
            if success { "succeeded" } else { "failed" },
            task_id
        );
        let details = format!(
            "Goal: {}\nPGE mode: {}\nScore: {:?}\nLatency: {}ms",
            goal, pge_mode, score, latency_ms
        );
        let mut learning = cog_core::Learning::new(
            category,
            priority,
            cog_core::Area::Backend,
            summary,
            details,
            "Use this outcome to improve future self-evolution change generation",
            cog_core::LearningSource::SelfReview,
        );
        learning.related_tasks.push(task_id.to_string());
        self.matcher.update_recurrence(&mut learning).await?;
        self.recorder.record_learning(learning.clone()).await?;

        if let Some(ref tracker) = self.effectiveness_tracker {
            let outcome = cog_core::SkillOutcome {
                skill_id: "squad_execution".into(),
                task_signature: format!("self_evolution:{}", goal),
                success,
                score,
                latency_ms,
                token_cost: 0,
                observed_at: chrono::Utc::now(),
            };
            tracker.record_outcome(outcome).await?;
        }

        Ok(())
    }

    /// Record the outcome of a generated change after it has been applied,
    /// tested, built, or deployed.
    pub async fn record_change_outcome(
        &self,
        change_id: &str,
        success: bool,
        test_output: &str,
    ) -> cog_core::SFResult<()> {
        let category = if success {
            cog_core::LearningCategory::BestPractice
        } else {
            cog_core::LearningCategory::Correction
        };
        let priority = if success {
            cog_core::Priority::Medium
        } else {
            cog_core::Priority::High
        };
        let summary = format!(
            "Change {} {}",
            change_id,
            if success {
                "deployed successfully"
            } else {
                "failed during apply/test/build/deploy"
            }
        );
        // Same spend as a refusal's evidence, and the same reason it is a spend
        // rather than a cut: see `failure_digest`. Slicing at a byte offset also
        // panicked here when the cut landed inside a multi-byte character, which
        // a transcript carrying one localised assertion message will do.
        let digest =
            cog_core::contract::reflection::failure_digest(test_output, CHANGE_EVIDENCE_BUDGET);
        let details = format!("Test output summary: {}", digest);
        let mut learning = cog_core::Learning::new(
            category,
            priority,
            cog_core::Area::Backend,
            summary,
            details,
            "Use this outcome to improve future change generation and validation",
            cog_core::LearningSource::SelfReview,
        );
        learning.related_tasks.push(change_id.to_string());
        self.matcher.update_recurrence(&mut learning).await?;
        self.recorder.record_learning(learning.clone()).await?;

        self.note_change_skill_outcome(change_id, success).await?;

        Ok(())
    }

    /// Record a change that a deterministic gate criterion refused.
    ///
    /// The refusal is the strongest evidence this system produces about its own
    /// generation: an artifact was written, the gate read it, and a check that
    /// needs no judgement said no. Two things make it usable, and neither was
    /// here.
    ///
    /// First, the recurrence key. A learning's count is what decides whether a
    /// defect is recurring enough to generate for, and between two refusals
    /// that count was decided by how much English their dumps happened to share
    /// — two changes stopped by two different checks could accumulate into one
    /// count, and one check failing on two files could fail to accumulate at
    /// all. The key here is built from the two facts that make the count mean
    /// something: which criterion, and which files it was refused on.
    ///
    /// Second, the offer to the triggers. Every other learning path hands its
    /// learning to `maybe_trigger_evolution_from_learning`; this one
    /// ended at the recorder, so the corpus grew a Correction per refused change
    /// while generation was never told about any of them. That is the whole
    /// reason a refusal is recorded at all.
    ///
    /// The general [`Self::record_change_outcome`] deliberately does not call
    /// the trigger: it also carries failures that are already answered by
    /// something bounded — a CI failure is re-driven under a per-cause budget —
    /// and generating from the same evidence as well would spend two budgets on
    /// one defect.
    pub async fn record_change_refusal(
        &self,
        change_id: &str,
        cause: cog_core::RejectionCause,
        files: &[std::path::PathBuf],
        detail: &str,
    ) -> cog_core::SFResult<()> {
        // Spend the budget on the diagnosis rather than on the head of the
        // transcript: a `--workspace` run puts its failing tests hundreds of
        // lines in, so a head-truncated dump hands generation the passing tests
        // and withholds the symptom. See `failure_digest`.
        let digest = cog_core::contract::reflection::failure_digest(detail, CHANGE_EVIDENCE_BUDGET);
        let mut learning = cog_core::Learning::new(
            cog_core::LearningCategory::Correction,
            cog_core::Priority::High,
            cog_core::Area::Backend,
            format!(
                "Change {} was refused by the {} check",
                change_id,
                cause.as_str()
            ),
            format!(
                "Refused on: {}\nEvidence: {}",
                refusal_subject(cause, files),
                digest
            ),
            format!(
                "Read what the {} check reported before generating for this again",
                cause.as_str()
            ),
            cog_core::LearningSource::ChangeRefusal,
        );
        learning.pattern_key = Some(refusal_pattern_key(cause, files));
        learning.rejection_cause = Some(cause);
        // The refused files travel as data, not only inside the prose of
        // `details`, because they are the target of the generation this record
        // may trigger: a requirement that says "Backend module" sends the next
        // attempt looking for the defect anywhere in a crate when the gate
        // named the file. Sorted and deduplicated the way the pattern key
        // spells them, so one refusal is one target set.
        learning.related_files = named_files(files)
            .split(',')
            .filter(|file| !file.is_empty())
            .map(str::to_string)
            .collect();
        learning.related_tasks.push(change_id.to_string());
        self.matcher.update_recurrence(&mut learning).await?;
        self.recorder.record_learning(learning.clone()).await?;
        self.note_change_skill_outcome(change_id, false).await?;

        self.maybe_trigger_evolution_from_learning(&learning).await;
        Ok(())
    }

    /// Feed one change's outcome to the skill effectiveness tracker.
    ///
    /// Shared by every way a change can end so the skill reading counts the
    /// same population whichever path recorded it.
    async fn note_change_skill_outcome(
        &self,
        change_id: &str,
        success: bool,
    ) -> cog_core::SFResult<()> {
        if let Some(ref tracker) = self.effectiveness_tracker {
            let outcome = cog_core::SkillOutcome {
                skill_id: "change_deployment".into(),
                task_signature: format!("change:{}", change_id),
                success,
                score: if success { Some(1.0) } else { Some(0.0) },
                latency_ms: 0,
                token_cost: 0,
                observed_at: chrono::Utc::now(),
            };
            tracker.record_outcome(outcome).await?;
        }
        Ok(())
    }

    /// Trigger skill refinement via the evolution engine.
    pub async fn evolve_skill(
        &self,
        skill_id: &str,
    ) -> cog_core::SFResult<Option<crate::types::EvolutionResult>> {
        match self.evolution {
            Some(ref evo) => evo.refine_skill(skill_id).await,
            None => Ok(None),
        }
    }

    /// Synthesize a hook definition from an observed event pattern.
    pub async fn synthesize_hook(
        &self,
        event_pattern: &str,
        action_outcomes: &[String],
    ) -> cog_core::SFResult<Option<crate::types::EvolutionResult>> {
        match self.evolution {
            Some(ref evo) => evo.synthesize_hook(event_pattern, action_outcomes).await,
            None => Ok(None),
        }
    }

    /// Suggest an improved tool variant based on observed error patterns.
    pub async fn suggest_tool_variant(
        &self,
        tool_name: &str,
        error_patterns: &[String],
    ) -> cog_core::SFResult<Option<crate::types::EvolutionResult>> {
        match self.evolution {
            Some(ref evo) => evo.suggest_tool_variant(tool_name, error_patterns).await,
            None => Ok(None),
        }
    }
}

#[async_trait::async_trait]
impl cog_core::ReflectionEngine for ReflectionEngine {
    async fn process_tool_result(
        &self,
        tool_name: &str,
        result: &serde_json::Value,
        is_error: bool,
    ) -> cog_core::SFResult<()> {
        Self::process_tool_result(self, tool_name, result, is_error).await
    }

    async fn process_context(&self, messages: &[cog_core::Message]) -> cog_core::SFResult<()> {
        Self::process_context(self, messages).await
    }

    async fn process_event(&self, event: &cog_core::AgentEvent) -> cog_core::SFResult<()> {
        Self::process_event(self, event).await
    }

    async fn process_skill_outcome(
        &self,
        outcome: cog_core::SkillOutcome,
    ) -> cog_core::SFResult<()> {
        Self::process_skill_outcome(self, outcome).await
    }

    async fn record_squad_result(
        &self,
        task_id: &str,
        goal: &str,
        success: bool,
        pge_mode: &str,
        score: Option<f32>,
        latency_ms: u64,
    ) -> cog_core::SFResult<()> {
        Self::record_squad_result(self, task_id, goal, success, pge_mode, score, latency_ms).await
    }

    async fn record_change_outcome(
        &self,
        change_id: &str,
        success: bool,
        test_output: &str,
    ) -> cog_core::SFResult<()> {
        Self::record_change_outcome(self, change_id, success, test_output).await
    }

    fn start_reviewer(&self) -> Option<tokio::task::JoinHandle<()>> {
        Self::start_reviewer(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cog_core::{Area, Learning, LearningCategory, LearningSource, Priority, SkillRegistry};

    /// 四个构造入口共用的那组数只留一个声明。
    ///
    /// 它们不在 `impl Default` 里，也不在 `fn default_*` 里，所以 D5 那条门和
    /// 容量登记表都看不见它们——四个 `new`/`with_*` 各写一遍 3600／3／3／5，
    /// 改一份的那天，四个入口建出来的引擎就是四种行为。
    #[test]
    fn every_constructor_reads_one_set_of_engine_thresholds() {
        let fields = [
            "evolution_cooldown_secs",
            "tool_error_threshold",
            "hook_recurrence_threshold",
            "change_recurrence_threshold",
        ];
        let inlined: Vec<String> = include_str!("lib.rs")
            .lines()
            .filter_map(|line| {
                let (field, value) = line.split_once(':')?;
                let field = field.trim();
                if !fields.contains(&field) {
                    return None;
                }
                let value = value.trim().trim_end_matches(',');
                value
                    .starts_with(|c: char| c.is_ascii_digit())
                    .then(|| format!("{field}: {value}"))
            })
            .collect();
        assert!(
            inlined.is_empty(),
            "构造入口又写死了一组阈值：{inlined:?}——它们只该读各自那条常量"
        );
    }

    #[tokio::test]
    async fn test_reflection_engine_processes_learning() {
        let registry = Arc::new(tokio::sync::RwLock::new(SkillRegistry::new()));
        let engine = ReflectionEngine::new_in_memory(registry);

        let learning = Learning::new(
            LearningCategory::Correction,
            Priority::High,
            Area::Backend,
            "Test correction",
            "Detailed description of the correction",
            "Fix the issue",
            LearningSource::UserFeedback,
        );

        let processed = engine.process_learning(learning.clone()).await.unwrap();
        assert_eq!(processed.id, learning.id);

        let stored = engine.recorder.get_learning(&learning.id).await.unwrap();
        assert!(stored.is_some());
    }

    #[tokio::test]
    async fn test_detector_finds_corrections() {
        let detector = DefaultLearningDetector::new();
        let messages = vec![cog_core::Message::user(
            "Actually, that's not right. You missed the error handling.",
        )];
        let learnings = detector.detect_correction(&messages);
        assert!(!learnings.is_empty());
        assert_eq!(learnings[0].category, LearningCategory::Correction);
    }

    #[tokio::test]
    async fn test_promoter_thresholds() {
        let registry = Arc::new(tokio::sync::RwLock::new(SkillRegistry::new()));
        let promoter = DefaultLearningPromoter::new(registry)
            .with_min_recurrence(3)
            .with_min_tasks(2)
            .with_max_age_days(30);

        let mut learning = Learning::new(
            LearningCategory::BestPractice,
            Priority::Medium,
            Area::Tests,
            "A best practice",
            "Details",
            "Action",
            LearningSource::SelfReview,
        );
        learning.recurrence_count = 2;
        assert!(!promoter.should_promote(&learning));

        learning.recurrence_count = 3;
        learning.related_tasks = vec!["task-1".into(), "task-2".into()];
        assert!(promoter.should_promote(&learning));
    }

    #[tokio::test]
    async fn test_matcher_detects_similar() {
        let recorder = Arc::new(InMemoryRecorder::new());
        let matcher = DefaultLearningMatcher::new(recorder.clone(), None);

        let l1 = Learning::new(
            LearningCategory::Insight,
            Priority::Medium,
            Area::Backend,
            "Database connection pooling",
            "Use connection pooling for better performance",
            "Implement pool",
            LearningSource::Conversation,
        );
        recorder.record_learning(l1.clone()).await.unwrap();

        let l2 = Learning::new(
            LearningCategory::Insight,
            Priority::Medium,
            Area::Backend,
            "Database connection pooling issue",
            "Connection pooling improves database performance significantly",
            "Add pooling",
            LearningSource::Conversation,
        );

        let similar = matcher.find_similar(&l2).await.unwrap();
        assert!(!similar.is_empty());
        assert_eq!(similar[0].id, l1.id);
    }

    /// 一张按台词答复的任务图：引擎投什么活都回同一段正文。
    ///
    /// L1 的三处判断现在是「交给名册」，所以量它们的地方要量的是**投了多少件活**
    /// 和**交回来的答复怎么被读**，不再是「模型被叫了几次」。
    struct ScriptedGraph {
        submitted: Arc<tokio::sync::Mutex<u32>>,
        answer: String,
    }

    impl ScriptedGraph {
        fn answering(answer: impl Into<String>) -> Self {
            Self {
                submitted: Arc::new(tokio::sync::Mutex::new(0)),
                answer: answer.into(),
            }
        }
    }

    #[async_trait::async_trait]
    impl cog_core::contract::work_item::WorkItemGraph for ScriptedGraph {
        async fn submit(
            &self,
            _goal: &str,
            tasks: Vec<cog_core::Task>,
        ) -> cog_core::SFResult<Vec<String>> {
            *self.submitted.lock().await += 1;
            Ok(tasks.into_iter().map(|task| task.id).collect())
        }

        async fn row(&self, _id: &str) -> cog_core::SFResult<Option<cog_core::Task>> {
            let mut row = cog_core::Task::new(
                "scripted",
                cog_core::TaskType::Custom("scripted".into()),
                serde_json::json!({}),
            );
            row.status = cog_core::TaskStatus::Completed;
            row.result = Some(serde_json::json!({ "result": self.answer }));
            Ok(Some(row))
        }
    }

    fn graph_answering(
        answer: impl Into<String>,
    ) -> Arc<dyn cog_core::contract::work_item::WorkItemGraph> {
        Arc::new(ScriptedGraph::answering(answer))
    }

    #[tokio::test]
    async fn test_process_tool_result_triggers_suggest_tool_variant_after_threshold() {
        let registry = Arc::new(tokio::sync::RwLock::new(SkillRegistry::new()));
        let mut engine = ReflectionEngine::new_in_memory(registry);
        let graph = Arc::new(ScriptedGraph::answering(
            r#"{"name":"auto_tool","description":"auto","parameters":{"type":"object"}}"#,
        ));
        let calls = graph.submitted.clone();
        engine.evolution = Some(Arc::new(
            EvolutionEngine::new(
                Arc::new(tokio::sync::RwLock::new(SkillRegistry::new())),
                None,
            )
            .with_task_graph(graph),
        ));
        // Lower threshold so the test doesn't need many iterations.
        engine.tool_error_threshold = 2;
        engine.set_cooldown_secs(0);

        let error_result = serde_json::json!({"error": "connection refused" });

        // First error – no trigger yet.
        engine
            .process_tool_result("test_tool", &error_result, true)
            .await
            .unwrap();
        let c1 = *calls.lock().await;
        assert_eq!(c1, 0, "Should not trigger on first error");

        // Second error – crosses threshold, should trigger suggest_tool_variant.
        engine
            .process_tool_result("test_tool", &error_result, true)
            .await
            .unwrap();
        let c2 = *calls.lock().await;
        assert_eq!(c2, 1, "Should trigger suggest_tool_variant on second error");

        // Success should reset the counter.
        engine
            .process_tool_result("test_tool", &serde_json::json!({"ok": true}), false)
            .await
            .unwrap();

        // Two more errors should trigger again (counter was reset).
        engine
            .process_tool_result("test_tool", &error_result, true)
            .await
            .unwrap();
        let c3 = *calls.lock().await;
        assert_eq!(c3, 1, "Still only 1 after first post-reset error");

        engine
            .process_tool_result("test_tool", &error_result, true)
            .await
            .unwrap();
        let c4 = *calls.lock().await;
        assert_eq!(c4, 2, "Should trigger again after reset + threshold");
    }

    #[tokio::test]
    async fn test_process_context_triggers_synthesize_hook_after_recurrence() {
        let registry = Arc::new(tokio::sync::RwLock::new(SkillRegistry::new()));
        let mut engine = ReflectionEngine::new_in_memory(registry.clone());
        let graph = Arc::new(ScriptedGraph::answering(
            r#"{"name":"auto_tool","description":"auto","parameters":{"type":"object"}}"#,
        ));
        let calls = graph.submitted.clone();
        engine.evolution = Some(Arc::new(
            EvolutionEngine::new(registry, None).with_task_graph(graph),
        ));
        // Lower thresholds.
        engine.hook_recurrence_threshold = 2;
        engine.change_recurrence_threshold = 5;
        engine.set_cooldown_secs(0);

        // Seed the recorder with a similar learning so recurrence bumps to 2.
        let mut seed = Learning::new(
            LearningCategory::Insight,
            Priority::High,
            Area::Backend,
            "Self-review critique for agent 'test-agent'",
            "The agent keeps making the same mistake.",
            "Add working-memory reminders",
            LearningSource::SelfReview,
        );
        seed.recurrence_count = 1;
        engine.recorder.record_learning(seed.clone()).await.unwrap();

        // Trigger a SelfReview event that produces a matching learning.
        let event = cog_core::AgentEvent::SelfReview {
            agent_id: "test-agent".into(),
            status: "NEED_REVISION".into(),
            score: 0.5,
            critique: Some("The agent keeps making the same mistake.".into()),
            suggestions: Some(vec!["Add working-memory reminders".into()]),
            summary: None,
            timestamp: chrono::Utc::now(),
        };

        engine.process_event(&event).await.unwrap();

        let c = *calls.lock().await;
        assert!(
            c >= 1,
            "Should trigger synthesize_hook when recurrence_count reaches threshold"
        );
    }

    /// The stored recurrence is the value the promoter reads, so an increment
    /// that never reaches the row cannot open the gate however often the
    /// pattern recurs. Asserting on the count in memory passes while every
    /// stored row still says 1 -- which is what the pipeline did for three
    /// weeks: the bump ran after `record_learning`, and `record_learning` is
    /// the only writer of the column.
    ///
    /// The assertion is on `list_learnings`, not on the local variable: that
    /// is the read-back the promotion check actually performs.
    #[tokio::test]
    async fn the_recurrence_of_a_repeat_is_stored_and_not_only_counted() {
        let registry = Arc::new(tokio::sync::RwLock::new(SkillRegistry::new()));
        let engine = ReflectionEngine::new_in_memory(registry);

        let event = cog_core::AgentEvent::SelfReview {
            agent_id: "test-agent".into(),
            status: "NEED_REVISION".into(),
            score: 0.5,
            critique: Some("The agent keeps making the same mistake.".into()),
            suggestions: Some(vec!["Add working-memory reminders".into()]),
            summary: None,
            timestamp: chrono::Utc::now(),
        };

        for occurrence in 1..=3u32 {
            engine.process_event(&event).await.unwrap();
            let stored = engine.recorder.list_learnings(None).await.unwrap();
            let highest = stored.iter().map(|l| l.recurrence_count).max().unwrap_or(0);
            assert_eq!(
                highest, occurrence,
                "occurrence {occurrence} of a pattern must be stored as {occurrence}"
            );
        }
    }

    /// A deployment with no reachable memory backend runs the in-memory engine,
    /// and that engine's corpus dies with the process — so the count the
    /// thresholds act on has to be readable from outside the process. A readings
    /// handle that is published but never handed to this constructor leaves the
    /// series at a constant zero, which is indistinguishable from a pipeline
    /// that detects nothing.
    #[tokio::test]
    async fn the_engine_a_deployment_falls_back_to_reports_the_recurrence_at_its_thresholds() {
        use crate::learning_recurrence_readings::{Gate, LearningRecurrenceReadings};

        let registry = Arc::new(tokio::sync::RwLock::new(SkillRegistry::new()));
        let readings = Arc::new(LearningRecurrenceReadings::new());
        let engine = ReflectionEngine::new_in_memory_reporting(registry, readings.clone());

        let event = cog_core::AgentEvent::SelfReview {
            agent_id: "test-agent".into(),
            status: "NEED_REVISION".into(),
            score: 0.5,
            critique: Some("The agent keeps making the same mistake.".into()),
            suggestions: Some(vec!["Add working-memory reminders".into()]),
            summary: None,
            timestamp: chrono::Utc::now(),
        };
        engine.process_event(&event).await.unwrap();

        // The hook threshold is consulted on every detected learning; the change
        // threshold only on the code-defect half, which a self-review is not.
        assert_eq!(
            readings.consulted(Gate::Hook, "1"),
            1,
            "the count a detected learning carries has to reach the reading"
        );
        assert_eq!(
            readings.consulted(Gate::Change, "1"),
            0,
            "the change threshold was never consulted, so it must not be counted"
        );
    }

    #[tokio::test]
    async fn test_process_tool_result_sends_to_tool_sink() {
        let registry = Arc::new(tokio::sync::RwLock::new(SkillRegistry::new()));
        let mut engine = ReflectionEngine::new_in_memory(registry);
        let (tool_tx, mut tool_rx) = tokio::sync::mpsc::unbounded_channel::<serde_json::Value>();

        let mut evolution = crate::evolution::EvolutionEngine::new(
            Arc::new(tokio::sync::RwLock::new(SkillRegistry::new())),
            None,
        )
        .with_task_graph(graph_answering(
            r#"{"name":"test_tool_v2","description":"Improved test tool","parameters":{"type":"object","properties":{}}}"#,
        ));
        evolution = evolution.with_tool_sink(tool_tx);
        engine.evolution = Some(Arc::new(evolution));
        engine.tool_error_threshold = 1;
        engine.set_cooldown_secs(0);

        engine
            .process_tool_result(
                "test_tool",
                &serde_json::json!({"error": "connection refused"}),
                true,
            )
            .await
            .unwrap();

        let received = tokio::time::timeout(std::time::Duration::from_secs(2), tool_rx.recv())
            .await
            .unwrap()
            .expect("tool_sink should receive a tool variant JSON");
        assert_eq!(received["name"], "test_tool_v2");
        assert_eq!(received["description"], "Improved test tool");
        assert_eq!(received["parameters"]["type"], "object");
    }

    #[tokio::test]
    async fn test_process_event_sends_to_hook_sink() {
        let registry = Arc::new(tokio::sync::RwLock::new(SkillRegistry::new()));
        let mut engine = ReflectionEngine::new_in_memory(registry.clone());
        let (hook_tx, mut hook_rx) = tokio::sync::mpsc::unbounded_channel::<serde_json::Value>();

        let mut evolution = crate::evolution::EvolutionEngine::new(registry, None)
            .with_task_graph(graph_answering(
                r#"{"id":"test-hook","trigger":"on_task_fail","action":{"type":"log","level":"info"}}"#,
            ));
        evolution = evolution.with_hook_sink(hook_tx);
        engine.evolution = Some(Arc::new(evolution));
        engine.hook_recurrence_threshold = 1;
        engine.set_cooldown_secs(0);

        // Seed the recorder with a matching learning so recurrence bumps to threshold.
        let mut seed = Learning::new(
            LearningCategory::Insight,
            Priority::High,
            Area::Backend,
            "Self-review critique for agent 'test-agent'",
            "The agent keeps making the same mistake.",
            "Add working-memory reminders",
            LearningSource::SelfReview,
        );
        seed.recurrence_count = 1;
        engine.recorder.record_learning(seed.clone()).await.unwrap();

        let event = cog_core::AgentEvent::SelfReview {
            agent_id: "test-agent".into(),
            status: "NEED_REVISION".into(),
            score: 0.5,
            critique: Some("The agent keeps making the same mistake.".into()),
            suggestions: Some(vec!["Add working-memory reminders".into()]),
            summary: None,
            timestamp: chrono::Utc::now(),
        };

        engine.process_event(&event).await.unwrap();

        let received = tokio::time::timeout(std::time::Duration::from_secs(2), hook_rx.recv())
            .await
            .unwrap()
            .expect("hook_sink should receive a hook JSON");
        assert_eq!(received["id"], "test-hook");
        assert_eq!(received["trigger"], "on_task_fail");
        assert_eq!(received["action"]["type"], "log");
    }

    #[tokio::test]
    async fn test_evolution_results_persisted_with_generated_status() {
        let evolution = EvolutionEngine::new(
            Arc::new(tokio::sync::RwLock::new(SkillRegistry::new())),
            None,
        )
        .with_task_graph(graph_answering(
            r#"{"name":"persisted_tool","description":"A tool","parameters":{"type":"object","properties":{}}}"#,
        ));

        let result = evolution
            .suggest_tool_variant("base_tool", &["error1".into()])
            .await
            .unwrap()
            .expect("suggest_tool_variant should return a result");

        assert_eq!(result.status, EvolutionStatus::Generated);
        assert_eq!(result.artifact_id, "persisted_tool");

        let listed = evolution.list_results().await;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].artifact_id, "persisted_tool");
        assert_eq!(listed[0].status, EvolutionStatus::Generated);
    }

    #[tokio::test]
    async fn test_evolution_update_status_transitions_correctly() {
        let evolution = EvolutionEngine::new(
            Arc::new(tokio::sync::RwLock::new(SkillRegistry::new())),
            None,
        )
        .with_task_graph(graph_answering(
            r#"{"name":"status_tool","description":"A tool","parameters":{"type":"object","properties":{}}}"#,
        ));

        evolution
            .suggest_tool_variant("base", &["err".into()])
            .await
            .unwrap()
            .expect("should generate");

        let found = evolution
            .update_status("status_tool", EvolutionStatus::Registered)
            .await;
        assert!(found, "update_status should find the result");

        let listed = evolution.list_results().await;
        assert_eq!(listed[0].status, EvolutionStatus::Registered);
    }

    #[tokio::test]
    async fn test_process_tool_result_full_loop_status_lifecycle() {
        let registry = Arc::new(tokio::sync::RwLock::new(SkillRegistry::new()));
        let mut engine = ReflectionEngine::new_in_memory(registry);
        let (tool_tx, mut tool_rx) = tokio::sync::mpsc::unbounded_channel::<serde_json::Value>();

        let mut evolution = crate::evolution::EvolutionEngine::new(
            Arc::new(tokio::sync::RwLock::new(SkillRegistry::new())),
            None,
        )
        .with_task_graph(graph_answering(
            r#"{"name":"lifecycle_tool","description":"Lifecycle test tool","parameters":{"type":"object","properties":{}}}"#,
        ));
        evolution = evolution.with_tool_sink(tool_tx);
        let evolution_arc = Arc::new(evolution);
        engine.evolution = Some(evolution_arc.clone());
        engine.tool_error_threshold = 1;
        engine.set_cooldown_secs(0);

        engine
            .process_tool_result(
                "test_tool",
                &serde_json::json!({"error": "connection refused"}),
                true,
            )
            .await
            .unwrap();

        // Bridge task: receive from channel and update status to Registered.
        let received = tokio::time::timeout(std::time::Duration::from_secs(2), tool_rx.recv())
            .await
            .unwrap()
            .expect("tool_sink should receive JSON");
        let name = received["name"].as_str().unwrap();
        evolution_arc
            .update_status(name, EvolutionStatus::Registered)
            .await;

        // Verify the result is now Registered.
        let results = evolution_arc.list_results().await;
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].artifact_id, "lifecycle_tool");
        assert_eq!(results[0].status, EvolutionStatus::Registered);
    }

    #[tokio::test]
    async fn test_synthesize_hook_persists_result_with_status() {
        let evolution = EvolutionEngine::new(
            Arc::new(tokio::sync::RwLock::new(SkillRegistry::new())),
            None,
        )
        .with_task_graph(graph_answering(
            r#"{"id":"hook-status-test","trigger":"on_task_fail","action":{"type":"log"}}"#,
        ));

        let result = evolution
            .synthesize_hook("pattern", &["outcome".into()])
            .await
            .unwrap()
            .expect("synthesize_hook should return a result");

        assert_eq!(result.status, EvolutionStatus::Generated);
        assert_eq!(result.artifact_id, "hook-status-test");

        let listed = evolution.list_results().await;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].status, EvolutionStatus::Generated);
    }

    /// A refusal is a verdict, not a pattern, so the first one is worth acting
    /// on. Waiting for the count to mature is what left the diagnosis undelivered
    /// — the observed recurrence was one or two refusals, and the threshold is
    /// five — while the same intent was regenerated from scratch by a path that
    /// knew nothing about the refusal.
    #[tokio::test]
    async fn a_refusal_reaches_the_main_flow_on_the_first_one() {
        let (mut engine, submissions, goals, _) = engine_that_records_rework();
        engine.set_cooldown_secs(0);

        let files = vec![std::path::PathBuf::from("crates/x/src/lib.rs")];
        engine
            .record_change_refusal("c-1", cog_core::RejectionCause::TestsFailed, &files, "boom")
            .await
            .unwrap();
        assert_eq!(
            *submissions.lock().await,
            1,
            "the first refusal is the one that carries evidence nothing else has"
        );

        let asked = goals.lock().await.join("\n");
        assert!(
            asked.contains("crates/x/src/lib.rs"),
            "the requirement has to name the file the gate refused on, not just \
             the area it lives in; got:\n{asked}"
        );
    }

    /// 路径拒绝是唯一一个把上面那条读法倒过来的判据。
    ///
    /// 别的判据点名的文件是**下一轮要瞄准的地方**；`ForbiddenPath` 点名的文件是
    /// **这份实例碰不得的地方**，照着瞄只会由构造被同一条规则再拒一次，把这笔
    /// 记录从"给出口"变成"烧预算重推同一句判词"。判据分两半读：这笔要回到主流程
    /// （否则退休仍是终态），且点名的路径在目标里是**要避开的集合**，不是要修的
    /// 目标。
    #[tokio::test]
    async fn a_path_refusal_aims_away_from_the_files_it_named() {
        let (mut engine, submissions, goals, _) = engine_that_records_rework();
        engine.set_cooldown_secs(0);

        let files = vec![
            std::path::PathBuf::from("deploy/k3s/evolution-configmap.yaml"),
            std::path::PathBuf::from("deploy/helm/cogneva/values.yaml"),
        ];
        engine
            .record_change_refusal(
                "c-path",
                cog_core::RejectionCause::ForbiddenPath,
                &files,
                "change touches non-contributable paths",
            )
            .await
            .unwrap();

        assert_eq!(
            *submissions.lock().await,
            1,
            "贡献面拒绝也是否决：不回主流程就等于没有出口"
        );
        let asked = goals.lock().await.join("\n");
        assert!(
            asked.contains("staying out of the paths that check refused"),
            "点名的文件要说成碰不得的集合：\n{asked}"
        );
        assert!(
            asked.contains("deploy/k3s/evolution-configmap.yaml"),
            "被判的路径本身要留在目标里，否则下一轮会再去撞一遍：\n{asked}"
        );
        assert!(
            !asked.contains("reported, on deploy/k3s/evolution-configmap.yaml"),
            "不许把它们拼成要修的目标——那正是这条判据的反面：\n{asked}"
        );
    }

    /// 上面那条的对照：换向只对路径判据成立。其余判据点名的文件仍然就是下一轮要
    /// 瞄准的地方，否则这一改会把"说清楚哪坏了"降成"哪儿都别说"。
    #[tokio::test]
    async fn a_content_refusal_still_aims_at_the_files_it_named() {
        let (mut engine, _, goals, _) = engine_that_records_rework();
        engine.set_cooldown_secs(0);

        let files = vec![std::path::PathBuf::from("crates/x/src/lib.rs")];
        engine
            .record_change_refusal(
                "c-content",
                cog_core::RejectionCause::TestsFailed,
                &files,
                "two tests failed",
            )
            .await
            .unwrap();

        let asked = goals.lock().await.join("\n");
        assert!(
            asked.contains("reported, on crates/x/src/lib.rs"),
            "内容类判据的目标还是它点名的那个文件：\n{asked}"
        );
    }

    /// 交出去的行必须自带「怎样算做完」。
    ///
    /// 判据不能只活在目标文本里：目标读的是生成器，而「这条要求关没关」是另一
    /// 个人按行问的。一行没有判据的返工任务在按状态取行的视图里与一条修好的
    /// 无差别——它完成得很干净，而拒绝它的那道门下一次照样会拒。
    #[tokio::test]
    async fn a_handed_back_requirement_carries_its_own_criterion() {
        let (mut engine, _, _, tasks) = engine_that_records_rework();
        engine.set_cooldown_secs(0);

        let files = vec![std::path::PathBuf::from("crates/x/src/lib.rs")];
        engine
            .record_change_refusal(
                "c-criterion",
                cog_core::RejectionCause::TestsFailed,
                &files,
                "two tests failed",
            )
            .await
            .unwrap();

        let filed = tasks.lock().await;
        assert_eq!(filed.len(), 1, "一次拒绝交出一次返工");
        let criteria = &filed[0].how_it_ends();
        assert_eq!(
            criteria.len(),
            1,
            "返工行要恰好一条判据，空判据的行读不出怎样算做完"
        );
        assert!(
            criteria[0].contains("tests_failed"),
            "判据要点名拒绝它的那道门，而不是笼统地说「变好」：{}",
            criteria[0]
        );
        assert!(
            criteria[0].contains("crates/x/src/lib.rs"),
            "判据要点名被判的面，否则读的人还得回头去翻这一行的负载：{}",
            criteria[0]
        );
    }

    /// 路径拒绝的判据要跟着上面那条读法一起倒过来：点名的路径不是要再通过的
    /// 面，而是这次尝试必须绕开的面。判据说成「同一道门放行这个文件」等于让
    /// 下一个人照着重开同一次拒绝。
    #[tokio::test]
    async fn a_path_refusals_criterion_asks_for_another_route() {
        let (mut engine, _, _, tasks) = engine_that_records_rework();
        engine.set_cooldown_secs(0);

        let files = vec![std::path::PathBuf::from("deploy/helm/cogneva/values.yaml")];
        engine
            .record_change_refusal(
                "c-path-criterion",
                cog_core::RejectionCause::ForbiddenPath,
                &files,
                "change touches non-contributable paths",
            )
            .await
            .unwrap();

        let filed = tasks.lock().await;
        let criterion = &filed[0].how_it_ends()[0];
        assert!(
            criterion.contains("从别的路径达成"),
            "路径拒绝的判据要说的是换条路，而不是原路再走一遍：{criterion}"
        );
        assert!(
            !criterion.contains("放行重新生成的变更"),
            "把路径拒绝读成同面再通过，就是在教下一次去撞同一条规则：{criterion}"
        );
    }

    /// The control for the test above: the threshold has not gone away, it just
    /// no longer applies to a verdict. A self-review pattern still has to be
    /// seen often enough to be a defect rather than a coincidence, and this is
    /// what stops "generate on the first record" from becoming "generate on
    /// every record".
    #[tokio::test]
    async fn a_self_review_pattern_still_waits_for_its_threshold() {
        let (mut engine, submissions, _, _) = engine_that_records_rework();
        engine.change_recurrence_threshold = 5;
        // The hook trigger shares this path and fires from three occurrences, so
        // it is pushed out of the way: this test is about the change threshold,
        // and a call it did not cause would read as one it did.
        engine.hook_recurrence_threshold = 99;
        engine.set_cooldown_secs(0);

        let mut learning = cog_core::Learning::new(
            cog_core::LearningCategory::Correction,
            cog_core::Priority::High,
            cog_core::Area::Backend,
            "a pattern",
            "seen once",
            "look at it",
            cog_core::LearningSource::SelfReview,
        );
        learning.pattern_key = Some("change:a-pattern:Backend".into());

        for seen in 1..5 {
            learning.recurrence_count = seen;
            engine
                .maybe_trigger_evolution_from_learning(&learning)
                .await;
            assert_eq!(
                *submissions.lock().await,
                0,
                "a self-review pattern seen {seen} times is still below its threshold of 5"
            );
        }

        learning.recurrence_count = 5;
        engine
            .maybe_trigger_evolution_from_learning(&learning)
            .await;
        assert_eq!(
            *submissions.lock().await,
            1,
            "at the threshold it hands the defect to the main flow, as it always did"
        );
    }

    /// Two refusals of different criteria are different defects; two refusals of
    /// the same criterion are also two defects. Neither waits its turn.
    ///
    /// The second half is the one that had to change. A refusal is one verdict on
    /// one artifact, the artifact is retired on that verdict, and the record this
    /// trigger holds is never seen again — so a turn it loses is a requirement
    /// dropped for good, not a round deferred. It is also the case the loop turns
    /// on: a regenerated change refused the same way is refused with the same
    /// cause on the same files, which is the same key, and a refusal that queued
    /// behind its own predecessor would stop the regeneration exactly where it
    /// was told to continue.
    #[tokio::test]
    async fn a_refusal_is_never_the_one_that_waits() {
        let (mut engine, submissions, _, _) = engine_that_records_rework();
        engine.set_cooldown_secs(3600);

        let files = vec![std::path::PathBuf::from("crates/x/src/lib.rs")];
        for change in ["c-1", "c-2"] {
            engine
                .record_change_refusal(
                    change,
                    cog_core::RejectionCause::TestsFailed,
                    &files,
                    "boom",
                )
                .await
                .unwrap();
        }
        assert_eq!(
            *submissions.lock().await,
            2,
            "the second artifact refused the same way is a second requirement, and \
             holding it back is what made the refusal terminal"
        );

        engine
            .record_change_refusal(
                "c-3",
                cog_core::RejectionCause::MalformedDiff,
                &files,
                "boom",
            )
            .await
            .unwrap();
        assert_eq!(
            *submissions.lock().await,
            3,
            "a refusal by a different check is a different defect, and it goes back \
             to the main flow like the others"
        );
    }

    /// The window still governs the half it was written for, and only that half.
    ///
    /// Asked of the decision itself rather than assembled from the trigger's
    /// conditions, because the asymmetry is the property: a self-review pattern
    /// recurs, so a round lost inside the window is bought again by the same
    /// defect showing up; a refusal does not recur.
    #[tokio::test]
    async fn the_window_still_holds_back_the_pattern_and_only_the_pattern() {
        let (engine, ..) = engine_that_records_rework();
        let key = "change:TestsFailed@crates/x/src/lib.rs:Backend";

        assert!(
            engine.the_hand_off_takes_its_turn(true, key).await,
            "the first refusal of a key goes back to the main flow"
        );
        assert!(
            engine.the_hand_off_takes_its_turn(true, key).await,
            "and so does the one right behind it: the refused artifact is retired, \
             so there is nothing left to hand off twice"
        );

        assert!(
            engine.the_hand_off_takes_its_turn(false, key).await,
            "a pattern at the threshold buys its generation"
        );
        assert!(
            !engine.the_hand_off_takes_its_turn(false, key).await,
            "the pattern half is still throttled inside the window"
        );
    }

    /// The recurrence key is what merges two refusals into one count, so its
    /// rule is worth pinning on its own: the same criterion and the same files
    /// is one key however the diff happened to order them, and any change to
    /// either half makes it another.
    #[test]
    fn a_refusal_key_is_the_criterion_and_the_files() {
        let a = std::path::PathBuf::from("crates/a/src/lib.rs");
        let b = std::path::PathBuf::from("crates/b/src/lib.rs");
        let cause = cog_core::RejectionCause::TestsFailed;

        let one = std::slice::from_ref(&a);
        let other = std::slice::from_ref(&b);
        assert_eq!(
            refusal_pattern_key(cause, &[a.clone(), b.clone()]),
            refusal_pattern_key(cause, &[b.clone(), a.clone()]),
            "the order the diff listed the files in is not part of the defect"
        );
        assert_eq!(
            refusal_pattern_key(cause, &[a.clone(), a.clone()]),
            refusal_pattern_key(cause, one),
            "the same file named twice is the same defect"
        );
        assert_ne!(
            refusal_pattern_key(cause, one),
            refusal_pattern_key(cause, other),
            "the same criterion on another file is another defect"
        );
        assert_ne!(
            refusal_pattern_key(cause, one),
            refusal_pattern_key(cog_core::RejectionCause::MalformedDiff, one),
            "another criterion on the same file is another defect"
        );
        assert_ne!(
            refusal_pattern_key(cause, &[]),
            refusal_pattern_key(cog_core::RejectionCause::MalformedDiff, &[]),
            "an artifact nothing could read still says which check refused it"
        );
    }

    /// 一个只回答「收下了」的编排器替身。
    ///
    /// 这条支路对编排器做的唯一一件事是 `submit_goal_auto`；其余方法在此
    /// `unimplemented!()`——一个会在测试里悄悄做事的替身，会让断言读到别的东西上去。
    struct RecordingOrchestrator {
        submissions: Arc<tokio::sync::Mutex<u32>>,
        goals: Arc<tokio::sync::Mutex<Vec<String>>>,
        tasks: Arc<tokio::sync::Mutex<Vec<cog_core::Task>>>,
    }

    #[async_trait::async_trait]
    impl cog_core::OrchestratorControl for RecordingOrchestrator {
        async fn submit_goal(
            &self,
            _goal: &str,
            _tasks: Vec<cog_core::Task>,
        ) -> cog_core::SFResult<()> {
            unimplemented!("the hand-off submits through submit_goal_auto")
        }
        async fn submit_goal_auto(
            &self,
            goal: &str,
            tasks: Vec<cog_core::Task>,
        ) -> cog_core::SFResult<Vec<String>> {
            *self.submissions.lock().await += 1;
            self.goals.lock().await.push(goal.to_string());
            self.tasks.lock().await.extend(tasks);
            Ok(Vec::new())
        }
        async fn assign_task(&self, _task_id: &str, _agent_id: &str) -> cog_core::SFResult<()> {
            unimplemented!()
        }
        async fn add_task(&self, _task: cog_core::Task) -> cog_core::SFResult<()> {
            unimplemented!()
        }
        async fn crew_can_retry(&self, _task_ids: &[String]) -> bool {
            unimplemented!()
        }
        async fn crew_retry_all(&self, _task_ids: &[String]) -> usize {
            unimplemented!()
        }
        async fn get_ready_tasks(&self) -> Vec<cog_core::Task> {
            unimplemented!()
        }
        async fn get_all_tasks(&self) -> Vec<cog_core::Task> {
            unimplemented!()
        }
        async fn push_to_dlq(&self, _task_id: &str, _error: String) -> cog_core::SFResult<bool> {
            unimplemented!()
        }
        async fn retry_task(&self, _task_id: &str) -> cog_core::SFResult<()> {
            unimplemented!()
        }
        async fn dlq_len(&self) -> cog_core::SFResult<usize> {
            unimplemented!()
        }
        async fn start_task(&self, _task_id: &str) -> cog_core::SFResult<()> {
            unimplemented!()
        }
        async fn complete_task(
            &self,
            _task_id: &str,
            _result: serde_json::Value,
        ) -> cog_core::SFResult<Vec<String>> {
            unimplemented!()
        }
        async fn fail_task(
            &self,
            _task_id: &str,
            _error: String,
            _cause: Option<cog_core::UpstreamFailure>,
        ) -> cog_core::SFResult<(bool, Vec<String>, bool)> {
            unimplemented!()
        }
        async fn fail_task_after(
            &self,
            _task_id: &str,
            _error: String,
            _cause: Option<cog_core::UpstreamFailure>,
            _retry_after_secs: Option<u64>,
        ) -> cog_core::SFResult<(bool, Vec<String>, bool)> {
            unimplemented!()
        }
        async fn cancel_task(&self, _task_id: &str) -> cog_core::SFResult<Vec<String>> {
            unimplemented!()
        }
        async fn get_task(&self, _task_id: &str) -> Option<cog_core::Task> {
            unimplemented!()
        }
        async fn schedule_task(&self, _task_id: &str) -> cog_core::SFResult<()> {
            unimplemented!()
        }
        async fn check_timeouts(&self) -> Vec<(String, bool, Vec<String>, bool)> {
            unimplemented!()
        }
        async fn get_dependents(&self, _task_id: &str) -> Option<Vec<cog_core::Task>> {
            unimplemented!()
        }
        async fn get_dependencies(&self, _task_id: &str) -> Option<Vec<cog_core::Task>> {
            unimplemented!()
        }
        async fn get_graph(&self) -> (Vec<cog_core::Task>, Vec<(String, String)>) {
            unimplemented!()
        }
        async fn delete_task(&self, _task_id: &str) -> cog_core::SFResult<()> {
            unimplemented!()
        }
        async fn all_completed(&self) -> bool {
            unimplemented!()
        }
        async fn replay_dlq(&self, _task_id: &str) -> cog_core::SFResult<bool> {
            unimplemented!()
        }
    }

    /// 一个把「回流到主流程」记下来的引擎：计数说回流发生过，目标文本说这次
    /// 被要求修的是什么——后者正是拒绝应当回答的问题。
    ///
    /// 属主门先武装、槽先填上：不武装的进程按设计不提交，而这里要读的正是
    /// 提交了几次。
    #[allow(clippy::type_complexity)]
    fn engine_that_records_rework() -> (
        ReflectionEngine,
        Arc<tokio::sync::Mutex<u32>>,
        Arc<tokio::sync::Mutex<Vec<String>>>,
        Arc<tokio::sync::Mutex<Vec<cog_core::Task>>>,
    ) {
        let registry = Arc::new(tokio::sync::RwLock::new(SkillRegistry::new()));
        let engine = ReflectionEngine::new_in_memory(registry);
        let submissions = Arc::new(tokio::sync::Mutex::new(0u32));
        let goals = Arc::new(tokio::sync::Mutex::new(Vec::new()));
        let tasks = Arc::new(tokio::sync::Mutex::new(Vec::new()));
        engine.rework.arm();
        engine
            .rework
            .set_orchestrator(Arc::new(RecordingOrchestrator {
                submissions: submissions.clone(),
                goals: goals.clone(),
                tasks: tasks.clone(),
            }));
        (engine, submissions, goals, tasks)
    }

    /// principle: feedback_gate_asked_before_its_answer_exists
    ///
    /// 门禁在上游结论存在之前求值 ⇒ 它挡的那笔代价照付。
    ///
    /// The gate is armed in `init` and its orchestrator slot — the upstream
    /// conclusion it waits on — is only filled in `start`. A refusal that
    /// arrives inside that window is answered `NoExecutor`, and the answer is
    /// taken before the conclusion exists. What it blocked is still a cost:
    /// the requirement had no way out, and an answer that left no trace would
    /// be the silent drop this branch is most likely to have. So the empty
    /// slot is counted, not skipped — the gate answers early, and the price of
    /// what it stopped is paid into the reading all the same.
    #[tokio::test]
    async fn a_gate_asked_before_its_conclusion_still_pays_what_it_blocked() {
        let registry = Arc::new(tokio::sync::RwLock::new(SkillRegistry::new()));
        let engine = ReflectionEngine::new_in_memory(registry);
        // Armed to own submission, and deliberately never given an
        // orchestrator: the gate is asked while its conclusion is still absent.
        engine.rework.arm();

        let files = vec![std::path::PathBuf::from("crates/x/src/lib.rs")];
        engine
            .record_change_refusal(
                "c-early",
                cog_core::RejectionCause::TestsFailed,
                &files,
                "boom",
            )
            .await
            .unwrap();

        assert_eq!(
            engine
                .rework
                .count(crate::change_rework::ChangeReworkOutcome::NoExecutor),
            1,
            "the gate answered before its conclusion existed, and the requirement it \
             stopped is a counted cost rather than a silent drop"
        );
        assert_eq!(
            engine
                .rework
                .count(crate::change_rework::ChangeReworkOutcome::Submitted),
            0,
            "nothing can have been submitted: the executor did not exist yet"
        );
    }
}

/// 这棵树的根：一份算法，全仓共用。
///
/// `tests/` 之外，`src/` 里的单测也要问「这棵树在哪」。声明在这里而不是每个单测
/// 模块各写一条 `#[path]`：`#[path]` 的基准目录会随所在内联模块的嵌套层数变化，
/// 挪一次模块就得改一次路径；crate 根这一处的基准固定是 `src/`。
#[cfg(test)]
#[path = "../../cogneva/tests/common/root.rs"]
pub(crate) mod checkout;

///
/// 产出面那条切口同理：`src/` 里的单测要问「这一半是不是会随产物跑」，而它只该
/// 有一份实现。
#[cfg(test)]
#[path = "../../cogneva/tests/common/rust_production.rs"]
pub(crate) mod rust_production;
