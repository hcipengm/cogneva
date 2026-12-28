//! Reflection plugin — implements [`cog_core::SystemPlugin`].
//! principle: feedback_a_source_shape_gate_is_a_false_green_for_behaviour
//! A host that gave no build slot is consumed as `ExecutedChange::NoBuildSlot`, not charged to the change's failure account.
// file-axis: one-axis — 触发: `start`：反思的两条循环在同一次插件启动里拉起

use std::sync::Arc;
use tracing::{debug, error, info, warn};

use cog_core::build_cache_readings::CapSource;

use crate::discovery_outcome_readings::{DiscoveryOutcomeReadings, OutcomeTally};

/// Loop name reported through the background-loop liveness family.
pub const MICROVM_EVOLUTION_LOOP: &str = "reflection_microvm_evolution";
/// Loop name reported through the background-loop liveness family.
pub const CHANGE_VERIFICATION_LOOP: &str = "reflection_change_verification";
/// Loop name reported through the background-loop liveness family.
pub const LEARNING_REVIEW_LOOP: &str = "reflection_learning_review";
/// Loop name reported through the background-loop liveness family.
///
/// 收的是这道门自己交上去、而等它的那次等待已经不在了的 A/B 行。它是个循环而不是
/// 走的是循环而不是启动那一趟：一次重启可能落在行还年轻的时候，那一趟会正确地
/// 放过它，而下一次重启也许要几天之后——中间这段时间里，那行既没人等、也没人清。
pub const PROMOTION_EVAL_SWEEP_LOOP: &str = "reflection_promotion_eval_sweep";
/// 这一趟多久走一次。
// cap: fixed — 等待上限是一小时，收一行迟到十分钟没有代价；跑得更勤快不了任何事
// keep: 删掉后清扫比等待上限还密，跑的更勤快不了任何事只占 CPU；由「等待上限一小时」兜住
pub const PROMOTION_EVAL_SWEEP_INTERVAL: std::time::Duration = std::time::Duration::from_secs(600);
/// Loop name reported through the background-loop liveness family.
pub const SKILL_EFFECTIVENESS_LOOP: &str = "reflection_skill_effectiveness";

/// The tunable this process's build-cache scan cadence belongs to. It is also
/// the name the loop's pacing reading carries, so a reader can look up the
/// registry row from the series without a second mapping table.
pub const CACHE_SCAN_PACING: &str = "evolution.workspaces.cacheScanIntervalSecs";
/// Loop name reported through the background-loop liveness family.
///
/// 「发现」这个词在本仓还有另一个意思：`cog-github` 的 `discovery_enabled`
/// 发现的是上游仓库里的 issue。这条发现的是**本系统自己**还没试过的能力组合
/// （工具配对）：不共用配置、不共用被发现的物件，**但共用同一套属主仲裁机制**
/// （`OwnerLeaseBroker` 的那些角色，各领一个）——2026-10-16 起如此，在那之前
/// 这条环的属主由 `self_evolution.executor_enabled` 决定，而那个开关管的是
/// 「谁执行变更」，两者本来是两件事（见 `SELF_DISCOVERY_ROLE`）。
pub const DISCOVERY_LOOP: &str = "reflection_discovery";

/// 发现循环的节拍读数落在登记表的哪一行。
pub(crate) const DISCOVERY_POLL_PACING: &str = "evolution.pollIntervalSecs";

/// 这条环在属主仲裁里领的角色名。
///
/// 与 `cog-github` 的 `issue_discovery` 并列：两条环发现的东西不同、各自领
/// 一个角色，但**仲裁机制是同一套**（`RoleHold` ＋ `may_act()`，读数是
/// `cogneva_loop_owner_held` 一族与三张规则 `background_loop_role_unowned` /
/// `_split` / `_probe_failing`）。
///
/// 为什么这条环需要一个角色而不是一句配置判断：`DiscoveryEngine` 的「已试过」
/// 集合是**进程内内存、没有回读路径**（同目录 `discovery.rs`），两个进程各挂
/// 一次就是同一条组合问两遍、各烧一份 token。副本数=1 是**今天的事实**、不是
/// **保证**——它写在渲染清单的五个 Deployment 上（各一处），没有任何门会在它
/// 变成 2 的时候红。角色把「至多一个持有者」变成账上可读的断言。
pub const SELF_DISCOVERY_ROLE: &str = "self_discovery";

/// 延迟持有的 LLM 上游池暂停句柄。`SchedulerGate` 由 supervisor 插件在
/// init 阶段发布，而 reflection 的 init 早于 supervisor（supervisor 可选依赖
/// reflection）；自进化循环在 init 阶段就已 spawn，因此用这个句柄跨越
/// init→start 的时间窗：init 建句柄、start 填充、循环只读取。gate 未就绪时
/// 视为不暂停（保持既有行为，不因 supervisor 缺席而停摆）。
#[derive(Default)]
struct PoolGate(std::sync::Mutex<Option<Arc<dyn cog_core::SchedulerGate>>>);

impl PoolGate {
    fn set(&self, gate: Arc<dyn cog_core::SchedulerGate>) {
        if let Ok(mut slot) = self.0.lock() {
            *slot = Some(gate);
        }
    }

    fn llm_paused(&self) -> bool {
        self.0
            .lock()
            .ok()
            .and_then(|slot| {
                slot.as_ref()
                    .map(|g| g.is_paused_kind(cog_core::TaskClass::LlmDependent))
            })
            .unwrap_or(false)
    }
}

/// Reflection plugin that self-assembles the reflection engine and spawns
/// evolution bridges.
pub struct ReflectionPlugin {
    initialized: bool,
    /// 学习语料的定期复审循环。init 从引擎上取下来，`start()` 挂载成一条
    /// 后台循环——它是这份进程里唯一会把学习推给 wiki / 技能注册表的驱动。
    reviewer: Option<Arc<crate::PeriodicReviewer>>,
    /// init 确认自进化管线真实启动且沙盒边界放行后为 true：start() 据此
    /// 挂基线移植触发循环（跨插件消费 OrchestratorControl 只能在 start，
    /// 见插件生命周期 init_all → start_all）。
    porter_armed: bool,
    /// 本进程是否承担变更执行器职责（配置里的 `executor_enabled`）。与
    /// `porter_armed` 分开：那道门还要求沙盒边界放行，因为越过它的循环会写
    /// git 工作树；而这里问的是「这份进程是不是那个唯一写者」，与边界无关。
    /// 判据：一份动作在多进程里各跑一次会得到互相覆盖的两份结果时，它只该
    /// 在持有这个位的进程里跑；反过来，读的是本进程内存态的环必须跑在填那份
    /// 内存的进程里——否则它读到的永远是空，并把「空」报成「没事要动」。
    executor_role: bool,
    /// 见 [`PoolGate`]；init 阶段 spawn 的循环据此跳过 LLM 依赖轮次。
    pool_gate: Arc<PoolGate>,
    /// 全插件唯一的分配器：部署器、各进化消费者都从这里取工作树。
    workspaces: Option<Arc<crate::workspace::WorkspaceManager>>,
    /// 产物级进化的读侧：既提供已记录的决策结果，也提供推荐路径此刻真正
    /// 在用的参数。参数搜索拿它当基线，不自己另推一份。
    meta_learning: Option<Arc<crate::MetaLearningEngine>>,
    /// 本进程从数据根加载了什么：`data_dir`、每个库的 ACTIVE、决策证据规模。
    /// init 里发布一次（那才是「新进程启动」的那一刻），`start()` 挂刷新循环。
    store_readouts: Option<Arc<crate::StoreReadouts>>,
    /// 产物级进化的写侧：保存新版本并热替换 active 指针。
    artifact_evolution: Option<Arc<crate::ArtifactEvolution>>,
    /// The shared build cache's readings, published in init and measured from
    /// start(). Only the deployment that runs builds has a cache of its own, so
    /// every other one holds None here.
    build_cache: Option<Arc<crate::build_cache_readings::BuildCacheReadings>>,
    /// The in-cluster registry store's footprint, published in init and measured
    /// from start() by the process that pushes to it. A deployment with an
    /// external registry, or one that runs no deployer, holds None here.
    registry_footprint: Option<Arc<crate::registry_footprint::RegistryFootprint>>,
    /// The distance between the ceilings the repository declares and the ones
    /// the cluster enforces, published in init and recorded from start() by the
    /// mainline deployer. Holds None wherever that deployer is not started --
    /// no handle at all is the one state a reader can tell from "nothing to
    /// compare".
    governance_drift: Option<Arc<crate::governance_drift::GovernanceDrift>>,
    /// What the self-discovery watcher finds each round. Published in init and
    /// counted from start(), by the process that arms the watcher: the handle
    /// is created unconditionally so a deployment that runs no watcher can
    /// still say so, and the loop that arms it is what flips the role flag.
    signal_readings: Arc<crate::signal_readings::SignalWatcherReadings>,
    /// What each round's discovery probes came back as, one series per exit.
    /// Published in init next to the engine the loop reads; the handle lives on
    /// the plugin so `start()` can hand it to the loop it arms there. Created
    /// unconditionally, like the watcher readings above: a process that never
    /// arms the loop still has an empty book, and publishing zero probes on it
    /// is a true statement rather than a measurement nobody took.
    discovery_outcome_readings: Arc<DiscoveryOutcomeReadings>,
    /// 被门禁拒绝的变更回流主流程那条支路的门与读数。init 建好并发布，
    /// `start()` 把编排器填进它的槽——跨插件消费只能在 start。
    rework_gate: Option<Arc<crate::change_rework::ChangeReworkGate>>,
    /// eval A/B 门求值器的「后填」槽：晋级器在 init 构造，而求值器要一个
    /// `OrchestratorControl`（只能在 start 消费）。init 把这个槽交给晋级器，
    /// start 拿到编排器后把求值器塞进去。
    promotion_eval_slot:
        Arc<std::sync::OnceLock<Arc<dyn crate::promotion_eval::PromotionEvaluator>>>,
    /// 卷声明按实测峰值自动上抬那条闭环的读数。无条件建：只有挂载并走查该卷的
    /// 进程会起循环，别的进程上这一族序列不存在，读作「没人在看这张卷」，
    /// 与「看了、够用」是两件事。
    volume_capacity: Arc<crate::volume_capacity::VolumeCapacityReadings>,
    /// 按实测定节拍的回路共用的读数面：目标间隔与求值计数。无条件建——没起的
    /// 回路在这里是「没有这条序列」，而不是一个看起来在跑的种子值。
    pacing: Arc<cog_core::pacing::PacingReadings>,
    /// 容器资源请求/上限跟着实测用量走那条闭环的读数。同样无条件建：
    /// 只有跑构建那个进程会起循环，别处读到「没人在量」正是事实。
    workload_resources: Arc<crate::workload_resources::WorkloadResourcesReadings>,
    /// 每站「能接多少 / 已经给了多少 / 实际用了多少」的读数面。放置仍由调度器按
    /// 节点标签与 topology spread 做；这里只把容量向量发出来，让放置决策有读数可
    /// 依。无条件建：没有回路报数的进程上，这一族序列的缺席就是「没人在量」。
    capacity_vector: Arc<crate::capacity_vector::CapacityVectorReadings>,
    /// Placement runtime observation/solver state readings.
    placement_runtime: Arc<crate::placement_runtime::PlacementRuntimeReadings>,
}

impl ReflectionPlugin {
    /// Create a plugin that will build the reflection engine during `init`.
    pub fn new() -> Self {
        Self {
            initialized: false,
            reviewer: None,
            porter_armed: false,
            executor_role: false,
            pool_gate: Arc::new(PoolGate::default()),
            workspaces: None,
            meta_learning: None,
            store_readouts: None,
            artifact_evolution: None,
            build_cache: None,
            registry_footprint: None,
            governance_drift: None,
            signal_readings: Arc::new(crate::signal_readings::SignalWatcherReadings::new()),
            discovery_outcome_readings: Arc::new(DiscoveryOutcomeReadings::new()),
            rework_gate: None,
            promotion_eval_slot: Arc::new(std::sync::OnceLock::new()),
            volume_capacity: Arc::new(crate::volume_capacity::VolumeCapacityReadings::new()),
            workload_resources: Arc::new(
                crate::workload_resources::WorkloadResourcesReadings::new(),
            ),
            capacity_vector: Arc::new(crate::capacity_vector::CapacityVectorReadings::new()),
            placement_runtime: Arc::new(crate::placement_runtime::PlacementRuntimeReadings::new()),
            pacing: Arc::new(cog_core::pacing::PacingReadings::new()),
        }
    }
}

impl Default for ReflectionPlugin {
    fn default() -> Self {
        Self::new()
    }
}

fn memory_disabled_value(value: &str) -> bool {
    matches!(value.trim().to_ascii_lowercase().as_str(), "false" | "0")
}

fn memory_disabled_by_env() -> bool {
    std::env::var(cog_core::env::ENV_MEMORY_ENABLED)
        .ok()
        .is_some_and(|value| memory_disabled_value(&value))
}

#[async_trait::async_trait]
impl cog_core::SystemPlugin for ReflectionPlugin {
    fn name(&self) -> &'static str {
        "reflection"
    }

    async fn init(&mut self, ctx: &cog_core::PluginContext) -> cog_core::SFResult<()> {
        if self.initialized {
            return Ok(());
        }

        let strict_persistence = ctx.config().system.strict_persistence;

        let llm_provider = ctx.consume_service::<dyn cog_core::LlmClient>();
        let memory_backend = ctx.consume_service::<dyn cog_core::MemoryBackend>();
        let skill_registry = ctx
            .require::<tokio::sync::RwLock<cog_core::SkillRegistry>>()?
            .clone();
        let prompt_manager = ctx
            .require_service::<dyn cog_core::PromptProvider>()?
            .clone();

        let (hook_tx, mut hook_rx) = tokio::sync::mpsc::unbounded_channel::<serde_json::Value>();
        let (tool_tx, mut tool_rx) = tokio::sync::mpsc::unbounded_channel::<serde_json::Value>();

        let project_root = std::env::current_dir().ok();
        let change_dir = ctx.config().self_evolution.change_dir.clone();

        // 工作区分配器：全插件唯一实例，部署器与各进化消费者共用。裸仓库取自
        // 部署器配置（默认 /host-git，与 GitOps 推送端同源）。
        // 这份配置在 init 里读一次并留到下面：registry 占用读数的声明要取它的
        // 端点与命名空间——同一条部署器配置，不另开一份 env，免得两条通道各写
        // 一个端点。
        let ml_config = crate::MainlineDeployerConfig::load()?;
        let bare_repo = ml_config.bare_repo.clone();
        let ws_cfg = &ctx.config().self_evolution.workspaces;
        // 索引健康度的采样去处。在这里取一次而不是各消费者各取一次：分配器是
        // 单例，采样点在它内部，调用方不该为了上报再去问一遍服务表。
        let metrics_backend = ctx.consume_service::<dyn cog_core::MetricsBackend>();
        // 两处保留界线的读数面。在这里发布而不是等部署器起来：`/metrics` 的采集
        // 端在插件初始化时取一次已发布的可观测对象，晚发布的那个没人持有。
        let retention = std::sync::Arc::new(cog_core::retention::RetentionReadings::new());
        ctx.publish_observable(retention.clone());
        // 实例身份在分配器建起来之前取：当前实例的 `evol/<id>` 分支永不回收，
        // 而回收判据要按它来——分配器不知道自己是哪个实例时，宁可整条跳过。
        let instance_id = resolve_port_instance_id().await;
        let mut workspaces =
            crate::workspace::WorkspaceManager::new(&bare_repo, &ws_cfg.root, &ws_cfg.target_dir)
                .with_ephemeral_ttl(std::time::Duration::from_secs(ws_cfg.ephemeral_ttl_secs))
                .with_orphan_branch_ttl(std::time::Duration::from_secs(
                    ws_cfg.orphan_branch_ttl_secs,
                ))
                .with_current_instance(instance_id.clone())
                .with_retention(retention);
        if let Some(metrics) = metrics_backend.clone() {
            workspaces = workspaces.with_metrics(metrics);
        }
        let workspaces = Arc::new(workspaces);
        info!(
            bare = %bare_repo,
            root = %ws_cfg.root,
            target_dir = %ws_cfg.target_dir,
            ttl_seed_secs = ws_cfg.ephemeral_ttl_secs,
            "workspace allocator configured"
        );
        self.workspaces = Some(workspaces);
        if let Some(ws) = self.workspaces.as_ref() {
            if let Err(e) = ws.ensure_post_receive_mirror_hook() {
                warn!(
                    bare = %ws.bare_repo().display(),
                    error = %e,
                    "post-receive mirror hook could not be installed; pushes remain synchronous"
                );
            }
        }

        // The governance drift handle is published **here** and not where the
        // deployer that records into it is built (`start()`): the metrics
        // endpoint and the store sampler both take their snapshot of the
        // published observables while the plugins initialise, so a handle
        // published from `start()` is held by nobody -- the reading would live
        // in this process and reach no scrape, and the alert rule that reads it
        // could never fire. The guard mirrors the block in `start()` that
        // starts the deployer: published exactly when something will record.
        if ml_config.enabled && self.workspaces.is_some() {
            let drift = Arc::new(crate::governance_drift::GovernanceDrift::new());
            ctx.publish_observable(drift.clone());
            self.governance_drift = Some(drift);
        }

        // 引擎只把 project_root 用于变更路径校验，给它一棵稳定只读的基线
        // 工作树即可；工作树随沙盒生命周期存在，不再是那棵被大家共用的树。
        let version = current_version(ctx);
        let mut engine_root = project_root.clone();
        // 引擎基线树与启动期工作树清理都要写裸仓库；控制面进程的 /host-git
        // 是只读挂载（executor_enabled=false，不派生进化循环），建不出也清
        // 不动，硬试只会每轮启动刷一串降级告警。基线树跟着执行器职责走。
        let self_evolution_cfg = &ctx.config().self_evolution;
        if self_evolution_cfg.enabled && self_evolution_cfg.executor_enabled {
            if let Some(ws) = self.workspaces.as_ref() {
                let base = ws.resolve_base(&instance_id, &version).await;
                let spec = crate::workspace::WorkspaceSpec::persistent(
                    crate::workspace::ENGINE_BASELINE_WORKSPACE_ID,
                    crate::workspace::WorkspaceKind::EngineBaseline,
                    base,
                );
                match ws.ensure_persistent(spec).await {
                    Ok(w) => engine_root = Some(w.path),
                    Err(e) => warn!(
                        error = %e,
                        "engine baseline workspace unavailable; change path validation falls \
                         back to the process working directory"
                    ),
                }
                // 实例身份来自装入期指纹并落盘在持久数据目录，重启与换机都不变；
                // 只有运维显式轮换指纹、或新装机没带上原 Secret 时，按实例命名的
                // 常驻工作树才会被遗弃。启动时收一次：先清理登记残留，再回收泄漏
                // 的临时树，最后回收已轮换实例的常驻树。
                if let Err(e) = ws.prune().await {
                    warn!(error = %e, "workspace prune failed");
                }
                match ws.gc_stale().await {
                    Ok(reclaimed) if !reclaimed.is_empty() => {
                        info!(count = reclaimed.len(), "reclaimed leaked workspaces")
                    }
                    Ok(_) => {}
                    Err(e) => warn!(error = %e, "workspace gc failed"),
                }
                match ws
                    .gc_orphan_instances(&instance_id, crate::workspace::ORPHAN_MIN_AGE)
                    .await
                {
                    Ok(reclaimed) if !reclaimed.is_empty() => {
                        info!(
                            count = reclaimed.len(),
                            "reclaimed rotated-instance workspaces"
                        )
                    }
                    Ok(_) => {}
                    Err(e) => warn!(error = %e, "workspace orphan gc failed"),
                }
                // 裸仓库里的 `evol/<id>` 分支只有推入、没有删除，身份每轮换一次就
                // 永久多一条。启动时收一次：只动非本实例、且已并入 main 或超期的。
                match ws.gc_orphan_evol_branches().await {
                    Ok(reclaimed) if !reclaimed.is_empty() => {
                        info!(
                            count = reclaimed.len(),
                            "reclaimed orphan evolution branches"
                        )
                    }
                    Ok(_) => {}
                    Err(e) => warn!(error = %e, "orphan evolution branch gc failed"),
                }
            }
        }

        // The metrics backend storage published. Consumed here rather than
        // passed down from wherever the reader sits: the readings that need it
        // are recorded by objects built in this function — the change pipeline
        // among them.
        // Build an evolution engine up-front for the in-memory fallback below,
        // which has no persistent memory backend to build one from. In
        // production the engine comes from `new_self_evolution`, which builds
        // its own — with the hook and tool sinks this one does not carry — so
        // this instance is not the one that runs the self-evolution pipeline.
        // It does not depend on a persistent memory backend, so it is created
        // whenever an LLM is available.
        // 名册入口在这里只是句柄：编排器由别的插件发布，可能在本插件 `start`
        // 之后才安装，所以解析推迟到第一次有人真的拿它投活。
        let work_graph =
            cog_core::LateService::<dyn cog_core::contract::work_item::WorkItemHandoff>::new(
                ctx.clone(),
            );
        let evolution_engine: Option<Arc<crate::EvolutionEngine>> = if llm_provider.is_some() {
            let mut evolution =
                crate::EvolutionEngine::new(skill_registry.clone(), Some(prompt_manager.clone()))
                    .with_change_dir(change_dir.clone())
                    .with_work_graph(work_graph.clone());
            if let Some(ref root) = engine_root {
                evolution = evolution.with_project_root(root.clone());
            }
            Some(Arc::new(evolution))
        } else {
            None
        };

        // A missing memory backend means learned state would be dropped on
        // restart, which is what strict_persistence forbids. A missing LLM
        // only lowers reflection quality, so it is not gated. When persistent
        // memory is explicitly disabled for this role (the stateless worker
        // edge), there is no persistent learning to drop and the in-memory
        // engine is the intended mode.
        if strict_persistence && memory_backend.is_none() && !memory_disabled_by_env() {
            return Err(cog_core::SFError::Config(
                "ReflectionEngine has no MemoryBackend; in-memory mode would drop persistent learning (strict_persistence=true)".into(),
            ));
        }

        // 反思条目与它的派生层是两次独立写，第二次失败或中途重启会留下「raw
        // 落了盘、schema 缺席」的孤儿，而检索走 schema，于是这条学习静默消失。
        // 补齐是确定性的（raw 里存的就是条目本身），不吃 LLM 配额，所以放在
        // init：它既不依赖自进化管线是否武装，也不受沙盒边界门禁影响——缺口
        // 在管线的哪一侧出现与门禁无关。
        {
            let repair_interval = ctx.config().self_evolution.schema_repair_interval_secs;
            if let Some(mb) = memory_backend.clone() {
                if repair_interval == 0 {
                    info!("memory schema repair disabled by config");
                } else {
                    let recorder =
                        crate::MemoryBackendRecorder::new(mb, crate::REFLECTION_NAMESPACE)
                            .with_metrics(metrics_backend.clone());
                    let shutdown = cog_core::ShutdownSignal::new();
                    if let Some(broadcast_tx) = ctx.consume::<cog_core::ShutdownBroadcastTx>() {
                        let shutdown = shutdown.clone();
                        let mut rx = broadcast_tx.0.subscribe();
                        tokio::spawn(async move {
                            cog_core::ignore_lost!(rx.recv().await);
                            shutdown.trigger();
                        });
                    }
                    info!(
                        interval_secs = repair_interval,
                        "memory schema repair loop started"
                    );
                    drop(crate::recorder::spawn_schema_repair_loop(
                        recorder,
                        std::time::Duration::from_secs(repair_interval),
                        shutdown,
                    ));
                }
            }
        }

        // Where a learning's recurrence stands when the thresholds that act on
        // it look at it. Built here, ahead of the branch, because both engines
        // below consult those thresholds: the production one on its persistent
        // store, and the in-memory fallback — which is the engine a deployment
        // without a reachable memory backend actually runs on, and whose corpus
        // dies with the process, so a reading published from only one branch
        // would be a series that is constant zero exactly where the count is the
        // only trace left.
        //
        // Published while the plugins initialise: the gateway takes its snapshot
        // of the observables during `init`, so a handle published from `start()`
        // reaches no scrape at all.
        let recurrence_readings = std::sync::Arc::new(
            crate::learning_recurrence_readings::LearningRecurrenceReadings::new(),
        );
        ctx.publish_observable(recurrence_readings.clone());

        // 在**解构之前**把「哪一样在」问出来：下面那个 `if let` 的初始化式会把两个
        // Option 移进元组，else 那一支里就再也问不出它们了（借用检查器的要求，不是风格）。
        let has_memory_backend = memory_backend.is_some();
        let has_llm_provider = llm_provider.is_some();
        // 生成侧的行数上限从落地侧读的那个配置键取。配置写错在这里响亮失败，
        // 而不是让生成侧带着一个默认值跑到写盘时才发现两边不一致。
        let generation_limits = crate::GenerationLimits::load()?;
        let engine = if let (Some(ref mb), Some(_)) = (memory_backend, llm_provider) {
            info!("ReflectionEngine initialized in production mode (persistent learning)");
            // The wiki backend is published by another plugin in this layer and
            // the promoter is built here, in the same layer: a backend read now
            // would be in time only when that plugin's init happens to finish
            // first. The handle resolves on first use instead, so promoted
            // learnings reach the wiki regardless of which plugin wins the race.
            let wiki = cog_core::LateService::<dyn cog_core::WikiBackend>::new(ctx.clone());
            crate::ReflectionEngine::new_self_evolution(
                skill_registry.clone(),
                Some(work_graph.clone()),
                crate::SELF_REVIEW_INTERVAL,
                mb.clone(),
                Some(prompt_manager.clone()),
                Some(hook_tx),
                Some(tool_tx),
                engine_root.clone(),
                Some(wiki),
                change_dir.clone(),
                generation_limits,
                recurrence_readings,
            )
        } else {
            // 两种缺法的处置不同（memory 后端是存储面接线，LLM provider 是上游面），
            // 合成一句会让读的人两遍都核；而且这一支**顺带**决定了另一件看上去不相干
            // 的事：in-memory 构造不建发现引擎 ⇒ 自主发现环在这一进程上永远挂不上
            // （2026-10-16 现网实测：进化 Pod 就是走这一支，而它的诊断只印了三个可能
            // 缺因里的那一个笼统说法）。两个 flag 各自印出来，缺的是哪个一眼可读。
            warn!(
                memory_backend = has_memory_backend,
                llm_provider = has_llm_provider,
                "ReflectionEngine falling back to in-memory mode; this construction builds no \
                 discovery engine, so the autonomous discovery loop cannot be armed on this \
                 process"
            );
            info!("ReflectionEngine initialized in in-memory mode");
            let mut engine = crate::ReflectionEngine::new_in_memory_reporting(
                skill_registry.clone(),
                recurrence_readings,
            );
            if let Some(ref evo) = evolution_engine {
                engine.evolution = Some(evo.clone());
                info!("ReflectionEngine evolution engine attached in in-memory mode");
            }
            engine
        };

        // 学习数据飞轮（审计 4.4）：所有学习记录在本地持久化之外，
        // 同步导出 JSONL 数仓原始区 `{data_dir}/warehouse/`，供离线分析与策略训练。
        let mut engine = engine;
        let warehouse_dir = format!("{}/warehouse", ctx.config().app.data_dir);
        engine.recorder = Arc::new(crate::WarehouseRecorder::new(
            engine.recorder.clone(),
            Arc::new(crate::JsonlFileSink::new(&warehouse_dir)),
        ));
        info!(dir = %warehouse_dir, "learning warehouse flywheel enabled");

        // 产物级进化：策略产物版本化存储 +
        // 哈希链完整性 + 热替换。MetaLearningEngine 的推荐参数从策略产物
        // active 版本读取；ArtifactEvolution 供评估侧在统计显著时升级策略。
        let policy_dir = crate::policies_path(std::path::Path::new(&ctx.config().app.data_dir));
        let policy_store = crate::PolicyStore::new(&policy_dir);
        // 决策聚合是进程内的，重启即空；而调参驱动与推荐路径都读它，所以它
        // 必须落在本进程自己的数据卷上——否则「攒够证据才调参」会被每次换版
        // 清零，参数搜索在频繁重建 Pod 的部署上永远到不了 min_trials。快照
        // 只被本进程读写，不碰共享库表，也不依赖 memory 后端。
        let stats_path =
            crate::decision_stats_path(std::path::Path::new(&ctx.config().app.data_dir))
                .display()
                .to_string();
        // 一个进程只造一个引擎，写侧和读侧共用同一个对象：squad 把决策结果
        // 记进它，推荐路径从它的 active 版本读参数，调参驱动也从它读已记录
        // 的结果。任何一侧拿到的是另一个实例，两边就都活着却谁也看不见谁
        // ——记录写进无人读的引擎，驱动对着空分组报证据不足。所以这里不按
        // 「原来有没有引擎」分叉：没有就造一个，造完一律挂上策略库。
        let meta_learning_engine = Arc::new(
            crate::MetaLearningEngine::with_durable_state(
                engine.recorder.clone(),
                crate::DecisionStatsSnapshot::new(&stats_path),
            )
            .await
            .with_policy_store(policy_store.clone(), crate::META_LEARNING_POLICY),
        );
        engine.meta_learning = Some(meta_learning_engine.clone());
        // 本进程「加载了什么」的读数。策略库在 init 里已经打开、引擎已经读回快照，
        // 所以启动的这一刻就是「新进程真加载了没有」唯一能回答的时刻：等 start()
        // 再发布，中间那段窗口里对外说的是「没有这个进程」，而恢复端可能已经据此
        // 判过一轮。start() 另挂一条循环刷新，那是让读数跟上策略库随后的移动。
        let store_readouts = Arc::new(crate::StoreReadouts::new(
            ctx.config().app.data_dir.clone(),
            vec![(
                crate::META_LEARNING_POLICY.to_string(),
                policy_store.clone(),
            )],
            meta_learning_engine.clone(),
            metrics_backend.clone(),
        ));
        store_readouts.publish().await;
        // 恢复交接单：包里的 ACTIVE 与试验数。核对通过才消费，核不上就留着，下一次
        // 启动仍然红。
        match crate::RestoreExpectation::take(std::path::Path::new(&ctx.config().app.data_dir)) {
            Some(expectation) => {
                info!(
                    package_created_at = %expectation.package_created_at,
                    revision = %expectation.package_revision,
                    "checking what this process loaded against the package a restore wrote back"
                );
                store_readouts.check_restore(&expectation).await;
            }
            None => info!(
                "no restore hand-over in the data root: this start follows no restore, so there \
                 is nothing to compare against a package"
            ),
        }
        self.store_readouts = Some(store_readouts);
        let artifact_evolution = Arc::new(crate::ArtifactEvolution::new(policy_store));
        // 循环在 start() 挂载；这里先把两侧拿在手上。
        self.meta_learning = Some(meta_learning_engine.clone());
        self.artifact_evolution = Some(artifact_evolution.clone());
        let engine = Arc::new(engine);
        ctx.publish(artifact_evolution.clone());
        info!(
            dir = %policy_dir.display(),
            "artifact-level evolution policy store enabled"
        );

        ctx.publish(engine.clone());
        // Readers take `dyn cog_core::ReflectionEngine` through the service
        // table -- a different pin than the concrete value published above,
        // stored under a different key -- so without this the collaboration
        // and github plugins read `None` and carry on as though no engine
        // existed. Published both ways, like the quota manager: the concrete
        // pin for value-typed readers, the service pin for trait-object ones.
        let engine_service: Arc<dyn cog_core::ReflectionEngine> = engine.clone();
        ctx.publish_service(engine_service);
        info!("ReflectionPlugin reflection engine published");

        // 发现环九个出口的读数。发布在**这里**而不是 `start()` 里那条环旁边：
        // 采集侧的快照是插件初始化期间抓的，从 `start()` 发布的句柄没人读——读数
        // 会一直活在本进程里、一次都到不了抓取面，而它在抓取面上的缺席与「这条
        // 环从来没收到过结局」逐字同形。句柄由 `start()` 交给那条环。
        ctx.publish_observable(self.discovery_outcome_readings.clone());

        // 学习语料的定期复审由 `start()` 挂载，但那一步要拿到这个对象。此前
        // 它只挂在引擎上、没有任何人启动：复审循环是「谁调用谁跑」，而这份
        // 进程里没有调用者，于是引擎手上那个 wiki 句柄一次也没被解引用过。
        self.reviewer = engine.reviewer.clone();

        // 被门禁拒绝的变更回流主流程那条支路的属主门与读数。读数在这里发布：
        // 采集侧的快照是插件初始化期间抓的，从 `start()` 发布的句柄没人读。提交
        // 权只给承担执行器职责的进程——插件表在两个进程里整表加载，都提交就是同一
        // 份需求提交两遍。编排器句柄要等 `start()` 才拿得到，这里只定属主。
        if ctx.config().self_evolution.executor_enabled {
            engine.rework.arm();
            if let Some(events) = ctx.consume_service::<dyn cog_core::EventStore>() {
                let _ = engine.events.set(events);
            }
        }
        ctx.publish_observable(engine.rework.clone());
        self.rework_gate = Some(engine.rework.clone());

        // Publish ChangeSink when self-evolution is available.
        if let Some(ref evo) = engine.evolution {
            let sink: Arc<dyn cog_core::ChangeSink> = evo.clone();
            ctx.publish_service(sink);
            info!("ReflectionPlugin ChangeSink published");
        }

        // Publish reflection trait objects for downstream consumers.
        let squad_reflection: Arc<dyn cog_core::SquadReflection> =
            Arc::new(crate::DefaultSquadReflection::new(
                engine.recorder.clone(),
                engine.matcher.clone(),
                engine.promoter.clone(),
            ));
        ctx.publish_service(squad_reflection);

        // 下游拿到的必须就是上面那个挂了库的引擎。此前这里在引擎缺席时另造
        // 一个无库实例发布出去，于是执行面记录到的结果落进一个没有策略库、
        // 也没有驱动在读的引擎里。
        let meta_learning: Arc<dyn cog_core::MetaLearning> = meta_learning_engine.clone();
        ctx.publish_service(meta_learning);

        let fault_classifier: Arc<dyn cog_core::FaultClassifier> =
            Arc::new(crate::RuleBasedFaultClassifier::new());
        ctx.publish_service(fault_classifier);
        info!("ReflectionPlugin reflection trait objects published");

        // Spawn evolution bridges.
        let hook_engine = ctx.require_service::<dyn cog_core::HookEngine>()?;
        let tool_registry = ctx.require_service::<dyn cog_core::ToolRegistry>()?;

        // Hook bridge.
        {
            let hook_engine = hook_engine.clone();
            let evolution = engine.evolution.clone();
            tokio::spawn(async move {
                while let Some(hook_json) = hook_rx.recv().await {
                    match serde_json::from_value::<cog_core::HookDef>(hook_json) {
                        Ok(def) => {
                            let id = def.id.clone();
                            hook_engine.register(def).await;
                            info!("Evolution hook auto-registered: {}", id);
                            if let Some(ref evo) = evolution {
                                if !evo
                                    .update_status(&id, crate::EvolutionStatus::Registered)
                                    .await
                                {
                                    error!("Evolution hook registered but status update failed for artifact_id={}", id);
                                }
                            }
                        }
                        Err(e) => {
                            warn!("Evolution hook registration skipped: parse error: {}", e);
                        }
                    }
                }
            });
        }

        // Tool bridge.
        //
        // 建议的产物已经由引擎写进 `change_dir/tools/` 下，状态是 `Generated`。
        // 这里只决定它要不要进工具表；答案是不进，理由见 `take_tool_suggestion`。
        {
            let tool_registry = tool_registry.clone();
            tokio::spawn(async move {
                while let Some(tool_json) = tool_rx.recv().await {
                    take_tool_suggestion(&tool_json, tool_registry.as_ref());
                }
            });
        }

        // Spawn self-evolution auto-deploy pipeline.
        {
            let self_evolution = ctx.config().self_evolution.clone();
            if self_evolution.enabled {
                // 晋级门配置是 cog-reflection 自有配置段（不进 core
                // config.rs）：本 crate 自己从 cogneva.json
                // self_evolution.promotion 段 + env 覆盖加载。
                let promotion = crate::PromotionGateConfig::load()?;
                // 按变更一次的 Job 那条路的上界与落点。读不到就是配置写坏了，
                // 不是"没配"：与上面那份门配置同一种读法，缺文件/缺段取默认。
                let change_job = crate::ChangeJobConfig::load()?;
                let evolution_metrics: Option<Arc<dyn cog_core::EvolutionMetrics>> =
                    ctx.consume_service::<dyn cog_core::EvolutionMetrics>();

                // Sandbox boundary check (audit roadmap Phase 3.1/3.2): real
                // auto apply/deploy is only allowed inside a detected
                // isolated environment, when the operator declares
                // sandbox_mode, or when force_autonomous bypasses the check.
                let (self_evolution, boundary) = crate::sandbox::enforce_sandbox_boundary(
                    &self_evolution,
                    &crate::sandbox::SandboxSignals::from_environment(),
                );
                match &boundary {
                    crate::sandbox::BoundaryDecision::Allowed(reason) => {
                        info!(reason = %reason, "Self-evolution sandbox boundary check passed");
                    }
                    crate::sandbox::BoundaryDecision::Downgraded(reason) => {
                        warn!(reason = %reason, "Self-evolution downgraded to dry-run");
                        if let Some(m) = evolution_metrics.as_ref() {
                            m.record_event(true).await;
                        }
                        // 通知模式（审计 Phase 3.1）：dry-run 降级必须让操作者
                        // 可见，不能只停留在日志里。
                        if self_evolution.notify_on_failure {
                            notify_sandbox_downgrade(ctx, reason).await;
                        }
                    }
                }

                // 闸门实际武装的那个预算，也是判超时那两个墙要读的那一个数。配置段里
                // 的 wait_secs 不是它：短于一次合法构建的预算会被抬到「构建超时 +
                // 释放余量」，抬起来之后武装的是这个数、拒绝也是按这个数拒——如果
                // 那两处墙仍读配置段里的原值，就会出现「按 4200 秒拒绝、读数里写着
                // 1800」，而被拒的构建在读数上找不到自己被按在哪个墙上。
                let build_gate_cfg = crate::build_gate::effective_gate_for(&self_evolution);

                // Firecracker 微虚拟机编排（审计 2.5.4）：microvm.enabled 时
                // host 不本地执行 change pipeline，而是每个 cycle 冷启动一个
                // MicroVM（挂载 PV → 执行进化 → 阅后即焚）。preflight 失败
                // 视为配置错误：显式报错并禁用 pipeline，绝不静默落到无沙盒
                // 的本地执行。
                // microVM 编排同样是执行器职责，且本分支会提前 return 跳过
                // 控制面（admin 服务 / GitOps 拉取端）。只有本进程承担变更执行
                // （executor_enabled）时才进入，否则主应用会被这条早退路径剥夺
                // 控制面。microvm 关闭时本就不进此分支，门禁只为防御「基础配置
                // 对全部 Pod 打开 microvm」的误配。
                if self_evolution.microvm.enabled && self_evolution.executor_enabled {
                    let microvm = crate::FirecrackerSandbox::new(self_evolution.microvm.clone());
                    if let Err(e) = microvm.preflight() {
                        error!(error = %e, "microvm preflight failed; self-evolution pipeline disabled");
                        return Err(e);
                    }
                    info!(
                        "Firecracker microVM sandbox enabled; evolution runs inside cold-start VMs"
                    );
                    let metrics = evolution_metrics.clone();
                    let poll = std::time::Duration::from_secs(self_evolution.poll_interval_secs);
                    let pool_gate = self.pool_gate.clone();
                    let microvm = std::sync::Arc::new(microvm);
                    // Nothing hands this loop a stop signal, and it has no exit
                    // of its own: if it ends while the process lives, the
                    // evolution work it drives has stopped with it.
                    drop(cog_core::loop_health::spawn_unstoppable(
                        MICROVM_EVOLUTION_LOOP,
                        cog_core::loop_health::Cadence::Periodic(poll),
                        // Rebuilt per attempt, so everything the body consumes is
                        // cloned here.
                        move |beat| {
                            let microvm = std::sync::Arc::clone(&microvm);
                            let metrics = metrics.clone();
                            let pool_gate = pool_gate.clone();
                            async move {
                                let mut interval = tokio::time::interval(poll);
                                loop {
                                    beat.beat();
                                    interval.tick().await;
                                    if pool_gate.llm_paused() {
                                        info!("LLM upstream pool unavailable; skipping microvm evolution cycle");
                                        continue;
                                    }
                                    match microvm.run_evolution().await {
                                        Ok(outcome) => {
                                            if let Some(m) = metrics.as_ref() {
                                                m.record_event(!outcome.completed).await;
                                            }
                                            if outcome.completed {
                                                info!(
                                                    vm_id = %outcome.vm_id,
                                                    secs = outcome.duration_secs,
                                                    "microvm evolution cycle complete"
                                                );
                                            }
                                        }
                                        Err(e) => {
                                            if let Some(m) = metrics.as_ref() {
                                                m.record_event(true).await;
                                            }
                                            warn!(error = %e, "microvm evolution cycle failed");
                                        }
                                    }
                                }
                            }
                        },
                    ));
                    self.initialized = true;
                    return Ok(());
                }

                let Some(project_root) = std::env::current_dir().ok() else {
                    warn!(
                        "Could not determine current directory; self-evolution pipeline disabled"
                    );
                    self.initialized = true;
                    return Ok(());
                };

                // 进程工作目录不再是源码树，环境校验改以基线工作树为准；
                // 基线不可用时退回工作目录（校验会显式报错，不静默降级）。
                let env_root = engine_root.clone().unwrap_or_else(|| project_root.clone());
                if let Err(e) = ensure_self_evolution_environment(&env_root, &self_evolution).await
                {
                    error!(error = %e, "Self-evolution environment validation failed");
                    return Err(e);
                }

                // 两个超时曾经只是配置面上的两个字段：写进去、没人读、也没有读数。
                // 现在它们是这一对运行的执行边界，所以既被 enforcement 读、也被观测面报，
                // 且**同一个对象**提供这两个数——分开传就会出现"读到 3600、实际按 1800 杀"
                // 的观测面，那比没有读数更坏。
                let budget =
                    std::sync::Arc::new(crate::verification_budget::VerificationBudget::new());

                let mut pipeline = crate::ChangePipeline::new(
                    &project_root,
                    &self_evolution.change_dir,
                    // manual_approve holds test-passed changes at AwaitingReview
                    // (working tree rolled back) until an operator approves via
                    // the admin API, even when auto_apply is enabled.
                    self_evolution.auto_apply && !self_evolution.manual_approve,
                )
                .with_verification_budget(budget.clone())
                .with_promotion_policy(promotion.clone())
                // The commands that judge a change come from the deployment,
                // not from this crate: a project that is not a Rust workspace
                // declares its own suite and its own formatter and linter here,
                // and the value recorded in a change's evidence is this one.
                .with_test_command(self_evolution.test_command.clone())
                .with_fmt_check_command(self_evolution.fmt_check_command.clone())
                .with_lint_command(self_evolution.lint_command.clone())
                .with_deploy_admission(self_evolution.deploy_admission.clone())
                .with_web_admission(self_evolution.web_admission.clone())
                .with_target_dir(&self_evolution.workspaces.target_dir);
                // 变更忠实度读数的去处：调用点在这里，句柄也从这里给，不再
                // 绕经生成引擎——那条路已经删了。
                if let Some(metrics) = metrics_backend.clone() {
                    pipeline = pipeline.with_metrics(metrics);
                }

                // What each change's build cost the host, split by which entry
                // point the change came from and by how it ended: a compile
                // failure, a budget kill and a refusal are three different
                // things to do about, and one "build failed" count cannot tell
                // which of them a run of failures was.
                let build_readings = std::sync::Arc::new(match metrics_backend.clone() {
                    Some(metrics) => crate::evolution_build_readings::EvolutionBuildReadings::new()
                        .with_metrics_backend(metrics),
                    None => crate::evolution_build_readings::EvolutionBuildReadings::new(),
                });

                let deployer = crate::EvolutionDeployer::new(
                    &project_root,
                    &self_evolution.binary_dir,
                    &self_evolution.backup_dir,
                )
                .with_verification_budget(budget.clone())
                .with_build_readings(build_readings.clone())
                .with_target_dir(&self_evolution.workspaces.target_dir);

                // 一条请求里不随变更变的那半：路径、预算、策略。**与流水线和部署器
                // 同源**——这里放进去的正是构造它们用的那几个值，不是把配置再解析
                // 一遍：再解析一次就可能让执行进程站在另一份世界里，而两份世界的
                // 差异要到很后面才以"文件不在这儿"的形式现形。
                let world = crate::change_execution::ChangeExecutionWorld {
                    project_root: project_root.clone(),
                    change_dir: self_evolution.change_dir.clone().into(),
                    workspace_root: self_evolution.workspaces.root.clone().into(),
                    bare_repo: bare_repo.clone().into(),
                    target_dir: self_evolution.workspaces.target_dir.clone().into(),
                    binary_dir: self_evolution.binary_dir.clone().into(),
                    backup_dir: self_evolution.backup_dir.clone().into(),
                    test_command: self_evolution.test_command.clone(),
                    fmt_check_command: self_evolution.fmt_check_command.clone(),
                    lint_command: self_evolution.lint_command.clone(),
                    deploy_admission: self_evolution.deploy_admission.clone(),
                    web_admission: self_evolution.web_admission.clone(),
                    auto_apply: self_evolution.auto_apply,
                    manual_approve: self_evolution.manual_approve,
                    promotion: promotion.clone(),
                    build_gate: build_gate_cfg.clone(),
                };

                // Published by clone: the flight readings below take the test
                // budget off this object rather than re-deriving it from the
                // configuration document, so the wall a flight is judged against
                // is the one it is actually killed by. Build readings likewise:
                // the Job route's parent has to record into the same object the
                // in-process route does.
                ctx.publish_observable(budget.clone());
                ctx.publish_observable(build_readings.clone());

                let binary_switcher = ctx.consume_service::<dyn cog_core::BinarySwitcher>();
                // 变更上游通道（平台集成侧实现）：沙盒验过的提交经它落到主分支。
                // 平台账号未连接时缺席——本轮照常构建部署，只是不回流上游。
                let landing = ctx.consume_service::<dyn cog_core::ChangeLanding>();
                if landing.is_none() {
                    info!(
                        "no ChangeLanding service; verified changes stay in the sandbox \
                         and are not landed upstream"
                    );
                }
                let audit_stream = ctx.consume_service::<dyn cog_core::AuditStream>();
                if audit_stream.is_none() {
                    warn!("AuditStream not published; change operations will not be audited");
                }
                let engine = engine.clone();

                // 本进程是否承担变更执行器职责。主应用（executor_enabled=false）
                // 只保留控制面（admin 服务 / GitOps 拉取端），不派生进化循环，
                // 也就不与共用同一实例指纹 / 裸仓库 / 工作树根目录的专用进化
                // worker 抢工作树。在这里读一次：下面的 spawn 会把 self_evolution
                // 整体 move 进闭包，事后再读它会触发 use-after-move，而队列读数
                // 与下面的循环都要这个值。
                let executor_enabled = self_evolution.executor_enabled;

                // The queue this process reads, published by every process and
                // measured only by the one that drains it: the role flag has to
                // exist on the control plane too, or "no process is set up to
                // drain this queue" would read the same as a series nobody
                // scraped. Same object the admin listing reports as its source,
                // so the directory a reader sees and the one a rule groups by
                // cannot drift apart.
                let queue_readings = Arc::new(
                    crate::evolution_queue_readings::EvolutionQueueReadings::new(
                        self_evolution.change_dir.clone(),
                        executor_enabled,
                        self_evolution.poll_interval_secs,
                        pipeline.clone(),
                        engine.evolution.clone(),
                    ),
                );
                ctx.publish_observable(queue_readings.clone());

                // The apply/test flight publishes itself while it runs, because
                // everything else about it is derived after it ends: a change
                // forty minutes into a healthy verification and a cycle stopped
                // at the verification had the same face, and the reading that
                // separates them is the age of the flight in progress.
                //
                // Only the age is published. There is no line above which that
                // age means "stuck": each step of the flight is stopped when it
                // stops moving, so a step may keep working for hours, and a wall
                // drawn on the total would go red on exactly the healthy long
                // flights this reading exists to describe. Only the process that
                // runs flights publishes any of it: the role is the same
                // `executor_enabled` the queue readings publish, and a second flag
                // here could drift out of step with that one.
                let flight = Arc::new(if executor_enabled {
                    crate::evolution_flight_readings::EvolutionFlightReadings::new(
                        self_evolution.change_dir.clone(),
                    )
                } else {
                    crate::evolution_flight_readings::EvolutionFlightReadings::none(
                        self_evolution.change_dir.clone(),
                    )
                });
                ctx.publish_observable(flight.clone());

                // What the self-discovery watcher does with each round's
                // signals. Published by every process and counted only by the
                // one that arms the watcher: without the handle on the control
                // plane too, a deployment that runs no watcher would publish a
                // flat count that reads as a watcher finding nothing. The loop
                // itself is armed in start(), with the other loops.
                ctx.publish_observable(self.signal_readings.clone());

                // 卷声明不够装时由谁抬高：实测峰值与准入上下界都在这一族读数里，
                // 循环由 start() 在跑构建的那个进程上起。发布无条件，因为
                // 「这张卷没人在看」本身就是读者最需要看到的那一格。
                ctx.publish_observable(self.volume_capacity.clone());

                // 资源请求/上限的实测目标。与卷容量同一条理由：发布无条件，
                // 由跑构建那个进程在 start() 起循环；别处读到的是「没人量」。
                ctx.publish_observable(self.workload_resources.clone());

                // 每站容量/已分配/需求。同样无条件发布；循环挂在有 kubectl 角色的
                // 那个进程上（与 workload_resources 同一个）。
                ctx.publish_observable(self.capacity_vector.clone());
                ctx.publish_observable(self.placement_runtime.clone());

                // 按实测定节拍的回路的读数面。发布无条件：没有回路在这格上
                // 报出自己的名字，正是「这一条没人在跑」。
                ctx.publish_observable(self.pacing.clone());

                // 自动晋级运行时一键暂停开关：admin API 与 AutoPromoter
                // 共享同一实例，暂停立即对排队晋级生效。
                let promotion_switch = Arc::new(crate::PromotionSwitch::new());
                let promotion_ledger: Option<Arc<dyn cog_core::PromotionLedger>> =
                    ctx.consume_service::<dyn cog_core::PromotionLedger>();

                // 接管台 SSE 推送通道：变更行状态即时广播。
                let (stream_tx, _) =
                    tokio::sync::broadcast::channel::<cog_core::EvolutionChangeInfo>(64);
                ctx.publish(Arc::new(stream_tx.clone()));

                // 晋级触发器：沙盒验证全过的 change 由它决定去向
                // （GitOps 自动晋级 / 审批台待办），配额/熔断/暂停全在
                // 其中判定。推送端只跟 Git 中央仓库说话，不持集群凭证。
                let promotion_channel: Option<Arc<dyn crate::PromotionChannel>> =
                    if promotion.gitops.enabled {
                        info!(
                            repo = %promotion.gitops.repo_url,
                            branch = %promotion.gitops.branch,
                            "GitOps promotion publisher enabled"
                        );
                        // 推送端只要求「能解析待发布提交的 git 目录」：指向裸仓库，
                        // 变更提交来自用完即弃的临时工作树也不影响推送。
                        Some(Arc::new(crate::GitOpsPublisher::new(
                            promotion.gitops.clone(),
                            &bare_repo,
                            &self_evolution.binary_dir,
                        )))
                    } else {
                        None
                    };

                // 现役 rev 的读数：变更账 loop 靠它把「已落地」与「在生效」分开——
                // 两者之间隔着构建、CI、准入与滚动，中间那段时间账上写着已完成而没有
                // 任何东西在跑它。名字与读法就是 live_revision 那一份（推送端读金丝雀
                // 基底也走它），这里只把同一件事接到服务面上。
                //
                // 与推送端是否启用无关：`gitops.enabled` 管的是往中央仓库推，读集群
                // 是另一回事。真读不到时它会报 ClusterUnreadable，那是一条真读数，
                // 不是「没有东西脱离生效」。
                ctx.publish_service::<dyn cog_core::LiveRevisionSource>(Arc::new(
                    crate::live_revision::KubectlLiveRevision::new(
                        &promotion.gitops.kubectl_bin,
                        &promotion.gitops.namespace,
                    ),
                ));

                let promoter: Option<Arc<crate::AutoPromoter>> = ctx
                    .consume_service::<dyn cog_core::PromotionLedger>()
                    .map(|ledger| {
                        Arc::new(
                            crate::AutoPromoter::new(
                                promotion.clone(),
                                ledger,
                                promotion_channel,
                                engine.clone(),
                            )
                            .with_switch(promotion_switch.clone())
                            // 与流水线、执行世界读同一份声明：晋级器判的族必须
                            // 是沙盒真能跑出条件的那几族。
                            .with_verifiable_families(crate::promotion_gate::VerifiableFamilies {
                                web: self_evolution
                                    .web_admission
                                    .as_ref()
                                    .is_some_and(|c| c.has_runnable_conditions()),
                            })
                            .with_eval_slot(self.promotion_eval_slot.clone()),
                        )
                    });
                if promoter.is_none() {
                    warn!("PromotionLedger not published; auto-promotion disabled");
                }

                // Publish admin-facing evolution control surface.
                let mut admin = crate::EvolutionAdminService::new(
                    engine.clone(),
                    pipeline.clone(),
                    deployer.clone(),
                    binary_switcher.clone(),
                    evolution_metrics.clone(),
                )
                .with_evolution_stream(stream_tx)
                .with_change_queue(queue_readings);
                if let Some(ref stream) = audit_stream {
                    admin = admin.with_audit_stream(stream.clone());
                }
                admin = admin.with_artifact_evolution(artifact_evolution.clone());
                if let Some(ws) = self.workspaces.clone() {
                    admin = admin.with_workspaces(ws);
                }
                if let Some(ref ledger) = promotion_ledger {
                    admin = admin.with_promotion_state(
                        promotion_switch.clone(),
                        ledger.clone(),
                        promotion.enabled,
                    );
                }
                // 审批台与自动通道共用同一个晋级器：批准一条「等人工审批」的
                // 变更要落成晋级台账的一次晋级，而不是另开一条路。
                if let Some(ref promoter) = promoter {
                    admin = admin.with_promoter(promoter.clone());
                }
                // 晋级周报（eval 长期趋势）：周期聚合台账写报告文件，趋势
                // 向下时写审计告警。latest 句柄同时交给 admin 端点。
                let mut trend_reporter = None;
                if promotion.trend_report_enabled {
                    if let Some(ref ledger) = promotion_ledger {
                        // 停摆（连续整周零晋级）没有告警就只是一份没人看的报告：
                        // 成功率为空的周会被趋势判定整周跳过，最响的失败读起来像
                        // 系统空闲。周报要有能力把它推进持久化告警面。
                        let alert_sink = ctx.consume_service::<dyn cog_core::PersistentAlertSink>();
                        if alert_sink.is_none() {
                            warn!("PersistentAlertSink not published; promotion stall alerts stay report-only");
                        }
                        // 抓取面那一份。缺了它报告照写、告警照进持久化面，只是
                        // 这几周的计数一条都不到 Prometheus——而监控栈上那张
                        // 「通道在不在落地」的面板读的正是这一份。
                        let trend_metrics = ctx.consume_service::<dyn cog_core::MetricsBackend>();
                        if trend_metrics.is_none() {
                            warn!("MetricsBackend not published; promotion weekly counts will not reach the scrape");
                        }
                        let reporter = crate::PromotionTrendReporter::new(
                            ledger.clone(),
                            std::time::Duration::from_secs(promotion.trend_report_interval_secs),
                            audit_stream.clone(),
                            alert_sink,
                            trend_metrics,
                        );
                        admin = admin.with_trend_latest(reporter.latest());
                        trend_reporter = Some(reporter);
                    }
                }
                if self_evolution.image_rollout.enabled {
                    admin = admin.with_image_rollout(Arc::new(crate::ImageRollout::new(
                        self_evolution.image_rollout.clone(),
                    )));
                    info!(
                        deployment = %self_evolution.image_rollout.deployment,
                        namespace = %self_evolution.image_rollout.namespace,
                        "image-based rolling update enabled for evolution deploys"
                    );
                }
                let admin_service: Arc<dyn cog_core::EvolutionAdmin> = Arc::new(admin);
                ctx.publish_service(admin_service);
                info!("ReflectionPlugin evolution admin service published");

                // 晋级周报后台循环：立即生成一期，之后按间隔周期生成。
                if let Some(reporter) = trend_reporter {
                    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
                    if let Some(broadcast_tx) = ctx.consume::<cog_core::ShutdownBroadcastTx>() {
                        let mut rx = broadcast_tx.0.subscribe();
                        tokio::spawn(async move {
                            cog_core::ignore_lost!(rx.recv().await);
                            cog_core::ignore_lost!(shutdown_tx.send(true));
                        });
                    }
                    info!("Promotion trend reporter enabled");
                    tokio::spawn(reporter.run(shutdown_rx));
                }

                // GitOps 拉取端：gitops.enabled 且 puller_enabled 时本进程
                // 所在集群各跑一个，poll 中央仓库 release 分支，各自金丝雀/
                // 回滚/熔断（台账 cluster 字段区分集群，单集群故障不影响
                // 其他集群）。沙盒推送端置 puller_enabled=false 只推不拉。
                if promotion.gitops.enabled && promotion.gitops.puller_enabled {
                    if let Some(ledger) = ctx.consume_service::<dyn cog_core::PromotionLedger>() {
                        let cluster = std::env::var(cog_core::env::ENV_CLUSTER_NAME)
                            .ok()
                            .filter(|s| !s.trim().is_empty())
                            .or_else(|| {
                                std::env::var("HOSTNAME")
                                    .ok()
                                    .filter(|s| !s.trim().is_empty())
                            })
                            .unwrap_or_else(|| "default".into());
                        let metrics_url = std::env::var(cog_core::env::ENV_GITOPS_METRICS_URL)
                            .ok()
                            .filter(|s| !s.trim().is_empty());
                        // A gate that could not read all watch needs its verdict
                        // to have a successor: a verdict that reaches only the
                        // ledger and the log reads like nobody being told. Without
                        // a sink, say so and stay report-only.
                        let alert_sink = ctx.consume_service::<dyn cog_core::PersistentAlertSink>();
                        if alert_sink.is_none() {
                            warn!(
                                "PersistentAlertSink not published; canary gate blindness \
                                 stays report-only"
                            );
                        }
                        // Each poll's outcome goes to the metric store: the loop's
                        // liveness is already read, but a puller that cycles and fails
                        // every round otherwise leaves only a log line, which dies with
                        // the pod and reads like a cluster with nothing to pull.
                        let gitops_metrics = ctx.consume_service::<dyn cog_core::MetricsBackend>();
                        if gitops_metrics.is_none() {
                            warn!(
                                "MetricsBackend not published; GitOps poll outcomes \
                                 stay in the log only"
                            );
                        }
                        let puller = Arc::new(
                            crate::GitOpsPuller::new(
                                promotion.gitops.clone(),
                                ledger,
                                cluster.clone(),
                            )
                            .with_metrics_url(metrics_url)
                            .with_metrics(gitops_metrics)
                            .with_alert_sink(alert_sink),
                        );
                        let puller_shutdown = cog_core::ShutdownSignal::new();
                        if let Some(broadcast_tx) = ctx.consume::<cog_core::ShutdownBroadcastTx>() {
                            let shutdown = puller_shutdown.clone();
                            let mut rx = broadcast_tx.0.subscribe();
                            tokio::spawn(async move {
                                cog_core::ignore_lost!(rx.recv().await);
                                shutdown.trigger();
                            });
                        }
                        info!(
                            cluster = %cluster,
                            repo = %promotion.gitops.repo_url,
                            branch = %promotion.gitops.branch,
                            "GitOps promotion puller enabled for this cluster"
                        );
                        tokio::spawn(crate::run_puller_loop(puller, puller_shutdown));
                    } else {
                        warn!("PromotionLedger not published; GitOps puller disabled");
                    }
                }

                // The build gate is a property of a process that runs builds, so
                // it is installed by role: the executor process takes the gate
                // (it runs the cycles, the mainline deployer and the porter, all
                // of which build), and the control plane publishes zero readings
                // instead of locking a private copy of the directory. Here
                // because nothing above builds and the spawns below move the
                // config into their closures.
                let build_gate = crate::build_gate::install_for(&build_gate_cfg, executor_enabled);
                ctx.publish_observable(build_gate);

                // What the shared build cache holds, layer by layer. Published
                // by every process so the series set does not depend on which
                // role this one has, and measured only by the one that builds:
                // a process with no cache of its own has nothing to report, and
                // reporting zero for it would read as an empty cache. The scan
                // loop is armed in start(), with the rest of the loops.
                let cache_interval = self_evolution.workspaces.cache_scan_interval_secs;
                let readings = crate::build_cache_readings::BuildCacheReadings::new(
                    self_evolution.workspaces.target_dir.clone(),
                );
                // An `auto` cap is the deployment declining to name the number:
                // the loop measures what the cache has to hold and bounds it
                // there, so the value tracks the build pattern instead of the
                // day somebody sized it.
                let readings = match self_evolution.workspaces.target_max_bytes {
                    cog_core::config::CacheCapSetting::Unbounded => readings,
                    cog_core::config::CacheCapSetting::Fixed(bytes) => {
                        readings.with_cap(bytes, cache_interval)
                    }
                    cog_core::config::CacheCapSetting::Auto => readings
                        .with_auto_cap(cache_interval)
                        .with_cap_source(CapSource::Derived),
                };
                let build_cache = std::sync::Arc::new(readings);
                ctx.publish_observable(build_cache.clone());
                self.build_cache = executor_enabled.then_some(build_cache);

                // 集群内 registry 的占用。那个 store 的唯一写者就是本进程的
                // 部署器（buildah push），但它自己不会报尺寸，走查也不在它的
                // 挂载表里；kubelet 那条 per-volume 序列对目录型卷报的是节点
                // 盘（本集群实测 12 块卷全读 689GB，10Gi 的声明量在里面）。
                // 读数因此从 registry 自己的 API 取，按声明挂到那张卷上。
                // 端点取部署面的那一份（配置或环境里声明的；两条来源指同一个值），
                // 走查函数自己不读环境，缺了就把这条读数报成「没有声明」。
                let registry_endpoint = if ml_config.registry.trim().is_empty() {
                    crate::registry_endpoint::declared().unwrap_or_default()
                } else {
                    ml_config.registry.clone()
                };
                let (registry_footprint, footprint_problems) = crate::registry_footprint::from_env(
                    &registry_endpoint,
                    std::env::var(crate::registry_footprint::CLAIM_ENV)
                        .ok()
                        .as_deref(),
                );
                for problem in &footprint_problems {
                    warn!(problem = %problem, "registry footprint declaration is unusable");
                }
                if let Some(footprint) = registry_footprint {
                    ctx.publish_observable(footprint.clone());
                    self.registry_footprint = Some(footprint);
                }

                if executor_enabled {
                    let poll_interval =
                        std::time::Duration::from_secs(self_evolution.poll_interval_secs);

                    // 一轮里的活不受节拍约束：一轮要把队列里的待验变更全部消费完，而
                    // 一条变更要过三次宿主构建槽、跑三条各自的超时封顶的命令。心跳在
                    // 轮首打一次、之后每消费完一条变更再打一次，所以这个界要盖住的是
                    // **一条**变更——队列有多长这条循环才知道，声明的数不能是队列总和。
                    //
                    // 一条变更的活：几次构建槽排队（闸门 wait_secs，闸门关着时不排队）
                    // 之后各跑一条命令——clippy、测试、发布构建——再加格式化那一段。
                    // 命令不再是按秒的界：它们跑到静默超过实测窗口才被判停，所以每一条
                    // 的上界就是那个窗口；这个数由 `one_change_wall_secs` 从排队次数、
                    // 命令条数与实测窗口算出来，不是挑一个整数把租约按住。
                    //
                    // Job 那条执行路径不用另外算：它的等待预算（deadline + 余量，默认
                    // 9900 秒）本来就短于这里算出来的进程内上界，盖得住。
                    // 闸门开不开只看 `enabled`：`max_concurrent=0` 不是"不设界"
                    // 而是"按宿主实测导出"，导出出来的界一样要排队，把它读成关着
                    // 会把这一段的等待预算算成 0。

                    let Some(cycle_workspaces) = self.workspaces.clone() else {
                        warn!("workspace allocator unavailable; self-evolution cycle disabled");
                        self.initialized = true;
                        return Ok(());
                    };
                    let cycle_instance = instance_id.clone();
                    let cycle_version = version.clone();
                    // Carried into the cycle below so a service that was not
                    // published yet when this init read it can still be picked
                    // up.  Cloning shares the registry, not a snapshot of it.
                    let cycle_ctx = ctx.clone();

                    // No stop signal reaches this loop and it has no exit of its
                    // own, so any end means pending changes stop being verified.
                    drop(cog_core::loop_health::spawn_unstoppable(
                        CHANGE_VERIFICATION_LOOP,
                        cog_core::loop_health::Cadence::EventDriven,
                        // Rebuilt per attempt, so everything the body consumes is
                        // cloned here.
                        move |beat| {
                            let pipeline = pipeline.clone();
                            let deployer = deployer.clone();
                            let mut binary_switcher = binary_switcher.clone();
                            let cycle_ctx = cycle_ctx.clone();
                            let engine = engine.clone();
                            let self_evolution = self_evolution.clone();
                            let evolution_metrics = evolution_metrics.clone();
                            let promoter = promoter.clone();
                            let cycle_workspaces = cycle_workspaces.clone();
                            let landing = landing.clone();
                            let flight = flight.clone();
                            let change_job = change_job.clone();
                            let world = world.clone();
                            let cycle_budget = budget.clone();
                            let cycle_build_readings = build_readings.clone();
                            let cycle_instance = cycle_instance.clone();
                            let cycle_version = cycle_version.clone();
                            async move {
                                let mut interval = tokio::time::interval(poll_interval);
                                loop {
                                    beat.beat();
                                    interval.tick().await;
                                    // 这个句柄在 init 里读一次是不够的：发布它的 supervisor
                                    // 与本插件同层并行 init，先跑完的那个读到的 None 是
                                    // 「还没发布」，不是「本进程没有」。缺失时每轮重读一次，
                                    // 读到即停——停是为了让接线台账数的是「边」而不是
                                    // 「循环轮数」（PinAudit.reads 是计数）。不写
                                    // `.or(init 那份)`：init 那份为 None 时本就该让位给现读的。
                                    // 第一轮 tick 是立即返回的，所以这一次重读可能仍落在 init
                                    // 窗口里、被记成同一 pin 的第二条 init 期 demand——启动报告
                                    // 里那句话会多打一遍，是报告噪声，不是判据变化。
                                    if binary_switcher.is_none() {
                                        binary_switcher = cycle_ctx
                                            .consume_service::<dyn cog_core::BinarySwitcher>();
                                        if binary_switcher.is_some() {
                                            info!(
                                                "BinarySwitcher resolved after init; \
                                                 auto-deploy and the promotion hand-off \
                                                 no longer wait on the init-time read"
                                            );
                                        }
                                    }
                                    // 取走 soak 已满的晋级交接。判定必须在这里做，而不是
                                    // 由部署那一轮自己回调：self_exec 的切换是 execve，
                                    // 成功即不返回，回调永远不会执行（见 pending_promotions）。
                                    if let Some(p) = promoter.as_ref() {
                                        p.drain_handed_off().await;
                                        // 等人工审批的台账行里，有一部分等的是一件
                                        // 已经发生的事：落地通道先把它合进了主线。
                                        // 那件事没有对话者来销账（变更落地后已不在
                                        // 队列里），只有停摆告警一直读着它的出口，
                                        // 所以每轮顺手回收。
                                        p.reclaim_landed_approvals().await;
                                        // 审批不是一个可以无限期停留的状态：到点
                                        // 仍未决的按判据与理由决断，免得审批台上
                                        // 排着永远不会有下文的行。
                                        p.sweep_expired_approvals().await;
                                    }
                                    // 本轮是纯确定性消费：同步工作树、取出待验变更、apply/test/
                                    // build、落地、切二进制，全程不调 LLM。上游全灭时跳过它，只会让
                                    // 一条已经生成好的变更干等（生成侧的池门在 discovery 那边）。
                                    let deps = CycleDeps {
                                        pipeline: &pipeline,
                                        deployer: &deployer,
                                        binary_switcher: binary_switcher.as_ref(),
                                        engine: &engine,
                                        config: &self_evolution,
                                        evolution_metrics: evolution_metrics.as_ref(),
                                        promoter: promoter.as_ref(),
                                        workspaces: &cycle_workspaces,
                                        landing: landing.as_ref(),
                                        flight: &flight,
                                        change_job: &change_job,
                                        world: &world,
                                        budget: &cycle_budget,
                                        build_readings: &cycle_build_readings,
                                        beat: &beat,
                                    };
                                    if let Err(e) =
                                        run_evolution_cycle(deps, &cycle_instance, &cycle_version)
                                            .await
                                    {
                                        warn!(error = %e, "Self-evolution cycle failed");
                                    }
                                }
                            }
                        },
                    ));

                    info!("Self-evolution auto-deploy pipeline started");
                } else {
                    info!(
                        "self-evolution executor disabled here; running control plane only \
                         (admin API + GitOps puller), no change-execution cycle spawned"
                    );
                }

                // 基线移植触发循环（连同 start() 里的主线部署器）只在本进程承担
                // 执行器职责、且沙盒边界真实放行时挂载（dry-run 降级环境不做任何
                // git 写操作）。start() 里消费 OrchestratorControl。
                self.porter_armed = executor_enabled
                    && matches!(boundary, crate::sandbox::BoundaryDecision::Allowed(_));
                // 与上面那道门分开记：越门写工作树的循环要「执行器 + 边界放行」，
                // 而「这份进程是不是唯一写者」只要执行器这一点就够了。
                self.executor_role = executor_enabled;
            }
        }

        self.initialized = true;
        Ok(())
    }

    async fn start(&self, ctx: &cog_core::PluginContext) -> cog_core::SFResult<()> {
        // 池暂停句柄在此填充（supervisor 已在 init 阶段发布 SchedulerGate）。
        let llm_gate = ctx.consume_service::<dyn cog_core::SchedulerGate>();
        if let Some(gate) = &llm_gate {
            self.pool_gate.set(gate.clone());
        } else {
            info!("no scheduler gate; LLM-dependent loops run unconditionally");
        }
        // 自发现信号 watcher 不依赖沙盒边界门禁：它只读 orchestrator 任务
        // 状态并提交内部意图，不碰 git 写操作。
        //
        // 但提交意图是**对外副作用**，而插件表在每个部署里都整表加载：主应用
        // 与进化 worker 都跑这个循环的话，同一个信号会被提交两遍，后到的那份
        // 只会撞上「任务已存在」，日志里看起来像提交失败。属主按执行器职责定
        // ——只有承担变更执行的那份部署产出自我发现意图。配置解析失败仍要在
        // 任何部署上响亮失败，所以先读配置再判属主。
        let sw_config = match crate::SignalWatcherConfig::load() {
            Ok(cfg) => cfg,
            Err(e) => return Err(e),
        };
        let owns_self_discovery = ctx.config().self_evolution.executor_enabled;
        let orchestrator = ctx.consume_service::<dyn cog_core::OrchestratorControl>();
        // 被拒变更的回流也要一个编排器句柄，而跨插件消费只能在 start 拿到。
        // 不承担提交职责的进程留空槽是设计内的一态；承担了却拿不到编排器，说明
        // 这条支路此刻没有出口，要响亮地说出来而不是静默丢弃。
        if let Some(gate) = self.rework_gate.as_ref() {
            match orchestrator.clone() {
                Some(orch) => gate.set_orchestrator(orch),
                None if gate.owns_submission() => warn!(
                    "no orchestrator; a change refused by a gate would have no way \
                     back into the main flow"
                ),
                None => {}
            }
        }
        // eval A/B 门求值器：晋级器在 init 就构造好，而它要的编排器只能在这里
        // 消费。把求值器填进 init 交出的那个槽，之后每一轮晋级判定前都会当次重跑
        // A/B。拿不到编排器就留空槽——门不测、也不拦（「门没接上」不是「门判了回归」）。
        //
        // 播种晋升站点那六格也在这里，跟着晋级器**自己的**接线走：移植循环那六格由
        // 移植循环自己播（见 `baseline_port`）。若改由移植侧一起播，移植侧被配置关掉
        // 时晋升侧的「0 而不缺席」会跟着消失——那正是 `site` 这一维要分开的两件事。
        if let Some(orch) = orchestrator.clone() {
            let eval_metrics = ctx.consume_service::<dyn cog_core::MetricsBackend>();
            if eval_metrics.is_none() {
                warn!(
                    "MetricsBackend not published; eval A/B gate outcomes (promotion site) \
                     will not be reported"
                );
            }
            // 晋级器只在 PromotionLedger 被发布时才构造（见 init），所以有台账即
            // 有这道门；没有台账就不播它的 0，免得摆出「门接好了却没跑」的假象。
            if ctx
                .consume_service::<dyn cog_core::PromotionLedger>()
                .is_some()
            {
                crate::promotion_eval::seed_eval_gate_site(
                    &eval_metrics,
                    crate::promotion_eval::EvalGateSite::Promotion,
                )
                .await;
            }
            let evaluator = Arc::new(crate::promotion_eval::PromotionEval::new(
                orch,
                crate::promotion_eval::DEFAULT_EVAL_TIMEOUT_SECS,
                crate::promotion_eval::DEFAULT_EVAL_POLL_INTERVAL_SECS,
                eval_metrics,
                ctx.consume_service::<dyn cog_core::EventStore>(),
            ));
            // 这道门交上去、而等它的那次等待已经不在了的 A/B 行：这道门是那个 id
            // 前缀唯一的写者，认得出它们、也只有它收得回来——把它们留在图上，就是
            // 一条永远不会开工、也永远不会清掉的待办。
            let sweeper = evaluator.clone();
            let sweep_shutdown = cog_core::ShutdownSignal::new();
            if let Some(broadcast_tx) = ctx.consume::<cog_core::ShutdownBroadcastTx>() {
                let sweep_shutdown = sweep_shutdown.clone();
                let mut rx = broadcast_tx.0.subscribe();
                tokio::spawn(async move {
                    cog_core::ignore_lost!(rx.recv().await);
                    sweep_shutdown.trigger();
                });
            }
            drop(cog_core::loop_health::spawn(
                PROMOTION_EVAL_SWEEP_LOOP,
                cog_core::loop_health::Cadence::Periodic(PROMOTION_EVAL_SWEEP_INTERVAL),
                sweep_shutdown.clone(),
                move |beat| {
                    let sweeper = sweeper.clone();
                    let shutdown = sweep_shutdown.clone();
                    async move {
                        let mut ticker = tokio::time::interval(PROMOTION_EVAL_SWEEP_INTERVAL);
                        loop {
                            beat.beat();
                            tokio::select! {
                                biased;
                                _ = shutdown.wait() => return,
                                // select-sleep: pace — 一拍一次：那一支取消的是等待本身（读或 tick，重来即可），不是一段做了一半的活
                                _ = ticker.tick() => {}
                            }
                            if let Err(e) = sweeper.withdraw_abandoned().await {
                                warn!(
                                    error = %e,
                                    "promotion eval: the sweep for abandoned A/B rows failed; \
                                     the next pass retries"
                                );
                            }
                        }
                    }
                },
            ));
            let _ = self.promotion_eval_slot.set(evaluator);
        }
        if !sw_config.enabled {
            info!("signal watcher disabled by config");
        } else if !owns_self_discovery {
            info!(
                "signal watcher: this process is not the change executor; \
                 self-discovery intents disabled"
            );
        } else if let Some(orch) = orchestrator.clone() {
            let shutdown = cog_core::ShutdownSignal::new();
            if let Some(broadcast_tx) = ctx.consume::<cog_core::ShutdownBroadcastTx>() {
                let shutdown = shutdown.clone();
                let mut rx = broadcast_tx.0.subscribe();
                tokio::spawn(async move {
                    cog_core::ignore_lost!(rx.recv().await);
                    shutdown.trigger();
                });
            }
            // Persisted-alert channel: published by the observability
            // plugin in init, so it is guaranteed visible here.
            let alert_source = ctx.consume_service::<dyn cog_core::ActiveAlertSource>();
            if alert_source.is_none() {
                info!("signal watcher: no ActiveAlertSource; persisted-alert channel off");
            }
            // 外部提交的价值判定落盘在共用库，由持有库的插件发布；本进程只拿读面
            // （加上把读到的那一行的去向写回去，读与写必须落在同一处）。
            let taste_source = ctx.consume_service::<dyn cog_core::TasteIntentSource>();
            if taste_source.is_none() {
                info!("signal watcher: no TasteIntentSource; taste channel off");
            }
            // 对话意图通道：读「还没被接手的那几句」，把接手的去向写回去。读与写
            // 由持有库的插件一同发布，所以两半要么都在、要么都不在；只到一半时
            // 通道关掉而不是读了不写——读了不写会让同一批话每拍被派一次。
            let intent_reader = ctx.consume_service::<dyn cog_core::IntentReader>();
            let intent_writer = ctx.consume_service::<dyn cog_core::EventStore>();
            if intent_reader.is_none() || intent_writer.is_none() {
                info!("signal watcher: no chat intent store; intent channel off");
            }
            drop(crate::spawn_signal_watcher_loop(
                orch,
                sw_config,
                shutdown,
                alert_source,
                taste_source,
                intent_reader,
                intent_writer,
                self.signal_readings.clone(),
                // 本循环产出的每个意图都会落到一个 squad，池全灭时跑一轮只买到一次 503。
                llm_gate.clone(),
            ));
        } else {
            info!("signal watcher: no orchestrator; self-discovery intents disabled");
        }

        // The cache size belongs to the role that builds: only the executor
        // deployment owns that directory, so on every other one the series does
        // not exist at all rather than existing as a zero nothing measured.
        match self.build_cache.as_ref() {
            Some(readings) => {
                let shutdown = cog_core::ShutdownSignal::new();
                if let Some(broadcast_tx) = ctx.consume::<cog_core::ShutdownBroadcastTx>() {
                    let shutdown = shutdown.clone();
                    let mut rx = broadcast_tx.0.subscribe();
                    tokio::spawn(async move {
                        cog_core::ignore_lost!(rx.recv().await);
                        shutdown.trigger();
                    });
                }
                // The scan cadence is a loop of its own: a pass is timed, and
                // the wait before the next one follows what it cost. The
                // declared interval is the floor here, not just the seed --
                // walking this tree more often than the deployment asked buys
                // nothing, so a measurement may only lengthen the wait, never
                // shorten it below the declaration.
                // The shared pacing face `init` published, not a second one: the
                // family is keyed by loop name, so a local instance would be a
                // second face for the same series -- and published from `start`
                // it would reach no scrape anyway, since the readers took their
                // snapshot during `init`.
                let seed = std::time::Duration::from_secs(readings.scan_interval_secs());
                let scan_pacer =
                    std::sync::Arc::new(self.pacing.pacer(CACHE_SCAN_PACING, seed, seed, 20.0));
                drop(crate::build_cache_readings::spawn_build_cache_watch(
                    readings.clone(),
                    shutdown,
                    Some(scan_pacer),
                ));
            }
            None => info!(
                dir = %ctx.config().self_evolution.workspaces.target_dir,
                "this process runs no builds; the build cache is measured where it is built"
            ),
        }

        // 卷声明不够装时把它抬上去。角色前提与构建缓存同一条：只有跑构建这个
        // 进程既挂着那几张卷、又有 patch 它们的权，别处起这条循环只会拿着一个
        // 自己走不了的判据去改别人的卷。
        if self.build_cache.is_some() {
            let shutdown = cog_core::ShutdownSignal::new();
            if let Some(broadcast_tx) = ctx.consume::<cog_core::ShutdownBroadcastTx>() {
                let shutdown = shutdown.clone();
                let mut rx = broadcast_tx.0.subscribe();
                tokio::spawn(async move {
                    cog_core::ignore_lost!(rx.recv().await);
                    shutdown.trigger();
                });
            }
            // 容器资源的目标跟着实测走。与卷容量同一条角色前提：只有跑构建
            // 那个进程有这套 kubectl 与 RBAC；别处起这条循环改不了对象。
            drop(crate::workload_resources::spawn_workload_resources_loop(
                self.workload_resources.clone(),
                ctx.consume_service::<dyn cog_core::HttpClient>(),
                shutdown.clone(),
            ));
            // 每站容量向量。与 workload_resources 同一个角色前提：只有这个进程
            // 有读节点/ Pod / metrics-server 的 kubectl RBAC。
            drop(crate::capacity_vector::spawn_capacity_vector_loop(
                self.capacity_vector.clone(),
                shutdown.clone(),
            ));
            drop(crate::placement_runtime::spawn_placement_runtime_loop(
                self.placement_runtime.clone(),
                shutdown.clone(),
            ));
            // A40: a new node's `cogneva.io/site` label becomes a cache without
            // a values edit. The same kubectl role and namespace grants as the
            // loops above; a process without them does not arm this one.
            drop(crate::registry_sites::spawn_registry_sites_loop(
                shutdown.clone(),
            ));
            drop(crate::volume_capacity::spawn_volume_capacity_loop(
                self.volume_capacity.clone(),
                // The cache, so the same loop that measures the claim tells the
                // cache what its declaration leaves. Without this the cache's
                // cap is derived from the peak it measured and from the node's
                // free space, and on a directory-backed volume both of those
                // are larger than the claim: measured 228 GiB against a 192 GiB
                // declaration on this deployment, so nothing was ever
                // reclaimed while the claim read 0.99 full.
                self.build_cache.clone(),
                shutdown,
            ));
        }

        // 待落地队列的写者：事件流。挂在这里而不是 init，理由与决策统计表相同
        // ——发布方（storage 插件）可能与本插件在同一层并行初始化。挂不上不是
        // 「队列是空的」，是「这份进程没有队列」：生成侧会拒绝一条没有去处可去的
        // 变更，而不是让它落成一份没人能说出状态的 `.diff`。
        match ctx.consume_service::<dyn cog_core::ChangeCandidateStore>() {
            Some(store) => {
                let attached = crate::change_pipeline::attach_process_candidates(store);
                if attached {
                    info!("the change candidate queue is attached to the event stream");
                } else {
                    info!("the change candidate queue was already attached by an earlier start");
                }
            }
            None => warn!(
                "no change candidate store published; generated changes have no queue to be \
                 recorded in and a generated change will be refused rather than left as an \
                 unrecorded diff"
            ),
        }

        // 决策统计的运行时作者从卷上的快照换成共享表。这一步放在 start 而不是
        // init：发布方（storage 插件）可能在 init 期间与本插件并行初始化，那时
        // 读服务表只在运气好时能读到；start 时所有插件的 init 都已完成。挂不上
        // 不是失败——没有库的部署仍以快照为作者，只是退回单写者。
        if let Some(engine) = self.meta_learning.clone() {
            match ctx.consume_service::<dyn cog_core::DecisionStatsStore>() {
                Some(store) => engine.attach_stats_store(store).await,
                None => info!(
                    "no decision stats store published; the meta-learning engine keeps the \
                     volume snapshot as its author"
                ),
            }
        }

        // 「本进程加载了什么」的刷新循环。排在共享表挂载之后：裁决挂表之前发布的那一
        // 轮会把卷上的旧值当成本进程的当前值，而表才是此刻的作者。
        if let Some(readouts) = self.store_readouts.clone() {
            let shutdown = cog_core::ShutdownSignal::new();
            if let Some(broadcast_tx) = ctx.consume::<cog_core::ShutdownBroadcastTx>() {
                let shutdown = shutdown.clone();
                let mut rx = broadcast_tx.0.subscribe();
                tokio::spawn(async move {
                    cog_core::ignore_lost!(rx.recv().await);
                    shutdown.trigger();
                });
            }
            drop(crate::store_readouts::spawn_store_readouts_loop(
                readouts, shutdown,
            ));
        }

        // 产物级进化的自主触发者：拿本进程已记录的决策结果重放候选参数，
        // 显著更优才写新版本并热替换。与自发现信号 watcher 不同，它的副
        // 作用只落在本进程自己的策略目录里（`app.data_dir` 下的 PV），既
        // 不碰共享上游也不碰共享库表，所以不需要按部署指定属主——每个进程
        // 调的本来就是自己那套参数。配置解析失败要响亮失败，所以先读配置。
        let pe_config = crate::PolicyEvolutionConfig::load()?;
        if !pe_config.enabled {
            info!("artifact-level evolution driver disabled by config");
        } else if let (Some(engine), Some(evolution)) =
            (self.meta_learning.clone(), self.artifact_evolution.clone())
        {
            let shutdown = cog_core::ShutdownSignal::new();
            if let Some(broadcast_tx) = ctx.consume::<cog_core::ShutdownBroadcastTx>() {
                let shutdown = shutdown.clone();
                let mut rx = broadcast_tx.0.subscribe();
                tokio::spawn(async move {
                    cog_core::ignore_lost!(rx.recv().await);
                    shutdown.trigger();
                });
            }
            // 每轮结局读数的产出面。缺失时只在日志里交代一次，否则采纳与失败
            // 都不会离开那条随 Pod 消失的日志。
            let pe_metrics = ctx.consume_service::<dyn cog_core::MetricsBackend>();
            if pe_metrics.is_none() {
                warn!(
                    "MetricsBackend not published; policy evolution round outcomes \
                     will not be reported"
                );
            }
            tokio::spawn(crate::run_policy_evolution_loop(
                Arc::new(
                    crate::PolicyEvolutionDriver::new(pe_config, engine, evolution)
                        .with_metrics(pe_metrics),
                ),
                shutdown,
            ));
        } else {
            info!("artifact-level evolution driver: no meta-learning engine; skipping");
        }

        // 学习语料的定期复审。在此之前这份进程里没有任何驱动去调晋级器：
        // 引擎带着一个 wiki 句柄、也带着复审器，但复审器要么只挂在那台由
        // `cog-agent` 自建的引擎上（那台没有 wiki 句柄），要么挂上了却没有
        // 任何调用者——两边各有半个条件，合起来是一次也没跑到落点。而唯一
        // 的读数（复审报告里「ready for promotion」的条数）在有驱动和没驱
        // 动时一模一样，所以缺的正是这条循环。
        //
        // 挂在 `porter_armed` 那道门**之前**：那道门管的是沙盒边界放没放行
        // 代码变更，而把一条学习写进 wiki 不跑沙盒、不改代码。落在这道门后
        // 面，等于「沙盒没就绪」时连带把落点也关掉，而两者无关。
        //
        // 周期取自复审器自己，不在这里再写一个数：一个参数两处定义时，
        // 漂掉的那处永远是这份。
        //
        // 每个部署都挂（插件表整表加载、配置同源），学习语料又是各部署自己
        // 那份，所以同一个 id 可能被写两遍。落点的键都由 learning id 派生
        // （wiki 文档路径、技能 id），重复是同一把键的改写而不是多一行；
        // 语料侧的 `Promoted` 回写让后跑的那份下一轮就跳过它。
        if let Some(ref reviewer) = self.reviewer {
            let reviewer = reviewer.clone();
            let period = reviewer.interval();
            let shutdown = cog_core::ShutdownSignal::new();
            if let Some(broadcast_tx) = ctx.consume::<cog_core::ShutdownBroadcastTx>() {
                let shutdown = shutdown.clone();
                let mut rx = broadcast_tx.0.subscribe();
                tokio::spawn(async move {
                    cog_core::ignore_lost!(rx.recv().await);
                    shutdown.trigger();
                });
            }
            cog_core::loop_health::spawn(
                LEARNING_REVIEW_LOOP,
                cog_core::loop_health::Cadence::Periodic(period),
                shutdown.clone(),
                move |beat| {
                    let reviewer = reviewer.clone();
                    let shutdown = shutdown.clone();
                    async move {
                        let mut ticker = tokio::time::interval(period);
                        loop {
                            beat.beat();
                            tokio::select! {
                                // select-sleep: pace — 一拍一次：那一支取消的是等待本身（读或 tick，重来即可），不是一段做了一半的活
                                _ = ticker.tick() => {}
                                _ = shutdown.wait() => return,
                            }
                            match reviewer.review_once().await {
                                Ok(report) => {
                                    // 按每条实际落到的层计数，不按「够格晋级」
                                    // 那批的条数：一整轮每一篇都降级与一整轮
                                    // 一篇都没降级，在「ready」那一格上是同一
                                    // 个数字。
                                    let (mut promoted, mut degraded) = (0usize, 0usize);
                                    for outcome in &report.promotions {
                                        match outcome.result {
                                            crate::types::PromotionResult::Promoted { .. } => {
                                                promoted += 1
                                            }
                                            crate::types::PromotionResult::Degraded { .. } => {
                                                degraded += 1
                                            }
                                            crate::types::PromotionResult::NotReady { .. } => {}
                                        }
                                    }
                                    info!(
                                        "periodic review complete: {} pending, {} patterns, {} ready for promotion, {} reached their layer, {} fell back",
                                        report.total_pending,
                                        report.patterns_detected.len(),
                                        report.promotions_ready.len(),
                                        promoted,
                                        degraded
                                    );
                                }
                                Err(e) => warn!("periodic review failed: {e}"),
                            }
                        }
                    }
                },
            );
        }

        // 技能面那条反馈环的驱动。记录与动作是两半，此前只有前一半有属主：
        // `process_skill_outcome` 之外，唯一会动注册表的
        // `apply_effectiveness_actions` 全仓没有一个调用者——退化被记下来了，
        // 却推不动任何东西，而这件事在读数上不可见（记了就是记了）。注册表由
        // 另一个插件的 init 发布，只有在全部 init 跑完之后才可靠可见，所以接线
        // 点在这里而不是 init。
        //
        // 挂在 `porter_armed` 那道门**之前**（与上面的复审循环同一个理由，
        // 再加一条更要紧的）：驱动这个环的判断都取自 `effectiveness_tracker`，
        // 而那份追踪器是**进程内内存、没有任何回读路径**——结局由跑 agent 的
        // 那份进程写进去，别的进程里的环读到的永远是空 tracker。空 tracker 不
        // 报错，它让 `tracked_skill_ids()` 返回空、动作一个都不跑，于是「这个
        // 技能已经退化到该被降级」的存在证据在读数上表现为「从来没有技能需要
        // 动」：一个安静的正常值。落在那道门后面，等于只有执行器 pod 能跑这条
        // 环，而执行器 pod 的追踪器是空的，反过来 app 侧（真正跑 agent、真正在
        // 记结局）连这条环都挂不上——两半被拆到了两个进程，各自看都「没问题」。
        // 边界放行与这件事无关：`Strengthen`/`Deprecate` 只改本进程那份注册表，
        // 不做任何 git 写。
        //
        // 唯一会被两个进程各跑一遍的是 `Refine`：它把一次精炼投进任务图、再把
        // 答案落成技能配置，两边跑会同一条技能各拿一份答案、互相覆盖，还白烧
        // 一倍 token。所以门只门这一支，粒度按动作给，不整块收口。
        let skill_registry = ctx.consume::<tokio::sync::RwLock<cog_core::SkillRegistry>>();
        match ctx.consume::<crate::ReflectionEngine>() {
            Some(engine) => {
                let period =
                    std::time::Duration::from_secs(ctx.config().self_evolution.poll_interval_secs);
                // 自主能力发现与技能有效性同址：两者读的注册表都由别的插件的
                // init 发布，只有全部 init 跑完才可靠可见。工具注册表在这里
                // 消费，是因为契约面刚刚才有列举方法——在那之前这一侧读不到它。
                //
                // **这条环不再由 `owns_self_discovery` 门住**（2026-10-16）：那个
                // 开关是「谁执行变更」的尺子（提交权，本文件里变更回流那一支也
                // 读它），而这条环要的是「谁手里有发现引擎、并且拿得到工具注册表
                // 与编排器」。两件事落在两个进程上：app 侧造的是 production 引擎
                // 但没有提交权，进化侧有提交权而引擎是 in-memory 造的、根本不含
                // 发现引擎。谁挂这条环改由角色仲裁给（`SELF_DISCOVERY_ROLE`）。
                // 上面那处 signal watcher **仍然**读 `owns_self_discovery`——
                // 它提交的是变更**执行**意图，属主本来就该是 executor_enabled。
                let shutdown = cog_core::ShutdownSignal::new();
                if let Some(broadcast_tx) = ctx.consume::<cog_core::ShutdownBroadcastTx>() {
                    let shutdown = shutdown.clone();
                    let mut rx = broadcast_tx.0.subscribe();
                    tokio::spawn(async move {
                        cog_core::ignore_lost!(rx.recv().await);
                        shutdown.trigger();
                    });
                }
                spawn_discovery_loop(
                    engine.clone(),
                    ctx.consume_service::<dyn cog_core::ToolRegistry>(),
                    skill_registry.clone(),
                    orchestrator.clone(),
                    ctx.consume_service::<dyn cog_core::OwnerLeaseBroker>(),
                    ctx.consume_service::<dyn cog_core::EventStore>(),
                    shutdown,
                    period,
                    self.pool_gate.clone(),
                    self.discovery_outcome_readings.clone(),
                    Some(self.pacing.clone()),
                );
                spawn_skill_effectiveness_loop(engine, skill_registry, period, self.executor_role);
            }
            None => info!("no reflection engine published; skill effectiveness actions disabled"),
        }

        // 这道门跳过的比它自己的名字多：可观测性栈的收敛也挂在下半段，而它自己那份
        // 配置默认是 enabled——那份配置在门后面才被读，所以只读代码的人看到的是
        // 「开着」。短路处不说话时，「循环没起」与「循环起了但找不到活」在日志里
        // 逐字同形（两边都不写一行），只能到集群里逐个点对象才分得开。说一句，
        // 不改变行为。
        if !self.porter_armed {
            warn!(
                "executor not armed: skipping the mainline deployer and the observability \
                 stack convergence loop too (their own config is read below the gate and \
                 would read as enabled); nothing will be delivered while this lasts"
            );
            return Ok(());
        }
        let Ok(project_root) = std::env::current_dir() else {
            warn!("no current dir; sandbox git loops disabled");
            return Ok(());
        };

        // 主线跟踪自动部署器：检测集群内 bare 仓库公版 main 前进 → 沙盒
        // 构建 → buildah 叠层推 registry → 派独立 Job 门禁滚动四部署。
        // 默认关闭，配置 enabled 才起循环（依赖 RBAC/registry 就位）。
        let ml_config = crate::MainlineDeployerConfig::load()?;
        if ml_config.enabled {
            let Some(workspaces) = self.workspaces.clone() else {
                warn!("mainline deployer enabled but workspace allocator missing; skipping");
                return Ok(());
            };
            let deployer = {
                // The distance between the declared ceilings and what the cluster
                // enforces. Attached to this loop rather than started on its own:
                // the declarations are only in hand at the moment a bundle is
                // assembled, and assembling one is this loop's own action, so the
                // process reading them shares its life. The handle itself was
                // published in init -- see the field's own note for why it cannot
                // be published from here.
                // registry 保留回路的读数与工作区 TTL 落在同一份面上：两者是同一条
                // 「容量换件数」的律，各开一套指标名只会让同一个量读起来像两个东西。
                let retention_face = workspaces.retention_face();
                let deployer = crate::MainlineDeployer::new(ml_config.clone(), workspaces)
                    // 判定 Job 的下一轮尺寸进同一个读数面：同一条律、同一个
                    // source 标签，别让它单独长一套指标名。
                    .with_workload_resources(self.workload_resources.clone())
                    // 轮询节拍、启动/滚动/静置的申报界与两处冷却落进同一个读数面：
                    // 一行一条序列，标签就是登记表的键。
                    .with_pacing(self.pacing.clone());
                let deployer = match ctx.consume_service::<dyn cog_core::EventStore>() {
                    Some(events) => deployer.with_events(events),
                    None => deployer,
                };
                let deployer = match retention_face {
                    Some(readings) => deployer.with_retention(readings),
                    None => deployer,
                };
                // The version contract's readings are recorded apart from the
                // other judgements: they answer "which name is running, and how
                // far that name sits past a release", which is not the question
                // the build and rollout judgements ask.
                let deployer = match ctx.consume_service::<dyn cog_core::MetricsBackend>() {
                    Some(metrics) => deployer.with_metrics(metrics),
                    None => deployer,
                };
                // A CI hold stops the rollout and then waits for a revision
                // nobody was asked to write. The failing checks are in hand at
                // that moment, so the finding goes to the same planner every
                // other goal goes through. Absent a planner the hold still
                // happens and still logs.
                std::sync::Arc::new(match orchestrator.clone() {
                    Some(planner) => deployer.with_orchestrator(planner),
                    None => deployer,
                })
            };
            let shutdown = cog_core::ShutdownSignal::new();
            if let Some(broadcast_tx) = ctx.consume::<cog_core::ShutdownBroadcastTx>() {
                let shutdown = shutdown.clone();
                let mut rx = broadcast_tx.0.subscribe();
                tokio::spawn(async move {
                    cog_core::ignore_lost!(rx.recv().await);
                    shutdown.trigger();
                });
            }
            info!(
                bare = %ml_config.bare_repo,
                registry = %ml_config.registry,
                interval_secs = ml_config.poll_interval_secs,
                "mainline deployer enabled"
            );
            // 可观测性栈清单的收敛：那些清单只有安装脚本一条交付路径，装完
            // 一次之后仓库与现场各走各的。这一步与主线滚动分开跑——主线循环
            // 在"没有新 rev"时直接返回，挂上去会让这条收敛几乎不运行。
            if ml_config.observability_stack.enabled {
                crate::observability_stack::validate_config(&ml_config.observability_stack)?;
                // 没有持久化告警口，结论只进日志——一条只在日志里的事实和
                // 「没人报」长得一样。
                let alert_sink = ctx.consume_service::<dyn cog_core::PersistentAlertSink>();
                if alert_sink.is_none() {
                    warn!("PersistentAlertSink not published; observability stack verdicts stay report-only");
                }
                // 漂移读数与主线部署器共用同一个句柄：两条循环比的是同一件事
                // （声明的与现场的不一样），一处分格、一处发序列，才读得出
                // 「哪一类在漂」。句柄本身在 init 里发布，见它的字段说明。
                let drift = self.governance_drift.clone();
                let stack = crate::observability_stack::StackConvergence::new(
                    deployer.clone(),
                    ml_config.observability_stack.clone(),
                    alert_sink,
                    drift,
                );
                info!(
                    namespace = %ml_config.observability_stack.namespace,
                    manifest_dir = %ml_config.observability_stack.manifest_dir,
                    interval_secs = ml_config.observability_stack.interval_secs,
                    "observability stack convergence enabled"
                );
                tokio::spawn(stack.run(shutdown.clone(), Some(self.pacing.clone())));
            } else {
                info!("observability stack convergence disabled by config");
            }
            // 占用读数与"谁在推镜像"绑在同一个进程：registry 的唯一写者就是
            // 上面这条部署器循环，读它的进程因此与它同生共死。声明缺席时这里
            // 什么也不起——没有那张卷要量。
            if let Some(footprint) = self.registry_footprint.clone() {
                drop(crate::registry_footprint::spawn_watch(
                    footprint,
                    crate::registry_footprint::scan_interval_from_env(),
                    shutdown.clone(),
                ));
            }
            tokio::spawn(crate::run_mainline_loop(
                deployer,
                shutdown,
                Some(self.pacing.clone()),
            ));
        } else {
            info!("mainline deployer disabled by config");
        }

        let bp_config = crate::BaselinePortConfig::load()?;
        if !bp_config.enabled {
            info!("baseline port trigger disabled by config");
            return Ok(());
        }

        // 无 orchestrator 也照常挂载：纯 cherry-pick 路径不依赖智能任务，
        // 只是冲突解决与语义吸收确认退化（porter 内部已按此降级）。
        if orchestrator.is_none() {
            info!("baseline port: no orchestrator; conflict resolution and semantic absorption checks degraded");
        }

        let instance_id = resolve_port_instance_id().await;
        let current_version = current_version(ctx);
        let state_path = std::path::PathBuf::from(format!(
            "{}/baseline-port-attempts.json",
            ctx.config().app.data_dir
        ));

        // 移植器按实例常驻一棵工作树：与部署器、引擎基线、各轮演进任务的工作
        // 树互不干涉，移植期间独占它做 checkout -B。
        let mut porter = if let Some(ws) = self.workspaces.clone() {
            let base = ws.resolve_base(&instance_id, &current_version).await;
            let spec = crate::workspace::WorkspaceSpec::persistent(
                format!("porter-{instance_id}"),
                crate::workspace::WorkspaceKind::Porter,
                base,
            );
            crate::BaselinePorter::new(ws.porter_workspace(&instance_id))
                .with_instance_id(instance_id.clone())
                .with_workspace(ws.clone(), spec)
                .with_target_dir(ws.target_dir().to_path_buf())
        } else {
            warn!(
                "no workspace allocator; baseline port falls back to the process working directory"
            );
            crate::BaselinePorter::new(&project_root).with_instance_id(instance_id.clone())
        };
        if let Some(orch) = orchestrator {
            porter = porter.with_orchestrator(orch);
        }
        if let Some(events) = ctx.consume_service::<dyn cog_core::EventStore>() {
            porter = porter.with_events(events);
        }
        // 池全灭时智能段（冲突解决/语义吸收/eval）退化，机械 cherry-pick 继续。
        if let Some(gate) = llm_gate {
            porter = porter.with_llm_gate(gate);
        }
        // 每轮结局读数的产出面：与 GitOps 拉取端同源。缺失时只在日志里交代一次，
        // 移植失败就不会只留在那条随 Pod 消失的日志里。
        let bp_metrics = ctx.consume_service::<dyn cog_core::MetricsBackend>();
        if bp_metrics.is_none() {
            warn!("MetricsBackend not published; baseline port tick outcomes will not be reported");
        }
        porter = porter.with_metrics(bp_metrics);
        let porter = Arc::new(porter);

        let shutdown = cog_core::ShutdownSignal::new();
        if let Some(broadcast_tx) = ctx.consume::<cog_core::ShutdownBroadcastTx>() {
            let shutdown = shutdown.clone();
            let mut rx = broadcast_tx.0.subscribe();
            tokio::spawn(async move {
                cog_core::ignore_lost!(rx.recv().await);
                shutdown.trigger();
            });
        }
        info!(
            instance = %instance_id,
            version = %current_version,
            repo = %project_root.display(),
            "baseline port trigger enabled"
        );
        tokio::spawn(crate::run_baseline_port_loop(
            porter,
            current_version,
            bp_config,
            state_path,
            shutdown,
        ));

        Ok(())
    }

    async fn shutdown(&self) -> cog_core::SFResult<()> {
        info!("ReflectionPlugin shutdown");
        Ok(())
    }
}

/// 收下一条工具建议，回答它要不要进工具表。
///
/// 答案是不进。生成侧交回来的是名字、描述和参数表（`suggest_tool_variant`
/// 要的就是这三样），里面没有工具表能调用的实现——原生闭包、WASM 导出、
/// 沙盒操作，一样都没有。此前这里给它套了一个只会回
/// `{"error": "not implemented yet"}` 的原生闭包登记进去，再把产物标成
/// `Registered`：模型因此看得见一个可调用的名字、调用一次失败一次，而读产物
/// 状态的人会以为这件事做完了。
///
/// 产物留在 `Generated`：它确实生成并写盘了（引擎写进 `change_dir/tools/`），
/// 仅此而已。要变成可调用的工具，得有人把实现写进代码、重新编译发布。
fn take_tool_suggestion(tool_json: &serde_json::Value, tool_registry: &dyn cog_core::ToolRegistry) {
    let Some(name) = tool_json.get("name").and_then(|v| v.as_str()) else {
        warn!(
            "Evolution tool variant carries no name; nothing was written that a reader could find"
        );
        return;
    };
    // 与在用的工具同名时更要说一句：这份建议改的是描述和参数，调用仍然会走到
    // 旧实现上，「看起来换过了」比「没有建议」更难查。
    let shadows_a_live_tool = tool_registry.names().iter().any(|n| n == name);
    warn!(
        artifact_id = name,
        shadows_a_live_tool = shadows_a_live_tool,
        "Evolution tool variant written for review is not registered: the artifact carries a \
         name, a description and a parameter schema, and no implementation for the tool table \
         to call"
    );
}

/// 当前运行版本号：部署注入的 COGNEVA_VERSION 优先（进化 Pod 种子即按它
/// 对齐基线），退化为应用配置版本；统一去掉 `v` 前缀。
fn current_version(ctx: &cog_core::PluginContext) -> String {
    std::env::var("COGNEVA_VERSION")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| ctx.config().app.version.clone())
        .trim_start_matches('v')
        .to_string()
}

/// 挂上把「记下来的技能有效性」变成「注册表里的动作」的那条循环。
///
/// 记录与动作此前只有前一半有属主：结局进了追踪器，而唯一会用它们的
/// `apply_effectiveness_actions` 全仓没有一个调用者，于是一个有效性已经退化的技能
/// 照旧被选中。注册表在缺失时不建这条循环——没有技能面就没有任何东西可动，
/// 说一次比开一条空转的循环好。
///
/// `refines` 说明本进程是不是那个唯一写者：不在时这条环照跑，只是不落 `Refine`
/// ——那一支要调 LLM 再写技能配置，多进程各来一次就是同一条技能的两份答案。
fn spawn_skill_effectiveness_loop(
    engine: Arc<crate::ReflectionEngine>,
    registry: Option<Arc<tokio::sync::RwLock<cog_core::SkillRegistry>>>,
    period: std::time::Duration,
    refines: bool,
) {
    let Some(registry) = registry else {
        info!("no shared skill registry published; skill effectiveness actions disabled");
        return;
    };
    // 「已启用」这句话打在**注册表检查之后**，不是调用点上。打在调用点上的话，
    // 注册表缺席那次会先印一行「enabled」、再在下面一条早退里一个循环都不 spawn
    // 就返回——于是「日志有、循环注册表里没有」这一组读数会被读成「改动没生效」，
    // 而真因是这个进程没发布那张注册表，它自己的原话就在上面那行。宣告「启用」
    // 的位置必须与真的启用在同一个分支里，否则那句宣告只证明代码走到了那里。
    info!(
        period_secs = period.as_secs(),
        refines, "skill effectiveness loop enabled"
    );
    drop(cog_core::loop_health::spawn_unstoppable(
        SKILL_EFFECTIVENESS_LOOP,
        cog_core::loop_health::Cadence::Periodic(period),
        // 每轮重建，所以循环体要用到的都先克隆出来。
        move |beat| {
            let engine = engine.clone();
            let registry = registry.clone();
            let refines = refines;
            async move {
                let mut interval = tokio::time::interval(period);
                loop {
                    beat.beat();
                    interval.tick().await;
                    if let Err(e) = engine
                        .apply_effectiveness_actions(registry.clone(), refines)
                        .await
                    {
                        warn!(error = %e, "applying skill effectiveness actions failed");
                    }
                }
            }
        },
    ));
}

/// 一条探针在队列里的档位。
///
/// 取负数是刻意的：这个平台上有两档已经用掉了 0 与 1——变更派发器的地板是 0，
/// `Task::new` 的默认是 1——而探针要比**这两档都低**。用一个负数表达「比所有
/// 落地的活儿都低」，就不会在下一档工作下沉到 0 时再次与探针打平。
// cap: fixed — 比派发变更（0）与默认工作（1）都低一档：探针只在没有别的活儿时跑
// keep: 删掉后探针与默认工作同档，有别的活儿时也抢着跑；由「只在没有别的活儿时跑」兜住
pub const PROBE_PRIORITY: i32 = -1;

/// 一条探针怎么变成任务图里的一行。
///
/// 抽成纯函数是为了让它能被单独量：这里的字段名拼错了不会让那条环停下来，
/// 只会让执行侧读到一个空的 `goal`——一条跑起来、什么也没问的探针，与一条
/// 真的在探的探针在日志面上同形。返回的 goal 单独给出来，是因为提交那一跳要
/// 它当目标文本，而它是任务的同一个字段，不该有两份。
pub fn discovery_probe_task(probe: &crate::types::DiscoveryTask) -> (String, cog_core::Task) {
    let goal = probe.hypothesis.clone();
    let mut task = cog_core::Task::new(
        probe.id.clone(),
        cog_core::TaskType::Custom("capability_discovery".into()),
        serde_json::json!({
            "goal": goal,
            (cog_core::INPUT_TASK_KIND): "capability_discovery",
            // 这道探针是**哪一个组合**的一次尝试，按生成器过滤用的那个串写出来。
            // 它随工作一起走，因为下游只有这一条路能知道：从 `tools` 反推只复现得出
            // 配对那一种语法（`tool:a+b`），另外三种（参数 / 迁移 / 边界）反推不出来，
            // 于是「这条探针的结局」就再也接不回它该退场的那一格。
            "explored_key": probe.explored_key,
            "strategy": probe.strategy,
            "tools": probe.tools,
            "prompt_variants": probe.prompt_variants,
            "evaluation_criteria": probe.evaluation_criteria,
        }),
    );
    // 派发器只开工「说了怎样算完」的行，而 `Task::new` 写的是空判据。少了这一句，
    // 这条探针停在 `Pending` 上，而发现这一环的结局要靠「交出去之后收回判词」才成立
    // ——一条永远不开工的探针，在账上与「这一轮什么都没生成」是同一格。
    task.add_how_it_ends(discovery_probe_acceptance(probe));
    // 探针排在**所有**别的活儿之后：比 `Task::new` 的默认 1 低，也比变更派发器的
    // 地板 0 低（`crates/cog-orchestrator/src/change_ledger.rs` 的
    // `DISPATCH_TASK_PRIORITY`）。
    //
    // 原先这里写 0，理由写的是「普通工作取 Task::new 的默认 1，所以 0 比它低一档」。
    // 那个前提在派发器把自己的地板定成 0 之后就不成立了：探针与真正会落地进树的变更
    // 同权重排队，而这一部署每个执行进程只有一份许可（`claimConcurrency`），于是谁
    // 先占住槽谁就赢。2026-11-05 实测：21:01–22:26 的 85 分钟里执行槽只跑探针（每
    // 条 2–5 分钟、首尾相接），同一时间图里有 1985 条变更在等，当天变更只跑完 45
    // 条。探针的产出是「这个组合能不能用」，不是一次落地；让它与落地同权重，等于
    // 用一个不会落地的活儿去和会落地的活儿抢同一份预算。
    //
    // 只在排队时读（`ready.sort_by_key(-priority)`），不限制探针能不能跑：队列里
    // 没有别的活儿时它照样跑，所以发现这一环不会僵住。
    task.priority = PROBE_PRIORITY;
    (goal, task)
}

/// 一条探针怎样算完：跑出结局，且这条结局能被 `evaluate_discovery_result` 判成
/// validate / reject / inconclusive 之一。
///
/// 判据从探针自己的 `evaluation_criteria` 来，不另写一句通用的话：那句通用的话对每
/// 一条探针都成立，账上却答不出这一条在验证哪件事。判据为空时说的是「带回一条可判的
/// 结局」——空判据本身是一种合法的探针形状（只问「这个组合能不能用」），不是缺一项。
pub fn discovery_probe_acceptance(probe: &crate::types::DiscoveryTask) -> String {
    if probe.evaluation_criteria.is_empty() {
        format!(
            "探针 `{}` 跑完并带回一条可判的结局：这个组合被证实或被证伪，而不是停在无判词",
            probe.explored_key
        )
    } else {
        format!(
            "探针 `{}` 按它自己的判据跑完：{}",
            probe.explored_key,
            probe.evaluation_criteria.join("；")
        )
    }
}

/// 一轮发现：生成、逐条提交、**按受理**退场。返回这一轮的账（`DiscoveryRound`），
/// 其中交出去的那几条带着 id 出去——结局要等编排器跑完，下一拍才收得回来。
///
/// 抽成函数不是为了复用，是为了让这一格的判据**能被打断地量到**：拿一次受理与一次
/// 拒绝喂进来，看被拒的那条组合下一轮还在不在池子里。此前它只由源码形状守（窗口夹在
/// `match …` 与汇总日志之间，断言 `Ok` 臂 < 退场调用 < `Err` 臂），而那扇门**锚在这段
/// 代码自己的文本上**：抽成函数之后提交点换了名字，它当场 panic——绿树上的红。形状能
/// 拦住的坏法取决于「字面量顺序」与「行为」的巧合，它拦不住的坏法也就无从测起。
/// 这一轮拿到的三样东西：拿什么去生成、宽多少、上一批还欠着几条。
///
/// 捆成一个结构不是为了少写字，是因为这三样**必须一起读**：宽度由工具面定，
/// 而「要不要生成」由宽度与欠账一起定。分成三个参数时，谁在调用点上少传一个
/// （比如把欠账写成 0）编译器不说话，而那一支的表现是「池子满了照样再交一批」
/// ——正是这三样捆在一起要拦的那件事。
#[derive(Debug, Clone, Copy)]
pub(crate) struct DiscoveryRoundInputs<'a> {
    pub tool_names: &'a [String],
    pub skill_ids: &'a [String],
    /// 这一轮最多交出去几条：工具面自身的大小。
    pub max_tasks: usize,
    /// 上一批交出去、判词还没回来的探针条数。
    pub waiting: usize,
}

async fn run_discovery_round<F, Fut>(
    engine: &crate::DiscoveryEngine,
    submit: F,
    inputs: DiscoveryRoundInputs<'_>,
    beat: &cog_core::loop_health::Beat,
    deadline: std::time::Instant,
) -> DiscoveryRound
where
    F: Fn(String, cog_core::Task) -> Fut + Send,
    Fut: std::future::Future<Output = cog_core::SFResult<Vec<String>>> + Send,
{
    let DiscoveryRoundInputs {
        tool_names,
        skill_ids,
        max_tasks,
        waiting,
    } = inputs;
    // 上一批探针还有一轮那么宽没收回判词时，这一轮一条也不再生成。
    //
    // 门槛不是另钉一个数，而是这一轮本来会交出去的宽度（`max_tasks`）：等于说，
    // 只有等着的探针比这一拍能交的还少，才值得再交一批。判据落在「池子有没有被
    // 消化」上，不落在「生成了几条」上，因为后者恒为正——生成器每轮都肯生成，
    // 而消化速度由执行槽决定。2026-11-05 一天交出去 1902 条、收回判词 131 条，
    // 剩下的 1766 条在池子里排队，那一小时八成花费都在这批交出去就没下文的探针
    // 身上。
    //
    // 不会僵住：`pending` 里每条都有 `outcome_deadline`，到期由
    // `settle_discovery_outcomes` 记成 `expired` 并移出册子（那里 `kept` 只收
    // 还在路上且没过期的），所以等着的条数只会减不会只增。
    if waiting >= max_tasks {
        return DiscoveryRound {
            generated: 0,
            submitted: 0,
            refused: 0,
            deferred: 0,
            held_back: waiting,
            handed_over: Vec::new(),
        };
    }

    let tasks = engine
        .generate_tasks(tool_names, skill_ids, max_tasks)
        .await;
    let generated = tasks.len();
    let mut submitted = 0usize;
    let mut refused = 0usize;
    let mut deferred = 0usize;
    let mut handed_over: Vec<(String, crate::types::DiscoveryTask, u64)> = Vec::new();

    let mut remaining = tasks.into_iter();
    while let Some(probe) = remaining.next() {
        // 过了这一轮的墙就不再开始新的交接，剩下的原样留给下一轮：没交出去的组合
        // 不该因为「这一拍没时间」而退场，见 `discovery_round_wall`。
        if std::time::Instant::now() >= deadline {
            deferred += 1 + remaining.count();
            break;
        }
        let (goal, task) = discovery_probe_task(&probe);
        // 交出去之前把这条任务**自己声明的执行契约**取下来：它决定这条探针多久
        // 没结局就该作废，见 `outcome_deadline`。取在这里是因为 `task` 下面那一步
        // 就交给编排器了，交出去之后这一侧再也读不到它。
        let declared_secs = task.declared_duration_seconds;
        // 返回值不当成败判：它只说这一趟往图里加了几行（已经在图里的幂等提交不算数），
        // 离「这条探针跑成了没有」还隔着一整条回路。那一段要先把 `TaskType::Custom`
        // 的结局在哪个面可读量出来，在那之前把 Ok 读成成功就是拿「提交成功」冒充
        // 「任务成功」。所以这里只看 Err。
        match submit(goal, task).await {
            Ok(ids) => {
                // 组合在**受理**之后才退场，不在生成时。被拒的那条留在池子里、下一轮
                // 原样再来：拒一次不是试过一次，在生成时就退掉等于拿一次拒把组合
                // 花掉——第一轮即可清空池子，此后每轮都读到「没有新组合」，与
                // 「搜索空间已穷尽」同形。
                engine.mark_explored(&probe).await;
                submitted += 1;
                // 受理和跑完是两件事，所以受理的这一刻要把「欠着一条结局」记下来。
                // 空列表（幂等提交，那件事已经在图里）不记：它的结局归**早先交出
                // 它的那一拍**管，这里再记一行就是同一件事记两遍。
                if let Some(id) = ids.first() {
                    handed_over.push((id.clone(), probe, declared_secs));
                }
            }
            Err(e) => {
                refused += 1;
                warn!(
                    task_id = %probe.id,
                    error = %e,
                    "discovery probe refused by the orchestrator"
                );
            }
        }
        // 每交完一条就心跳一次。这条环两拍之间隔着的是一**条**探针的往返，不是一整
        // 轮：声明在 `Cadence::PeriodicWithWork` 上的工期界量的正是这个间隔，而一条
        // 探针最多跑多久由它自己的执行契约说了算（`discovery_round_wall`）。少了这一
        // 心跳，界就只能按整轮的时长申报，而整轮取决于工具面有多大。
        beat.beat();
    }

    DiscoveryRound {
        generated,
        submitted,
        refused,
        deferred,
        held_back: 0,
        handed_over,
    }
}

/// 一轮交出去之后的账：生成／受理／被拒，加上这一轮交出去、**结局还没回来**的探针。
///
/// 把「交出去的每一条」从这一层带出去，是因为收回结局的那一拍在别处：
/// 结局要等编排器把任务跑完，而这一轮不等它（见 `settle_discovery_outcomes`）。
#[derive(Debug, Default)]
pub(crate) struct DiscoveryRound {
    pub generated: usize,
    pub submitted: usize,
    pub refused: usize,
    /// 这一轮的墙到了还没轮到的条数：它们没退场，下一轮会原样再生成。
    pub deferred: usize,
    /// 本拍一条也没生成的理由：上几批交出去的探针还有这么多条没收回判词。
    /// 非零时 `generated` 必然是 0，而两者必须分开印——「没有人想出新组合」
    /// 与「新组合有，但上一批还没走完」是相反的两件事，后者的下一步是等，前者
    /// 的下一步是别等了。
    pub held_back: usize,
    /// 每条是（编排器给的任务 id，探针本体，这条任务声明的执行契约秒数）。
    pub handed_over: Vec<(String, crate::types::DiscoveryTask, u64)>,
}

/// 一条已经交出去、结局还没收回来的探针。
struct PendingProbe {
    task_id: String,
    probe: crate::types::DiscoveryTask,
    /// 过了这一刻还没结束，这条探针就从册子上作废（记成 `expired`）。
    deadline: std::time::Instant,
}

/// 一条探针的结局最晚什么时候该回来。
///
/// 由**那条任务行上带的那个数**导出，不钉一个数：`Task::new` 给每条任务写一个
/// `declared_duration_seconds`，这条册子拿它当「按经验这条探针也该有结局了」的尺度。
///
/// 它**不再是一条会被兑现的界**：执行侧不按时钟回收任何一条正在跑的尝试，也不按
/// 静默窗口判停。所以这里的越界只说明「按经验该回来了」，
/// 不说明「不会有结果了」——册子的判词必须写成这一种，写成前者就是拿一个已经
/// 没有执行者的界去宣布事实。
///
/// 那个数之外再加 `OUTCOME_QUEUE_MARGIN_ROUNDS` 轮，因为那个数只覆盖**开跑之后**：
/// 探针还要在 ready 队列里等一个执行槽，而那段没有任何声明。余量按这条环自己的
/// 节拍算是就地可读的（一轮的时长就是 `period`），比钉一个秒数更经得起节拍调整。
///
/// 这个边界怎么重新量：轮次那一行里 `still_open` 长期非零而任务其实早就结束了 ⇒
/// 余量偏小；`expired` 有值而任务随后仍跑出结果 ⇒ 同一个方向。两者恒为 0 而
/// `row_missing` 有值 ⇒ 这块册子根本收不到东西，别再抬。
fn outcome_deadline(declared_secs: u64, period: std::time::Duration) -> std::time::Instant {
    std::time::Instant::now()
        + std::time::Duration::from_secs(declared_secs)
        + period * OUTCOME_QUEUE_MARGIN_ROUNDS
}

/// The same window as [`outcome_deadline`], measured from the row's creation
/// time for rows recovered after a restart or from an earlier process.
fn discovery_probe_window(declared_secs: u64, period: std::time::Duration) -> std::time::Duration {
    std::time::Duration::from_secs(declared_secs) + period * OUTCOME_QUEUE_MARGIN_ROUNDS
}

fn discovery_probe_is_stale(
    created_at: chrono::DateTime<chrono::Utc>,
    declared_secs: u64,
    period: std::time::Duration,
    now: chrono::DateTime<chrono::Utc>,
) -> bool {
    match now.signed_duration_since(created_at).to_std() {
        Ok(age) => age > discovery_probe_window(declared_secs, period),
        Err(_) => false,
    }
}

/// Move one expired probe row to its terminal state: it is no longer owed an
/// outcome, so it must not stay Pending/Scheduled in every queue reading.
fn mark_discovery_probe_expired(task: &mut cog_core::Task) -> bool {
    if !matches!(
        task.status,
        cog_core::TaskStatus::Pending | cog_core::TaskStatus::Scheduled
    ) {
        return false;
    }
    task.status = cog_core::TaskStatus::Cancelled;
    task.gap =
        "探针超过声明执行契约与排队余量仍无结局，过期退场；需要的组合由发现环重新生成".to_string();
    true
}

/// On the first real round after start, retire pending/scheduled probes left
/// by a previous process. They are not on this process's in-memory books, so
/// without this sweep an expired probe stays Pending forever.
async fn retire_orphaned_discovery_probes(
    orchestrator: &Arc<dyn cog_core::OrchestratorControl>,
    period: std::time::Duration,
    now: chrono::DateTime<chrono::Utc>,
) -> usize {
    let tasks = match orchestrator.get_all_tasks_checked().await {
        Ok(tasks) => tasks,
        Err(e) => {
            warn!(
                error = %e,
                "orphaned discovery probes could not be read; none were retired this round"
            );
            return 0;
        }
    };
    let mut retired = 0usize;
    for mut task in tasks {
        if task.task_type.kind_key() != "capability_discovery" {
            continue;
        }
        if !matches!(
            task.status,
            cog_core::TaskStatus::Pending | cog_core::TaskStatus::Scheduled
        ) {
            continue;
        }
        if !discovery_probe_is_stale(task.created_at, task.declared_duration_seconds, period, now) {
            continue;
        }
        let task_id = task.id.clone();
        mark_discovery_probe_expired(&mut task);
        match orchestrator.replace_task(task).await {
            Ok(()) => retired += 1,
            Err(e) => warn!(
                task_id = %task_id,
                error = %e,
                "expired orphaned discovery probe could not be retired"
            ),
        }
    }
    if retired > 0 {
        info!(
            retired,
            "expired orphaned discovery probes retired on startup"
        );
    }
    retired
}

/// 执行契约之外多等几轮。见 `outcome_deadline`：它是一段**没有声明**的排队时间
/// 的覆盖位，所以是一个标了来源的数，而不是一条实测出来的界。
// cap: fixed — 是 outcome_deadline 那段没有声明的排队时间的覆盖位，所以标来源而不是实测
// keep: 删掉后回到「是 outcome_deadline 那段没有声明的排队时间的覆盖位，所以标来源而不是实测」所描述的情形；由这条约定兜住
const OUTCOME_QUEUE_MARGIN_ROUNDS: u32 = 3;

/// 一条探针的执行契约（秒）：`Task::new` 给每一条任务写的 `declared_duration_seconds`。
///
/// 这里写一份是为了让**一轮的工期**有一个可读的来源——一轮把几条探针依次交给编排器，
/// 每一次交接等的是同一条流水线，那条流水线对「最多跑多久」的声明就是它。真值仍在
/// `Task::new` 里：`discovery_probe_declares_the_contract_its_round_is_sized_from`
/// 那条测试盯着两处一致，那边改了而这里没跟，它会红。
// cap: fixed — 直接读 `Task::new` 写进去的那个名字，两处不再是两个数
// keep: 删掉这个界：直接读 `Task::new` 写进去的那个名字，两处不再是两个数
// not-a-bound: 直接读 `Task::new` 写进去的那个名字，两处不再是两个数
const DISCOVERY_PROBE_CONTRACT_SECS: u64 = cog_core::types::task::DEFAULT_DECLARED_DURATION_SECS;

/// 一轮最多能把多久花在「开始新的交接」上。
///
/// 与 `outcome_deadline` 用的是同一个窗口：一次交接等的是同一条流水线，于是「这条
/// 探针多久没结局该作废」与「一轮最多交多久」量的是同一段时间。过了这条线，这一轮
/// 不再开始新的交接，剩下的探针**原样留到下一轮**（不 `mark_explored`）。
///
/// 为什么要有这条线：轮不是总账，是这一拍愿意等的那一段。一轮按工具面大小生成
/// `tool_names.len()` 条，池不可用时每条要等一整条协作流水线才拿到 429；串行跑完
/// 这样一轮是几个钟头，而这期间下一拍要收的结局一个也收不回来。更直接的代价在
/// 告警面：这条环要是按「健康的一轮能跑多久」申报工期，墙就被拉到数小时，`background_
/// loop_stalled` 从此对这条环失去意义；不申报，则「健康但慢」与「停摆」同形——
/// 2026-11-03 那次 `tick_age 690 > 6×60` 的红就是这个形状。
fn discovery_round_wall(period: std::time::Duration) -> std::time::Duration {
    std::time::Duration::from_secs(DISCOVERY_PROBE_CONTRACT_SECS)
        + period * OUTCOME_QUEUE_MARGIN_ROUNDS
}

/// 把已经交出去的探针的结局收回来：每条只读一次，**不等它跑完**。
///
/// 每轮每条探针读一次 `get_task`，读完立刻判：结局面里带着判词就交给引擎记账，
/// 没带判词就记「未测」，还没结束就留在册上等下一轮。不在任何一条上 await 到
/// 结束——探针走的是普通任务路径，一条要跑几分钟到几十分钟，等它就把整条环停在
/// 那一条上（同文件那条「认领消息不能串行处理」的理由）。
///
/// 结局是什么由引擎判，这里不自己解释载荷：判断的入口只有
/// `ReflectionEngine::evaluate_discovery_result` 一处，第二处读法就是第二份语法。
async fn settle_discovery_outcomes<G, FutG, R, FutR>(
    engine: &crate::ReflectionEngine,
    pending: &mut Vec<PendingProbe>,
    readings: &DiscoveryOutcomeReadings,
    fetch: G,
    retire: R,
) -> OutcomeTally
where
    G: Fn(String) -> FutG,
    FutG: std::future::Future<Output = cog_core::SFResult<Option<cog_core::Task>>>,
    R: Fn(cog_core::Task) -> FutR,
    FutR: std::future::Future<Output = cog_core::SFResult<()>>,
{
    let mut tally = OutcomeTally::default();
    let mut kept: Vec<PendingProbe> = Vec::with_capacity(pending.len());
    for entry in pending.drain(..) {
        // 读不到不是「这一条没带判词回来」，也不是「这一行不在」：这一条留在在途，
        // 把读失败说出来——计数落在 row_missing 上会让一次库抖动看起来像探针丢了（CC26）。
        let row = match fetch(entry.task_id.clone()).await {
            Ok(row) => row,
            Err(e) => {
                let task_id = entry.task_id.clone();
                tally.still_open += 1;
                kept.push(entry);
                warn!(
                    task_id = %task_id,
                    error = %e,
                    "discovery probe outcome could not be read; it stays on the books"
                );
                continue;
            }
        };
        match row.as_ref().map(|t| t.status) {
            None => tally.row_missing += 1,
            Some(cog_core::TaskStatus::Completed) => {
                let payload = row.as_ref().and_then(|t| t.result.as_ref());
                match engine
                    .evaluate_discovery_result(&entry.probe, payload)
                    .await
                {
                    Ok(crate::types::DiscoveryStatus::Validated) => tally.validated += 1,
                    Ok(crate::types::DiscoveryStatus::Rejected) => tally.rejected += 1,
                    Ok(crate::types::DiscoveryStatus::Inconclusive) => tally.inconclusive += 1,
                    Ok(crate::types::DiscoveryStatus::Unmeasured) => tally.unanswered += 1,
                    // 判词这一路写不出这两个非终态。真出现了说明上面那张表被改过，
                    // 这里不吞掉它，也不把它记成上面任何一格。
                    Ok(other) => debug!(
                        task_id = %entry.task_id,
                        status = ?other,
                        "discovery probe came back with a status this reading does not expect"
                    ),
                    Err(e) => {
                        tally.not_recorded += 1;
                        warn!(
                            task_id = %entry.task_id,
                            error = %e,
                            "discovery verdict read but not recorded"
                        );
                    }
                }
            }
            Some(cog_core::TaskStatus::Failed) | Some(cog_core::TaskStatus::Cancelled) => {
                tally.run_ended_without_result += 1;
            }
            // 还在路上（Pending / Scheduled / Running）：到期就把还没开跑的
            // 行落到终态并移出在途，否则留着。
            Some(_) => {
                if std::time::Instant::now() >= entry.deadline {
                    tally.expired += 1;
                    if let Some(mut task) = row {
                        if mark_discovery_probe_expired(&mut task) {
                            let task_id = task.id.clone();
                            if let Err(e) = retire(task).await {
                                warn!(
                                    task_id = %task_id,
                                    error = %e,
                                    "expired discovery probe could not be moved to its terminal state"
                                );
                            }
                        }
                    }
                } else {
                    tally.still_open += 1;
                    kept.push(entry);
                }
            }
        }
    }
    *pending = kept;
    // 写在这里而不是调用点上：调用点是一个**位置**，而位置判据看不见提前 return
    // 的控制流——这条函数只要多一支出路，那一支出路上的一拍就不会有人记账，而
    // 读数上它长得像「这一拍什么都没有」。记账绑在产出这一份 tally 的地方，
    // 产出与发布就没有第二次机会走散。
    readings.record(&tally);
    tally
}

/// 这条环缺的是哪几样输入——**逐样点名，缺几样印几行**。
///
/// 抽成纯函数是为了让「每种缺法各说各的」能被单独量：合成一句（旧形状是
/// `(no tool registry, no orchestrator or no discovery engine)`）在**数字上**是
/// 对的——三样里至少缺一样——却把读的人送去核两样没坏的东西，而真正要改的那一样
/// 往往一个字没提。判据就取在这一点上：每一样自己的话里只许出现自己（反例对照写
/// 在同文件的单测里，谁把它合成一句，那一格当场红）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiscoveryInput {
    ToolRegistry,
    Orchestrator,
    DiscoveryEngine,
}

impl DiscoveryInput {
    fn name(&self) -> &'static str {
        match self {
            Self::ToolRegistry => "tool_registry",
            Self::Orchestrator => "orchestrator",
            Self::DiscoveryEngine => "discovery_engine",
        }
    }

    /// 这一样缺了**意味着什么、要动哪一段**——不是「它不在」的同义反复。
    fn why(&self) -> &'static str {
        match self {
            Self::ToolRegistry => {
                "no tool registry was published before this plugin's start; the loop \
                 enumerates tool names to pair them, so with none there is no probe to \
                 generate (a wiring gap: some other plugin publishes it in its init)"
            }
            Self::Orchestrator => {
                "no orchestrator control was published; a probe would have nowhere to be \
                 submitted (a wiring gap, not a defect in this loop)"
            }
            Self::DiscoveryEngine => {
                "this process's reflection engine carries no discovery engine; the \
                 in-memory construction sets `discovery: None`, and that construction is \
                 chosen whenever the memory backend or the LLM provider is absent — so \
                 this one is fixed by the engine's construction, not by wiring"
            }
        }
    }
}

fn discovery_loop_missing_inputs(
    has_tool_registry: bool,
    has_orchestrator: bool,
    has_discovery_engine: bool,
) -> Vec<DiscoveryInput> {
    let mut missing = Vec::new();
    if !has_tool_registry {
        missing.push(DiscoveryInput::ToolRegistry);
    }
    if !has_orchestrator {
        missing.push(DiscoveryInput::Orchestrator);
    }
    if !has_discovery_engine {
        missing.push(DiscoveryInput::DiscoveryEngine);
    }
    missing
}

/// 挂上「把还没试过的工具配对拿去试」的那条循环。
///
/// 引擎早就造好了（自进化档里 `ReflectionEngine::discovery` 是
/// `Some(DiscoveryEngine::new(..))`），`generate_tasks` 也早就写完，可全仓
/// **没有一个调用者**：没有工具名喂进去，它一条也生不出来。而工具名的唯一列举面
/// 此前只挂在 cog-agent 的**具体类型**上（`tools.rs` 的 `names()`），契约 trait
/// 只有 `register`——于是这一侧连「现在有哪些工具」都读不到，两个 crate 隔着一条
/// 边界各看不见对方。契约补上 `names()` 之后，这条环才有东西可喂。
///
/// 三道门，各自挡的是一件会重复做的事：
///
/// - **属主**：每条探针都在任务图里落一行、都要过池子，两份部署各跑一遍就是同一条
///   组合问两遍；而且 `DiscoveryEngine` 的「已试过」集合是**进程内内存、没有回读
///   路径**，跑在别的进程里读到的永远是空集合。所以至多一个进程挂它——由
///   `SELF_DISCOVERY_ROLE` 这个**角色**保证（`cog_core::RoleHold` ＋ 每轮
///   `may_act()`），不是由配置判断保证。**这一格 2026-10-16 之前读的是
///   `self_evolution.executor_enabled`**，那是「谁执行变更」的尺子（提交权），
///   与「谁手里有发现引擎」是两件事——实测它们落在两个不同的进程上（见下）。
/// - **供给面**：工具注册表由别的插件的 init 发布，编排器句柄也只能在 `start`
///   跨插件消费。三样缺一样就一条也交不出去，此时**不挂**这条环、也不去争角色——
///   并且把「enabled」那句话打在这道门**里面**：打在调用点上的宣告只证明代码走到了
///   那里，而「日志有、循环注册表里没有」这一组读数会被读成「改动没生效」。
/// - **池闸**：探针要过 LLM。池被闸住的那一轮连生成都不做——生成出来也不该交出去，
///   交出去的每一条都会在图里留下一行注定失败的任务，与「真的有探针在跑」在账面上
///   同形（现网池自报 2026-10-18T16:00Z 才可能回来）。
///
/// **供给面那道门拒的时候，必须点名缺的是哪一样。** 2026-10-16 现网实测（保留期内
/// 3 次重启，两句话在时间上成对）：**持这条环的进程与「引擎是 in-memory 造的」是同
/// 一个进程**——`ReflectionEngine initialized in in-memory mode` 之后 1 秒就是这句
/// `loop not armed`（09:55:15 → 09:55:16，另两次同形）；而 `production mode` 那句后面
/// 跟着的是 `not the self-discovery owner`（09:52:34 → 09:52:35，1 秒）。也就是说：
/// 有真引擎的进程因那条配置门不持这条环，持这条环的进程用的是 in-memory 构造、而这
/// 一种构造根本不建发现引擎，于是三样输入里缺的永远是**发现引擎**那一格，且缺法是
/// **构造**而非接线（同一个进程里 `AgentPlugin tool registry published` 与
/// `OrchestratorPlugin DAG executor control published` 都发布过、时间戳都在这句之前）。
/// 旧的那一句把三样一起念出来，读的人会去核两样**没坏**的东西，而且那两样**在这个
/// 进程里不可能坏**。
///
/// **换掉配置门之后，行为会第一次真的变化**：app 侧（production 引擎、三样俱全）
/// 从「不归我」变成会去争角色、争到就挂起来，而现网池要到 2026-10-18T16:00Z 才可能
/// 回来 ⇒ 它的每一轮都会被池闸扣住。所以池闸那句必须是**可读的**（级别与同族的
/// `cog-github` 对齐，并带上角色与连续被扣住的轮数）：症状从「安静地没挂上」翻成
/// 「安静地挂上了又被扣住」，**两者读数同形**。
// 八个参数是八样互不相同的接线（三样供给、仲裁者、停机信号、周期、池闸），
// 没有哪两个能自然合成一个类型；同 crate 的 `ReflectionEngine::new_self_evolution`
// 是同一个形状、同样的处置。
#[allow(clippy::too_many_arguments)]
fn spawn_discovery_loop(
    engine: Arc<crate::ReflectionEngine>,
    tool_registry: Option<Arc<dyn cog_core::ToolRegistry>>,
    skill_registry: Option<Arc<tokio::sync::RwLock<cog_core::SkillRegistry>>>,
    orchestrator: Option<Arc<dyn cog_core::OrchestratorControl>>,
    role_broker: Option<Arc<dyn cog_core::OwnerLeaseBroker>>,
    events: Option<Arc<dyn cog_core::EventStore>>,
    shutdown: cog_core::ShutdownSignal,
    period: std::time::Duration,
    pool_gate: Arc<PoolGate>,
    readings: Arc<DiscoveryOutcomeReadings>,
    pacing: Option<Arc<cog_core::pacing::PacingReadings>>,
) {
    // 三样在不在**先问一遍**再解构：`let … else` 的初始化式会把两个 Option 移进那个
    // 元组，else 那一支里就再也问不出它们了（这一句不是风格，是借用检查器的要求）。
    let inputs_present = (
        tool_registry.is_some(),
        orchestrator.is_some(),
        engine.discovery.is_some(),
    );
    let (Some(tool_registry), Some(orchestrator), Some(discovery)) =
        (tool_registry, orchestrator, engine.discovery.clone())
    else {
        // 缺几样印几行、每行只说自己那一样（判据在 `DiscoveryInput::why` 上）。
        for input in
            discovery_loop_missing_inputs(inputs_present.0, inputs_present.1, inputs_present.2)
        {
            warn!(
                missing = input.name(),
                why = input.why(),
                "autonomous discovery loop not armed"
            );
        }
        return;
    };
    info!(
        period_secs = period.as_secs(),
        "autonomous discovery loop enabled"
    );
    // 节拍读数与登记行同名。地板是周期：发现跑的是同一批工具与技能，快于配置
    // 的节拍只会多花 token，没有理由。
    let pacer = pacing.map(|pacing| pacing.pacer(DISCOVERY_POLL_PACING, period, period, 1.0));
    // 部署有没有发布仲裁者——**与「角色持有」必须同一句印**：`may_act()` 在
    // `lease: None` 时早退返回真，既不调 `try_hold()` 也不在 beat 上记任何东西
    // （`cog-core/src/contract/owner_lease.rs:201-204`），于是「没仲裁者」与
    // 「我持有」在读数上同形。只印后者会让这个进程多一个安静的正常值。
    let broker_present = role_broker.is_some();
    // 这条环的一拍里包着一件它不控制时长的事：把探针交给编排器，等它走完一整条协作
    // 流水线。`Cadence::Periodic` 只声明「多久醒一次」，于是每一轮健康但慢的拍都会
    // 老过「六倍周期」那条墙——2026-11-03 实测 `tick_age 690 > 6×60`，池耗尽时每条
    // 探针要等 ~90s 才拿到 429，这一轮串行跑完就是把「在干活」读成「停摆」。
    //
    // 工期界从探针自己的执行契约导出（`discovery_round_wall`），而且轮内每交完一条
    // 就心跳一次：界要盖住的是**两条心跳之间**那一段，也就是一条探针的往返，不是
    // 一整轮。整轮另有自己的墙（同一个数），到了就停手、把剩下的留给下一拍。
    drop(cog_core::loop_health::spawn_unstoppable(
        DISCOVERY_LOOP,
        cog_core::loop_health::Cadence::PeriodicWithWork {
            period,
            work: discovery_round_wall(period),
        },
        // 每轮重建，所以循环体要用到的都先克隆出来。
        move |beat| {
            let tool_registry = tool_registry.clone();
            let skill_registry = skill_registry.clone();
            let orchestrator = orchestrator.clone();
            let events = events.clone();
            let discovery = discovery.clone();
            // 收结局那一拍要的是**引擎**而不是 `DiscoveryEngine`：判词怎么读只有一处
            // （`ReflectionEngine::evaluate_discovery_result`），这一侧不自己再读一遍
            // 载荷。
            let outcome_engine = engine.clone();
            let pool_gate = pool_gate.clone();
            let readings = readings.clone();
            let role_broker = role_broker.clone();
            let shutdown = shutdown.clone();
            let role_beat = beat.clone();
            let pacer = pacer.clone();
            async move {
                // 角色不是一个「领了就一直攥在手里」的东西：**池闸关着的那几轮要松手**。
                //
                // 池不可用，正是带外写者（宿主侧 claude code）该顶上来的时候；而它顶上来
                // 靠的是**自己每轮来问**，读两个跨进程值——这个角色的租约**空着**，加上
                // `llm:pool:status` 报不可用。只要这条环在闸门关着时还继续续租，第一格就
                // 永远是「有人持着」：带外再怎么每轮来问都拿不到，而它拿不到就没人做这段
                // 工作——这正是「池不可用时角色归带内」这条要求的反面。
                //
                // 松手＝丢掉 `RoleHold`（它的续期任务随 `Drop` 中止），**不再续租就是放弃**，
                // 租约到期后角色就是空的。不显式删那一行：删行会让「刚放弃」与「从来没人
                // 要过」在租约面上同形，而**到期**是这件事唯一自带时刻的证据。池一恢复，
                // 下一轮 `RoleHold::start` 就把空着的角色领回来。
                let mut held: Option<cog_core::RoleHold> = None;
                // 下一拍等多久。首拍不等：一轮发现本该在启动后立刻发生。
                let mut wait = std::time::Duration::ZERO;
                // 交出去、结局还没回来的探针。**跨轮**留着，所以声明在 `loop` 外面：
                // 受理与跑完之间隔着编排器那一整条路，同一拍里收不回来。
                let mut pending: Vec<PendingProbe> = Vec::new();
                let mut orphans_swept = false;
                // 连续被扣住的轮数，这一支**唯一**的时长读数：池闸关着是正常态，
                // 而「刚关上」与「关了 6 小时」在这一句里长得一模一样。
                let mut held_rounds: u64 = 0;
                loop {
                    beat.beat();
                    tokio::select! {
                        biased;
                        _ = shutdown.wait() => break,
                        // select-sleep: pace — 一拍一次：那一支取消的是等待本身（读或 tick，重来即可），不是一段做了一半的活
                        _ = tokio::time::sleep(wait) => {}
                    }
                    let started = std::time::Instant::now();
                    'round: {
                        // 闸住的那一轮不生成也不提交：省下的是必然失败的任务行，
                        // 不是「这一轮没事发生」。松手也在这里——见上。
                        if pool_gate.llm_paused() {
                            if held.take().is_some() {
                                info!(
                                    role = SELF_DISCOVERY_ROLE,
                                    broker = broker_present,
                                    "discovery role released: the LLM pool gate is closed, so the \
                                 out-of-band writer can take it"
                                );
                            }
                            // 这一轮不是持有者。**必须显式写回**：`may_act()` 这一轮不再问，
                            // `cogneva_loop_owner_held` 会上一次写的 1 一直留着，那条 gauge
                            // 于是会一直说「我持着」，直到池恢复——而池恢复可能在几小时之后。
                            //
                            // 写的是 `Yielded` 而不是 `Elsewhere`：这条环不是**输了**这个角色
                            // （没有别人持着它，也没有人告诉过它是别人的），是**自己站开了**。
                            // 这个区别在告警面上是真金白银——`Yielded` 会把
                            // `cogneva_loop_role_declared` 写成 0，而「已声明但没人持」那条
                            // critical 规则要的是 1；塌成 `Elsewhere`（声明仍是 1、持有是 0）
                            // 会让池一关超过 15 分钟就报一条「这条环没人管了」，而那时恰恰是
                            // 它按设计把角色让出去的时候。
                            beat.note_ownership(cog_core::Ownership::Yielded);
                            held_rounds += 1;
                            info!(
                                role = SELF_DISCOVERY_ROLE,
                                broker = broker_present,
                                held_rounds,
                                period_secs = period.as_secs(),
                                "discovery round held off: the LLM pool gate is closed"
                            );
                            break 'round;
                        }

                        // 池开着：这一轮手里必须有角色。没有就现领一个（`RoleHold` 自带按契约
                        // 节拍续租的续期任务；租约那一刻空着的话，这一领当轮即成）。
                        // 克隆先落到局部变量，是为了让这次领角色的**实参表里不出现带括号的
                        // 表达式**——源码判据按第一个 `)` 截实参表，`.clone()` 会让它截在
                        // `role_broker.clone(` 上，于是「领的是不是这个角色」那一条恒假。
                        if held.is_none() {
                            let broker = role_broker.clone();
                            let beat_for_role = role_beat.clone();
                            held = Some(cog_core::RoleHold::start(
                                broker,
                                SELF_DISCOVERY_ROLE,
                                beat_for_role,
                                &shutdown,
                            ));
                        }
                        let hold = held.as_ref().expect("上一行刚保证这里有一个 RoleHold");

                        // 角色在别处：这一轮不动手。跳过的那一答 `may_act()` 已经记在
                        // beat 上（`cogneva_loop_owner_held` 一族），所以这句是给人看的
                        // 第二面而不是唯一读数面；级别与同族对齐（`cog-github` 那条环
                        // 同样的跳过是 `info!`）。
                        if !hold.may_act().await {
                            held_rounds += 1;
                            info!(
                            role = SELF_DISCOVERY_ROLE,
                            broker = broker_present,
                            held_rounds,
                            "discovery round skipped: another process holds the self-discovery role"
                        );
                            break 'round;
                        }

                        // 恢复后的**第一个真跑轮**把计数写回 0 并印一次：状态类读数必须由
                        // 结束那一轮写回，否则「连续被扣住到某轮为止」永远读不到尾——池一
                        // 恢复那句就不再出现，读者手上只剩最后一个非零值。
                        if held_rounds > 0 {
                            info!(
                                role = SELF_DISCOVERY_ROLE,
                                broker = broker_present,
                                held_rounds,
                                "discovery round resumed after being held off"
                            );
                            held_rounds = 0;
                        }

                        if !orphans_swept {
                            orphans_swept = true;
                            retire_orphaned_discovery_probes(
                                &orchestrator,
                                period,
                                chrono::Utc::now(),
                            )
                            .await;
                        }
                        // 先把已经交出去的探针的结局收回来。**在生成之前**：这一拍要不要再
                        // 生成看的是池子（受理那一刻已过滤），与结局无关；但两件事放在同一拍
                        // 的日志里，读数才在同一个窗口上。
                        let waiting_before = pending.len();
                        let outcomes = settle_discovery_outcomes(
                            &outcome_engine,
                            &mut pending,
                            &readings,
                            |id| {
                                let orchestrator = orchestrator.clone();
                                // 读失败留成错误：结算那边把它留在在途，而不是读成
                                // 「这一条没带判词回来」（CC26）。
                                async move { orchestrator.get_task_checked(&id).await }
                            },
                            |task| {
                                let orchestrator = orchestrator.clone();
                                async move { orchestrator.replace_task(task).await }
                            },
                        )
                        .await;
                        if waiting_before > 0 {
                            // 一处出口、一行读数、每个出口一个数：合并成「收了 N 条」会让
                            // 「全都读到了判词」与「全都没带判词回来」逐字同形，而后者正是
                            // 「这条环还没有判官」那条发现本身。
                            info!(
                                role = SELF_DISCOVERY_ROLE,
                                waited = waiting_before,
                                validated = outcomes.validated,
                                rejected = outcomes.rejected,
                                inconclusive = outcomes.inconclusive,
                                unanswered = outcomes.unanswered,
                                run_ended_without_result = outcomes.run_ended_without_result,
                                row_missing = outcomes.row_missing,
                                expired = outcomes.expired,
                                still_open = outcomes.still_open,
                                not_recorded = outcomes.not_recorded,
                                "discovery probe outcomes read back"
                            );
                        }

                        let tool_names = tool_registry.names();
                        // 一轮的宽度以工具面自身的大小为界，不钉一个数：工具面翻倍时
                        // 这一轮跟着放宽，而生成器自己按组合去重，试过的不再出现——
                        // 稳态下这一轮生成 0 条，循环的代价就不在生成上。
                        let max_tasks = tool_names.len().max(1);
                        let skill_ids: Vec<String> = match skill_registry.as_ref() {
                            Some(reg) => {
                                let guard = reg.read().await;
                                guard.get_all().iter().map(|s| s.id.clone()).collect()
                            }
                            None => Vec::new(),
                        };
                        let round = run_discovery_round(
                            &discovery,
                            |goal, task| {
                                let orchestrator = orchestrator.clone();
                                let events = events.clone();
                                async move {
                                    let arrival = cog_core::record_arrival(
                                        events.as_ref(),
                                        cog_core::IntentRow::new(
                                            "self-discovery",
                                            "self-discovery",
                                            "",
                                            &goal,
                                            None,
                                        ),
                                    )
                                    .await;
                                    cog_core::submit_triaged_task(
                                        events.as_ref(),
                                        orchestrator.as_ref(),
                                        arrival.as_deref(),
                                        &goal,
                                        task,
                                        "self-discovery",
                                        "self-discovery probe submitted as a task",
                                    )
                                    .await
                                }
                            },
                            DiscoveryRoundInputs {
                                tool_names: &tool_names,
                                skill_ids: &skill_ids,
                                max_tasks,
                                // 结算之后册子上还剩多少条：这是「上一批消化了没有」的
                                // 读数，取结算前的 `waiting_before` 会把刚收完的那一批
                                // 又算一遍。
                                waiting: pending.len(),
                            },
                            &beat,
                            std::time::Instant::now() + discovery_round_wall(period),
                        )
                        .await;
                        // 受理了就要欠着一条结局——**这一句是回程的入口**。少了它，
                        // `evaluate_discovery_result` 又一次没有调用者，而这条环会在每一拍
                        // 重新问同一个问题、没有任何一条证据留下来。
                        for (task_id, probe, declared_secs) in round.handed_over {
                            pending.push(PendingProbe {
                                task_id,
                                probe,
                                deadline: outcome_deadline(declared_secs, period),
                            });
                        }
                        if round.held_back > 0 {
                            // 与下一句分开：这一拍**有**新组合可提，只是上一批还没走完。
                            // 合成一句「没有新组合」会让「池子消化不动」读成「搜索空间
                            // 穷尽」，而两者下一拍该做的事相反。
                            info!(
                                role = SELF_DISCOVERY_ROLE,
                                waiting = round.held_back,
                                round_width = max_tasks,
                                "discovery round deferred: earlier probes are still unanswered"
                            );
                            break 'round;
                        }
                        if round.generated == 0 {
                            debug!(
                                tools = tool_names.len(),
                                "discovery round: every combination in reach has been tried"
                            );
                            break 'round;
                        }

                        info!(
                            tools = tool_names.len(),
                            skills = skill_ids.len(),
                            submitted = round.submitted,
                            refused = round.refused,
                            deferred = round.deferred,
                            "autonomous discovery round"
                        );
                    }
                    let pass = started.elapsed();
                    wait = discovery_wait(pacer.as_ref(), period, pass);
                }
            }
        },
    ));
}

/// 一轮发现之后下一拍等多久。
///
/// 目标周期是这一轮实测与种子的较大者（被地板托住），等待是它减去这一轮用掉的
/// 时间：一轮交出几条探针、收几条结局，比节拍久是常态，那一轮不该再叠一个节拍。
fn discovery_wait(
    pacer: Option<&cog_core::pacing::Pacer>,
    period: std::time::Duration,
    pass: std::time::Duration,
) -> std::time::Duration {
    let target = match pacer {
        Some(pacer) => pacer.beat(Some(pass)),
        None => period,
    };
    target.saturating_sub(pass)
}

/// 移植工作分支 `evol/<id>` 的实例 id 解析：显式 env 覆盖最优先，其次
/// 读 cog-github 身份状态文件里的 branch_id（同一机器两个 crate 推导出的
/// 分支名必须一致，否则 seed 对齐的 evol/* 与 porter 写出的 evol/<id>
/// 会错开），最后退化 "local"。cog-reflection 不依赖 cog-github，直接读
/// 其状态文件的 branch_id 字段。
async fn resolve_port_instance_id() -> String {
    if let Ok(v) = std::env::var("COGNEVA_INSTANCE_ID") {
        let v = v.trim();
        if !v.is_empty() {
            return v.to_string();
        }
    }
    let dir = cog_core::paths::data_dir();
    let path = std::path::PathBuf::from(dir).join("identity.json");
    if let Ok(text) = tokio::fs::read_to_string(&path).await {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
            if let Some(b) = v.get("branch_id").and_then(|x| x.as_str()) {
                if !b.is_empty() {
                    return b.to_string();
                }
            }
        }
    }
    "local".into()
}

/// Persist + dispatch a notification when the sandbox boundary check
/// downgrades the pipeline to dry-run. Both services are optional: when no
/// notification backend is configured, the warn log remains the only signal.
async fn notify_sandbox_downgrade(ctx: &cog_core::PluginContext, reason: &str) {
    // A downgrade is a fact about the deployment, not about a person, so the
    // recipient is whoever owns the instance. Inventing an id here would be a
    // row addressed to nobody that still counts as delivered.
    let Some(owner) = ctx.consume_service::<dyn cog_core::UserStore>() else {
        warn!(
            "Self-evolution downgraded to dry-run, but no user store is configured to \
             address the notice to; the log line above is the only signal"
        );
        return;
    };
    let recipient = match owner.find_owner().await {
        Ok(Some(user)) => user.id.to_string(),
        Ok(None) => {
            warn!(
                "Self-evolution downgraded to dry-run, but this instance has no user yet, \
                 so there is nobody to notify; the log line above is the only signal"
            );
            return;
        }
        Err(e) => {
            warn!(error = %e, "Could not resolve the instance owner for the downgrade notice");
            return;
        }
    };

    let notification = cog_core::Notification {
        // The table stores the id as a UUID, and a persistent store writes what
        // it is handed rather than minting its own. A prefixed id would be a
        // notification the durable backend could not write.
        id: uuid::Uuid::new_v4().to_string(),
        user_id: recipient,
        ntype: cog_core::NotificationType::System,
        title: "Self-evolution downgraded to dry-run".into(),
        body: reason.to_string(),
        is_read: false,
        created_at: chrono::Utc::now(),
        read_at: None,
    };

    // The order and the failure rule come from the contract, not from here: a
    // store that failed means the dispatch does not happen, so an operator is
    // never sent to a notification list that does not contain what they were
    // just told. This site warns instead of propagating because a downgrade
    // must still be reported by the log even when no channel took it.
    let store = ctx.consume_service::<dyn cog_core::NotificationStore>();
    let dispatcher = ctx.consume_service::<dyn cog_core::NotificationDispatcher>();
    if let Err(e) =
        cog_core::persist_then_dispatch(store.as_ref(), dispatcher.as_ref(), notification).await
    {
        warn!(error = %e, "Failed to persist and dispatch sandbox-downgrade notification");
    }
}

/// Ensure the host environment is ready for self-evolution.
///
/// This function first checks, then attempts to repair the environment. In
/// `sandbox_mode` it is allowed to perform aggressive fixes (`chmod`,
/// `git init`, copying the current binary into place, installing missing
/// tools). Outside of a sandbox it stays conservative and only reports
/// actionable errors.
///
/// Checks / fixes:
/// - Required CLI tools (`cargo`, `git`, `rustc`) are on PATH.
/// - `project_root` exists and is a directory.
/// - `binary_dir` and `backup_dir` exist and are writable, and `change_dir`
///   does too — but only on the process that drains that queue.
/// - The project is inside a git repository.
/// - For `self_exec` switch mode, the current executable is installed at
///   the configured binary path.
async fn ensure_self_evolution_environment(
    project_root: &std::path::Path,
    config: &cog_core::SelfEvolutionConfig,
) -> cog_core::SFResult<()> {
    // Project root exists.
    if !project_root.is_dir() {
        return Err(cog_core::SFError::Config(format!(
            "project_root does not exist or is not a directory: {}",
            project_root.display()
        )));
    }

    // Required tools — install only when explicitly running in a sandbox.
    for tool in ["cargo", "git", "rustc"] {
        if !check_tool(tool).await && config.sandbox_mode {
            warn!(
                tool,
                "Missing build tool; attempting install because sandbox_mode=true"
            );
            if let Err(e) = install_tool(tool).await {
                warn!(tool, error = %e, "Automatic tool install failed");
            }
        }

        if !check_tool(tool).await {
            return Err(cog_core::SFError::Config(format!(
                "required build tool '{}' is not on PATH or not working. Please install it before enabling self-evolution.{}",
                tool,
                if config.sandbox_mode {
                    " Automatic install was attempted but failed."
                } else {
                    " Set self_evolution.sandbox_mode=true to allow automatic installation inside a sandbox."
                }
            )));
        }
    }

    // Resolve directories relative to project_root when they are relative paths.
    let resolve = |p: &str| -> std::path::PathBuf {
        let path = std::path::PathBuf::from(p);
        if path.is_absolute() {
            path
        } else {
            project_root.join(path)
        }
    };

    let change_dir = resolve(&config.change_dir);
    let binary_dir = resolve(&config.binary_dir);
    let backup_dir = resolve(&config.backup_dir);

    // Create and ensure writable directories.
    //
    // The queue directory belongs to the process that drains it. A process
    // without the executor role never receives a change to consume, so an
    // `evolution-changes` directory it created would sit empty on a filesystem
    // where nothing reads it, and "the queue is empty" is exactly the reading
    // that must not be manufactured: whoever inspects it cannot tell it from a
    // queue the reader is not allowed to see. The other two stay for every
    // process — staging and rolling back a binary is an action an admin API on
    // a non-executor can still take.
    let mut dirs: Vec<&std::path::PathBuf> = vec![&binary_dir, &backup_dir];
    if config.executor_enabled {
        dirs.push(&change_dir);
    }
    for dir in dirs {
        ensure_dir_writable(dir, config.sandbox_mode).await?;
    }

    // Inside a git repository — init if sandbox allows.
    ensure_git_repository(project_root, config.sandbox_mode).await?;

    // Self-exec path check — auto-deploy current binary if sandbox allows.
    if config.switch_mode == "self_exec" {
        ensure_binary_in_place(&binary_dir, config.sandbox_mode).await?;
    }

    Ok(())
}

async fn check_tool(tool: &str) -> bool {
    match tokio::process::Command::new(tool)
        .arg("--version")
        .output()
        .await
    {
        Ok(output) => output.status.success(),
        Err(_) => false,
    }
}

async fn install_tool(tool: &str) -> cog_core::SFResult<()> {
    match tool {
        "git" => install_git().await,
        "cargo" | "rustc" => install_rust().await,
        _ => Err(cog_core::SFError::Config(format!(
            "No automatic installer configured for tool {}",
            tool
        ))),
    }
}

async fn install_git() -> cog_core::SFResult<()> {
    info!("Attempting to install git via package manager");

    if check_tool("apt-get").await {
        run_command("apt-get", &["update"]).await?;
        run_command("apt-get", &["install", "-y", "git"]).await?;
    } else if check_tool("yum").await {
        run_command("yum", &["install", "-y", "git"]).await?;
    } else if check_tool("apk").await {
        run_command("apk", &["add", "git"]).await?;
    } else {
        return Err(cog_core::SFError::Config(
            "No supported package manager found for installing git".into(),
        ));
    }

    if !check_tool("git").await {
        return Err(cog_core::SFError::Config(
            "git installation reported success but git is still not on PATH".into(),
        ));
    }

    info!("git installed successfully");
    Ok(())
}

async fn install_rust() -> cog_core::SFResult<()> {
    info!("Attempting to install Rust via rustup");

    if check_tool("rustup").await {
        run_command("rustup", &["default", "stable"]).await?;
    } else {
        let rustup_init = std::env::temp_dir().join("rustup-init.sh");
        let output = tokio::process::Command::new("curl")
            .args([
                "--proto",
                "=https",
                "--tlsv1.2",
                "-sSf",
                "https://sh.rustup.rs",
            ])
            .output()
            .await
            .map_err(|e| cog_core::SFError::IO(format!("Failed to download rustup: {}", e)))?;

        if !output.status.success() {
            return Err(cog_core::SFError::IO(format!(
                "rustup download failed: {}",
                String::from_utf8_lossy(&output.stderr)
            )));
        }

        tokio::fs::write(&rustup_init, &output.stdout).await?;
        run_command("sh", &[rustup_init.to_string_lossy().as_ref(), "-y"]).await?;
    }

    // Ensure cargo/rustc are on PATH for the current process by sourcing cargo env.
    let cargo_env = std::env::var_os("HOME")
        .map(|h| std::path::PathBuf::from(h).join(".cargo").join("env"))
        .filter(|p| p.exists());
    if let Some(env_path) = cargo_env {
        let _ = tokio::process::Command::new("sh")
            .args([
                "-c",
                &format!(
                    "source {} && cargo --version && rustc --version",
                    env_path.display()
                ),
            ])
            .output()
            .await;
    }

    if !check_tool("cargo").await || !check_tool("rustc").await {
        return Err(cog_core::SFError::Config(
            "Rust installation reported success but cargo/rustc are still not on PATH".into(),
        ));
    }

    info!("Rust installed successfully");
    Ok(())
}

async fn run_command(cmd: &str, args: &[&str]) -> cog_core::SFResult<()> {
    run_command_in_dir(cmd, args, None).await
}

async fn run_command_in_dir(
    cmd: &str,
    args: &[&str],
    dir: Option<&std::path::Path>,
) -> cog_core::SFResult<()> {
    let mut command = tokio::process::Command::new(cmd);
    command.args(args);
    if let Some(d) = dir {
        command.current_dir(d);
    }
    let output = command
        .output()
        .await
        .map_err(|e| cog_core::SFError::IO(format!("Failed to run {}: {}", cmd, e)))?;

    if !output.status.success() {
        return Err(cog_core::SFError::IO(format!(
            "{} {} failed: {}",
            cmd,
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(())
}

async fn ensure_dir_writable(dir: &std::path::Path, sandbox_mode: bool) -> cog_core::SFResult<()> {
    if let Err(e) = tokio::fs::create_dir_all(dir).await {
        return Err(cog_core::SFError::IO(format!(
            "Failed to create directory {}: {}. Please ensure the process has permission to create this directory or create it manually and grant write access.",
            dir.display(),
            e
        )));
    }

    // Test writability by creating a temp file.
    match tempfile::NamedTempFile::new_in(dir) {
        Ok(probe) => {
            drop(probe);
            Ok(())
        }
        Err(_) if sandbox_mode => {
            warn!(dir = %dir.display(), "Directory not writable; attempting chmod in sandbox mode");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut perms = tokio::fs::metadata(dir).await?.permissions();
                perms.set_mode(perms.mode() | 0o777);
                tokio::fs::set_permissions(dir, perms).await?;
            }

            let probe = tempfile::NamedTempFile::new_in(dir).map_err(|e| {
                cog_core::SFError::IO(format!(
                    "Directory {} is still not writable after chmod: {}. Please grant the cogneva process write permission on this directory.",
                    dir.display(),
                    e
                ))
            })?;
            drop(probe);
            info!(dir = %dir.display(), "Directory made writable in sandbox mode");
            Ok(())
        }
        Err(e) => Err(cog_core::SFError::IO(format!(
            "Directory {} is not writable: {}. Please grant the cogneva process write permission on this directory. Set self_evolution.sandbox_mode=true to allow automatic chmod inside a sandbox.",
            dir.display(),
            e
        ))),
    }
}

async fn ensure_git_repository(
    project_root: &std::path::Path,
    sandbox_mode: bool,
) -> cog_core::SFResult<()> {
    let git_output = tokio::process::Command::new("git")
        .args(["rev-parse", "--git-dir"])
        .current_dir(project_root)
        .output()
        .await
        .map_err(|e| {
            cog_core::SFError::IO(format!(
                "Failed to run git in {}: {}. Self-evolution requires a git repository.",
                project_root.display(),
                e
            ))
        })?;

    if git_output.status.success() {
        return Ok(());
    }

    if sandbox_mode {
        warn!(project_root = %project_root.display(), "Not a git repository; attempting git init in sandbox mode");
        run_command_in_dir("git", &["init"], Some(project_root))
            .await
            .map_err(|e| {
                cog_core::SFError::IO(format!(
                    "Failed to git init in {}: {}. Self-evolution requires a git repository.",
                    project_root.display(),
                    e
                ))
            })?;

        let git_output = tokio::process::Command::new("git")
            .args(["rev-parse", "--git-dir"])
            .current_dir(project_root)
            .output()
            .await
            .map_err(|e| {
                cog_core::SFError::IO(format!(
                    "git init succeeded but verification failed in {}: {}",
                    project_root.display(),
                    e
                ))
            })?;

        if git_output.status.success() {
            info!(project_root = %project_root.display(), "Initialized git repository in sandbox mode");
            return Ok(());
        }
    }

    let stderr = String::from_utf8_lossy(&git_output.stderr);
    Err(cog_core::SFError::Config(format!(
        "{} is not a git repository (git error: {}). Self-evolution requires git for rollback and deployment.{}",
        project_root.display(),
        stderr.trim(),
        if sandbox_mode {
            " Automatic git init was attempted but failed."
        } else {
            " Set self_evolution.sandbox_mode=true to allow automatic git init inside a sandbox."
        }
    )))
}

async fn ensure_binary_in_place(
    binary_dir: &std::path::Path,
    sandbox_mode: bool,
) -> cog_core::SFResult<()> {
    let expected_binary = binary_dir.join(cog_core::paths::APP_BINARY_NAME);

    let current_exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            warn!(error = %e, "Could not determine current executable path; skipping self_exec path check");
            return Ok(());
        }
    };

    let matches = match tokio::fs::canonicalize(&expected_binary).await {
        Ok(canon) => canon == current_exe,
        Err(_) => false,
    };

    if matches {
        return Ok(());
    }

    if sandbox_mode {
        warn!(
            current_exe = %current_exe.display(),
            expected = %expected_binary.display(),
            "Current executable path does not match configured binary_dir/cogneva; copying binary in sandbox mode"
        );
        // Stage then rename: another process may be executing the destination
        // (a previous instance or a dispatched Job), and truncating a binary
        // someone is running fails with ETXTBSY while exposing a half-written
        // executable to the exec that follows. The rename swaps whole files.
        let staged = binary_dir.join("cogneva.staging");
        tokio::fs::copy(&current_exe, &staged).await.map_err(|e| {
            cog_core::SFError::IO(format!(
                "Failed to copy current executable {} to {}: {}. Self-exec switch mode needs the binary at the configured binary_dir.",
                current_exe.display(),
                expected_binary.display(),
                e
            ))
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            tokio::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755)).await?;
        }
        tokio::fs::rename(&staged, &expected_binary)
            .await
            .map_err(|e| {
                cog_core::SFError::IO(format!(
                    "Failed to install current executable at {}: {e}. Self-exec switch mode needs the binary at the configured binary_dir.",
                    expected_binary.display()
                ))
            })?;
        info!(path = %expected_binary.display(), "Copied current executable to configured binary path in sandbox mode");
        return Ok(());
    }

    warn!(
        current_exe = %current_exe.display(),
        expected = %expected_binary.display(),
        "Current executable path does not match configured binary_dir/cogneva. self_exec switch mode will replace {}, not the running process. Set self_evolution.sandbox_mode=true to allow automatic binary copy inside a sandbox.",
        expected_binary.display()
    );
    Ok(())
}

/// 一轮演进所需的共享依赖，逐轮不变。打包成一个结构体而不是摊成参数列表，
/// 免得每加一个消费者都要改所有调用点。
#[derive(Clone, Copy)]
struct CycleDeps<'a> {
    pipeline: &'a crate::ChangePipeline,
    deployer: &'a crate::EvolutionDeployer,
    binary_switcher: Option<&'a Arc<dyn cog_core::BinarySwitcher>>,
    engine: &'a Arc<crate::ReflectionEngine>,
    config: &'a cog_core::SelfEvolutionConfig,
    evolution_metrics: Option<&'a Arc<dyn cog_core::EvolutionMetrics>>,
    promoter: Option<&'a Arc<crate::AutoPromoter>>,
    workspaces: &'a Arc<crate::workspace::WorkspaceManager>,
    /// 变更上游通道：沙盒验收过的提交经它落到主分支。缺席时只做本地
    /// 构建部署，不做上游落地。
    landing: Option<&'a Arc<dyn cog_core::ChangeLanding>>,
    /// 本进程的 apply/test 飞行读数：起飞打戳、落地由守卫清除，年龄在抓取期
    /// 现算。变更在这段里不产出任何别的读数，因而"在飞"与"卡住"要靠它分开。
    flight: &'a Arc<crate::evolution_flight_readings::EvolutionFlightReadings>,
    /// 按变更一次的 Job 这条路的上界与落点。默认 `enabled=false`：执行留在常驻
    /// 进程里，与从前逐字相同。`enabled` 真的用来决定派不派 Job，`max_parallel`
    /// 真的用来限并发派发。
    change_job: &'a crate::config::ChangeJobConfig,
    /// 一条请求里不随变更变的那半（路径、预算、策略），与流水线、部署器同源。
    world: &'a crate::change_execution::ChangeExecutionWorld,
    /// 这一对的超时预算，也是两个超时读数（`cogneva_verification_*`）的落点。
    /// Job 里那两次运行搬回来的读数要并进**同一个**对象：读数跟着工作搬，不随着
    /// 进程留下，另开一份就成了同一个量的两个来源。
    budget: &'a Arc<crate::verification_budget::VerificationBudget>,
    /// 每次构建的代价按入口与结局分开记的那个读数族。Job 那条路的结局由执行侧
    /// 做出（只有它知道 cargo 是被预算杀的还是自己失败的），所以它的记账要在这里
    /// 补上——否则这个族在开关打开之后会安静地少掉那部分构建。
    build_readings: &'a Arc<crate::evolution_build_readings::EvolutionBuildReadings>,
    /// 本轮循环的心跳句柄。一轮消费多条变更，而每一条的活都可能长过声明的节拍；
    /// 逐条打点把"上一跳到现在"这一段收窄到**一条**变更，声明的工期界才盖得住。
    /// 只在轮首打点的话，界就得是整队之和，而那个数这条循环自己也不知道。
    beat: &'a cog_core::loop_health::Beat,
}

/// 把两条输入通道汇合成本轮要验证的变更集合。
///
/// 本地队列是"生成与验证必须同一个进程"留下的临时口；落地记录是这份交接的持久
/// 面——换一个部署生成、或者进程重启丢掉内存里的描述，记录仍然在。只认本地队列，
/// "某条主线后来验证它"这一支就不存在：记录会永远停在 unverified，既没人验也没人
/// 问。两条通道用同一个 id 指同一份变更，所以只按 id 去重、只验一次。
///
/// 返回的映射里是记录那份变更本身。落地要落它，而不是落一份从产物重建的副本——
/// 重建只剩描述与正文，记录里比产物多出来的字段（问题号、评审分）会被覆盖掉。
/// 队列里已有的变更也放进去：它同样有记录，只是这份记录还没被验过。
///
/// 汇合顺带判一次贡献面：判不过的变更**不进这一轮**，而是连同理由交回调用方收口
/// （收口要引擎与指标，这里没有）。判在这里而不是沙箱里，是因为沙箱的代价是那把
/// 唯一的构建槽——2026-09-27 一条被白名单拒掉的变更 6 小时里被 apply、测、冷编了
/// 12 次，每次都占着部署器推进也要的那把槽。判据归通道所有，这里只是问一句，不碰
/// 网络也不碰工作树，所以问到的答案与落地时给出的那个逐字相同。
async fn merge_verification_inputs(
    queued: Vec<crate::types::EvolutionResult>,
    landing: Option<&dyn cog_core::ChangeLanding>,
    max_changed_lines: Option<usize>,
) -> (
    Vec<crate::types::EvolutionResult>,
    std::collections::HashMap<String, cog_core::GeneratedChange>,
    Vec<(
        String,
        String,
        Vec<std::path::PathBuf>,
        cog_core::RejectionCause,
        Option<String>,
        Option<String>,
    )>,
) {
    let mut recorded: std::collections::HashMap<String, cog_core::GeneratedChange> =
        std::collections::HashMap::new();
    let Some(landing) = landing else {
        return (queued, recorded, Vec::new());
    };
    let list = match landing.unverified_changes().await {
        Ok(list) => list,
        Err(e) => {
            // 读不到记录不是"没有记录"：这一轮只验本地队列，但要把这件事说出来，
            // 否则"记录不可读"和"没有待验证记录"在日志里长得一模一样。
            warn!(
                error = %e,
                "Unverified landing records could not be read; verifying the local queue only"
            );
            return (queued, recorded, Vec::new());
        }
    };

    let mut changes = queued;
    for change in list {
        let already_queued = changes.iter().any(|c| c.artifact_id == change.change_id);
        if !already_queued {
            changes.push(crate::types::EvolutionResult {
                unit_of_work: None,
                kind: crate::types::EvolutionKind::CodeChange,
                artifact_id: change.change_id.clone(),
                description: change.goal.clone(),
                content: change.content.clone(),
                status: crate::types::EvolutionStatus::CompileChecked,
                created_at: chrono::Utc::now(),
                eval_summary: None,
                tiering: None,
            });
        }
        recorded.insert(change.change_id.clone(), change);
    }

    // 每条变更只按"落地时会读的那份正文"判一次：记录在就是记录那份（落地落的也是
    // 它），否则队列那份。按 id 去重已经做过，所以同一份变更不会一个载体被拒、另一个
    // 载体照跑。
    let mut kept = Vec::with_capacity(changes.len());
    let mut refused = Vec::new();
    for change in changes {
        let diff = recorded
            .get(&change.artifact_id)
            .map(|c| c.content.as_str())
            .unwrap_or(change.content.as_str());
        // 走不完的那条路先判：这条变更无论验证得多好，落地时都会按下限被拒，而现在
        // 拒它只花掉一个读数，放进流水线要花掉 fmt、clippy、整棵树的套件与一次
        // release 构建——那一次构建占的是唯一那把槽，部署器推进同一时间也在等它。
        // 判据与落地侧同一个数（`cog_core::count_diff_lines` 与同一个配置键）：
        // 两处各数一遍，就是同一条变更在两个地方各有各的行数。
        let changed_lines = cog_core::count_diff_lines(diff);
        let refusal = if let Some(cap) = max_changed_lines.filter(|cap| changed_lines > *cap) {
            Some((
                format!(
                    "the change is {changed_lines} changed lines, over the {cap} line budget the landing policy holds it to"
                ),
                cog_core::RejectionCause::PromotionGateRefused,
            ))
        } else {
            match landing.check_contribution_allowed(diff) {
                Ok(()) => None,
                // The channel carries the LandingCategory it decided; its
                // refusal_cause names the terminal cause, and an unjudged diff
                // has none. Leave the unjudged case to the pipeline's
                // MalformedDiff verdict instead of inventing a path criterion.
                Err((category, reason)) => match category.refusal_cause() {
                    Some(cause) => Some((reason, cause)),
                    None => {
                        warn!(
                            change_id = %change.artifact_id,
                            category = category.as_str(),
                            error = %reason,
                            "Contribution check could not judge this change's diff; leaving the verdict to the pipeline"
                        );
                        None
                    }
                },
            }
        };
        match refusal {
            None => kept.push(change),
            Some((reason, cause)) => {
                // 被拒的文件从**同一条规则**里取，而不是把这句英文再解析一遍：
                // 拒绝要按判据与文件归档，而重新读一遍同一条规则正是这两者与
                // 判词开始各说各话的方式。连路径都读不出来的 diff 保留拒绝本身，
                // 只丢掉名字。
                let files = landing.contribution_refusal_paths(diff).unwrap_or_default();
                let source = recorded.get(&change.artifact_id);
                let source_task_id = source
                    .and_then(|c| c.unit_of_work.as_deref())
                    .or(change.unit_of_work.as_deref())
                    .map(|unit| unit.strip_prefix("task:").unwrap_or(unit).to_string());
                let producer = source.and_then(|c| c.producer.clone());
                // 记录不留给这一轮的落地：这条变更不会落地。真正的收口（两份载体
                // 一起退休）由调用方做，见 `run_evolution_cycle_in`。
                recorded.remove(&change.artifact_id);
                refused.push((
                    change.artifact_id.clone(),
                    reason,
                    files,
                    cause,
                    source_task_id,
                    producer,
                ));
            }
        }
    }
    (kept, recorded, refused)
}

/// 记录一次终局失败，并把变更移出待处理队列。
///
/// 两件事必须一起做：登记结论是审计线索，移出队列才让"拒绝"成为终局。队列本身
/// 就是变更目录，不带任何记忆；结论保存在引擎内存里，进程一重启就没了。记录一旦
/// 消失，目录里遗留的 .diff 和刚生成的变更完全无法区分（都读成 CompileChecked），
/// 于是一个永远打不上的变更会在部署存续期内每轮被重新 apply、每次都记一条学习，
/// 还把落地通道一直占住。
///
/// 只在"对变更本身的确定性判据"上退休（解析/校验/apply/测试），环境类失败
/// （校验管线报错、构建、落地、部署）不移除：那些是环境的问题，环境修好后同一个
/// 变更还该能落地。判据与环境的边界由 `apply_and_test_in` 的返回类型划开——判定走
/// `Ok(verdict: Refused(..))`，环境走 `Err`。
///
/// 同一个变更可能来自两条输入通道之一——本地队列（`.diff` 文件）或落地记录——
/// 所以两处都要收口，各自只认自己那一份，缺席的一方是空操作。只收口一边，另一边
/// 的输入会在下一轮原样回来：目录里的 `.diff` 被读成全新变更，记录被重新送进验证
/// 队列，于是同一个"打不上"的变更每轮重跑一次，永远不终局。
async fn fail_and_retire_change(
    engine: &crate::ReflectionEngine,
    pipeline: &crate::ChangePipeline,
    landing: Option<&dyn cog_core::ChangeLanding>,
    outcome: &crate::change_pipeline::ApplyResult,
    source: Option<&cog_core::GeneratedChange>,
) {
    let change_id = outcome.change_id.as_str();
    let reason = outcome.test_output.as_str();
    // 拒绝的结论要带上判据与它落在哪些文件上：学习里的重复计数就是按这两件事
    // 归并的，只留一句英文 dump 的话，两条不同的判据会被算成同一个反复出现的缺陷
    // ——而"反复出现"正是触发再生成的唯一依据。
    if let Some(cause) = outcome.verdict.cause() {
        let source_task_id = source
            .and_then(|change| change.unit_of_work.as_deref())
            .map(|unit| unit.strip_prefix("task:").unwrap_or(unit));
        let producer = source.and_then(|change| change.producer.as_deref());
        let _ = engine
            .record_change_refusal(
                change_id,
                cause,
                &outcome.files_changed,
                reason,
                source_task_id,
                producer,
            )
            .await;
    } else {
        // 调用方只在判定类失败上走这条路，没有判据说明调用点错了；记一条不带
        // 判据的结论而不是凭空补一个，免得把"读不到判据"写成某个具体判据。
        warn!(
            change_id = %change_id,
            "A change was retired without a refusal cause; its record cannot be counted by criterion"
        );
        cog_core::ignore_lost!(engine.record_change_outcome(change_id, false, reason).await);
    }
    retire_change_everywhere(
        pipeline,
        engine.evolution.as_ref(),
        landing,
        change_id,
        reason,
    )
    .await;
}

/// Take a change out of both places it can be offered from again.
///
/// The queue and the landing record are two independent input channels for the
/// same change, and each is read on its own: a `.diff` left in the directory
/// reads back as a change nobody has looked at yet, and an unverified record
/// is offered to whoever owns the verify loop. Retiring one side only lets the
/// other bring the change back on the next cycle, which is how a change that
/// can never land keeps being rebuilt.
async fn retire_change_everywhere(
    pipeline: &crate::ChangePipeline,
    evolution: Option<&Arc<crate::EvolutionEngine>>,
    landing: Option<&dyn cog_core::ChangeLanding>,
    change_id: &str,
    reason: &str,
) {
    if let Err(e) = pipeline
        .retire_change(change_id, cog_core::CandidateOutcome::Rejected, reason)
        .await
    {
        warn!(
            change_id = %change_id,
            error = %e,
            "Change could not be retired; it stays in the pending queue"
        );
    }
    drop_resident_record(pipeline, evolution, change_id).await;
    if let Some(landing) = landing {
        if let Err(e) = landing.retire_unverified(change_id, reason).await {
            warn!(
                change_id = %change_id,
                error = %e,
                "Change could not be settled on the landing channel; it stays unverified"
            );
        }
    }
}

/// Take a landed change out of the pending queue.
///
/// The retirement above is what makes "this change cannot be applied" terminal,
/// and it runs on the refusal path only. Landing is at least as terminal, and
/// had no such step: once the push succeeds the change is on the base branch,
/// and everything that follows it -- the release build, the promotion, the
/// deployer that ships revisions -- reads the base branch rather than this
/// directory. The entry is a leftover from that moment on.
///
/// A leftover is not inert. The next cycle finds the `.diff` in the queue,
/// cannot tell it from a change nobody has looked at yet, and verifies it from
/// scratch: apply, test, release build. That build takes the host's build slot,
/// and the slot is a single one shared with the deployer -- so the deployment
/// advancing past the revision the change just landed waits on the build of
/// the change it already has. On 2026-09-27 a change landed at 04:07, was still
/// the queue's only entry two hours later, and the deployer was refused the
/// build slot three times in twenty minutes by that change's own release build.
///
/// The entry is retired rather than deleted, so what was in the queue stays
/// readable after the fact.
async fn retire_landed_change(
    pipeline: &crate::ChangePipeline,
    evolution: Option<&Arc<crate::EvolutionEngine>>,
    change_id: &str,
) {
    if let Err(e) = pipeline
        .retire_change(
            change_id,
            cog_core::CandidateOutcome::Accepted,
            "landed on the base branch",
        )
        .await
    {
        warn!(
            change_id = %change_id,
            error = %e,
            "Change landed but could not be retired from the pending queue; it will be verified again next cycle"
        );
    }
    drop_resident_record(pipeline, evolution, change_id).await;
}

/// 产物退休之后，把常驻索引里那一格也丢掉。
///
/// 常驻索引只是队列的缓存，不是状态的事实来源——状态已经落在产物旁边的
/// 元数据记录里、随产物一起挪进 `retired/`。所以这一格的寿命就是"产物还在
/// 队列里"的寿命：产物退休了它就该跟着走，否则它只是把一份已经不活的状态
/// 一直占在内存里（每生成一条代码变更就多一格，直到进程重启）。
///
/// 丢之前由 `retire_result` 自己再断言一次产物确实已在 `retired/`——顺序在这里
/// 不靠调用方记得住：调用方多、每条路都可能失败，而这条断言只有一处。
async fn drop_resident_record(
    pipeline: &crate::ChangePipeline,
    evolution: Option<&Arc<crate::EvolutionEngine>>,
    change_id: &str,
) {
    if let Some(evolution) = evolution {
        evolution.retire_result(pipeline, change_id).await;
    }
}

/// Run one pass of the self-evolution auto-deploy pipeline.
///
/// 每轮演进独占一棵工作树（轮内多个变更串行复用），轮首刷新回基线：任何检出
/// 停在哪里都不影响部署器与别的轮次。工作树按实例常驻而非每轮新建，路径稳定才
/// 能让共享 target 目录命中增量缓存——换新路径会让全部本地 crate 重编一次。
async fn run_evolution_cycle(
    deps: CycleDeps<'_>,
    instance: &str,
    version: &str,
) -> cog_core::SFResult<()> {
    use crate::workspace::{WorkspaceKind, WorkspaceSpec, ENGINE_BASELINE_WORKSPACE_ID};

    let base = deps.workspaces.resolve_base(instance, version).await;
    let workspace = deps
        .workspaces
        .ensure_persistent(WorkspaceSpec::persistent(
            format!("cycle-{instance}"),
            WorkspaceKind::Cycle,
            base.clone(),
        ))
        .await?;
    // 起点取本轮真正要工作的那棵树。版本 tag 落在主线历史上且落后于主线，而本轮
    // 马上会同步到主线；回退到 tag 再前进等于把两者之间每个文件重写两次，mtime
    // 一变，路径稳定换来的增量缓存就没了——正是上面那段注释要避免的事。
    let round_base = deps.workspaces.round_base(&workspace, base.clone()).await;
    deps.workspaces.refresh(&workspace, round_base).await?;
    info!(path = %workspace.path.display(), "evolution cycle workspace ready");

    // 引擎基线树在这里只保证存在；它停在哪由本轮工作树的实际 HEAD 决定，
    // 见 `align_engine_baseline`。这里若顺手 reset 一次，同步到主线后反而
    // 把基线留在解析出的旧基线上。
    if let Err(e) = deps
        .workspaces
        .ensure_persistent(WorkspaceSpec::persistent(
            ENGINE_BASELINE_WORKSPACE_ID,
            WorkspaceKind::EngineBaseline,
            base,
        ))
        .await
    {
        warn!(error = %e, "engine baseline workspace unavailable");
    }

    run_evolution_cycle_in(deps, &workspace.path).await
}

/// 把引擎基线工作树挪到本轮工作树的 HEAD。
///
/// 引擎拿基线树跑 `git apply --check` 校验生成的变更，而变更真正被应用与测试
/// 的是本轮工作树。两棵树停在不同的提交上时，校验结论说的是另一棵树：主线新
/// 带进来的改动会让本来合法的变更被判成打不上，随后被丢弃却说不出原因。读不
/// 到本轮 HEAD 就不移动——没有证据时沿用上一轮基线，好过按猜的提交去 reset。
async fn align_engine_baseline(
    workspaces: &Arc<crate::workspace::WorkspaceManager>,
    workdir: &std::path::Path,
) {
    use crate::workspace::{BaseRef, WorkspaceKind, WorkspaceSpec, ENGINE_BASELINE_WORKSPACE_ID};

    let Some(head) = workspaces.head_of(workdir).await else {
        warn!(
            path = %workdir.display(),
            "cycle workspace HEAD unreadable; engine baseline left where it was"
        );
        return;
    };
    let baseline = match workspaces
        .ensure_persistent(WorkspaceSpec::persistent(
            ENGINE_BASELINE_WORKSPACE_ID,
            WorkspaceKind::EngineBaseline,
            BaseRef::Commit(head.clone()),
        ))
        .await
    {
        Ok(b) => b,
        Err(e) => {
            warn!(
                error = %e,
                "engine baseline workspace unavailable; change validation keeps the previous baseline"
            );
            return;
        }
    };
    if workspaces.head_of(&baseline.path).await.as_deref() == Some(head.as_str()) {
        return;
    }
    if let Err(e) = workspaces
        .refresh(&baseline, BaseRef::Commit(head.clone()))
        .await
    {
        warn!(
            error = %e,
            head = %head,
            "engine baseline refresh failed; change validation keeps the previous baseline"
        );
    } else {
        info!(head = %head, "engine baseline aligned to the round workspace");
    }
}

/// 一条变更执行完之后交到消费阶段的东西。
///
/// 执行（apply/fmt/test/commit/release/暂存）与消费（落地/切二进制/晋升）在这里
/// 分开：前者可以搬到别的进程里，后者不能——切二进制按定义只能由正在跑的那个进程
/// 做，落地与晋升要一个跨变更串行的账本。分开之后两条执行路径（本进程内 / 一个
/// Job）交出同一个形状，消费那一段因此只有一份，不会随执行方式分叉。
enum ExecutedChange {
    /// 没能做出判定，且坏在环境上。`stage` 是坏在哪一步，`None` 连结果都没读回来；
    /// 它只用来挑那句已有的措辞——判据不在文本里。
    Unjudged {
        change: crate::types::EvolutionResult,
        stage: Option<crate::change_execution::UnavailableStage>,
        error: String,
    },
    /// 主机整个等待预算里没给出构建槽位：什么都没被判定、什么也没失败。
    NoBuildSlot {
        change: crate::types::EvolutionResult,
        error: String,
    },
    /// 有判定。`held` 为真表示按配置停在人工审批上，此时按定义没有产物——它与
    /// "该有产物却缺了"是两回事，所以缺产物这件事必须由这个标志解释，不能靠推断。
    Judged {
        change: crate::types::EvolutionResult,
        result: crate::ApplyResult,
        artifact: Option<crate::BuildArtifact>,
        held: bool,
    },
}

/// 派发方的记账：这条变更派出去了，等着收回来。
enum DispatchedChange {
    /// 执行留在本进程里（默认）：没有可等的对象，收回来就是在这里把它跑完。
    InProcess {
        change: crate::types::EvolutionResult,
        intent: Option<cog_core::EvolutionIntent>,
    },
    /// 已经在集群里跑：等它结束，读回程。入口跟着走——构建的代价记在哪个入口的
    /// 账上是派发方知道的事，执行侧只报告结局。
    Job {
        change: crate::types::EvolutionResult,
        intent: Option<cog_core::EvolutionIntent>,
        plan: Box<crate::change_execution::ChangeJobPlan>,
    },
    /// 派发就没走成（基线读不到、清单造不出来、kubectl 起不来）。这条变更**没有被
    /// 执行过**，按"没能做出判定"收口；它是部署面的问题，不是变更的问题，所以理由
    /// 要带着走，不能假装没发生。
    Failed {
        change: crate::types::EvolutionResult,
        error: String,
    },
}

/// 本批的执行侧：每条变更由谁执行。
///
/// `job` 为 `None` 就是"执行留在常驻进程里"（默认）——那里没有别的东西在跑，执行
/// 就发生在调用它的这个进程里。
struct ChangeExecutor<'a> {
    job: Option<Box<crate::change_execution::ChangeJobContext>>,
    world: &'a crate::change_execution::ChangeExecutionWorld,
    /// 本轮的工作树：基线读它，进程内执行也在它里面跑。
    workdir: &'a std::path::Path,
    workspaces: &'a Arc<crate::workspace::WorkspaceManager>,
}

impl<'a> ChangeExecutor<'a> {
    /// 本批走哪条执行路径。
    ///
    /// 开关关着时连一次 kubectl 都不发生：否则"关"与"开着但派不出去"在集群侧读起来
    /// 一模一样。开关开着但现场读不回来（命名空间、Pod 名、镜像摘要、挂载面）时退回
    /// 进程内执行并留一句 warn——那条路把活干完，只是不并行，比丢掉这一轮强；而
    /// "这一轮没派 Job"必须说出来，不能退成沉默。
    async fn for_cycle(
        config: &crate::config::ChangeJobConfig,
        world: &'a crate::change_execution::ChangeExecutionWorld,
        workdir: &'a std::path::Path,
        workspaces: &'a Arc<crate::workspace::WorkspaceManager>,
    ) -> Self {
        let mut job = None;
        if config.enabled {
            match crate::change_execution::ChangeJobContext::read(config).await {
                Ok(ctx) => job = Some(Box::new(ctx)),
                Err(e) => warn!(
                    error = %e,
                    "change-execution jobs are enabled but the dispatch side cannot be read; \
                     executing inside this process for this cycle"
                ),
            }
        }
        Self {
            job,
            world,
            workdir,
            workspaces,
        }
    }

    /// 并发窗口。进程内那条路是 1：一次构建只有一份算力，"并行"在那里没有对应的
    /// 东西；窗口的意义只在于常驻进程这一侧最多同时有几个 Job 在跑。
    fn window(&self) -> usize {
        match &self.job {
            None => 1,
            Some(ctx) => ctx.config.max_parallel,
        }
    }

    /// 把这条变更派出去，不等它结束。
    async fn dispatch(
        &self,
        change: crate::types::EvolutionResult,
        intent: Option<cog_core::EvolutionIntent>,
    ) -> DispatchedChange {
        let Some(ctx) = &self.job else {
            return DispatchedChange::InProcess { change, intent };
        };
        // 基线是**派发这一刻**常驻进程那棵树上的 HEAD，不是本轮开始时的那个：
        // 执行侧要站在与它同一个提交上。本轮已经落地的变更都在这个 HEAD 里面，
        // 拿一个更旧的提交当基线，给出的判词就不是这棵树的判词。
        let Some(base) = self.workspaces.head_of(self.workdir).await else {
            let error = format!(
                "the base revision of the cycle workspace at {} could not be read",
                self.workdir.display()
            );
            warn!(change_id = %change.artifact_id, error = %error, "change not dispatched");
            return DispatchedChange::Failed { change, error };
        };
        let request = self.world.request(change.clone(), base, intent);
        match ctx.dispatch(&request).await {
            Ok(plan) => DispatchedChange::Job {
                change,
                intent,
                plan: Box::new(plan),
            },
            Err(e) => {
                warn!(change_id = %change.artifact_id, error = %e, "change not dispatched");
                DispatchedChange::Failed {
                    change,
                    error: e.to_string(),
                }
            }
        }
    }

    /// 等这条变更的执行结束，收成一个值。
    async fn collect(
        &self,
        dispatched: DispatchedChange,
        deps: CycleDeps<'_>,
        evo_engine: &crate::EvolutionEngine,
    ) -> ExecutedChange {
        match dispatched {
            DispatchedChange::Failed { change, error } => ExecutedChange::Unjudged {
                change,
                stage: None,
                error,
            },
            DispatchedChange::InProcess { change, intent } => {
                self.run_in_process(change, intent, deps, evo_engine).await
            }
            DispatchedChange::Job {
                change,
                intent,
                plan,
            } => match &self.job {
                Some(ctx) => collect_dispatched_job(ctx, *plan, change, intent, deps).await,
                // `dispatch` 只在 `job` 为真时给出 `Job`，这里不可能走到。
                None => ExecutedChange::Unjudged {
                    change,
                    stage: None,
                    error: "no change-execution job context for a dispatched change".into(),
                },
            },
        }
    }

    /// 进程内执行一条变更：与从前逐字相同的那一段，只是把结果收成一个值交出去。
    async fn run_in_process(
        &self,
        change: crate::types::EvolutionResult,
        intent: Option<cog_core::EvolutionIntent>,
        deps: CycleDeps<'_>,
        evo_engine: &crate::EvolutionEngine,
    ) -> ExecutedChange {
        let CycleDeps {
            pipeline,
            deployer,
            flight,
            evolution_metrics,
            config,
            ..
        } = deps;
        // The flight is the apply/test run and nothing after it: the commit, the
        // release build and the landing that follow each produce readings of
        // their own, and an age that covered them would report a state the
        // change is no longer in. The guard ends the reading on the way out of
        // every path -- a refusal, an error, a panic -- so the only way it can
        // read as still in flight is for the process to be inside it.
        let result = match flight
            .cover(pipeline.apply_and_test_requiring(
                &change,
                self.workdir,
                crate::change_pipeline::RedReproduction::for_intent(intent),
            ))
            .await
        {
            Ok(r) => r,
            Err(e) => {
                // `Err` 意味着管线没能对这个变更做出判定（工作树脏、git 起不来），
                // 判定类失败都以 `Ok(verdict: Refused(..))` 返回并在消费那一侧处理。
                return ExecutedChange::Unjudged {
                    change,
                    stage: Some(crate::change_execution::UnavailableStage::Verification),
                    error: e.to_string(),
                };
            }
        };

        evo_engine
            .update_status(&result.change_id, result.new_status)
            .await;

        if result.reformatted {
            // The change was conformed to this workspace's formatting and then
            // judged on what it does. Not a refusal and not a failure: the
            // count exists because the gate no longer returns such a change, so
            // without it a generator whose output never needs conforming and
            // one whose output always does read the same.
            info!(
                change_id = %result.change_id,
                "Change was conformed to the workspace's formatting before it was judged"
            );
            if let Some(m) = evolution_metrics {
                m.record_change_reformatted().await;
            }
        }

        if matches!(
            result.verdict,
            crate::change_pipeline::ChangeVerdict::Refused(_)
        ) {
            return ExecutedChange::Judged {
                change,
                result,
                artifact: None,
                held: false,
            };
        }

        // 等人工批准：管线按同一个判断把树回滚了，这条路上没有构建，也不该有。
        // 判词照给，"没有产物"作为一个事实由 `held` 解释。
        if !config.auto_apply || config.manual_approve {
            return ExecutedChange::Judged {
                change,
                result,
                artifact: None,
                held: true,
            };
        }

        match deployer
            .commit_and_build_in(&result.change_id, self.workdir, intent)
            .await
        {
            Ok(artifact) => ExecutedChange::Judged {
                change,
                result,
                artifact: Some(artifact),
                held: false,
            },
            // No slot for the whole wait budget: the build never ran, so nothing
            // about the change was judged and nothing failed. It is not a change
            // failure and does not go on that account -- the refusal is already
            // its own reading, and charging the host's load to the change is how
            // a busy machine reads as broken code.
            Err(e) if e.is_build_slot_refused() => ExecutedChange::NoBuildSlot {
                change,
                error: e.to_string(),
            },
            Err(e) => ExecutedChange::Unjudged {
                change,
                stage: Some(crate::change_execution::UnavailableStage::Build),
                error: e.to_string(),
            },
        }
    }
}

/// 等一个已经派出去的 Job 结束，把回程收成一次执行结果。
async fn collect_dispatched_job(
    ctx: &crate::change_execution::ChangeJobContext,
    plan: crate::change_execution::ChangeJobPlan,
    change: crate::types::EvolutionResult,
    intent: Option<cog_core::EvolutionIntent>,
    deps: CycleDeps<'_>,
) -> ExecutedChange {
    let returned = match ctx.collect(&plan).await {
        Ok(returned) => returned,
        Err(e) => {
            // 等待预算用尽、Pod 不在了、kubectl 起不来：这一类里没有判定，也没有
            // 哪一步失败的证据。变更留在队列里，下一轮接管它。
            return ExecutedChange::Unjudged {
                change,
                stage: None,
                error: e.to_string(),
            };
        }
    };

    let Some(outcome) = returned.outcome.as_ref() else {
        // 类别说不可用、又没有结果文件：连请求都没读进去，或者进程根本没起来，
        // 或者结果写不出去。这不是"构建失败"，是**没读回来**。
        return ExecutedChange::Unjudged {
            change,
            stage: None,
            error: format!(
                "the change job ended as {} without leaving an outcome",
                returned.category.as_str()
            ),
        };
    };

    // 读数跟着工作搬：Job 里那两次运行的耗时与超时次数并进常驻进程的同一个预算
    // 对象，于是 `cogneva_verification_*` 在执行搬走之后仍然覆盖这些运行。构建的
    // 结局只有执行侧知道（cargo 是被预算杀的还是自己失败的），所以它随回程一起
    // 搬回来，在这里记进同一个读数族。
    deps.budget.adopt_run(
        crate::verification_budget::KIND_TEST,
        outcome.test.last_secs,
        outcome.test.stopped,
    );
    deps.budget.adopt_run(
        crate::verification_budget::KIND_BUILD,
        outcome.build.last_secs,
        outcome.build.stopped,
    );
    if let Some(ending) = outcome.build_ending {
        // 结局只有跑在 Job 里的构建自己知道，变更身份只有这一侧知道：两边
        // 拼起来才是「哪条变更的这一次尝试」这一行。
        deps.build_readings.record(
            &change.artifact_id,
            intent,
            ending,
            outcome.build_peak_rss_bytes,
        );
    }

    let result = match outcome.apply_result() {
        Ok(result) => result,
        Err(e) => {
            return ExecutedChange::Unjudged {
                change,
                stage: None,
                error: e.to_string(),
            }
        }
    };

    match returned.category {
        crate::change_execution::ExecutionCategory::Passed => {
            let artifact = outcome.build_artifact();
            let held = outcome.held_for_approval;
            ExecutedChange::Judged {
                change,
                result,
                artifact,
                held,
            }
        }
        crate::change_execution::ExecutionCategory::Refused => ExecutedChange::Judged {
            change,
            result,
            artifact: None,
            held: false,
        },
        crate::change_execution::ExecutionCategory::Unavailable => match &outcome.unavailable {
            // 主机没给槽位：这一轮这条变更没被判定过，也没有任何东西失败。
            Some(u) if u.cause == crate::change_execution::UnavailableCause::NoBuildSlot => {
                ExecutedChange::NoBuildSlot {
                    change,
                    error: u.reason.clone(),
                }
            }
            Some(u) => ExecutedChange::Unjudged {
                change,
                stage: Some(u.stage),
                error: u.reason.clone(),
            },
            None => ExecutedChange::Unjudged {
                change,
                stage: None,
                error: "the change job reports no verdict and no reason".into(),
            },
        },
    }
}

async fn run_evolution_cycle_in(
    deps: CycleDeps<'_>,
    workdir: &std::path::Path,
) -> cog_core::SFResult<()> {
    // 这一层只用得上通往执行与消费的那几项：部署器、切二进制、策略、晋级触发器
    // 都在消费那一段里按原样取用，在这里解出来只会多出四个没人读的名字。
    let CycleDeps {
        pipeline,
        engine,
        evolution_metrics,
        workspaces,
        landing,
        change_job,
        world,
        ..
    } = deps;
    let Some(evo_engine) = engine.evolution.as_ref() else {
        return Ok(());
    };

    // 先对齐上游主线再处理 change：沙盒树陈旧会让 GitOps 拉取端应用晋级
    // 产物时连带回退无关文件。同步失败不阻塞本轮（用当前树继续）。
    if let Err(e) = pipeline.sync_with_upstream_in(workdir).await {
        warn!(error = %e, "Sandbox source sync failed; continuing with current tree");
    }

    // 校验基线跟着本轮工作树走：同步后工作树已经在新主线上，基线还停在
    // 解析出的版本 tag 上就是两个提交。
    align_engine_baseline(workspaces, workdir).await;

    let queued = pipeline.pending_changes(Some(evo_engine)).await?;
    // 行数预算读落地侧那个键（同一份 `GenerationLimits`，不是第二份定义）。
    // 生成侧在写盘前已经判过一次，但变更还有别的入口——直接写进落地记录的
    // 那条不经写盘那道门。判据必须在两个入口处是同一个数，否则同一条变更在
    // 一条路上被拒、另一条路上走完全程才在落地时被拒。
    let max_changed_lines = crate::GenerationLimits::load()?.max_changed_lines;
    let (changes, recorded, refused) =
        merge_verification_inputs(queued, landing.map(|l| l.as_ref()), max_changed_lines).await;

    // 在沙箱跑起来之前就能定的拒绝，都在这里收口：两份载体一起退休，并留下一条
    // 读数。判据是变更自身与这份部署的规则，重跑同一个变更只会得到同一个结论，
    // 所以两条路都只走一次——而"被拒"与"从没生成过"在记录里必须分得开，否则
    // 同一个缺口会一遍遍被重新发现。
    for (change_id, reason, files, cause, source_task_id, producer) in refused {
        warn!(
            change_id = %change_id,
            reason = %reason,
            "Change is refused before the sandbox runs"
        );
        // 这一笔从前记成一条**没有判据**的 outcome，而 outcome 那条路有意不调
        // 触发器——两者合起来，一次贡献面拒绝既不进判据轴，也从不回到主流程，
        // 退休就成了一个没有出口的终态。记成 refusal 才带上判据、按判据计数，
        // 并交给回投那条路。
        let _ = engine
            .record_change_refusal(
                &change_id,
                cause,
                &files,
                &reason,
                source_task_id.as_deref(),
                producer.as_deref(),
            )
            .await;
        if let Some(m) = evolution_metrics {
            m.record_event(true).await;
            m.record_change_failed().await;
        }
        retire_change_everywhere(
            pipeline,
            engine.evolution.as_ref(),
            landing.map(|l| l.as_ref()),
            &change_id,
            &format!("refused before the sandbox ran: {reason}"),
        )
        .await;
    }

    if changes.is_empty() {
        return Ok(());
    }

    info!(count = changes.len(), "Pending evolution changes found");
    // 执行侧：默认每条变更在本进程里跑完（与从前逐字相同）；`change_job.enabled`
    // 打开后每条交给一个一过性 Job。窗口只限**派发**：常驻进程这一侧仍然一次
    // 消费一条——落地、切二进制、晋升都是跨变更的单点，两处并行会把它们变成竞态，
    // 而这一项要搬的只是「执行」。
    let executor = ChangeExecutor::for_cycle(change_job, world, workdir, workspaces).await;
    let window = executor.window();
    let mut inflight: Vec<DispatchedChange> = Vec::new();
    let mut next = 0usize;
    // 派满窗口、收最老的那条、再补派。窗口为 1（默认，也是进程内那条路）时，
    // 这就是从前那个逐条循环：派一条、收一条、消费一条，顺序一字不差。
    while next < changes.len() || !inflight.is_empty() {
        // 逐条打点：上一跳到这一跳之间只有窗口里那些变更的活，声明的工期界盖的是
        // 一条。打完点再派，所以这一跳盖的是"接下来这一条"，而不是"刚过去那一条"。
        deps.beat.beat();
        while inflight.len() < window && next < changes.len() {
            let change = changes[next].clone();
            next += 1;
            let intent = recorded.get(&change.artifact_id).and_then(|c| c.intent);
            inflight.push(executor.dispatch(change, intent).await);
        }
        let dispatched = inflight.remove(0);
        let executed = executor.collect(dispatched, deps, evo_engine).await;
        consume_executed_change(executed, deps, &recorded).await?;
    }

    Ok(())
}

/// 消费一条执行完的变更：判定、落地、切二进制、记账。
///
/// 这一段与执行方式无关：它拿到的永远是同一个形状，无论判定来自本进程还是来自一个
/// 已经退出的 Job。「执行在哪儿发生」是这一项要改的事，而它不该改变任何一条消费
/// 规则——所以这里的分支与从前逐字相同，只是判定与产物从外面传进来。
async fn consume_executed_change(
    executed: ExecutedChange,
    deps: CycleDeps<'_>,
    recorded: &std::collections::HashMap<String, cog_core::GeneratedChange>,
) -> cog_core::SFResult<()> {
    let CycleDeps {
        pipeline,
        binary_switcher,
        engine,
        config,
        evolution_metrics,
        promoter,
        workspaces,
        landing,
        ..
    } = deps;

    let (change, result, artifact, held) = match executed {
        ExecutedChange::Unjudged {
            change,
            stage,
            error,
        } => {
            // 没能做出判定（工作树脏、git 起不来、结果没读回来）是**环境**问题：
            // 变更本身未必有毛病，重试有意义。所以只记结论、不移出队列——在这里
            // 退休会因一次环境抖动丢掉一个好变更。
            warn!(error = %error, "Change apply/test could not reach a verdict");
            let _ = engine
                .record_change_outcome(&change.artifact_id, false, &unjudged_message(stage, &error))
                .await;
            if let Some(m) = evolution_metrics {
                m.record_event(true).await;
                m.record_change_failed().await;
            }
            return Ok(());
        }
        ExecutedChange::NoBuildSlot { change, error } => {
            // 主机的负载不是变更的毛病：这一轮什么也没被判定，也什么都没失败。
            warn!(
                change_id = %change.artifact_id,
                error = %error,
                "Change not built this cycle: host had no build slot"
            );
            return Ok(());
        }
        ExecutedChange::Judged {
            change,
            result,
            artifact,
            held,
        } => (change, result, artifact, held),
    };

    // 档位在这里只是转手：执行侧从一棵 checkout 上算过一次，而从那以后工作树
    // 还会被判定、构建、落地继续改写，在这里重算就是在另一棵树上读第二次。
    // 带上它，好让 soak 之后才做的晋级判定不用回头去猜这条变更当初被路由到哪。
    let mut change = change;
    change.tiering = result.tiering.clone();

    if let Some(cause) = result.verdict.cause() {
        // The reason is already in the result; carrying it into the log is
        // what makes a rejection diagnosable without digging the artifact
        // out of the sandbox by hand.
        let reason: String = result.test_output.chars().take(500).collect();
        warn!(
            change_id = %result.change_id,
            status = ?result.new_status,
            cause = cause.as_str(),
            reason = %reason,
            "Change rejected; skipping deploy"
        );
        fail_and_retire_change(
            engine,
            pipeline,
            landing.map(|l| l.as_ref()),
            &result,
            recorded.get(&result.change_id),
        )
        .await;
        // 被拒的这一笔与从前的尾部分支同源：一次否决同时进聚合与它自己的判据。
        if let Some(m) = evolution_metrics {
            m.record_event(true).await;
            m.record_change_failed().await;
            // Counted under its criterion as well as in the aggregate: the
            // aggregate says how much the loop is losing, the criterion
            // says whether to look at the generator, at what it reads from,
            // or at the verification run — three different repairs that one
            // number cannot tell apart.
            m.record_change_rejected(cause).await;
        }
        return Ok(());
    }

    if held {
        info!(change_id = %result.change_id, "Change awaiting manual approval");
        // 与从前逐字相同：判的是 auto_deploy（部署那道门），不是决定要不要构建的
        // auto_apply。两个开关不同向时这里会少记一笔，那是既有的形状，本项只把
        // 执行搬了家，不改它。
        if !config.auto_deploy || config.manual_approve {
            record_awaiting_approval(engine, evolution_metrics, &result.change_id).await;
        }
        return Ok(());
    }

    // 通过必然带产物：进程内那一侧按定义如此（没有产物就只可能是被拒或在等审批），
    // 跨进程那一侧由读回那一侧保证。走到这里说明那条保证被破坏了——绝不按通过
    // 放行：没有产物的「通过」会送一条没构建过的变更去落地。
    let Some(artifact) = artifact else {
        warn!(
            change_id = %result.change_id,
            "A passed change arrived with no artifact; treating it as an environment failure"
        );
        let _ = engine
            .record_change_outcome(
                &result.change_id,
                false,
                "Passed with no artifact: nothing was built to deploy",
            )
            .await;
        if let Some(m) = evolution_metrics {
            m.record_event(true).await;
            m.record_change_failed().await;
        }
        return Ok(());
    };

    info!(
        change_id = %artifact.change_id,
        commit = %artifact.commit_hash,
        "Change committed and built"
    );

    // 沙盒已经验过这个提交（apply → test → release build）：把它落到
    // 主分支上，而不是把这个变更留在沙盒里。落地必须先于二进制切换——
    // 切换会 exec 掉本进程，之后的代码在真实部署里永远不会执行。
    // 落地失败不放行部署：镜像里跑着主分支没有的代码，是最难排查的
    // 那种分叉。
    if let Some(landing) = landing {
        // 变更本来是记录里的那份就落它那份：从产物重建出来的副本只剩
        // 描述与正文，记录里比产物多出来的字段（问题号、评审分）会被
        // 落地的写回覆盖成默认值。
        let landed = recorded
            .get(&artifact.change_id)
            .cloned()
            .unwrap_or_else(|| cog_core::GeneratedChange {
                change_id: artifact.change_id.clone(),
                goal: change.description.clone(),
                content: change.content.clone(),
                affected_files: cog_core::parse_diff_affected_files(&change.content)
                    .unwrap_or_default(),
                ..Default::default()
            });
        let source = cog_core::LandedSource {
            repo: workspaces.bare_repo().to_path_buf(),
            rev: artifact.commit_hash.clone(),
        };
        match landing.land(&landed, Some(&source)).await {
            Ok(rev) => {
                info!(
                    change_id = %artifact.change_id,
                    rev = %rev,
                    "Change landed on the base branch"
                );
                retire_landed_change(pipeline, engine.evolution.as_ref(), &artifact.change_id)
                    .await;
            }
            Err((category, message)) => {
                warn!(
                    change_id = %artifact.change_id,
                    category = category.as_str(),
                    error = %message,
                    "Landing on the base branch failed; change left undeployed"
                );
                let _ = engine
                    .record_change_outcome(
                        &artifact.change_id,
                        false,
                        &format!("Landing failed: {message}"),
                    )
                    .await;
                if let Some(m) = evolution_metrics {
                    m.record_event(true).await;
                    m.record_change_failed().await;
                }
                // The category is the channel's verdict: a category with a
                // refusal cause is a property of the change that re-driving
                // would only repeat, so retire it and hand the raw facts back
                // through the rework path. Every other category keeps its
                // retryable queue entry because another attempt may land.
                if let Some(cause) = category.refusal_cause() {
                    let refused_files: Vec<std::path::PathBuf> = landed
                        .affected_files
                        .iter()
                        .map(std::path::PathBuf::from)
                        .collect();
                    let _ = engine
                        .record_change_refusal(
                            &artifact.change_id,
                            cause,
                            &refused_files,
                            &message,
                            landed
                                .unit_of_work
                                .as_deref()
                                .map(|unit| unit.strip_prefix("task:").unwrap_or(unit)),
                            landed.producer.as_deref(),
                        )
                        .await;
                    retire_change_everywhere(
                        pipeline,
                        engine.evolution.as_ref(),
                        Some(landing.as_ref()),
                        &artifact.change_id,
                        &format!("landing refused the change itself: {message}"),
                    )
                    .await;
                }
                return Ok(());
            }
        }
    }

    if !config.auto_deploy {
        info!(change_id = %artifact.change_id, "Build artifact awaiting manual deploy");
    } else {
        let Some(switcher) = binary_switcher else {
            warn!("auto_deploy enabled but no BinarySwitcher service available");
            let _ = engine
                .record_change_outcome(
                    &artifact.change_id,
                    false,
                    "No BinarySwitcher service available",
                )
                .await;
            if let Some(m) = evolution_metrics {
                m.record_event(true).await;
                m.record_change_failed().await;
            }
            return Ok(());
        };

        if let Err(e) = switcher.stage_new_binary(&artifact.new_binary_path).await {
            warn!(change_id = %artifact.change_id, error = %e, "Staging failed");
            let _ = engine
                .record_change_outcome(
                    &artifact.change_id,
                    false,
                    &format!("Staging failed: {}", e),
                )
                .await;
            if let Some(m) = evolution_metrics {
                m.record_event(true).await;
                m.record_change_failed().await;
            }
            return Ok(());
        }
        info!(change_id = %artifact.change_id, "Staging new binary for switch");

        // 晋级判定在切换**之前**交出去（soak → 分级 → GitOps/审批台）。
        // self_exec 的切换就是本进程的 execve，成功即不返回——挂在它后面的回调
        // 永不执行，而这是晋级台账唯一可达的写者，所以判定不能长在本轮栈上。
        // 显式带上待发布提交：本轮工作树是临时的，判定要等 soak 期满才做，
        // 那时工作树可能已经归还，推送端只按裸仓库里的提交发布。
        let handed_off = if promoter.is_some() {
            let source = crate::PromotionSource {
                repo: workspaces.bare_repo().to_path_buf(),
                rev: artifact.commit_hash.clone(),
            };
            match crate::pending_promotions::hand_off(&change, &source).await {
                Ok(path) => Some(path),
                Err(e) => {
                    warn!(
                        change_id = %artifact.change_id,
                        error = %e,
                        "cannot hand off the promotion decision; this change will not be promoted"
                    );
                    None
                }
            }
        } else {
            None
        };

        // 切换就是本进程的 execve：进程里的所有任务在那一刻一起消失。别的任务可能正
        // 占着宿主的构建槽在编译——主线推进与变更验证都是——exec 把槽的锁按描述符释放，
        // 而构建还在另一个进程里跑，于是宿主以为槽空了出来；那个构建的收尾（推镜像、
        // 写 state、放锁）随本进程一起没了，锁文件留在盘上，下一实例读成「有人正在
        // 构建」。2026-10-18 实测：主线推进的构建跑到第 17 分钟被一次切换抹掉，宿主
        // 此后一小时拒绝构建，而构建本来就要成功了。
        //
        // 先等构建场空出来再切。预算取构建超时的量级（一次构建十几分钟），等不到就
        // 当切换失败：让调用方记一笔失败，比在别人的构建上切一刀要好。
        let _switch_field = match crate::build_gate::await_exclusive(
            "self-exec switch",
            crate::build_gate::SWITCH_FIELD_WAIT,
        )
        .await
        {
            Ok(field) => field,
            Err(e) => {
                warn!(
                    change_id = %artifact.change_id,
                    error = %e,
                    "cannot exclude running builds for the switch; the staged binary stays in place"
                );
                if let Some(path) = handed_off {
                    crate::pending_promotions::withdraw(&path).await;
                }
                let _ = engine
                    .record_change_outcome(
                        &artifact.change_id,
                        false,
                        &format!("Switch not attempted: {e}"),
                    )
                    .await;
                if let Some(m) = evolution_metrics {
                    m.record_event(true).await;
                    m.record_change_failed().await;
                }
                return Err(e);
            }
        };

        // switch_and_restart may exec the current process and never return.
        if let Err(e) = switcher.switch_and_restart().await {
            warn!(error = %e, "Switch failed; attempting rollback");
            // 切换没成功就不存在「沙盒部署成功」这一件事：把交接撤掉，别让一条
            // 从没上过沙盒的变更凭一次没发生的切换去晋级。
            if let Some(path) = handed_off {
                crate::pending_promotions::withdraw(&path).await;
            }
            if let Err(rb_e) = switcher.rollback().await {
                warn!(error = %rb_e, "Rollback failed");
            }
            let _ = engine
                .record_change_outcome(&artifact.change_id, false, &format!("Switch failed: {}", e))
                .await;
            if let Some(m) = evolution_metrics {
                m.record_event(true).await;
                m.record_change_failed().await;
            }
            return Err(e);
        }

        // Reaching this point means the switch is the returning kind (systemd /
        // sidecar / image rollout) — `self_exec` replaced the process image at
        // the line above. So this bookkeeping only runs in those modes; that is
        // why `evolution_change_applied_total` is flat at zero in a `self_exec`
        // deployment, and it does not mean no change ever deployed. The exposed
        // name is exactly that, with no `cogneva_` prefix; the prefixed
        // `cogneva_change_fate_total` is a different series, the upstream
        // landing funnel. Promotion is not decided here: it was handed off
        // above and the next round's `drain_handed_off` picks it up, the same
        // way in both modes.
        let _ = engine
            .record_change_outcome(
                &artifact.change_id,
                true,
                "Change applied, tested, built, and deployed",
            )
            .await;
        if let Some(m) = evolution_metrics {
            m.record_change_applied().await;
            m.record_event(false).await;
        }
        return Ok(());
    }

    // 落了地但没有部署（auto_deploy 关着）：与从前逐字相同的那一笔。
    if !config.auto_deploy || config.manual_approve {
        record_awaiting_approval(engine, evolution_metrics, &result.change_id).await;
    }
    Ok(())
}

/// 「测试过了、在等人工批准」这一笔：既用在按配置停在审批上的那条路，也用在构建
/// 好了但没部署的那条路。措辞与从前一字不差。
async fn record_awaiting_approval(
    engine: &crate::ReflectionEngine,
    metrics: Option<&Arc<dyn cog_core::EvolutionMetrics>>,
    change_id: &str,
) {
    // Change succeeded tests but is waiting for approval; count as
    // a successful processing step without applying/deploying.
    let _ = engine
        .record_change_outcome(
            change_id,
            true,
            "Change passed tests; awaiting manual approval",
        )
        .await;
    if let Some(m) = metrics {
        m.record_event(false).await;
    }
}

/// 执行侧报回来的「没做出判定」该写成哪句话。
///
/// 措辞在这一侧定：跨进程搬回来的只有「坏在哪一步」这个事实，文本本身不是判据，
/// 也不该被拿去做判据。
fn unjudged_message(
    stage: Option<crate::change_execution::UnavailableStage>,
    reason: &str,
) -> String {
    use crate::change_execution::UnavailableStage;
    match stage {
        // 与进程内那条路上已有的两句话同源：构建失败与「管线没能判定」要落在
        // 不同的账上，合并成一句就是把归因丢掉。
        Some(UnavailableStage::Build) => format!("Build failed: {reason}"),
        Some(UnavailableStage::Verification) => format!("Pipeline error: {reason}"),
        // 连执行都没读回来（Job 没起来、结果没写出来、等待预算用尽）：它既不是
        // 「管线没能判定」，也不是「构建失败」，所以不借用那两句话。
        None => format!("Change execution could not be read back: {reason}"),
    }
}

/// Static descriptor for auto-discovery.
pub const DESCRIPTOR: cog_core::PluginDescriptor = cog_core::PluginDescriptor {
    name: "reflection",
    requires: &["skill", "prompt", "agent"],
    // supervisor 可选：其 SchedulerGate 用于池全灭时暂停 LLM 依赖型循环；
    // 不能写成 requires（supervisor 反向可选依赖 reflection，会成环）。
    optional_requires: &["llm", "memory", "supervisor"],
    factory: || Box::new(ReflectionPlugin::new()),
};

#[cfg(test)]
mod tests {
    use super::*;

    /// A tool table that remembers what was registered into it. `execute` is
    /// never reached by these cases, but has to exist to satisfy the trait.
    #[derive(Default)]
    struct RecordingRegistry {
        registered: std::sync::Mutex<Vec<cog_core::Tool>>,
    }

    #[async_trait::async_trait]
    impl cog_core::ToolExecutor for RecordingRegistry {
        async fn execute(
            &self,
            name: &str,
            _arguments: serde_json::Value,
        ) -> cog_core::SFResult<serde_json::Value> {
            Err(cog_core::SFError::Agent(format!(
                "nothing is registered under {name}"
            )))
        }
    }

    impl cog_core::ToolRegistry for RecordingRegistry {
        fn register(&self, tool: cog_core::Tool) {
            self.registered.lock().expect("left unpoisoned").push(tool);
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<String> = self
                .registered
                .lock()
                .expect("left unpoisoned")
                .iter()
                .map(|t| t.name.clone())
                .collect();
            names.sort();
            names
        }

        fn definitions(&self) -> Vec<cog_core::Tool> {
            self.registered.lock().expect("left unpoisoned").clone()
        }

        fn calls(&self) -> std::collections::BTreeMap<String, u64> {
            self.names().into_iter().map(|n| (n, 0)).collect()
        }
    }

    /// 生成侧只交回来名字、描述和参数表。这样的建议进不了工具表：没有实现可
    /// 调用，登记进去只会多出一个「看得见、调用就失败」的名字。
    #[tokio::test]
    async fn a_tool_variant_without_an_implementation_does_not_enter_the_tool_table() {
        use cog_core::ToolRegistry as _;

        let registry = RecordingRegistry::default();
        let suggestion = serde_json::json!({
            "name": "improved_grep",
            "description": "a better search",
            "parameters": {"type": "object", "properties": {}}
        });

        take_tool_suggestion(&suggestion, &registry);

        assert!(
            registry.names().is_empty(),
            "the suggestion has no implementation, so nothing may be callable under its name: {:?}",
            registry.names()
        );
    }

    // proves: evolution.pollIntervalSecs
    /// 发现循环的等待由上一轮实测决定：同一段代码换一次耗时，下一拍就换一个数，
    /// 并且求值计数在走——回路在跑，不是一次启动时算出来的常量。
    #[test]
    fn the_discovery_wait_follows_what_a_round_cost() {
        let readings = std::sync::Arc::new(cog_core::pacing::PacingReadings::new());
        let pacer = readings.pacer(
            DISCOVERY_POLL_PACING,
            std::time::Duration::from_secs(300),
            std::time::Duration::from_secs(300),
            1.0,
        );
        assert_eq!(
            discovery_wait(
                Some(&pacer),
                std::time::Duration::from_secs(300),
                std::time::Duration::from_secs(30)
            ),
            std::time::Duration::from_secs(270)
        );
        // 一轮跑了 700 秒：这一拍已经把节拍用光，等待为零，目标跟到 700。
        assert_eq!(
            discovery_wait(
                Some(&pacer),
                std::time::Duration::from_secs(300),
                std::time::Duration::from_secs(700)
            ),
            std::time::Duration::ZERO
        );
        let (target, evaluations, derived) = readings
            .target(DISCOVERY_POLL_PACING)
            .expect("both waits were beats");
        assert_eq!(target, std::time::Duration::from_secs(700));
        // Two waits, two beats: the count is what separates a loop that is
        // keeping its cadence from one that last moved the target and stopped.
        assert_eq!(evaluations, 2);
        assert!(derived);
    }

    /// 探针 → 任务那一跳单独量：目标文本与 payload 里的 `goal` 必须是同一个值
    /// （两处分家时，执行侧读到的问句与提交时写下的目标就不是一回事），工具对
    /// 要原样到执行侧，`task_kind` 要与 `TaskType::Custom` 里那个串对上——拼错的
    /// 字段名不会让这条环停下来，只会让执行侧读到一条什么也没问的探针。
    #[test]
    fn a_discovery_probe_carries_its_own_question_into_the_task() {
        let probe = crate::types::DiscoveryTask {
            id: "DSC-20261016-ABCDEF01".into(),
            explored_key: "tool:read_file+write_file".into(),
            hypothesis: "Combining read_file and write_file may yield a new composite capability."
                .into(),
            strategy: crate::types::DiscoveryStrategy::ToolCombination,
            tools: vec!["read_file".into(), "write_file".into()],
            prompt_variants: vec!["Use read_file then write_file to solve a general task.".into()],
            evaluation_criteria: vec!["Does not error".into()],
            status: crate::types::DiscoveryStatus::Pending,
            created_at: chrono::Utc::now(),
        };

        let (goal, task) = discovery_probe_task(&probe);

        assert_eq!(task.id, probe.id);
        assert_eq!(goal, probe.hypothesis);
        assert_eq!(task.input["goal"], goal);
        assert_eq!(task.input["task_kind"], "capability_discovery");
        assert_eq!(task.input["tools"], serde_json::json!(probe.tools));

        assert_eq!(
            task.task_type,
            cog_core::TaskType::Custom("capability_discovery".into())
        );
        // 探针排在**所有**会落地的活儿后面。比较的基准不是「普通工作的默认 1」——
        // 那个基准 2026-11-05 已经不成立了：变更派发器的地板就是 0
        // （`crates/cog-orchestrator/src/change_ledger.rs` 的
        // `DISPATCH_TASK_PRIORITY`），探针原先的 0 与它打平，于是 85 分钟的执行槽
        // 被首尾相接的探针占满、1985 条变更在队列里等。这里钉的是两档：
        // `Task::new` 的默认，以及派发变更真正用的地板。
        assert_eq!(
            task.priority, PROBE_PRIORITY,
            "探针的档位改了：它只在没有别的活儿时才该跑"
        );
        let default_rank = cog_core::Task::new(
            "x",
            cog_core::TaskType::Custom("t".into()),
            serde_json::json!({}),
        )
        .priority;
        assert!(
            task.priority < default_rank,
            "探针必须比默认工作低：{} 不小于 {default_rank}",
            task.priority
        );
        // 派发变更的地板，从它自己的定义抄来（那个常量在另一个 crate 里，且不是
        // pub）。抄这一格而不是写 `task.priority < 0`，是为了让「派发地板哪天又
        // 下沉」这件事在这里红，而不是在调度器里悄悄地再打平一次。
        const DISPATCHED_CHANGE_FLOOR: i32 = 0;
        assert!(
            task.priority < DISPATCHED_CHANGE_FLOOR,
            "探针与派发的变更打平了：两条同权重排在一条队伍里，先占住执行槽的赢，\
             而探针不会落地。现场见 2026-11-05 21:01–22:26 的执行槽记录"
        );
    }

    /// 执行侧的"没做出判定"按**坏在哪一步**分账，不合并成一句话。
    ///
    /// 两句话各自对上进程内那条路上原有的写法：构建失败与管线没能判定要落在不同的
    /// 账上。而"连执行都没读回来"（Job 没起来、结果没写出来、等待预算用尽）是第三
    /// 种，不许借用前两句话——那会把归因从"没读到"改成"某一步失败了"，判词里就有
    /// 了一个没发生过的失败。
    #[test]
    fn an_unreadable_execution_does_not_borrow_a_step_failure_wording() {
        use crate::change_execution::UnavailableStage;
        assert_eq!(
            unjudged_message(Some(UnavailableStage::Verification), "dirty working tree"),
            "Pipeline error: dirty working tree"
        );
        assert_eq!(
            unjudged_message(Some(UnavailableStage::Build), "no build slot"),
            "Build failed: no build slot"
        );
        let unread = unjudged_message(None, "the change job never started");
        assert!(
            !unread.starts_with("Pipeline error") && !unread.starts_with("Build failed"),
            "an unreadable execution borrowed a failure wording: {unread}"
        );
        // 理由必须带着走：没有理由的"不可用"在读的人那里等于没有读数。
        assert!(unread.contains("the change job never started"), "{unread}");
    }

    /// 落地通道替身：验证循环从它只读"待验证的记录"。其余方法一律炸掉——输入
    /// 汇合这一步不该落地、不该记录、也不该退休。
    #[derive(Debug)]
    struct FakeLanding {
        unverified: Vec<cog_core::GeneratedChange>,
        readable: bool,
        /// 通道对"这条变更能不能被贡献"的回答。汇合这一步会问它，所以这个替身不能
        /// 像别的方法那样炸掉：判在沙箱之前正是这一轮要钉住的行为。
        contributable: bool,
        /// 通道读不出这份 diff 的路径——真实通道把这一态交成
        /// `UnreadableDiff`，与路径拒绝（`Path`）分开。
        unreadable_diff: bool,
    }

    #[async_trait::async_trait]
    impl cog_core::ChangeLanding for FakeLanding {
        async fn land(
            &self,
            _change: &cog_core::GeneratedChange,
            _source: Option<&cog_core::LandedSource>,
        ) -> std::result::Result<String, (cog_core::LandingCategory, String)> {
            unreachable!("input merging never lands a change")
        }

        async fn record_unverified(
            &self,
            _change: &cog_core::GeneratedChange,
        ) -> cog_core::SFResult<()> {
            unreachable!("input merging never records a change")
        }

        async fn unverified_changes(&self) -> cog_core::SFResult<Vec<cog_core::GeneratedChange>> {
            if !self.readable {
                return Err(cog_core::SFError::IO("landing dir unreadable".into()));
            }
            Ok(self.unverified.clone())
        }

        fn check_contribution_allowed(
            &self,
            _diff: &str,
        ) -> std::result::Result<(), (cog_core::LandingCategory, String)> {
            if self.unreadable_diff {
                return Err((
                    cog_core::LandingCategory::UnreadableDiff,
                    "diff could not be read: No file paths found in change \
                     (expected '--- a/<path>' or '+++ b/<path>' lines)"
                        .into(),
                ));
            }
            if self.contributable {
                Ok(())
            } else {
                Err((
                    cog_core::LandingCategory::Path,
                    "change touches non-contributable paths: crates/x/tests/y.rs".into(),
                ))
            }
        }

        /// 与 `check_contribution_allowed` 同源：放行时两边都空，拒绝时两边都
        /// 指名同一个文件。两份答案各写一份清单就会漂开，而这条替身存在的意义
        /// 正是"判据只有一份"。
        fn contribution_refusal_paths(
            &self,
            _diff: &str,
        ) -> std::result::Result<Vec<std::path::PathBuf>, (cog_core::LandingCategory, String)>
        {
            if self.unreadable_diff {
                return Err((
                    cog_core::LandingCategory::UnreadableDiff,
                    "diff could not be read: No file paths found in change \
                     (expected '--- a/<path>' or '+++ b/<path>' lines)"
                        .into(),
                ));
            }
            if self.contributable {
                Ok(Vec::new())
            } else {
                Ok(vec![std::path::PathBuf::from("crates/x/tests/y.rs")])
            }
        }

        async fn retire_unverified(&self, _id: &str, _reason: &str) -> cog_core::SFResult<()> {
            unreachable!("input merging never retires a change")
        }
    }

    fn generated(id: &str, goal: &str) -> cog_core::GeneratedChange {
        cog_core::GeneratedChange {
            unit_of_work: None,
            change_id: id.into(),
            goal: goal.into(),
            content: "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n".into(),
            affected_files: vec!["crates/x/src/lib.rs".into()],
            rationale: Some("because".into()),
            pge_mode: "squad".into(),
            self_review_score: Some(0.85),
            issue_number: Some(4),
            intent: Some(cog_core::EvolutionIntent::IssueFix),
            kind: None,
            producer: None,
        }
    }

    fn queued(id: &str, description: &str) -> crate::types::EvolutionResult {
        crate::types::EvolutionResult {
            unit_of_work: None,
            kind: crate::types::EvolutionKind::CodeChange,
            artifact_id: id.into(),
            description: description.into(),
            content: "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n".into(),
            status: crate::types::EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        }
    }

    /// 落地侧那条行数预算的默认值：这些用例里的 diff 都是一两行，判据只要不
    /// 比它更松就够；要验界线的那条自己把这个数写成 1。
    fn budget() -> Option<usize> {
        crate::GenerationLimits::default().max_changed_lines
    }

    /// 一条 diff，按要写多少行造出来。
    fn diff_of(lines: usize) -> String {
        let mut body = String::from("--- a/x\n+++ b/x\n@@ -1,1 +1,1 @@\n");
        for n in 0..lines {
            body.push_str(&format!("+line {n}\n"));
        }
        body
    }

    /// 契约承诺 unverified 的变更"等某条主线后来验证它"才落地。这条支线要真的
    /// 存在，验证循环就必须把记录当成一份输入——只有本地队列时，一条只留在记录里
    /// 的变更永远进不了验证，那句承诺就是空的。
    #[tokio::test]
    async fn a_record_without_a_local_diff_enters_verification() {
        let landing = FakeLanding {
            unverified: vec![generated("github-issue-4-abc", "Fix issue 4")],
            readable: true,
            contributable: true,
            unreadable_diff: false,
        };

        let (changes, recorded, refused) =
            merge_verification_inputs(Vec::new(), Some(&landing), budget()).await;

        assert_eq!(changes.len(), 1, "记录必须成为本轮要验证的变更");
        assert_eq!(changes[0].artifact_id, "github-issue-4-abc");
        assert_eq!(
            changes[0].description, "Fix issue 4",
            "描述取记录里的目标，不是从临时文件路径猜出来的"
        );
        let kept = recorded
            .get("github-issue-4-abc")
            .expect("记录那份变更要留着");
        assert_eq!(
            kept.issue_number,
            Some(4),
            "落地要落记录那份：从产物重建的副本会把这个字段抹成默认值"
        );
        assert!(
            refused.is_empty(),
            "贡献面之内的变更一个都不许被提前拒掉：拒是终局，误拒等于把能落的活扔掉"
        );
    }

    /// 两条通道用同一个 id 指同一份变更：生成它的进程写本地队列，提交时又留下
    /// 一条记录。汇合后只能剩一条，否则同一份变更被 apply 两次。
    #[tokio::test]
    async fn a_change_present_in_both_channels_is_verified_once() {
        let landing = FakeLanding {
            unverified: vec![generated("chg-1", "goal from the record")],
            readable: true,
            contributable: true,
            unreadable_diff: false,
        };

        let (changes, recorded, refused) = merge_verification_inputs(
            vec![queued("chg-1", "goal from the queue")],
            Some(&landing),
            budget(),
        )
        .await;

        assert_eq!(changes.len(), 1, "同一份变更只能被验一次");
        assert_eq!(
            changes[0].description, "goal from the queue",
            "队列里已有的那份保留原样，记录只补队列没有的"
        );
        assert!(
            recorded.contains_key("chg-1"),
            "变更就算来自队列，它的记录也要留给落地用"
        );
        assert!(
            refused.is_empty(),
            "两份载体都指同一份变更时也没有可拒的东西"
        );
    }

    /// 贡献面之外的变更**不进这一轮**——判在沙箱之前，因为沙箱的代价是那把唯一的
    /// 构建槽：2026-09-27 一条被白名单拒掉的变更 6 小时里被冷编了 12 次，每次都占着
    /// 部署器推进也要的那把槽。判据只有通道手里那一份，这里只是问一句。
    ///
    /// 三句都要：这条变更确实在供货（否则"没进这一轮"可能只是探针没伸到）；它没进
    /// 要验证的集合；它被交回调用方收口——静默丢掉与"从没生成过"在记录里长得一样。
    #[tokio::test]
    async fn a_change_outside_the_contributable_surface_never_enters_the_round() {
        let mut outside = generated("chg-1", "goal from the record");
        outside.unit_of_work = Some("task:origin-9".into());
        outside.producer = Some("alice-0fca56bd".into());
        let landing = FakeLanding {
            unverified: vec![outside],
            readable: true,
            contributable: false,
            unreadable_diff: false,
        };

        assert_eq!(
            cog_core::ChangeLanding::unverified_changes(&landing)
                .await
                .unwrap()
                .len(),
            1,
            "记录必须在供货，否则下面的空集什么都证明不了"
        );

        let (changes, recorded, refused) = merge_verification_inputs(
            vec![queued("chg-1", "goal from the queue")],
            Some(&landing),
            budget(),
        )
        .await;

        assert_eq!(changes.len(), 0, "贡献不出去的变更不许进这一轮");
        assert!(recorded.is_empty(), "它的记录也不留给落地");
        assert_eq!(refused.len(), 1, "被拒的要交回调用方收口，不能静默丢掉");
        assert_eq!(refused[0].0, "chg-1");
        assert!(
            refused[0].1.contains("non-contributable"),
            "理由要带通道给出的原因：{}",
            refused[0].1
        );
        // 被拒的路径要和拒绝一起交回，且来自通道自己的那条规则：调用方要按
        // 「判据 + 文件」归档这笔拒绝，而从句子里再解析一遍就是第二个判定者。
        assert_eq!(
            refused[0].2,
            vec![std::path::PathBuf::from("crates/x/tests/y.rs")],
            "被拒的路径必须随拒绝一起过来，否则归档时只能去拆那句英文"
        );
        assert_eq!(
            refused[0].3,
            cog_core::RejectionCause::ForbiddenPath,
            "the terminal refusal cause comes directly from the channel's Path category"
        );
        assert_eq!(refused[0].4.as_deref(), Some("origin-9"));
        assert_eq!(refused[0].5.as_deref(), Some("alice-0fca56bd"));
    }

    /// 走不完的那条路先判：落地侧会按行数预算拒掉的变更，不该先花掉 fmt、clippy、
    /// 整棵树的套件与一次 release 构建。2026-11-06 实测一条 733 行的变更 12:35:32
    /// 提交、release 构建 269 秒、12:40:35 才被落地按 200 行的上限拒掉——那 269 秒
    /// 占的是部署器推进也要的那把唯一构建槽。
    ///
    /// 两条界线各验一边：超过预算的被拒并交回调用方收口，正好用满的进这一轮。
    /// 少验一边，「判据写成 >=」与「一律拒」都会绿。
    #[tokio::test]
    async fn a_change_over_the_landing_line_budget_is_refused_before_the_round() {
        let mut over = generated("chg-over", "goal over the budget");
        over.content = diff_of(4);
        let mut exact = generated("chg-exact", "goal exactly at the budget");
        exact.content = diff_of(3);
        let landing = FakeLanding {
            unverified: vec![over, exact],
            readable: true,
            contributable: true,
            unreadable_diff: false,
        };

        let (changes, recorded, refused) =
            merge_verification_inputs(Vec::new(), Some(&landing), Some(3)).await;

        assert_eq!(
            changes
                .iter()
                .map(|c| c.artifact_id.as_str())
                .collect::<Vec<_>>(),
            vec!["chg-exact"],
            "正好用满预算的进这一轮，超出的不进"
        );
        assert!(!recorded.contains_key("chg-over"), "超预算的记录不留给落地");
        assert!(recorded.contains_key("chg-exact"));
        assert_eq!(refused.len(), 1, "被拒的要交回调用方收口，不能静默丢掉");
        assert_eq!(refused[0].0, "chg-over");
        assert_eq!(
            refused[0].3,
            cog_core::RejectionCause::PromotionGateRefused,
            "归档的判据要与落地侧那条一致，而不是另起一种拒绝"
        );
        assert!(
            refused[0].1.contains('4') && refused[0].1.contains('3'),
            "理由要把两个数都说出来，读者才判得出差多少：{}",
            refused[0].1
        );
    }

    /// 预算对两条输入通道是同一条：只在本地队列里的超预算变更也不许进这一轮。
    /// 只验记录那一侧，队列这条入口就仍会把超预算的活送进沙箱。
    #[tokio::test]
    async fn an_over_budget_change_from_the_local_queue_is_refused_too() {
        let landing = FakeLanding {
            unverified: Vec::new(),
            readable: true,
            contributable: true,
            unreadable_diff: false,
        };
        let mut change = queued("chg-1", "goal");
        change.content = diff_of(9);

        let (changes, recorded, refused) =
            merge_verification_inputs(vec![change], Some(&landing), Some(8)).await;

        assert!(changes.is_empty(), "队列里的超预算变更也不许进这一轮");
        assert!(recorded.is_empty());
        assert_eq!(refused.len(), 1);
        assert_eq!(refused[0].0, "chg-1");
        assert_eq!(refused[0].3, cog_core::RejectionCause::PromotionGateRefused);
    }

    /// 读不到记录不是"没有记录"：读失败时本轮只验本地队列，但不能连本地队列也
    /// 丢掉，否则一次读抖动就让待验证的变更集体消失。
    #[tokio::test]
    async fn an_unreadable_record_set_leaves_the_local_queue_intact() {
        let landing = FakeLanding {
            unverified: Vec::new(),
            readable: false,
            contributable: true,
            unreadable_diff: false,
        };

        let (changes, recorded, refused) =
            merge_verification_inputs(vec![queued("chg-1", "goal")], Some(&landing), budget())
                .await;

        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].artifact_id, "chg-1");
        assert!(recorded.is_empty());
        assert!(
            refused.is_empty(),
            "记录读不到只是少一份输入，本地队列那份照样进这一轮，不许变成一次终局拒绝"
        );
    }

    /// 读不出路径的 diff 不是一次路径拒绝。
    ///
    /// 真实通道把这一态交成 `LandingCategory::UnreadableDiff`（重跑可能变好），
    /// 只有 `Path` / `Oversized` 才有终局拒绝原因。汇合这一步若把两者一并
    /// 当成终局拒绝，一份读不懂的 diff
    /// 就会被提前退休，而下一轮生成既不知道瞄准哪个文件，也读不出真正坏的
    /// 是 diff。这里钉的是：读不懂的 diff 不进拒绝清单、不被提前收口，留给
    /// 流水线按 `MalformedDiff` 判它。
    #[tokio::test]
    async fn an_unreadable_diff_is_not_filed_as_a_forbidden_path_refusal() {
        let landing = FakeLanding {
            unverified: vec![generated("chg-1", "goal from the record")],
            readable: true,
            contributable: true,
            unreadable_diff: true,
        };

        let (changes, recorded, refused) =
            merge_verification_inputs(Vec::new(), Some(&landing), budget()).await;

        assert!(
            refused.is_empty(),
            "读不出路径不是读出了禁改路径：不许按 forbidden_path 拒它"
        );
        assert_eq!(
            changes
                .iter()
                .map(|c| c.artifact_id.as_str())
                .collect::<Vec<_>>(),
            vec!["chg-1"],
            "它要进这一轮，由流水线那条能说出 MalformedDiff 的路判它"
        );
        assert!(
            recorded.contains_key("chg-1"),
            "记录也不能被提前摘掉：真正的判词还没到"
        );
    }

    /// 未连平台账号时没有落地通道，行为要与从前一致：只验本地队列。
    #[tokio::test]
    async fn without_a_landing_channel_the_local_queue_is_unchanged() {
        let (changes, recorded, refused) =
            merge_verification_inputs(vec![queued("chg-1", "goal")], None, budget()).await;

        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].artifact_id, "chg-1");
        assert!(recorded.is_empty());
        assert!(
            refused.is_empty(),
            "没有落地通道就没有贡献面可判，本地队列不许被这条判据挡下"
        );
    }

    /// A change that lands leaves the pending queue.
    ///
    /// Retirement was written for the refusal path alone, so a change that
    /// reached the base branch stayed in the queue and was read as untouched
    /// work on the next cycle: applied, tested, and release-built again, on the
    /// build slot the deployer advancing past that very revision also needs.
    ///
    /// The judgement is in two halves and neither is enough on its own. The
    /// first says the queue really does offer this change, so the empty set
    /// afterwards cannot be a probe that never reached the file; the second
    /// says it stops offering it once the change has landed.
    #[tokio::test]
    async fn a_landed_change_leaves_the_pending_queue() {
        let temp = tempfile::tempdir().unwrap();
        let change_dir = temp.path().join("changes");
        tokio::fs::create_dir_all(&change_dir).await.unwrap();
        tokio::fs::write(
            change_dir.join("chg-1.diff"),
            "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n",
        )
        .await
        .unwrap();
        let pipeline = crate::change_pipeline::test_pipeline(temp.path(), &change_dir, true);
        pipeline
            .write_change_record(&crate::types::EvolutionResult {
                unit_of_work: None,
                kind: crate::types::EvolutionKind::CodeChange,
                artifact_id: "chg-1".to_string(),
                description: "goal".to_string(),
                content: String::new(),
                status: crate::types::EvolutionStatus::CompileChecked,
                created_at: chrono::Utc::now(),
                eval_summary: None,
                tiering: None,
            })
            .await
            .unwrap();

        assert_eq!(
            pipeline.pending_changes(None).await.unwrap().len(),
            1,
            "the queue has to be offering this change, or the assertion below proves nothing"
        );

        retire_landed_change(&pipeline, None, "chg-1").await;

        assert!(
            pipeline.pending_changes(None).await.unwrap().is_empty(),
            "a landed change must not be offered for verification again"
        );
        // Retired rather than deleted: what was in the queue stays readable.
        assert!(change_dir.join("retired/chg-1.diff").exists());
    }

    /// 落地通道替身：记下退休调用。其余方法一律炸掉——退休一条变更不该落地、
    /// 也不该记录。
    #[derive(Debug)]
    struct RecordingLanding {
        unverified: std::sync::Mutex<Vec<cog_core::GeneratedChange>>,
        retired: std::sync::Mutex<Vec<(String, String)>>,
    }

    #[async_trait::async_trait]
    impl cog_core::ChangeLanding for RecordingLanding {
        async fn land(
            &self,
            _change: &cog_core::GeneratedChange,
            _source: Option<&cog_core::LandedSource>,
        ) -> std::result::Result<String, (cog_core::LandingCategory, String)> {
            unreachable!("retiring a change never lands one")
        }

        async fn record_unverified(
            &self,
            _change: &cog_core::GeneratedChange,
        ) -> cog_core::SFResult<()> {
            unreachable!("retiring a change never records one")
        }

        async fn unverified_changes(&self) -> cog_core::SFResult<Vec<cog_core::GeneratedChange>> {
            Ok(self.unverified.lock().unwrap().clone())
        }

        /// 这些测试钉的是"一条变更要从两份载体里一起退休"，不是贡献面的判定本身
        /// （那一条在 `FakeLanding` 侧有自己的用例），所以这里一律放行——放行也
        /// 是让下面那些断言仍然只测它要测的那件事。
        fn check_contribution_allowed(
            &self,
            _diff: &str,
        ) -> std::result::Result<(), (cog_core::LandingCategory, String)> {
            Ok(())
        }

        fn contribution_refusal_paths(
            &self,
            _diff: &str,
        ) -> std::result::Result<Vec<std::path::PathBuf>, (cog_core::LandingCategory, String)>
        {
            Ok(Vec::new())
        }

        /// 与真实通道同语义，不只是记一笔：收口就是把记录**移出未验证集**，而
        /// 不是未验证的记录（已落地、已退休、或压根不在这一侧）原样不动。
        /// 只记日志的替身会继续把这条变更供出去，那正好是这条测试要证伪的。
        async fn retire_unverified(&self, id: &str, reason: &str) -> cog_core::SFResult<()> {
            let mut unverified = self.unverified.lock().unwrap();
            if let Some(pos) = unverified.iter().position(|c| c.change_id == id) {
                unverified.remove(pos);
                self.retired
                    .lock()
                    .unwrap()
                    .push((id.to_string(), reason.to_string()));
            }
            Ok(())
        }
    }

    /// 一份同时摆上两份载体的变更：队列里的候选事件与落地记录里的那条。
    ///
    /// 队列那一侧要先**记下候选**：一条只在盘上有 `.diff` 的变更是历史遗留的
    /// 孤儿，队列不认识它，也就没有东西可以退役。
    async fn queued_and_recorded() -> (tempfile::TempDir, crate::ChangePipeline, RecordingLanding) {
        let temp = tempfile::tempdir().unwrap();
        let change_dir = temp.path().join("changes");
        std::fs::create_dir_all(&change_dir).unwrap();
        std::fs::write(
            change_dir.join("chg-1.diff"),
            "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n",
        )
        .unwrap();
        let pipeline = crate::change_pipeline::test_pipeline(temp.path(), &change_dir, true);
        pipeline
            .write_change_record(&crate::types::EvolutionResult {
                unit_of_work: None,
                kind: crate::types::EvolutionKind::CodeChange,
                artifact_id: "chg-1".to_string(),
                description: "goal from the record".to_string(),
                content: String::new(),
                status: crate::types::EvolutionStatus::CompileChecked,
                created_at: chrono::Utc::now(),
                eval_summary: None,
                tiering: None,
            })
            .await
            .unwrap();
        let landing = RecordingLanding {
            unverified: std::sync::Mutex::new(vec![generated("chg-1", "goal from the record")]),
            retired: std::sync::Mutex::new(Vec::new()),
        };
        (temp, pipeline, landing)
    }

    /// 一条被通道拒死的变更必须**同时**离开两份载体。
    ///
    /// 队列里的 `.diff` 与落地记录各自独立供货：只收口一边，另一边下一轮照样
    /// 把这条变更送进验证队列，代价是再 apply、再测、再发布构建，占的是部署器
    /// 推进也要的那把唯一的槽。2026-09-27 那条被白名单拒掉的变更，6 小时里被
    /// 构建了 12 次。
    ///
    /// 判据分两半：前半说两份载体**都在供货**，所以后面的空集不可能是"探针根本
    /// 没伸到那里"；后半说下一轮那次汇合——验证循环自己调的那个函数——在两份
    /// 载体里都找不到它。
    #[tokio::test]
    async fn a_refused_change_leaves_both_channels() {
        let (_temp, pipeline, landing) = queued_and_recorded().await;

        assert_eq!(
            pipeline.pending_changes(None).await.unwrap().len(),
            1,
            "队列必须在供货，否则下面的空集什么都证明不了"
        );
        assert_eq!(
            cog_core::ChangeLanding::unverified_changes(&landing)
                .await
                .unwrap()
                .len(),
            1,
            "记录也在供货：只清队列那一半，这条变更下一轮照样回来"
        );

        retire_change_everywhere(
            &pipeline,
            None,
            Some(&landing),
            "chg-1",
            "landing refused the change",
        )
        .await;

        assert_eq!(
            landing.retired.lock().unwrap().as_slice(),
            [(
                "chg-1".to_string(),
                "landing refused the change".to_string()
            )],
            "记录那份要一起收口，并带上关掉它的原因"
        );
        let (again, _, refused) = merge_verification_inputs(
            pipeline.pending_changes(None).await.unwrap(),
            Some(&landing),
            budget(),
        )
        .await;
        assert!(again.is_empty(), "下一轮不该在两份载体里再找到它");
        assert!(
            refused.is_empty(),
            "已经退休的变更不属于本轮被拒的那一类：它压根没进供货，再拒一次等于给它记第二笔"
        );
    }

    /// 只收口一边不算退休。这条是"成对"那一半的证伪件：队列清干净了，记录
    /// 仍把同一条变更交给下一轮。
    #[tokio::test]
    async fn one_channel_alone_brings_a_retired_change_back() {
        let (_temp, pipeline, landing) = queued_and_recorded().await;

        pipeline
            .retire_change(
                "chg-1",
                cog_core::CandidateOutcome::Rejected,
                "landing refused the change",
            )
            .await
            .unwrap();
        assert!(
            pipeline.pending_changes(None).await.unwrap().is_empty(),
            "队列那一半已经关了"
        );

        let (again, _, refused) = merge_verification_inputs(
            pipeline.pending_changes(None).await.unwrap(),
            Some(&landing),
            budget(),
        )
        .await;
        assert_eq!(again.len(), 1, "记录还在供货，所以这条变更根本没有被退休");
        assert!(
            refused.is_empty(),
            "它回到这一轮的方式不能是提前拒掉：那等于把这条测试要证的缺陷换成另一种形态"
        );
    }

    #[tokio::test]
    async fn ensure_env_passes_for_current_repo() {
        let temp = tempfile::tempdir().unwrap();
        let project_root = std::env::current_dir().unwrap();
        let config = cog_core::SelfEvolutionConfig {
            change_dir: temp.path().join("changes").to_string_lossy().to_string(),
            binary_dir: temp.path().join("bin").to_string_lossy().to_string(),
            backup_dir: temp.path().join("backups").to_string_lossy().to_string(),
            switch_mode: "systemd".to_string(),
            ..Default::default()
        };

        let result = ensure_self_evolution_environment(&project_root, &config).await;
        assert!(result.is_ok(), "expected ensure to pass: {:?}", result);
    }

    #[tokio::test]
    async fn ensure_env_fails_for_missing_project_root() {
        let project_root = std::path::PathBuf::from("/nonexistent/path/that/should/not/exist");
        let config = cog_core::SelfEvolutionConfig::default();

        let result = ensure_self_evolution_environment(&project_root, &config).await;
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("project_root does not exist"),
            "error should mention project root: {}",
            err
        );
    }

    #[tokio::test]
    async fn ensure_env_creates_and_checks_writable_dirs() {
        let temp = tempfile::tempdir().unwrap();
        let project_root = temp.path().join("repo");
        tokio::fs::create_dir_all(&project_root).await.unwrap();

        // Initialize a git repo so the git check passes.
        let init = tokio::process::Command::new("git")
            .args(["init"])
            .current_dir(&project_root)
            .output()
            .await
            .unwrap();
        assert!(init.status.success());

        let config = cog_core::SelfEvolutionConfig {
            change_dir: "changes".to_string(),
            binary_dir: "bin".to_string(),
            backup_dir: "backups".to_string(),
            switch_mode: "systemd".to_string(),
            ..Default::default()
        };

        let result = ensure_self_evolution_environment(&project_root, &config).await;
        assert!(result.is_ok(), "expected ensure to pass: {:?}", result);

        assert!(project_root.join("changes").is_dir());
        assert!(project_root.join("bin").is_dir());
        assert!(project_root.join("backups").is_dir());
    }

    /// A process without the executor role never consumes a change, so it must
    /// not create a queue directory either: an empty `evolution-changes` on a
    /// filesystem nobody reads from is a decoy that reads exactly like a queue
    /// that is empty. The sibling test above is the control here — it runs the
    /// same configuration with the default role, which is the one that drains
    /// the queue, and asserts the directory is created.
    #[tokio::test]
    async fn ensure_env_leaves_no_queue_dir_on_a_process_that_does_not_drain_it() {
        let temp = tempfile::tempdir().unwrap();
        let project_root = temp.path().join("repo");
        tokio::fs::create_dir_all(&project_root).await.unwrap();
        let init = tokio::process::Command::new("git")
            .args(["init"])
            .current_dir(&project_root)
            .output()
            .await
            .unwrap();
        assert!(init.status.success());

        let config = cog_core::SelfEvolutionConfig {
            change_dir: "changes".to_string(),
            binary_dir: "bin".to_string(),
            backup_dir: "backups".to_string(),
            switch_mode: "systemd".to_string(),
            executor_enabled: false,
            ..Default::default()
        };

        let result = ensure_self_evolution_environment(&project_root, &config).await;
        assert!(result.is_ok(), "expected ensure to pass: {:?}", result);

        assert!(
            !project_root.join("changes").exists(),
            "a non-owner must not manufacture a queue it never reads"
        );
        assert!(project_root.join("bin").is_dir());
        assert!(project_root.join("backups").is_dir());
    }

    #[tokio::test]
    async fn ensure_env_sandbox_mode_auto_git_inits() {
        let temp = tempfile::tempdir().unwrap();
        let project_root = temp.path().join("repo");
        tokio::fs::create_dir_all(&project_root).await.unwrap();

        let config = cog_core::SelfEvolutionConfig {
            sandbox_mode: true,
            change_dir: temp.path().join("changes").to_string_lossy().to_string(),
            binary_dir: temp.path().join("bin").to_string_lossy().to_string(),
            backup_dir: temp.path().join("backups").to_string_lossy().to_string(),
            switch_mode: "systemd".to_string(),
            ..Default::default()
        };

        let result = ensure_self_evolution_environment(&project_root, &config).await;
        assert!(
            result.is_ok(),
            "expected sandbox ensure to pass: {:?}",
            result
        );

        // Verify git repo was initialized.
        assert!(project_root.join(".git").is_dir());
    }

    #[tokio::test]
    async fn ensure_env_sandbox_mode_non_sandbox_rejects_missing_git() {
        let temp = tempfile::tempdir().unwrap();
        let project_root = temp.path().join("repo");
        tokio::fs::create_dir_all(&project_root).await.unwrap();

        let config = cog_core::SelfEvolutionConfig {
            sandbox_mode: false,
            change_dir: temp.path().join("changes").to_string_lossy().to_string(),
            binary_dir: temp.path().join("bin").to_string_lossy().to_string(),
            backup_dir: temp.path().join("backups").to_string_lossy().to_string(),
            switch_mode: "systemd".to_string(),
            ..Default::default()
        };

        let result = ensure_self_evolution_environment(&project_root, &config).await;
        assert!(
            result.is_err(),
            "non-sandbox mode should fail without git repo"
        );
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("not a git repository"),
            "error should mention git repo: {}",
            err
        );
    }

    #[tokio::test]
    async fn ensure_env_sandbox_mode_copies_binary_for_self_exec() {
        let temp = tempfile::tempdir().unwrap();
        let project_root = std::env::current_dir().unwrap();
        let config = cog_core::SelfEvolutionConfig {
            sandbox_mode: true,
            change_dir: temp.path().join("changes").to_string_lossy().to_string(),
            binary_dir: temp.path().join("bin").to_string_lossy().to_string(),
            backup_dir: temp.path().join("backups").to_string_lossy().to_string(),
            switch_mode: "self_exec".to_string(),
            ..Default::default()
        };

        let result = ensure_self_evolution_environment(&project_root, &config).await;
        assert!(
            result.is_ok(),
            "expected sandbox self_exec ensure to pass: {:?}",
            result
        );

        let expected_binary = temp.path().join("bin").join("cogneva");
        assert!(
            expected_binary.exists(),
            "binary should be copied to binary_dir/cogneva in sandbox mode"
        );
    }

    fn git_in(dir: &std::path::Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// 裸仓库带两个提交：`old` 相当于版本 tag，`new` 相当于已前进的上游主线。
    fn seed_two_commits(root: &std::path::Path) -> (std::path::PathBuf, String, String) {
        let work = root.join("seed");
        std::fs::create_dir_all(&work).unwrap();
        git_in(&work, &["init", "-q", "-b", "main"]);
        std::fs::write(work.join("a.txt"), "a\n").unwrap();
        git_in(&work, &["add", "-A"]);
        git_in(&work, &["commit", "-qm", "a"]);
        let old = git_in(&work, &["rev-parse", "HEAD"]);
        std::fs::write(work.join("b.txt"), "b\n").unwrap();
        git_in(&work, &["add", "-A"]);
        git_in(&work, &["commit", "-qm", "b"]);
        let new = git_in(&work, &["rev-parse", "HEAD"]);
        let bare = root.join("bare.git");
        git_in(
            root,
            &[
                "clone",
                "-q",
                "--bare",
                work.to_str().unwrap(),
                bare.to_str().unwrap(),
            ],
        );
        (bare, old, new)
    }

    async fn seeded_workspaces(
        root: &std::path::Path,
        old: &str,
    ) -> Arc<crate::workspace::WorkspaceManager> {
        use crate::workspace::{BaseRef, WorkspaceKind, WorkspaceSpec};
        let bare = root.join("bare.git");
        let workspaces = Arc::new(crate::workspace::WorkspaceManager::new(
            &bare,
            root.join("workspaces"),
            root.join("target"),
        ));
        // 轮首：解析出的基线是版本 tag，工作树与基线都停在旧提交。
        workspaces
            .ensure_persistent(WorkspaceSpec::persistent(
                "cycle-t",
                WorkspaceKind::Cycle,
                BaseRef::Commit(old.to_string()),
            ))
            .await
            .unwrap();
        workspaces
            .ensure_persistent(WorkspaceSpec::persistent(
                "engine-baseline",
                WorkspaceKind::EngineBaseline,
                BaseRef::Commit(old.to_string()),
            ))
            .await
            .unwrap();
        workspaces
    }

    /// 引擎拿基线树跑 `git apply --check`，变更却在轮工作树里应用与测试：两棵树
    /// 必须停在同一个提交，否则校验结论说的是另一棵树。轮内工作树被同步到上游
    /// 主线之后，基线要跟着走。
    #[tokio::test]
    async fn engine_baseline_follows_the_round_workspace_head() {
        use crate::workspace::BaseRef;
        let tmp = tempfile::tempdir().unwrap();
        let (_bare, old, new) = seed_two_commits(tmp.path());
        let workspaces = seeded_workspaces(tmp.path(), &old).await;
        let cycle = workspaces.cycle_workspace("t");

        // 同步到上游主线：工作树前进了，基线还停在轮首的版本 tag 上。
        let ws = workspaces
            .ensure_persistent(crate::workspace::WorkspaceSpec::persistent(
                "cycle-t",
                crate::workspace::WorkspaceKind::Cycle,
                BaseRef::Commit(old.clone()),
            ))
            .await
            .unwrap();
        workspaces
            .refresh(&ws, BaseRef::Commit(new.clone()))
            .await
            .unwrap();
        let baseline = workspaces.engine_baseline_workspace();
        assert_eq!(
            workspaces.head_of(&baseline).await.as_deref(),
            Some(old.as_str()),
            "前提：基线此刻还停在旧提交"
        );

        align_engine_baseline(&workspaces, &cycle).await;

        assert_eq!(
            workspaces.head_of(&baseline).await.as_deref(),
            Some(new.as_str()),
            "基线与校验对象必须停在同一个提交"
        );
    }

    /// 读不到轮工作树的 HEAD 就不移动基线：没有证据时沿用上一轮的基线，好过按
    /// 猜的提交去 reset。
    #[tokio::test]
    async fn engine_baseline_stays_put_when_round_head_is_unreadable() {
        let tmp = tempfile::tempdir().unwrap();
        let (_bare, old, _new) = seed_two_commits(tmp.path());
        let workspaces = seeded_workspaces(tmp.path(), &old).await;
        let baseline = workspaces.engine_baseline_workspace();

        align_engine_baseline(&workspaces, &tmp.path().join("not-a-repo")).await;

        assert_eq!(
            workspaces.head_of(&baseline).await.as_deref(),
            Some(old.as_str()),
            "没有 HEAD 证据时基线不能被移动"
        );
    }

    /// **受理才退场**：一轮里受理一条、拒一条，被拒的那条下一轮必须还在池子里。
    ///
    /// 这条替掉了原先那版只能读源码形状的判据（窗口夹在 `match …` 与汇总日志之间，
    /// 断言 `Ok` 臂 < `mark_discovery_explored` < `Err` 臂）。**替掉它的理由不是它漏
    /// 了坏法**：实测三种改法（退场提到生成处、挪进 `Err` 臂、挪到 `match` 之后）旧门
    /// 都会红。理由是**它守的是文本顺序，而文本顺序只是行为的代理**——它红在「正确但
    /// 换了写法」上：这一轮抽成函数之后提交点写成 `match submit(goal, task).await`，
    /// 旧门的锚点 `match orchestrator.submit_goal_auto` 已不存在，`.expect()` 当场
    /// panic，即 **绿树上的红**。锚点就是它守的那段代码自己的文本，于是重构与写坏在
    /// 它眼里同形。行为面同样是那个缺陷的破坏面：一轮生成的是**整批**组合，这里只放行
    /// 一条、其余全拒，被拒的那些要一条不少地留在池子里，而受理的那条要走。
    ///
    /// 替身是一个闭包，不是 `OrchestratorControl` 的一条完整实现：这一轮只用到「提交
    /// 一件事」这一件能力，为它造一份二十个方法的图实现等于在测试里放第二份没人读的
    /// 编排器。组合名从**交出去的载荷**里读——下一轮的池子正是按它过滤的。
    #[tokio::test]
    async fn only_an_accepted_probe_retires_its_combination() {
        let tools: Vec<String> = ["read_file", "run_command", "write_file"]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let engine = crate::DiscoveryEngine::new(std::sync::Arc::new(
            crate::recorder::InMemoryRecorder::new(),
        ));

        let first = engine.generate_tasks(&tools, &[], 64).await;
        let accepted = first
            .iter()
            .find(|t| t.explored_key.starts_with("tool:"))
            .expect("no tool combination proposed")
            .explored_key
            .clone();
        let refused_keys: Vec<String> = first
            .iter()
            .map(|t| t.explored_key.clone())
            .filter(|k| *k != accepted)
            .collect();
        assert!(!refused_keys.is_empty(), "one round proposes more than one");

        let round = run_discovery_round(
            &engine,
            |_goal, task| {
                let key = task
                    .input
                    .get("explored_key")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                let accepted = accepted.clone();
                async move {
                    if key == accepted {
                        Ok(vec![task.id.clone()])
                    } else {
                        Err(cog_core::SFError::Validation(
                            "the orchestrator refused this probe".into(),
                        ))
                    }
                }
            },
            DiscoveryRoundInputs {
                tool_names: &tools,
                skill_ids: &[],
                max_tasks: 64,
                // 册子是空的：上一批探针都收完了，这一轮该照常交接。
                waiting: 0,
            },
            &cog_core::loop_health::registry().register(
                "discovery_round_probe",
                cog_core::loop_health::Cadence::Periodic(std::time::Duration::from_secs(60)),
            ),
            std::time::Instant::now() + std::time::Duration::from_secs(3600),
        )
        .await;

        assert_eq!(
            (round.generated, round.submitted, round.refused),
            (first.len(), 1, first.len() - 1),
            "一轮的账：生成 {} 条、受理一条、其余全拒",
            first.len()
        );
        // 受理的那一条必须**带着 id 出去**：回程靠它把结局认回来。只数受理数
        // 不够——交出去的账要是空的，这一轮照样报「受理 1 条」，而那条探针的结局
        // 永远不会有人读，与「没有回程」逐字同形。
        assert_eq!(
            round.handed_over.len(),
            1,
            "受理的那条探针要带着 id 出去，否则它的结局没人收"
        );

        let after = engine.generate_tasks(&tools, &[], 64).await;
        let after_keys: Vec<String> = after.iter().map(|t| t.explored_key.clone()).collect();
        assert!(
            !after_keys.contains(&accepted),
            "受理过的组合要退场：{after_keys:?}"
        );
        for key in &refused_keys {
            assert!(
                after_keys.contains(key),
                "被拒的 {key} 也要留在池子里等下一轮，否则一次拒绝就把组合花掉了：{after_keys:?}"
            );
        }
    }

    /// 一轮的墙到了就停手，**不是**把剩下的探针退场掉。
    ///
    /// 墙存在的理由有两条，这条测试守的是第二条的破坏面：一轮按工具面大小生成
    /// `tool_names.len()` 条，池不可用时每条要等一整条协作流水线才拿到 429；没有墙，
    /// 这样一轮串行跑几个钟头，下一拍该收的结局一个也收不回来。而有墙没这条判据，
    /// 最省事的写法是「超时就当试过了」——`mark_explored` 一写，那些组合从此不再
    /// 出现，池子被「这一拍没时间」清空，与「搜索空间已穷尽」同形。
    #[tokio::test]
    async fn a_round_out_of_time_defers_probes_instead_of_retiring_them() {
        let tools: Vec<String> = ["read_file", "run_command", "write_file"]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let engine = crate::DiscoveryEngine::new(std::sync::Arc::new(
            crate::recorder::InMemoryRecorder::new(),
        ));
        let before: Vec<String> = engine
            .generate_tasks(&tools, &[], 64)
            .await
            .iter()
            .map(|t| t.explored_key.clone())
            .collect();
        assert!(!before.is_empty(), "前提：这一轮本来有组合可交");

        // 墙已经过去了：这一轮一条也不该开始交接。
        let round = run_discovery_round(
            &engine,
            |_goal, task| async move { Ok(vec![task.id.clone()]) },
            DiscoveryRoundInputs {
                tool_names: &tools,
                skill_ids: &[],
                max_tasks: 64,
                waiting: 0,
            },
            &cog_core::loop_health::registry().register(
                "discovery_deferred_probe",
                cog_core::loop_health::Cadence::Periodic(std::time::Duration::from_secs(60)),
            ),
            std::time::Instant::now() - std::time::Duration::from_secs(1),
        )
        .await;

        assert_eq!(
            (round.submitted, round.refused),
            (0, 0),
            "墙过了就不该再有交接：交出去就是要等一条流水线"
        );
        assert_eq!(
            round.deferred, round.generated,
            "被留下的必须是**整批**：{} 条生成、{} 条记账",
            round.generated, round.deferred
        );

        let after: Vec<String> = engine
            .generate_tasks(&tools, &[], 64)
            .await
            .iter()
            .map(|t| t.explored_key.clone())
            .collect();
        assert_eq!(
            after, before,
            "没交出去的组合要原样留在池子里：这一次没时间不是试过一次"
        );
    }

    /// 上一批探针还没收回判词时，这一轮一条也不交接；收到了就照常交接。
    ///
    /// 钉的是一个在生产里量到的结局：生成速度不受限，消化速度由执行槽决定，于是
    /// 池子只增不减，而每一条压着的探针每一拍都还会被派发一次。2026-11-05 一天
    /// 交出去 1902 条、收回判词 131 条；那一小时八成花费在这批「交出去就没下文」
    /// 的探针身上。门槛取这一轮的宽度，所以两侧都要试：等着的比宽度少一格时要照
    /// 常交（否则这条环在池子刚空出一点时也停了），等于宽度时一条都不交。
    #[tokio::test]
    async fn unanswered_probes_hold_the_next_round_back() {
        let tools: Vec<String> = ["read_file", "run_command", "write_file"]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let width = tools.len();
        let engine = crate::DiscoveryEngine::new(std::sync::Arc::new(
            crate::recorder::InMemoryRecorder::new(),
        ));

        // 一格的余量：照常交接。
        let below = run_discovery_round(
            &engine,
            |_goal, task| async move { Ok(vec![task.id.clone()]) },
            DiscoveryRoundInputs {
                tool_names: &tools,
                skill_ids: &[],
                max_tasks: width,
                waiting: width - 1,
            },
            &cog_core::loop_health::registry().register(
                "discovery_held_back_below",
                cog_core::loop_health::Cadence::Periodic(std::time::Duration::from_secs(60)),
            ),
            std::time::Instant::now() + std::time::Duration::from_secs(3600),
        )
        .await;
        assert!(
            below.submitted > 0,
            "等着的比这一轮的宽度还少，这一轮就该照常交接：{below:?}"
        );
        assert_eq!(below.held_back, 0);

        // 攒满一轮的宽度：这一拍一条也不交，而且**生成都没发生**。
        let held = run_discovery_round(
            &engine,
            |_goal, _task| async move {
                panic!("上一批还没走完，这一轮不该再往图里交探针")
            },
            DiscoveryRoundInputs {
                tool_names: &tools,
                skill_ids: &[],
                max_tasks: width,
                waiting: width,
            },
            &cog_core::loop_health::registry().register(
                "discovery_held_back_at",
                cog_core::loop_health::Cadence::Periodic(std::time::Duration::from_secs(60)),
            ),
            std::time::Instant::now() + std::time::Duration::from_secs(3600),
        )
        .await;
        assert_eq!(
            (held.generated, held.submitted, held.refused),
            (0, 0, 0),
            "本该等着的一拍不该生成或交出任何探针"
        );
        assert_eq!(
            held.held_back, width,
            "这一拍要说出它在等多少条：`generated == 0` 的另一半是「没人想出组合」，两者不能同形"
        );
    }

    /// 轮的墙与告警的工期界都从探针自己的执行契约导出，而契约的真值在 `Task::new`。
    ///
    /// 这一条盯的是那两处的一致性：`Task::new` 的默认 `declared_duration_seconds` 改了而
    /// `DISCOVERY_PROBE_CONTRACT_SECS` 没跟，`background_loop_stalled` 就会按一个
    /// 比真实往返短的界判这条环——池一慢它就红，而环其实在干活。反过来，这里要是
    /// 比真值大，红会晚到，迟到的红等于没有。
    #[tokio::test]
    async fn discovery_probe_declares_the_contract_its_round_is_sized_from() {
        let engine = crate::DiscoveryEngine::new(std::sync::Arc::new(
            crate::recorder::InMemoryRecorder::new(),
        ));
        let tools: Vec<String> = ["read_file", "run_command"]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let probe = engine
            .generate_tasks(&tools, &[], 8)
            .await
            .into_iter()
            .next()
            .expect("no probe proposed");
        let (_goal, task) = discovery_probe_task(&probe);
        assert_eq!(
            task.declared_duration_seconds, DISCOVERY_PROBE_CONTRACT_SECS,
            "一轮的工期界是按这个数算的：`Task::new` 的契约改了这一行也得跟着改"
        );

        let one = discovery_round_wall(std::time::Duration::from_secs(60));
        assert!(
            one >= std::time::Duration::from_secs(DISCOVERY_PROBE_CONTRACT_SECS),
            "墙至少得盖住一条探针的契约，否则每一条探针都会把这一轮走成超时"
        );
        assert!(
            discovery_round_wall(std::time::Duration::from_secs(120)) > one,
            "排队余量按这条环自己的节拍算：周期翻倍，墙就得跟着放宽"
        );
    }

    #[test]
    fn an_expired_pending_probe_reaches_terminal_state() {
        let period = std::time::Duration::from_secs(60);
        let now = chrono::Utc::now();
        let window = discovery_probe_window(DISCOVERY_PROBE_CONTRACT_SECS, period);
        assert!(discovery_probe_is_stale(
            now - chrono::Duration::from_std(window).unwrap() - chrono::Duration::seconds(1),
            DISCOVERY_PROBE_CONTRACT_SECS,
            period,
            now,
        ));
        assert!(!discovery_probe_is_stale(
            now - chrono::Duration::from_std(window).unwrap() + chrono::Duration::seconds(1),
            DISCOVERY_PROBE_CONTRACT_SECS,
            period,
            now,
        ));

        let mut task = task_row("probe-old", cog_core::TaskStatus::Pending, None);
        assert!(mark_discovery_probe_expired(&mut task));
        assert_eq!(task.status, cog_core::TaskStatus::Cancelled);
        assert!(!task.gap.is_empty());
        assert!(!mark_discovery_probe_expired(&mut task));

        let mut running = task_row("probe-running", cog_core::TaskStatus::Running, None);
        assert!(!mark_discovery_probe_expired(&mut running));
        assert_eq!(running.status, cog_core::TaskStatus::Running);
    }

    /// 一条探针的结局在册子上长什么样：一条跑完的任务行。
    fn task_row(
        task_id: &str,
        status: cog_core::TaskStatus,
        result: Option<serde_json::Value>,
    ) -> cog_core::Task {
        let mut task = cog_core::Task::new(
            task_id.to_string(),
            cog_core::TaskType::Custom("capability_discovery".into()),
            serde_json::json!({}),
        );
        task.status = status;
        task.result = result;
        task
    }

    fn pending_probe(
        probe: &crate::types::DiscoveryTask,
        task_id: &str,
        declared_secs: u64,
    ) -> PendingProbe {
        PendingProbe {
            task_id: task_id.to_string(),
            probe: probe.clone(),
            deadline: outcome_deadline(declared_secs, std::time::Duration::from_secs(60)),
        }
    }

    /// **结局收回来了，但里面没有判词**——这一格要数得出来，不能沉默。
    ///
    /// 守的是这条环今天真实的形态：探针被通用执行者接走（`CollaborationExecutor`
    /// 的 `supports` 除 `WasmSkill` 外全认），跑完之后那条任务的结局里写的是
    /// 「那次 codegen 的产出」，与「这条组合被评估过没有」是两个命题。这条测试量
    /// 四个出口：读到这种结局记 `unanswered`（不记学习、也不算没发生）；一条带真
    /// 判词的结局落到它自己那一格并留下一条学习；还在跑的那条留在册上等下一轮；
    /// **带判词这个键、值却不在闭集里的那条也记 `unanswered`**——两个没人答的取值
    /// 在读数上合成一格，但它们在**解析**上必须是两格：少了这一条，「闭集外的取值当场
    /// 读成 `validated`」这个变异在整棵树上没有用例会红（解析器只有这一个调用点）。
    ///
    /// 计数不是装饰：合并成一句「收了 N 条」会让「全都答了」与「全都没答」逐字
    /// 同形，而后者正是「这条环还没有判官」那条发现本身。
    #[tokio::test]
    async fn an_outcome_without_a_verdict_is_counted_rather_than_silent() {
        use cog_core::contract::task::DISCOVERY_VERDICT_FIELD;

        let recorder = std::sync::Arc::new(crate::recorder::InMemoryRecorder::new());
        // 读回学习要用 trait 上的 `list_learnings`，它不在本模块的作用域里。
        use crate::recorder::LearningRecorder;
        let mut engine = crate::ReflectionEngine::new_in_memory(std::sync::Arc::new(
            tokio::sync::RwLock::new(cog_core::SkillRegistry::new()),
        ));
        engine.discovery = Some(std::sync::Arc::new(crate::DiscoveryEngine::new(
            recorder.clone(),
        )));

        let tools: Vec<String> = ["read_file", "run_command", "write_file"]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let probes = engine
            .discovery
            .as_ref()
            .expect("discovery engine attached")
            .generate_tasks(&tools, &[], 4)
            .await;
        assert!(
            probes.len() >= 4,
            "这一格要四条探针，只生成到 {} 条",
            probes.len()
        );

        let mut pending: Vec<PendingProbe> = vec![
            // 结局里没有判词：正是通用 codegen 那条路今天交回来的东西。
            pending_probe(&probes[0], "p-unmeasured", 60),
            // 结局里带着判词。
            pending_probe(&probes[1], "p-validated", 60),
            // 还没跑完：契约没过期，留在册上。
            pending_probe(&probes[2], "p-running", 3600),
            // 有判词这个键，值却不在闭集里：一个改了措辞的生产者。
            pending_probe(&probes[3], "p-unrecognized", 60),
        ];

        let readings = DiscoveryOutcomeReadings::new();
        let tally = settle_discovery_outcomes(
            &engine,
            &mut pending,
            &readings,
            |id| async move {
                Ok(match id.as_str() {
                    "p-unmeasured" => Some(task_row(
                        "p-unmeasured",
                        cog_core::TaskStatus::Completed,
                        Some(serde_json::json!({ "output": "codegen finished" })),
                    )),
                    "p-validated" => Some(task_row(
                        "p-validated",
                        cog_core::TaskStatus::Completed,
                        Some(serde_json::json!({
                            DISCOVERY_VERDICT_FIELD: "validated",
                            "discovery_notes": "held on 3/3 cases",
                        })),
                    )),
                    "p-unrecognized" => Some(task_row(
                        "p-unrecognized",
                        cog_core::TaskStatus::Completed,
                        Some(serde_json::json!({ DISCOVERY_VERDICT_FIELD: "looks-good" })),
                    )),
                    _ => Some(task_row("p-running", cog_core::TaskStatus::Running, None)),
                })
            },
            |_task| async { Ok(()) },
        )
        .await;

        assert_eq!(
            tally,
            OutcomeTally {
                validated: 1,
                unanswered: 2,
                still_open: 1,
                ..Default::default()
            },
            "四个出口各一条，其余格必须是 0：多出来的那一格说明有探针走了别的路"
        );
        // 返回的那份 tally 与发布出去的那份必须是同一个：记账若挂在调用点上，
        // 这一条是唯一会红的地方——上面那条断言读的是返回值，而返回值与
        // `record` 走散恰恰是「有读数、读数没人写」这种失败的样子。
        assert_eq!(
            readings.last(),
            tally,
            "九格要同时到达抓取面，不能只在返回值上"
        );
        assert_eq!(pending.len(), 1, "只有还没结束的那条留在册上");
        assert_eq!(pending[0].task_id, "p-running");
        assert_eq!(
            recorder
                .list_learnings(None)
                .await
                .expect("list_learnings")
                .len(),
            1,
            "带判词的那条要留下一条学习；没判词的那两条一条都不许留"
        );
    }

    /// **供给面那道门拒的时候，缺的是哪一样要点得出来。**
    ///
    /// 旧形状是一句 `(no tool registry, no orchestrator or no discovery engine)`：
    /// 「三样里至少缺一样」——在数字上它没错，可它把读的人送去核两样**没坏**的东西。
    /// 2026-10-16 现网实测（进化 Pod，本部署里唯一持这条环的进程）：三样里缺的只有
    /// **发现引擎**（那句 in-memory 构造把 `discovery` 留成 `None`），而工具注册表与
    /// 编排器控制都在同一个进程里发布过、时间戳都在那句之前 —— 照那句话去查，两处
    /// 都查得到「已发布」，于是这一格读起来像「三样都在，环却挂不上」。
    ///
    /// 判据四条，一条都不许少：
    ///   1. 三样都在 ⇒ 一条都不缺（否则正常启动也会被念一遍，这一格就没人信了）；
    ///   2. 只缺一样 ⇒ 恰好点名那一样；
    ///   3. 缺两样以上 ⇒ **各出各的**，缺几样出几行（合成一句正是要替掉的形状）；
    ///   4. 每一样自己的话里**只出现自己**（第 4 条是这一组存在的理由：前三条只钉
    ///      「点得出名字」，合成一句照样能让它们全绿）。
    #[test]
    fn each_absent_discovery_input_is_named_on_its_own() {
        use DiscoveryInput::*;
        const ALL: [DiscoveryInput; 3] = [ToolRegistry, Orchestrator, DiscoveryEngine];

        assert!(
            discovery_loop_missing_inputs(true, true, true).is_empty(),
            "三样都在时不许说缺了什么"
        );

        for (i, want) in ALL.into_iter().enumerate() {
            let mut flags = [true, true, true];
            flags[i] = false;
            assert_eq!(
                discovery_loop_missing_inputs(flags[0], flags[1], flags[2]),
                vec![want],
                "只缺 {} 时要恰好点名它、不多不少",
                want.name()
            );
        }

        assert_eq!(
            discovery_loop_missing_inputs(false, false, true),
            vec![ToolRegistry, Orchestrator],
            "缺两样就要出两行，不许合成一行"
        );
        assert_eq!(
            discovery_loop_missing_inputs(false, false, false),
            ALL.to_vec(),
            "三样都缺就三行都出"
        );

        let names: std::collections::HashSet<&str> = ALL.iter().map(|i| i.name()).collect();
        assert_eq!(
            names.len(),
            ALL.len(),
            "三个名字要互不相同，否则分不出是哪一样"
        );

        // 第 4 条：每一样的话里只许出现自己。合成一句（旧形状）在这一格上必红。
        let nouns = ["tool registry", "orchestrator", "discovery engine"];
        for (i, input) in ALL.into_iter().enumerate() {
            let why = input.why();
            assert!(
                why.contains(nouns[i]),
                "{} 的话里点不出自己，读的人对不上是哪一样：{why}",
                input.name()
            );
            for (j, noun) in nouns.iter().enumerate() {
                if i != j {
                    assert!(
                        !why.contains(noun),
                        "{} 的话里捎带了 {noun} —— 把三种缺法合成一句正是被替掉的形状：{why}",
                        input.name()
                    );
                }
            }
        }
    }

    #[test]
    fn memory_disabled_env_allows_strict_persistence_without_a_memory_backend() {
        for value in ["false", "0", " FALSE ", "0 "] {
            assert!(
                memory_disabled_value(value),
                "{value:?} should disable memory"
            );
        }
        for value in ["true", "1", "yes", ""] {
            assert!(
                !memory_disabled_value(value),
                "{value:?} should not disable memory"
            );
        }
    }
}
