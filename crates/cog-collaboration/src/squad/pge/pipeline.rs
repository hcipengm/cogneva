//! PGE Pipeline mode: Planner → Generator → Evaluator with optional
//! Generator feedback loop.
//! ```text
//! Planner ──▶ Generator ──▶ Evaluator
//!                ▲             │
//!                └─────────────┘
//!              (local repair feedback)
//! ```
//! Rules enforced by this module:
//! - Planner produces the specification; it is not questioned by the Generator.
//! - Generator can receive evaluator feedback and attempt local repairs while
//!   the plan remains fixed.
//! - Evaluator cannot mutate the artifact — it only emits [`EvaluationResult`].
//! - When local repair is exhausted, the pipeline performs a global reset
//!   (re-runs the Planner) and keeps going until the terminal holds or the
//!   stall detector says no attempt is buying progress — there is no attempt cap.

use crate::actors::{EvaluatorActor, GeneratorActor, PlannerActor};
use crate::squad::pge::stall::{
    degenerate_loop_feedback, progress_signals_from_evaluation, StallDetector, StallVerdict,
    STALL_THRESHOLD,
};
use crate::squad::pge::types::{
    EvaluationResult, GeneratorOutput, LocalRepairAttempt, PlannerOutput, Verdict,
};

/// Configuration for [`PgePipeline`].
#[derive(Debug)]
pub struct PgePipelineConfig {
    /// Maximum number of full Planner→Generator→Evaluator passes before
    /// returning the last attempt regardless of evaluator outcome.
    /// this is exposed so callers and orchestrators can record/respect it.
    /// Maximum number of local repair attempts within a single full pass.
    /// When the evaluator fails, the feedback is sent back to the generator
    /// while the plan remains unchanged. 0 disables local repair.
    pub local_repair_max: u32,
    /// Consecutive non-progress attempts that declare the run a degenerate
    /// loop (evaluation score and criteria both flat) and stop it early. The
    /// criterion is whether spend buys progress, never a flat spend cap.
    /// 0 disables stall detection.
    pub stall_threshold: u32,
}

// 三次完整重跑：一次重跑是重规划、重生成、重评审，评审还带一遍独立复核；
// 第三次仍然不过，说明问题不在一次生成的抖动里。
// cap: fixed — 三次：每次重跑都带独立复核，第三次不过就不是抖动了
// keep: 删掉后把非抖动当成抖动放过，或把抖动当成真坏；由「三次不过就不是抖动了」兜住

impl Default for PgePipelineConfig {
    fn default() -> Self {
        Self {
            // cap: fixed — 0 是哨兵不是旋钮：没写＝这个配置不打开局部修复，真正的上限由 PgeSettings 给
            // keep: 删掉这个界：0 是哨兵不是旋钮：没写＝这个配置不打开局部修复，真正的上限由 PgeSettings 给
            // not-a-bound: 0 是哨兵不是旋钮：没写＝这个配置不打开局部修复，真正的上限由 PgeSettings 给
            local_repair_max: 0,
            stall_threshold: STALL_THRESHOLD,
        }
    }
}

/// Single pass through Planner → Generator → Evaluator.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PgePipelineAttempt {
    pub attempt: u32,
    pub plan: PlannerOutput,
    pub generation: GeneratorOutput,
    pub evaluation: EvaluationResult,
    /// Local repair cycles performed within this attempt.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub local_repairs: Vec<LocalRepairAttempt>,
}

/// Final result of a [`PgePipeline::execute_task`] run.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PgePipelineResult {
    /// Total number of attempts executed.
    pub attempts: u32,
    /// Whether the final evaluator pass returned `passed == true`.
    pub passed: bool,
    /// Plan from the final attempt.
    pub final_plan: PlannerOutput,
    /// Generation from the final attempt.
    pub final_generation: GeneratorOutput,
    /// Evaluation from the final attempt.
    pub final_evaluation: EvaluationResult,
    /// Full attempt history, ordered oldest → newest.
    pub history: Vec<PgePipelineAttempt>,
    /// The composed cause when this run ended on a deterministic
    /// environment/protocol failure, `None` when it ended any other way.
    /// It names the role that actually failed, which is not always the
    /// generator: a planner that spent its own iteration budget ends the run
    /// before any generation happens, and a reader that re-derives the cause
    /// from `final_generation` alone blames the generator for a run it never
    /// took part in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_reason: Option<String>,
}

/// Linear Planner → Generator → Evaluator orchestrator with optional
/// Generator local repair feedback.
/// On evaluator failure the pipeline first tries to repair the generation
/// while keeping the plan fixed, up to [`PgePipelineConfig::local_repair_max`]
/// times. Only when local repair is exhausted does it perform a global reset
/// (re-run the Planner); the loop itself has no attempt cap — its exits are the
/// terminal holding, a deterministic environment failure, or the stall detector.
/// The intake a planner-written design-document draft goes through before
/// generation. Returning `Ok(true)` holds the task until projection; `Ok(false)`
/// means the task already carries the verified reference and may proceed.
#[async_trait::async_trait]
pub trait DesignDocDraftHandler: Send + Sync {
    async fn handle(
        &self,
        draft: &crate::squad::pge::types::DesignDocDraft,
    ) -> cog_core::SFResult<bool>;
}

pub struct PgePipeline {
    config: PgePipelineConfig,
    archive: Option<GenerationArchive>,
    surface_adapters: cog_core::contract::observable_surface::SurfaceAdapterRegistry,
    design_doc_draft_handler: Option<std::sync::Arc<dyn DesignDocDraftHandler>>,
}

impl std::fmt::Debug for PgePipeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PgePipeline")
            .field("config", &self.config)
            .field("surface_adapters", &self.surface_adapters)
            .field(
                "design_doc_draft_handler",
                &self.design_doc_draft_handler.is_some(),
            )
            .finish()
    }
}

/// Where each stage of a task's run is written down as it is produced.
///
/// A run is a chain of up to seven inference calls, and every one of them
/// produces something the next one consumes and nobody can rebuild for free.
/// Keeping them only in memory means a run that dies halfway — an upstream
/// quota running out between two calls is the observed case — throws away
/// everything it had already paid for, and the next pass over the same task
/// buys the same bytes again.
///
/// One row per `(task, generation, repair iteration, stage)`. The row is
/// rewritten when the same stage is reached a second time, so a reader always
/// finds how far this generation got without having to ask the process that
/// wrote it — and the next pass over the same task starts from there instead of
/// buying the same bytes again.
///
/// The rows live in the same database as the change ledger, keyed by the task's
/// own id, which a dispatched change already fixes from its identity. The
/// previous form of this kept one file per generation on the evolution volume;
/// a local volume is bound to the node it was written on and invisible to every
/// reader except the process that owns the directory.
#[derive(Clone)]
pub struct GenerationArchive {
    store: std::sync::Arc<dyn cog_core::PgeStageStore>,
    /// 读阶段正本的入口：索引里只有 call_id，阶段输出按它从 `llm_call` 现算。
    events: Option<std::sync::Arc<dyn cog_core::EventStore>>,
    task_id: String,
}

impl std::fmt::Debug for GenerationArchive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GenerationArchive")
            .field("task_id", &self.task_id)
            .finish_non_exhaustive()
    }
}

/// What an earlier pass over this task already bought for one generation.
///
/// Three independent halves, because a run can stop between any two of them: a
/// plan with no generation is a planner that was paid for and a generator that
/// never reached its upstream, and the next pass should buy only the second.
/// Repairs are kept beside the initial attempt because each one is another paid
/// generation and verdict on the same request.
#[derive(Default)]
struct ResumedAttempt {
    plan: Option<PlannerOutput>,
    initial: ResumedStage,
    repairs: std::collections::BTreeMap<u32, ResumedStage>,
}

/// One generation and the verdict it received, if either was reached.
#[derive(Default, Clone)]
struct ResumedStage {
    generation: Option<GeneratorOutput>,
    evaluation: Option<EvaluationResult>,
}

/// 一次角色调用的任务副本：只多带一个隐藏阶段标记，运行入口读出后从提示里摘掉，
/// 盖在 `llm_call` 的定位字段上。
fn stage_marker(task: &cog_core::Task, attempt: u32, repair: u32, stage: &str) -> String {
    format!(
        "task={};gen={};repair={};stage={};req={}",
        task.id,
        attempt,
        repair,
        stage,
        GenerationArchive::request_sha256(task)
    )
}

fn task_at_stage(task: &cog_core::Task, attempt: u32, repair: u32, stage: &str) -> cog_core::Task {
    let mut staged = task.clone();
    if let Some(fields) = staged.input.as_object_mut() {
        fields.insert(
            cog_core::INPUT_CALL_STAGE.to_string(),
            serde_json::json!(stage_marker(task, attempt, repair, stage)),
        );
    }
    staged
}

async fn stage_call_value(
    events: &std::sync::Arc<dyn cog_core::EventStore>,
    task: &cog_core::Task,
    attempt: u32,
    repair: u32,
    stage: &str,
) -> Option<serde_json::Value> {
    let marker = stage_marker(task, attempt, repair, stage);
    match events.llm_call_for_stage(&task.id, &marker).await {
        Ok(Some(call)) => cog_core::role_result_from_call(&call),
        Ok(None) => None,
        Err(e) => {
            tracing::warn!(task_id = %task.id, stage = %marker, error = %e, "could not look up the stage call by its marker");
            None
        }
    }
}

/// 这一轮已经钉住的工作集：条目与任务事实一起交给完成判，不再让管线从
/// 计划或任务输入反推批次。
#[derive(Clone, Copy)]
struct FixedBatch<'a> {
    items: &'a [cog_core::contract::task_cells::TaskCells],
    tasks: &'a [cog_core::Task],
}

#[derive(Clone, Copy)]
struct CompletionBoundary<'a> {
    items: &'a [cog_core::contract::task_cells::TaskCells],
    batch_tasks: Option<&'a [cog_core::Task]>,
}

/// Where an attempt's plan comes from.
///
/// Two shapes, because they are two different facts: a planner works the
/// request's shape out and can fail to reach its upstream, while a declared scope
/// is stated by the request and has no upstream to reach. Carrying both in one
/// `Option` would make "no planner and no declaration" representable, and every
/// reader would then have to decide for itself what that means.
#[derive(Clone, Copy)]
pub enum PlanScope<'a> {
    /// A planner agent writes the plan, once per attempt.
    Planned(&'a PlannerActor),
    /// The request states its own scope, so the plan stands for every attempt.
    Declared(&'a PlannerOutput),
}

impl PgePipeline {
    pub fn new(config: PgePipelineConfig) -> Self {
        Self {
            config,
            archive: None,
            surface_adapters:
                cog_core::contract::observable_surface::SurfaceAdapterRegistry::with_builtin(),
            design_doc_draft_handler: None,
        }
    }

    /// Attach the intake for a planner-written design-document draft.
    pub fn with_design_doc_draft_handler(
        mut self,
        handler: std::sync::Arc<dyn DesignDocDraftHandler>,
    ) -> Self {
        self.design_doc_draft_handler = Some(handler);
        self
    }

    /// Register the observation adapters this run resolves declared surfaces through.
    pub fn with_surface_adapters(
        mut self,
        adapters: cog_core::contract::observable_surface::SurfaceAdapterRegistry,
    ) -> Self {
        self.surface_adapters = adapters;
        self
    }

    /// The registered observation adapters this pipeline judges surfaces with.
    ///
    /// The pre-batch criterion review uses the same registry as completion
    /// judgement, so a custom adapter cannot pass one gate and fail the other.
    pub fn surface_adapters(
        &self,
    ) -> &cog_core::contract::observable_surface::SurfaceAdapterRegistry {
        &self.surface_adapters
    }

    /// Write every stage product to `store` the moment it is produced.
    ///
    /// `task_id` is the task the run is on behalf of, which is not the id of
    /// the throwaway request each pass is issued under: the record is read
    /// later to answer "what did this task's run produce", and the per-pass id
    /// answers no such question.
    pub fn with_stage_store(
        mut self,
        store: std::sync::Arc<dyn cog_core::PgeStageStore>,
        task_id: impl Into<String>,
    ) -> Self {
        self.archive = Some(GenerationArchive {
            store,
            events: None,
            task_id: task_id.into(),
        });
        self
    }

    /// 接上事件流读面：续跑时按索引里的 `call_id` 取回原响应并重算阶段输出；
    /// 索引本身不保存任何解析后的 product。
    pub fn with_llm_events(mut self, events: std::sync::Arc<dyn cog_core::EventStore>) -> Self {
        if let Some(archive) = self.archive.as_mut() {
            archive.events = Some(events);
        }
        self
    }

    /// 把一个阶段的产物写下来，供本次运行之外的读者取用。
    ///
    /// 写失败不终止运行：这份记录是这次生成多出来的一份保险，不是运行的前置条件，
    /// 为它放弃一份已经付费的 diff 就本末倒置了。但失败要留下一条具名日志，
    /// 否则「以为存了」与「存了」在任何读数上都没有分别。
    async fn archive_stage(
        &self,
        task: &cog_core::Task,
        attempt: u32,
        repair_iteration: u32,
        stage: cog_core::PgeStage,
        call_id: Option<String>,
        output: Option<&str>,
    ) {
        let Some(archive) = self.archive.as_ref() else {
            return;
        };
        let Some(call_id) = call_id else {
            // 没有调用身份就没有可指向的正本：不编一个、不存解析结果。
            tracing::debug!(
                task_id = %archive.task_id,
                attempt,
                repair_iteration,
                stage = stage.as_str(),
                "no canonical call_id for this stage; nothing indexed"
            );
            return;
        };
        let record = cog_core::PgeStageCall {
            task_id: archive.task_id.clone(),
            generation: attempt,
            repair_iteration,
            stage,
            request_sha256: GenerationArchive::request_sha256(task),
            change_identity: task
                .input
                .get(cog_core::INPUT_CHANGE_IDENTITY)
                .filter(|v| !v.is_null())
                .cloned(),
            call_id,
            output_oid: None,
            output_sha256: None,
            output_bytes: None,
        };
        let stored = match output {
            Some(text) => archive.store.record_output(&record, text.as_bytes()).await,
            None => archive.store.record(&record).await,
        };
        match stored {
            Ok(()) => tracing::debug!(
                task_id = %archive.task_id,
                attempt,
                repair_iteration,
                stage = stage.as_str(),
                "stage call indexed"
            ),
            Err(e) => tracing::warn!(
                task_id = %archive.task_id,
                attempt,
                repair_iteration,
                stage = stage.as_str(),
                error = %e,
                "could not index this stage's call; a later pass over this task will buy it again"
            ),
        }
    }

    async fn archive_plan(&self, task: &cog_core::Task, attempt: u32, call_id: Option<String>) {
        self.archive_stage(task, attempt, 0, cog_core::PgeStage::Planned, call_id, None)
            .await;
    }

    async fn archive_generation(
        &self,
        task: &cog_core::Task,
        attempt: u32,
        repair_iteration: u32,
        generation: &GeneratorOutput,
        call_id: Option<String>,
        content_override: Option<&str>,
    ) {
        if generation.is_empty_envelope() {
            return;
        }
        self.archive_stage(
            task,
            attempt,
            repair_iteration,
            cog_core::PgeStage::Generated,
            call_id,
            content_override,
        )
        .await;
    }

    async fn archive_evaluation(
        &self,
        task: &cog_core::Task,
        attempt: u32,
        repair_iteration: u32,
        generation: &GeneratorOutput,
        evaluation: &EvaluationResult,
        call_id: Option<String>,
    ) {
        if generation.is_empty_envelope() {
            return;
        }
        // 确定性判词（没有模型调用）不建索引：下次重算零成本，不该多一行。
        if evaluation.is_terminal_env_failure() {
            return;
        }
        self.archive_stage(
            task,
            attempt,
            repair_iteration,
            cog_core::PgeStage::Evaluated,
            call_id,
            None,
        )
        .await;
    }

    /// What an earlier pass over this task already bought for this generation.
    ///
    /// Only reused when the request is the same one recorded: the same task id
    /// can be re-issued against a different goal, and a generation produced for
    /// the previous one is not an answer to this one. The comparison is over the
    /// request's hash, which is what the row keeps — the request text itself is
    /// in the exchange ledger, not copied onto every stage row.
    ///
    /// A read that fails is treated as "nothing to resume", with a log: a store
    /// that is briefly unreachable must cost a run its savings, not its result.
    async fn archived_attempt(
        &self,
        task: &cog_core::Task,
        attempt: u32,
    ) -> Option<ResumedAttempt> {
        let archive = self.archive.as_ref()?;
        let events = archive.events.as_ref()?;
        let rows = match archive.store.generation(&archive.task_id, attempt).await {
            Ok(rows) => rows,
            Err(e) => {
                tracing::warn!(
                    task_id = %archive.task_id,
                    attempt,
                    error = %e,
                    "could not read the stage index for this generation; \
                     this pass buys its plan and diff again"
                );
                return None;
            }
        };
        let want = GenerationArchive::request_sha256(task);
        let goal = task
            .input
            .get("goal")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(task.id.as_str());
        let mut resumed = ResumedAttempt::default();
        // Rows arrive in the order they were reached (repair iteration, then
        // stage). Each row names the canonical `llm_call`; its response is parsed
        // again here instead of trusting a second stored copy.
        for row in rows.iter().filter(|row| row.request_sha256 == want) {
            let record = match events.llm_call_by_id(&row.call_id).await {
                Ok(Some(record)) => record,
                Ok(None) => continue,
                Err(e) => {
                    tracing::warn!(
                        task_id = %archive.task_id,
                        call_id = %row.call_id,
                        error = %e,
                        "could not load the canonical call behind a stage index row; skipping it"
                    );
                    continue;
                }
            };
            let Some(value) = cog_core::role_result_from_call(&record) else {
                continue;
            };
            let value = if row.stage == cog_core::PgeStage::Generated && row.output_oid.is_some() {
                match archive.store.output(row).await {
                    Ok(Some(bytes)) => serde_json::json!({
                        "content": String::from_utf8_lossy(&bytes),
                    }),
                    Ok(None) => value,
                    Err(e) => {
                        tracing::warn!(task_id = %archive.task_id, call_id = %row.call_id, error = %e, "could not read the harvested stage output; falling back to the call response");
                        value
                    }
                }
            } else {
                value
            };
            match row.stage {
                cog_core::PgeStage::Planned => {
                    resumed.plan = Some(crate::squad::pge::parse_planner_output(&value, goal));
                }
                cog_core::PgeStage::Generated => {
                    let generation = crate::squad::pge::parse_generator_output(&value);
                    let generation = (!generation.is_empty_envelope()).then_some(generation);
                    let slot = if row.repair_iteration == 0 {
                        &mut resumed.initial
                    } else {
                        resumed.repairs.entry(row.repair_iteration).or_default()
                    };
                    slot.generation = generation;
                    slot.evaluation = None;
                }
                cog_core::PgeStage::Evaluated => {
                    let plan = resumed.plan.clone().unwrap_or_else(|| PlannerOutput {
                        definition: None,
                        summary: String::new(),
                        plan: serde_json::json!({}),
                        sub_tasks: Vec::new(),
                        acceptance_criteria: Vec::new(),
                        targets: Vec::new(),
                        items: Vec::new(),
                        design_doc_draft: None,
                    });
                    let mut evaluation =
                        crate::squad::pge::types::completion_evaluation_from_answer(
                            &value,
                            &plan.items,
                        );
                    let slot = if row.repair_iteration == 0 {
                        &mut resumed.initial
                    } else {
                        resumed.repairs.entry(row.repair_iteration).or_default()
                    };
                    if let Some(generation) = slot.generation.as_ref() {
                        evaluation.enforce_change_artifact_integrity(
                            generation.change_artifact_defect(task),
                        );
                        slot.evaluation = Some(evaluation);
                    }
                }
            }
        }
        // 索引行可能因进程死在「调用已落盘、索引未写」之间而缺失；阶段标记写在
        // `llm_call` 自身属性上，按同一（task, generation, repair, stage, req）兜底找。
        if resumed.plan.is_none() {
            if let Some(value) = stage_call_value(events, task, attempt, 0, "planned").await {
                resumed.plan = Some(crate::squad::pge::parse_planner_output(&value, goal));
            }
        }
        let plan_items = resumed
            .plan
            .as_ref()
            .map(|plan| plan.items.clone())
            .unwrap_or_default();
        for repair_iteration in 0..=self.config.local_repair_max {
            let missing_generation = if repair_iteration == 0 {
                resumed.initial.generation.is_none()
            } else {
                resumed
                    .repairs
                    .get(&repair_iteration)
                    .is_none_or(|slot| slot.generation.is_none())
            };
            if missing_generation {
                if let Some(value) =
                    stage_call_value(events, task, attempt, repair_iteration, "generated").await
                {
                    let generation = crate::squad::pge::parse_generator_output(&value);
                    if !generation.is_empty_envelope() {
                        let slot = if repair_iteration == 0 {
                            &mut resumed.initial
                        } else {
                            resumed.repairs.entry(repair_iteration).or_default()
                        };
                        slot.generation = Some(generation);
                        slot.evaluation = None;
                    }
                }
            }
            let has_generation = if repair_iteration == 0 {
                resumed.initial.generation.is_some()
            } else {
                resumed
                    .repairs
                    .get(&repair_iteration)
                    .is_some_and(|slot| slot.generation.is_some())
            };
            let missing_evaluation = if repair_iteration == 0 {
                resumed.initial.evaluation.is_none()
            } else {
                resumed
                    .repairs
                    .get(&repair_iteration)
                    .is_none_or(|slot| slot.evaluation.is_none())
            };
            if has_generation && missing_evaluation {
                if let Some(value) =
                    stage_call_value(events, task, attempt, repair_iteration, "evaluated").await
                {
                    let mut evaluation =
                        crate::squad::pge::types::completion_evaluation_from_answer(
                            &value,
                            &plan_items,
                        );
                    let slot = if repair_iteration == 0 {
                        &mut resumed.initial
                    } else {
                        resumed.repairs.entry(repair_iteration).or_default()
                    };
                    if let Some(generation) = slot.generation.as_ref() {
                        evaluation.enforce_change_artifact_integrity(
                            generation.change_artifact_defect(task),
                        );
                        slot.evaluation = Some(evaluation);
                    }
                }
            }
        }
        (resumed.plan.is_some()
            || resumed.initial.generation.is_some()
            || resumed
                .repairs
                .values()
                .any(|repair| repair.generation.is_some()))
        .then_some(resumed)
    }

    /// Build the failing result for a deterministic environment/protocol
    /// failure: a synthesized zero-score evaluation marks the attempt, and
    /// the feedback prefix lets outer loops (Ralph, squad escalation)
    /// recognize the failure as terminal without re-parsing the generation.
    ///
    /// The cause travels in [`PgePipelineResult::terminal_reason`] and in the
    /// evaluation's feedback — never in `final_generation`. That field may
    /// hold a placeholder written here for a role that never ran, so it is
    /// structurally identical to a real empty output and cannot be told apart
    /// by inspection: a reader that re-derives the cause from it reports the
    /// wrong role.
    fn terminal_result(
        attempt: u32,
        plan: PlannerOutput,
        generation: GeneratorOutput,
        explicit_reason: Option<String>,
        mut history: Vec<PgePipelineAttempt>,
    ) -> PgePipelineResult {
        // 谁先坏谁的原因优先，调用方知道得最清楚，其次才按链路顺序回落。
        // 计划侧优先于生成侧：本轮 planner 都没到上游时，拿生成侧兜底文案会把
        // 责任记在一个从未被调用过的生成器头上。
        let declared = explicit_reason
            .or_else(|| plan.terminal_env_failure_reason())
            .or_else(|| generation.terminal_env_failure_reason())
            .unwrap_or_else(crate::squad::pge::types::unnamed_terminal_reason);
        let evaluation = EvaluationResult {
            verdict: Verdict::Fail,
            // 声明这次运行按终止性环境故障处置；边界会不会把它记成同一分类，
            // 由分类可达性自查比对（声明过却从未被记录 = 分类被丢了）。声明的
            // 分类由这段文本自己给出，不在调用点再写一遍。
            feedback: crate::squad::classify::declare_for(declared.clone()),
            score: Some(0),
            criteria: Vec::new(),
            details: None,
        };
        history.push(PgePipelineAttempt {
            attempt,
            plan: plan.clone(),
            generation: generation.clone(),
            evaluation: evaluation.clone(),
            local_repairs: Vec::new(),
        });
        PgePipelineResult {
            attempts: history.len() as u32,
            passed: false,
            final_plan: plan,
            final_generation: generation,
            final_evaluation: evaluation,
            history,
            terminal_reason: Some(declared),
        }
    }

    /// 完成判的接线：判词由 [`EvaluatorActor::completion_evaluation`] 合成，这里只
    /// 补上这一族自己的确定性完整性检查（交付物是不是一个可应用的改动）。
    #[cfg(test)]
    async fn judge_completion(
        evaluator: &EvaluatorActor,
        goal: &str,
        plan: &PlannerOutput,
        task: &cog_core::Task,
        generation: &GeneratorOutput,
        context: &serde_json::Value,
    ) -> EvaluationResult {
        let registry =
            cog_core::contract::observable_surface::SurfaceAdapterRegistry::with_builtin();
        Self::judge_completion_with(
            &registry,
            evaluator,
            goal,
            plan,
            task,
            generation,
            context,
            CompletionBoundary {
                items: &plan.items,
                batch_tasks: None,
            },
        )
        .await
        .0
    }

    #[allow(clippy::too_many_arguments)]
    async fn judge_completion_with(
        registry: &cog_core::contract::observable_surface::SurfaceAdapterRegistry,
        evaluator: &EvaluatorActor,
        goal: &str,
        plan: &PlannerOutput,
        task: &cog_core::Task,
        generation: &GeneratorOutput,
        context: &serde_json::Value,
        boundary: CompletionBoundary<'_>,
    ) -> (EvaluationResult, Option<String>) {
        let fixed_batch = boundary.batch_tasks.is_some();
        let mut surfaces = match boundary.batch_tasks {
            Some(batch_tasks) => batch_tasks
                .iter()
                .flat_map(cog_core::Task::observable_surfaces)
                .collect(),
            None => task.observable_surfaces(),
        };
        for sub_task in &plan.sub_tasks {
            if !fixed_batch || boundary.items.iter().any(|item| item.id == sub_task.id) {
                surfaces.extend(cog_core::contract::observable_surface::surfaces_from_input(
                    &sub_task.input,
                ));
            }
        }
        if let Some(reason) = registry.unmeasured_reason(&surfaces) {
            return (
                EvaluationResult {
                    verdict: Verdict::Fail,
                    feedback: reason,
                    score: Some(0),
                    criteria: Vec::new(),
                    details: None,
                },
                None,
            );
        }
        let artifacts: Vec<(String, String, String)> = generation
            .change_diff()
            .map(|diff| {
                vec![(
                    "content".to_string(),
                    "change".to_string(),
                    diff.to_string(),
                )]
            })
            .unwrap_or_default();
        let world = cog_core::contract::observable_surface::SurfaceWorld {
            artifacts: &artifacts,
            before: context.get("surface_before"),
            after: context.get("surface_after"),
            root: None,
            task_input: &task.input,
        };
        let observations = match registry.observe_all(&surfaces, &world) {
            Ok(observations) => observations,
            Err(reason) => {
                return (
                    EvaluationResult {
                        verdict: Verdict::Fail,
                        feedback: reason,
                        score: Some(0),
                        criteria: Vec::new(),
                        details: None,
                    },
                    None,
                )
            }
        };
        let changed_any = observations.iter().any(|observation| observation.changed);
        let in_scope_any = observations
            .iter()
            .any(|observation| observation.changed && observation.changed_in_scope);
        let content_non_empty = match &generation.content {
            serde_json::Value::Null => false,
            serde_json::Value::String(text) => !text.trim().is_empty(),
            serde_json::Value::Array(items) => !items.is_empty(),
            serde_json::Value::Object(map) => !map.is_empty(),
            _ => true,
        };
        let non_empty_deliverable = content_non_empty;
        if !non_empty_deliverable && !changed_any {
            return (
                EvaluationResult {
                    verdict: Verdict::Fail,
                    feedback: "empty_output: the run handed back no non-empty deliverable and no observable change".into(),
                    score: Some(0),
                    criteria: Vec::new(),
                    details: None,
                },
                None,
            );
        }
        if !observations.is_empty() && !changed_any && non_empty_deliverable {
            return (
                EvaluationResult {
                    verdict: Verdict::Fail,
                    feedback: "unchanged_from_baseline: the delivered change did not move any declared observable surface".into(),
                    score: Some(0),
                    criteria: Vec::new(),
                    details: None,
                },
                None,
            );
        }
        if !observations.is_empty() && changed_any && !in_scope_any {
            let detail = observations
                .iter()
                .find_map(|observation| observation.detail.clone())
                .unwrap_or_else(|| {
                    format!(
                        "the change is outside declared surfaces {:?}",
                        surfaces
                            .iter()
                            .map(|surface| surface.selector.clone())
                            .collect::<Vec<_>>()
                    )
                });
            return (
                EvaluationResult {
                    verdict: Verdict::Fail,
                    feedback: format!("out_of_scope: {detail}"),
                    score: Some(0),
                    criteria: Vec::new(),
                    details: None,
                },
                None,
            );
        }
        let change_fingerprint = if !surfaces.is_empty() {
            Some(cog_core::contract::observable_surface::combined_fingerprint(&observations))
        } else {
            None
        };
        if let Some(fingerprint) = change_fingerprint {
            let baseline_changed_paths: Vec<String> = context
                .get("baseline_changed_paths")
                .and_then(|value| value.as_array())
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            if let Some(cached) = context.get("cached_completion_review") {
                let cache_task_id = context
                    .get("_completion_task_id")
                    .and_then(|v| v.as_str())
                    .filter(|id| !id.trim().is_empty())
                    .unwrap_or(&task.id);
                let cache_terminal = context
                    .get("_completion_terminal")
                    .and_then(|v| v.as_str())
                    .filter(|text| !text.trim().is_empty())
                    .unwrap_or(&task.terminal);
                let same_identity =
                    cog_core::contract::observable_surface::cached_completion_review_matches(
                        cached,
                        cache_task_id,
                        cache_terminal,
                        &fingerprint,
                    );
                let baseline_untouched =
                    !cog_core::contract::observable_surface::baseline_move_affects_task(
                        task,
                        &baseline_changed_paths,
                    );
                let single_task_batch = boundary
                    .batch_tasks
                    .map(|tasks| tasks.len() == 1)
                    .unwrap_or(true);
                if same_identity
                    && baseline_untouched
                    && single_task_batch
                    && !boundary.items.is_empty()
                {
                    if let Ok(reused) = serde_json::from_value::<
                        crate::squad::pge::types::EvaluationResult,
                    >(cached.clone())
                    {
                        return (reused, None);
                    }
                }
            }
        }
        let deliverable = serde_json::json!({ "content": generation.content });
        let model_called = !boundary.items.is_empty();
        let mut evaluation = evaluator
            .completion_evaluation_with_deliverable_and_design_docs(
                goal,
                boundary.items,
                plan.definition.as_deref(),
                &task.design_docs,
                Some(&deliverable),
            )
            .await;
        evaluation.enforce_change_artifact_integrity(generation.change_artifact_defect(task));
        let call_id = model_called
            .then(|| evaluator.last_call_id(&task.id))
            .flatten();
        (evaluation, call_id)
    }

    /// Run the pipeline with a structured [`cog_core::Task`] instead of a plain `goal` string.
    /// This is the preferred entry point for new code.
    pub async fn execute_task(
        &self,
        task: &cog_core::Task,
        context: serde_json::Value,
        planner: &PlannerActor,
        generator: &GeneratorActor,
        evaluator: &EvaluatorActor,
    ) -> PgePipelineResult {
        self.execute(
            task,
            context,
            PlanScope::Planned(planner),
            None,
            generator,
            evaluator,
        )
        .await
    }

    /// Run the pipeline on a request that declares its own scope: no planner.
    ///
    /// The declared plan stands for every attempt. There is no planner output a
    /// reset could replace — the scope of a request does not change between
    /// attempts, and a stage that would restate it is the cost this path exists
    /// to avoid.
    pub async fn execute_declared_scope(
        &self,
        task: &cog_core::Task,
        context: serde_json::Value,
        declared_plan: &PlannerOutput,
        generator: &GeneratorActor,
        evaluator: &EvaluatorActor,
    ) -> PgePipelineResult {
        self.execute(
            task,
            context,
            PlanScope::Declared(declared_plan),
            None,
            generator,
            evaluator,
        )
        .await
    }

    /// Run the pipeline against the batch already pinned from task facts. The
    /// generator and every completion check see these cells and task surfaces;
    /// a later planner or a narrower plan cannot replace them.
    #[allow(clippy::too_many_arguments)]
    pub async fn execute_declared_batch(
        &self,
        task: &cog_core::Task,
        context: serde_json::Value,
        declared_plan: &PlannerOutput,
        batch_items: &[cog_core::contract::task_cells::TaskCells],
        batch_tasks: &[cog_core::Task],
        generator: &GeneratorActor,
        evaluator: &EvaluatorActor,
    ) -> PgePipelineResult {
        self.execute(
            task,
            context,
            PlanScope::Declared(declared_plan),
            Some(FixedBatch {
                items: batch_items,
                tasks: batch_tasks,
            }),
            generator,
            evaluator,
        )
        .await
    }

    /// The Pipeline body, told where an attempt's plan comes from.
    ///
    /// The plan source is a parameter rather than a flag on the config because it
    /// decides whether a planner exists at all: a run without one has no planner
    /// to reach for, and a branch that had to check "is there a planner" on every
    /// use would leave that answer unenforced everywhere it mattered.
    async fn execute(
        &self,
        task: &cog_core::Task,
        _context: serde_json::Value,
        scope: PlanScope<'_>,
        fixed_batch: Option<FixedBatch<'_>>,
        generator: &GeneratorActor,
        evaluator: &EvaluatorActor,
    ) -> PgePipelineResult {
        let mut history: Vec<PgePipelineAttempt> = Vec::new();
        let mut last_evaluation: Option<EvaluationResult> = None;
        let mut last_generation: Option<GeneratorOutput> = None;
        let mut stall = StallDetector::new(self.config.stall_threshold);

        for attempt in 1.. {
            // 重入：这一代上一次已经买过的计划、生成与判词都记在库里。上游在半路
            // 断掉时，付过钱的东西不该跟着进程一起没——这一次从记录接着跑，
            // 不重买一遍。
            let resumed = self.archived_attempt(task, attempt).await;
            if resumed.is_some() {
                tracing::info!(
                    task_id = %task.id,
                    attempt,
                    "re-entering this generation from what the last pass recorded"
                );
            }

            // Stage 1: Planner — or, on a declared scope, the plan the request
            // already states.
            let mut plan_call_id = None;
            let mut plan = match resumed.as_ref().and_then(|r| r.plan.clone()) {
                Some(plan) => plan,
                None => match scope {
                    PlanScope::Planned(planner) => {
                        let staged_task = task_at_stage(task, attempt, 0, "planned");
                        let plan = planner
                            .plan(
                                &staged_task,
                                attempt,
                                last_evaluation.as_ref().map(|e| e.feedback.as_str()),
                                last_evaluation.as_ref().and_then(|e| e.score),
                                None,
                                None,
                            )
                            .await;
                        plan_call_id = planner.last_call_id(&task.id);
                        plan
                    }
                    PlanScope::Declared(declared) => (*declared).clone(),
                },
            };

            // 批次已在开工时钉死。计划可以提出做法与定义，但不能改写这一轮
            // 要判的待办；这里把同一批 cells 放回计划，后续每一通调用都只见它。
            if let Some(batch) = fixed_batch {
                plan.items = batch.items.to_vec();
            }

            // 计划侧的确定性环境失败：planner 的 prompt 没到上游，重试必然同样
            // 失败。在这里收口，既不白花一次生成，也不把一个空计划当成正常计划
            // 一路送进评估。（声明式计划没有上游可言，这一分支对它天然不成立。）
            if plan.is_terminal_env_failure() {
                tracing::warn!(
                    attempt,
                    "Planner reported terminal environment failure; aborting pipeline without generation"
                );
                // 生成器没被调用，这里是占位而非产出：真因由 plan 侧合成进
                // terminal_reason，读侧不能拿这个空生成反推是谁失败。
                let generation = GeneratorOutput::none();
                return Self::terminal_result(attempt, plan, generation, None, history);
            }

            // 计划一拿到就记下来：生成是这条链上最贵、也最可能没被问到的那一通，
            // 运行死在两者之间时，已经付过费的计划不该在下一趟里再买一次。
            self.archive_plan(task, attempt, plan_call_id).await;

            if let Some(draft) = plan.design_doc_draft.clone() {
                let generation = GeneratorOutput::none();
                let waiting = match self.design_doc_draft_handler.as_ref() {
                    Some(handler) => handler.handle(&draft).await,
                    None => Err(cog_core::SFError::Config(
                        "planner wrote a design doc draft but no writeback handler is configured"
                            .into(),
                    )),
                };
                match waiting {
                    Ok(true) => {
                        return Self::terminal_result(
                            attempt,
                            plan,
                            generation,
                            Some("awaiting_design_doc_projection".into()),
                            history,
                        );
                    }
                    Ok(false) => {}
                    Err(error) => {
                        return Self::terminal_result(
                            attempt,
                            plan,
                            generation,
                            Some(cog_core::contract::outcome::environment_error_content(
                                format!("design doc writeback failed: {error}"),
                            )),
                            history,
                        );
                    }
                }
            }

            // Stage 2: Generator (initial attempt).
            let prev_eval_json = last_evaluation
                .as_ref()
                .map(|e| serde_json::to_value(e).unwrap_or_default());
            let prev_gen_json = last_generation
                .as_ref()
                .map(|g| serde_json::to_value(g).unwrap_or_default());
            let plan_json = serde_json::to_value(&plan).unwrap_or_default();
            let mut generation_call_id = None;
            let mut generation_override = None;
            let mut generation = match resumed.as_ref().and_then(|r| r.initial.generation.clone()) {
                Some(generation) => generation,
                None => {
                    let staged_task = task_at_stage(task, attempt, 0, "generated");
                    let generation = generator
                        .generate(
                            &staged_task,
                            &plan_json,
                            attempt,
                            crate::actors::PreviousAttempt {
                                evaluation: prev_eval_json.as_ref(),
                                generation: prev_gen_json.as_ref(),
                                ..Default::default()
                            },
                            None,
                        )
                        .await;
                    generation_call_id = generator.last_call_id(&task.id);
                    generation_override = generator.last_content_override();
                    generation
                }
            };

            // Deterministic environment/protocol failure: the generator
            // produced nothing because tools never ran or the upstream cannot
            // honor the protocol. Skip the evaluator and all retries — every
            // further attempt must fail identically and only burns tokens.
            if generation.is_terminal_env_failure() {
                tracing::warn!(
                    attempt,
                    "Generator reported terminal environment failure; aborting pipeline without evaluation"
                );
                return Self::terminal_result(attempt, plan, generation, None, history);
            }

            // 信封在评估之前落盘：从这里往后每一通调用都可能因为上游配额耗尽而
            // 中断整条流水线，而中断带走的是内存里的这一份 generation。落盘放在
            // 评估之前，才有「下一通调用失败时 diff 已经在盘上」这个性质。
            self.archive_generation(
                task,
                attempt,
                0,
                &generation,
                generation_call_id.clone(),
                generation_override.as_deref(),
            )
            .await;

            // An empty envelope is not a terminal failure, and it is nothing to
            // spend an inference call on either: there is no artifact to judge,
            // so the evaluator's only possible answer is "there is nothing
            // here". Judge it deterministically under its own cause instead, and
            // hand the repair loop a name it can act on.
            let mut evaluation_call_id: Option<String> = None;
            let mut evaluation = if let Some(recorded) =
                resumed.as_ref().and_then(|r| r.initial.evaluation.clone())
            {
                // 上一次已经问过判词，而且它判的就是这一份生成。
                recorded
            } else if generation.is_empty_envelope() {
                tracing::warn!(
                    attempt,
                    "Generator returned an empty envelope; failing the attempt under its own cause instead of evaluating nothing"
                );
                crate::squad::pge::types::empty_envelope_evaluation()
            } else {
                // Stage 3: 完成判——对着每条的终态读这一轮的树。没有三格就没有
                // 可对的终态，直接把「先写三格」交回去，不花模型调用。
                let goal = _context
                    .get("goal")
                    .and_then(serde_json::Value::as_str)
                    .or_else(|| task.input.get("goal").and_then(serde_json::Value::as_str))
                    .unwrap_or_default()
                    .to_string();
                let staged_task = task_at_stage(task, attempt, 0, "evaluated");
                let (evaluation, call_id) = Self::judge_completion_with(
                    &self.surface_adapters,
                    evaluator,
                    &goal,
                    &plan,
                    &staged_task,
                    &generation,
                    &_context,
                    CompletionBoundary {
                        items: fixed_batch.map(|b| b.items).unwrap_or(&plan.items),
                        batch_tasks: fixed_batch.map(|b| b.tasks),
                    },
                )
                .await;
                evaluation_call_id = call_id;
                evaluation
            };

            // Same guard as the two above, on the third role: an evaluator that
            // ran out of iterations judged nothing, so repairing towards its
            // empty feedback and re-judging with the same budget both spend
            // without being able to conclude.
            if let Some(reason) = evaluation.terminal_env_failure_reason() {
                tracing::warn!(
                    attempt,
                    "Evaluator reported terminal environment failure; aborting pipeline without repair or retry"
                );
                return Self::terminal_result(
                    attempt,
                    plan.clone(),
                    generation,
                    Some(reason),
                    history,
                );
            }

            // 判词与它判的那份生成写在同一份记录里：读的人不会拿到一个没有对象
            // 的分数，重入时也不用再问一次。
            self.archive_evaluation(
                task,
                attempt,
                0,
                &generation,
                &evaluation,
                evaluation_call_id.clone(),
            )
            .await;

            let mut local_repairs: Vec<LocalRepairAttempt> = Vec::new();
            let mut repair_stall = StallDetector::new(self.config.stall_threshold);

            // Local repair loop: feed evaluator feedback back to generator.
            for repair_iteration in 1..=self.config.local_repair_max {
                if matches!(evaluation.verdict, Verdict::Pass) {
                    break;
                }

                let repair_feedback = evaluation.feedback.clone();
                let resumed_repair = resumed
                    .as_ref()
                    .and_then(|r| r.repairs.get(&repair_iteration))
                    .cloned();

                let mut repair_generation_call_id = None;
                let mut repair_generation_override = None;
                match resumed_repair.as_ref().and_then(|r| r.generation.clone()) {
                    Some(recorded) => generation = recorded,
                    None => {
                        let repair_eval_json =
                            serde_json::to_value(&evaluation).unwrap_or_default();
                        let repair_gen_json = serde_json::to_value(&generation).unwrap_or_default();
                        let staged_task =
                            task_at_stage(task, attempt, repair_iteration, "generated");
                        generation = generator
                            .generate(
                                &staged_task,
                                &plan_json,
                                attempt,
                                crate::actors::PreviousAttempt {
                                    evaluation: Some(&repair_eval_json),
                                    generation: Some(&repair_gen_json),
                                    repair_feedback: Some(&repair_feedback),
                                },
                                None,
                            )
                            .await;
                        repair_generation_call_id = generator.last_call_id(&task.id);
                        repair_generation_override = generator.last_content_override();

                        // Same terminal-failure guard as the initial generation: a
                        // repair that produced nothing for environment reasons must
                        // not be evaluated or retried.
                        if generation.is_terminal_env_failure() {
                            tracing::warn!(
                                attempt,
                                repair_iteration,
                                "Generator repair reported terminal environment failure; aborting pipeline"
                            );
                            return Self::terminal_result(
                                attempt,
                                plan.clone(),
                                generation,
                                None,
                                history,
                            );
                        }

                        // 与首轮同一条：修复出来的信封在下一次调用之前就落盘。
                        self.archive_generation(
                            task,
                            attempt,
                            repair_iteration,
                            &generation,
                            repair_generation_call_id.clone(),
                            repair_generation_override.as_deref(),
                        )
                        .await;
                    }
                }

                // Same rule as the initial generation: a repair that delivered
                // nothing is judged under its own cause, not spent on an
                // inference call that can only answer "there is nothing here".
                let mut repair_evaluation_call_id: Option<String> = None;
                evaluation = if let Some(recorded) =
                    resumed_repair.as_ref().and_then(|r| r.evaluation.clone())
                {
                    recorded
                } else if generation.is_empty_envelope() {
                    tracing::warn!(
                        attempt,
                        repair_iteration,
                        "Generator repair returned an empty envelope; failing the repair under its own cause"
                    );
                    crate::squad::pge::types::empty_envelope_evaluation()
                } else {
                    let goal = _context
                        .get("goal")
                        .and_then(serde_json::Value::as_str)
                        .or_else(|| task.input.get("goal").and_then(serde_json::Value::as_str))
                        .unwrap_or_default()
                        .to_string();
                    let staged_task = task_at_stage(task, attempt, repair_iteration, "evaluated");
                    let (evaluation, call_id) = Self::judge_completion_with(
                        &self.surface_adapters,
                        evaluator,
                        &goal,
                        &plan,
                        &staged_task,
                        &generation,
                        &_context,
                        CompletionBoundary {
                            items: fixed_batch.map(|b| b.items).unwrap_or(&plan.items),
                            batch_tasks: fixed_batch.map(|b| b.tasks),
                        },
                    )
                    .await;
                    repair_evaluation_call_id = call_id;
                    evaluation
                };

                if let Some(reason) = evaluation.terminal_env_failure_reason() {
                    tracing::warn!(
                        attempt,
                        repair_iteration,
                        "Evaluator reported terminal environment failure during repair; aborting pipeline"
                    );
                    return Self::terminal_result(
                        attempt,
                        plan.clone(),
                        generation,
                        Some(reason),
                        history,
                    );
                }

                // 修复出来的那一代同样把判词写在自己的记录里：重入时读到的是
                // 「这一代已经判过了」，而不是「还要再问一次」。
                if resumed_repair
                    .as_ref()
                    .and_then(|r| r.evaluation.as_ref())
                    .is_none()
                {
                    self.archive_evaluation(
                        task,
                        attempt,
                        repair_iteration,
                        &generation,
                        &evaluation,
                        repair_evaluation_call_id.clone(),
                    )
                    .await;
                }

                local_repairs.push(LocalRepairAttempt {
                    repair_iteration,
                    generation: generation.clone(),
                    evaluation: evaluation.clone(),
                    feedback: repair_feedback,
                });

                // Repair-level stall guard: repairs that buy no progress stop
                // early instead of burning the full local_repair_max budget.
                if !matches!(evaluation.verdict, Verdict::Pass)
                    && matches!(
                        repair_stall.observe(progress_signals_from_evaluation(&evaluation),),
                        StallVerdict::Stalled
                    )
                {
                    tracing::warn!(
                        attempt,
                        repair_iteration,
                        "degenerate repair loop detected; stopping local repairs early"
                    );
                    break;
                }
            }

            // 复核这一问已经并入第三段：完成判本身就是另一次调用，对着终态读同一棵树。
            // 再买一次同题复核，问的是同一份字节、同一段描述，答的还是同一件事——
            // 这一次不花。读数记「已被取代」，不是「关掉了」：关掉是有人决定的，
            // 取代是结构上不再需要。
            if matches!(evaluation.verdict, Verdict::Pass) {
                crate::observable::global_observable().record_independent_review(
                    crate::observable::INDEPENDENT_REVIEW_NOT_ASKED_SUPERSEDED,
                );
            }

            let passed = matches!(evaluation.verdict, Verdict::Pass);

            // Attempt-level stall guard: when consecutive full attempts buy no
            // progress, mark the run degenerate and stop before spending more.
            // The prefixed feedback lets outer loops classify the failure as
            // non-retryable and route it to reflection as learning material.
            if !passed {
                let signals = progress_signals_from_evaluation(&evaluation);
                if matches!(stall.observe(signals), StallVerdict::Stalled) {
                    let mut evaluation = evaluation;
                    evaluation.feedback = degenerate_loop_feedback(format!(
                        "{} consecutive attempts bought no progress \
                         (evaluation score and criteria both flat); stopped early: {}",
                        self.config.stall_threshold, evaluation.feedback
                    ));
                    tracing::warn!(attempt, "degenerate loop detected; stopping pipeline early");
                    history.push(PgePipelineAttempt {
                        attempt,
                        plan,
                        generation,
                        evaluation,
                        local_repairs,
                    });
                    break;
                }
            }

            history.push(PgePipelineAttempt {
                attempt,
                plan,
                generation: generation.clone(),
                evaluation: evaluation.clone(),
                local_repairs,
            });
            last_evaluation = Some(evaluation);
            last_generation = Some(generation);

            if passed {
                break;
            }
        }

        let last = history.last().cloned().expect(
            "PgePipeline::execute always runs at least one attempt: the loop has no attempt cap",
        );

        PgePipelineResult {
            attempts: history.len() as u32,
            passed: matches!(last.evaluation.verdict, Verdict::Pass),
            final_plan: last.plan,
            final_generation: last.generation,
            final_evaluation: last.evaluation,
            history,
            terminal_reason: None,
        }
    }
}

impl GenerationArchive {
    /// The request a stage answered, as the row keeps it.
    ///
    /// Hashed rather than stored: the request text is copied onto every stage
    /// row otherwise, and it already lives verbatim in the gateway's exchange
    /// ledger. What a resume has to answer is "is this the same request", and a
    /// hash answers exactly that.
    ///
    /// The id is half of the request, not decoration on it. Two attempts can
    /// hand the pipeline byte-identical input and still be different requests:
    /// the Ralph loop re-asks the same goal under a new task id after choosing a
    /// different reset strategy, and the id is the only thing that says so. Hash
    /// the input alone and the second iteration resumes the first one's plan and
    /// generation, so the strategy it was told to try is never tried and the run
    /// stalls on a diff it already judged. Within one task the id is fixed —
    /// a re-dispatched change moves only its generation suffix — so hashing both
    /// halves still lets a crashed pass resume what it paid for.
    ///
    /// A request that cannot be serialized hashes to nothing, which matches no
    /// row — resume then buys the stage again rather than reusing a product
    /// that was produced for something this build cannot compare.
    fn request_sha256(task: &cog_core::Task) -> String {
        use sha2::{Digest, Sha256};
        let Ok(input) = serde_json::to_vec(&task.input) else {
            return String::new();
        };
        let mut hasher = Sha256::new();
        hasher.update(task.id.as_bytes());
        hasher.update([0]);
        hasher.update(&input);
        let digest = hasher.finalize();
        digest.iter().map(|byte| format!("{byte:02x}")).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::squad::pge::test_support::as_completion_answer;
    use cog_core::contract::outcome::{
        is_deterministic_failure, DEGENERATE_LOOP_PREFIX, EMPTY_GENERATION_PREFIX,
    };

    /// 整链重跑的次数只有一处声明：默认值读常量，常量上面写着它由什么钉住。
    ///
    /// 两面一起钉：运行时默认值等于常量（改常量就改默认值），源码面
    /// `impl Default` 的字段里不再有数字（下一笔写回裸字面量就红）。
    #[test]
    fn the_pipeline_default_reads_its_full_pass_count() {
        let source = include_str!("pipeline.rs");
        let body = source
            .split("impl Default for PgePipelineConfig")
            .nth(1)
            .expect("the impl is in this file")
            .split("\n}\n")
            .next()
            .unwrap();
        let bare: Vec<&str> = body
            .lines()
            .map(str::trim)
            .filter(|line| {
                line.split_once(':').is_some_and(|(field, value)| {
                    let value = value.trim().trim_end_matches(',');
                    !field.is_empty()
                        && field.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                        && value.starts_with(|c: char| c.is_ascii_digit())
                        // 哨兵 0 不是旋钮，是「没写」：`local_repair_max` 的 0 关掉
                        // 本地修复，它没有第二个取值要命名。
                        && value != "0"
                })
            })
            .collect();
        assert!(bare.is_empty(), "默认值要读具名常量：{bare:?}");
    }

    /// Test-only mock implementing the object-level [`cog_core::Agent`] trait.
    /// All methods except [`prompt`] are no-op stubs.
    struct MockAgent {
        response: serde_json::Value,
    }

    /// 让一个测试替身在被问到时代码路径中断（而不是返回一个答案）。
    ///
    /// 有的性质只能靠「这一刻它还没被问到」来量：生成信封是否在评估之前落盘，
    /// 就是这样一个性质。让评估这一格真的炸掉，是唯一能证明「信封早已在盘上」
    /// 而不是「运行跑完顺手写的」的办法。
    const PANIC_ON_PROMPT: &str = "__panic_on_prompt__";

    #[async_trait::async_trait]
    impl cog_core::Agent for MockAgent {
        fn last_call_id(&self, _task_id: &str) -> Option<String> {
            // 测试里没有事件流：把脚本答复本身当作正本身份，MemoryCallStore
            // 按它合成一条 llm_call 响应，续跑从这条正本重算输出。
            Some(self.response.to_string())
        }

        async fn prompt(&self, input: serde_json::Value) -> cog_core::SFResult<serde_json::Value> {
            if self.response.as_str() == Some(PANIC_ON_PROMPT) {
                panic!("this role was asked for an answer it must never be asked for");
            }
            Ok(as_completion_answer(&input, self.response.clone()))
        }

        async fn start(&self) {}

        async fn snapshot(
            &self,
            _task_id: String,
        ) -> cog_core::SFResult<cog_core::AgentCheckpoint> {
            Ok(cog_core::AgentCheckpoint {
                checkpoint_id: String::new(),
                task_id: String::new(),
                agent_state: serde_json::Value::Null,
                context_window: Vec::new(),
                event_offset: 0,
                timestamp: chrono::Utc::now(),
            })
        }

        async fn restore(&self, _snapshot: &cog_core::AgentCheckpoint) -> cog_core::SFResult<()> {
            Ok(())
        }

        async fn continue_(
            &self,
            _input: serde_json::Value,
        ) -> cog_core::SFResult<serde_json::Value> {
            Ok(self.response.clone())
        }

        async fn steer(&self, _instruction: String) -> cog_core::SFResult<()> {
            Ok(())
        }

        async fn abort(&self) -> cog_core::SFResult<()> {
            Ok(())
        }

        async fn reset(&self) -> cog_core::SFResult<()> {
            Ok(())
        }

        async fn state(&self) -> cog_core::SFResult<cog_core::AgentState> {
            Ok(cog_core::AgentState::Idle)
        }

        async fn wait_for_idle(&self) -> cog_core::SFResult<()> {
            Ok(())
        }

        async fn restore_from_id(&self, _checkpoint_id: &str) -> cog_core::SFResult<()> {
            Ok(())
        }

        async fn chat_stream(
            &self,
            _messages: &[cog_core::Message],
            _options: &cog_core::ChatOptions,
        ) -> cog_core::SFResult<cog_core::AssistantMessageEventStream> {
            let (stream, mut producer) = cog_core::AssistantMessageEventStream::with_capacity(1);
            producer.end(cog_core::ChatResponse::default());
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

        async fn read_board(
            &self,
            _task_id: &str,
            _field: &str,
        ) -> cog_core::SFResult<Option<String>> {
            Ok(None)
        }

        async fn write_board(
            &self,
            _task_id: &str,
            _field: &str,
            _value: &str,
        ) -> cog_core::SFResult<()> {
            Ok(())
        }

        fn subscribe(&self) -> tokio::sync::broadcast::Receiver<cog_core::AgentEvent> {
            let (_tx, rx) = tokio::sync::broadcast::channel(1);
            rx
        }

        async fn receive_message(&self, _msg: cog_core::InboxMessage) -> cog_core::SFResult<()> {
            Ok(())
        }
    }

    fn test_task(goal: &str) -> cog_core::Task {
        cog_core::Task::new(
            format!("test-{}", uuid::Uuid::new_v4()),
            cog_core::TaskType::Custom("test".into()),
            serde_json::json!({"goal": goal}),
        )
    }

    #[tokio::test]
    async fn a_planner_surface_without_an_adapter_fails_before_the_evaluator() {
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!(PANIC_ON_PROMPT),
        }));
        let task = test_task("change the data");
        let plan = PlannerOutput {
            summary: "plan".into(),
            plan: serde_json::json!({}),
            sub_tasks: vec![crate::squad::pge::types::TaskSpec {
                id: "t1".into(),
                name: "update the table".into(),
                task_type: "worker".into(),
                input: serde_json::json!({
                    "observable_surfaces": [{
                        "kind": "database",
                        "selector": "orders",
                        "adapter": ""
                    }]
                }),
                blocked_by: Vec::new(),
                acceptance: Vec::new(),
            }],
            acceptance_criteria: Vec::new(),
            targets: Vec::new(),
            items: Vec::new(),
            definition: None,
            design_doc_draft: None,
        };
        let generation = GeneratorOutput {
            content: "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n".into(),
        };
        let verdict = PgePipeline::judge_completion(
            &evaluator,
            "change the data",
            &plan,
            &task,
            &generation,
            &serde_json::json!({}),
        )
        .await;
        assert_eq!(verdict.verdict, Verdict::Fail);
        assert!(
            verdict.feedback.starts_with("unmeasured:"),
            "{}",
            verdict.feedback
        );
    }

    #[tokio::test]
    async fn a_change_outside_the_declared_surface_fails_before_the_evaluator() {
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!(PANIC_ON_PROMPT),
        }));
        let task = cog_core::Task::new(
            "out-of-scope-task",
            cog_core::TaskType::Custom("test".into()),
            serde_json::json!({
                "goal": "change crates",
                "observable_surfaces": [{
                    "kind": "code_tree",
                    "selector": "crates",
                    "adapter": "git_diff"
                }]
            }),
        );
        let plan = PlannerOutput {
            summary: "plan".into(),
            plan: serde_json::json!({}),
            sub_tasks: Vec::new(),
            acceptance_criteria: Vec::new(),
            targets: Vec::new(),
            items: Vec::new(),
            definition: None,
            design_doc_draft: None,
        };
        let generation = GeneratorOutput {
            content: "--- a/docs/other.md\n+++ b/docs/other.md\n@@ -1 +1 @@\n-a\n+b\n".into(),
        };
        let verdict = PgePipeline::judge_completion(
            &evaluator,
            "change crates",
            &plan,
            &task,
            &generation,
            &serde_json::json!({}),
        )
        .await;
        assert_eq!(verdict.verdict, Verdict::Fail);
        assert!(
            verdict.feedback.starts_with("out_of_scope:"),
            "{}",
            verdict.feedback
        );
    }

    #[tokio::test]
    async fn a_cached_completion_verdict_with_the_same_terminal_and_change_is_reused() {
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!(PANIC_ON_PROMPT),
        }));
        let diff = "--- a/crates/x/src/lib.rs\n+++ b/crates/x/src/lib.rs\n@@ -1 +1 @@\n-a\n+b\n";
        let surface = serde_json::from_value(serde_json::json!({
            "kind": "code_tree",
            "selector": "crates",
            "adapter": "git_diff"
        }))
        .unwrap();
        let artifacts = vec![(
            "change.diff".to_string(),
            "change".to_string(),
            diff.to_string(),
        )];
        let world = cog_core::contract::observable_surface::SurfaceWorld {
            artifacts: &artifacts,
            before: None,
            after: None,
            root: None,
            task_input: &serde_json::json!({}),
        };
        let fingerprint = cog_core::contract::observable_surface::observation_fingerprint(
            &[surface],
            &world,
            &cog_core::contract::observable_surface::SurfaceAdapterRegistry::with_builtin(),
        )
        .unwrap()
        .unwrap();
        let task = cog_core::Task::new(
            "cached-task",
            cog_core::TaskType::Custom("test".into()),
            serde_json::json!({
                "goal": "change crates",
                "observable_surfaces": [{
                    "kind": "code_tree",
                    "selector": "crates",
                    "adapter": "git_diff"
                }],
            }),
        )
        .with_cells("the world holds the change", "old world", "missing");
        let terminal_sha = cog_core::contract::observable_surface::terminal_sha256(&task.terminal);
        let context = serde_json::json!({
            "_completion_terminal_sha": terminal_sha,
            "cached_completion_review": {
                "task_id": "cached-task",
                "verdict": "pass",
                "feedback": "cached judgment",
                "score": 100,
                "criteria": [],
                "terminal_sha256": terminal_sha,
                "change_fingerprint": fingerprint
            }
        });
        let plan = PlannerOutput {
            summary: "plan".into(),
            plan: serde_json::json!({}),
            sub_tasks: Vec::new(),
            acceptance_criteria: Vec::new(),
            targets: Vec::new(),
            items: vec![cog_core::contract::task_cells::TaskCells {
                id: "t1".into(),
                terminal: "the world holds the change".into(),
                now: "old world".into(),
                gap: "missing".into(),
                state: cog_core::contract::task_cells::LedgerState::Open,
            }],
            definition: None,
            design_doc_draft: None,
        };
        let generation = GeneratorOutput {
            content: diff.into(),
        };
        let verdict = PgePipeline::judge_completion(
            &evaluator,
            "change crates",
            &plan,
            &task,
            &generation,
            &context,
        )
        .await;
        assert_eq!(verdict.verdict, Verdict::Pass);
        assert_eq!(verdict.feedback, "cached judgment");
    }

    #[tokio::test]
    async fn a_changed_fingerprint_is_rejudged_instead_of_reusing_the_cached_verdict() {
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({
                "verdict": "fail",
                "score": 40,
                "feedback": "fresh judge",
                "criteria": []
            }),
        }));
        let diff = "--- a/crates/x/src/lib.rs\n+++ b/crates/x/src/lib.rs\n@@ -1 +1 @@\n-a\n+b\n";
        let task = cog_core::Task::new(
            "cached-task",
            cog_core::TaskType::Custom("test".into()),
            serde_json::json!({
                "goal": "change crates",
                "observable_surfaces": [{
                    "kind": "code_tree",
                    "selector": "crates",
                    "adapter": "git_diff"
                }],
            }),
        )
        .with_cells("the world holds the change", "old world", "missing");
        let terminal_sha = cog_core::contract::observable_surface::terminal_sha256(&task.terminal);
        let context = serde_json::json!({
            "_completion_terminal_sha": terminal_sha,
            "cached_completion_review": {
                "task_id": "cached-task",
                "verdict": "pass",
                "feedback": "old judgment",
                "score": 100,
                "criteria": [],
                "terminal_sha256": terminal_sha,
                "change_fingerprint": "different-fingerprint"
            }
        });
        let plan = PlannerOutput {
            summary: "plan".into(),
            plan: serde_json::json!({}),
            sub_tasks: Vec::new(),
            acceptance_criteria: Vec::new(),
            targets: Vec::new(),
            items: vec![cog_core::contract::task_cells::TaskCells {
                id: "t1".into(),
                terminal: "the world holds the change".into(),
                now: "old world".into(),
                gap: "missing".into(),
                state: cog_core::contract::task_cells::LedgerState::Open,
            }],
            definition: None,
            design_doc_draft: None,
        };
        let generation = GeneratorOutput {
            content: diff.into(),
        };
        let verdict = PgePipeline::judge_completion(
            &evaluator,
            "change crates",
            &plan,
            &task,
            &generation,
            &context,
        )
        .await;
        assert_eq!(verdict.verdict, Verdict::Fail);
        assert!(
            verdict.feedback.contains("fresh judge"),
            "{}",
            verdict.feedback
        );
    }

    #[tokio::test]
    async fn a_run_with_no_deliverable_and_no_change_fails_as_empty_output() {
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!(PANIC_ON_PROMPT),
        }));
        let task = cog_core::Task::new(
            "empty-task",
            cog_core::TaskType::Custom("test".into()),
            serde_json::json!({"goal": "answer the question"}),
        );
        let plan = PlannerOutput {
            summary: "plan".into(),
            plan: serde_json::json!({}),
            sub_tasks: Vec::new(),
            acceptance_criteria: Vec::new(),
            targets: Vec::new(),
            items: vec![cog_core::contract::task_cells::TaskCells {
                id: "t1".into(),
                terminal: "the answer is present".into(),
                now: "nothing".into(),
                gap: "the answer".into(),
                state: cog_core::contract::task_cells::LedgerState::Open,
            }],
            definition: None,
            design_doc_draft: None,
        };
        let generation = crate::squad::pge::types::GeneratorOutput {
            content: serde_json::Value::Null,
        };
        let verdict = PgePipeline::judge_completion(
            &evaluator,
            "answer the question",
            &plan,
            &task,
            &generation,
            &serde_json::json!({}),
        )
        .await;
        assert_eq!(verdict.verdict, Verdict::Fail);
        assert!(
            verdict.feedback.starts_with("empty_output:"),
            "{}",
            verdict.feedback
        );
    }

    #[tokio::test]
    async fn a_declared_surface_that_did_not_move_fails_as_unchanged_from_baseline() {
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!(PANIC_ON_PROMPT),
        }));
        let task = cog_core::Task::new(
            "unchanged-task",
            cog_core::TaskType::Custom("test".into()),
            serde_json::json!({
                "goal": "change crates",
                "observable_surfaces": [{
                    "kind": "code_tree",
                    "selector": "crates",
                    "adapter": "git_diff"
                }]
            }),
        );
        let plan = PlannerOutput {
            summary: "plan".into(),
            plan: serde_json::json!({}),
            sub_tasks: Vec::new(),
            acceptance_criteria: Vec::new(),
            targets: Vec::new(),
            items: Vec::new(),
            definition: None,
            design_doc_draft: None,
        };
        let generation = crate::squad::pge::types::GeneratorOutput {
            content: serde_json::json!("notes only"),
        };
        let verdict = PgePipeline::judge_completion(
            &evaluator,
            "change crates",
            &plan,
            &task,
            &generation,
            &serde_json::json!({}),
        )
        .await;
        assert_eq!(verdict.verdict, Verdict::Fail);
        assert!(
            verdict.feedback.starts_with("unchanged_from_baseline:"),
            "{}",
            verdict.feedback
        );
    }

    #[tokio::test]
    async fn a_baseline_move_through_the_tasks_surface_invalidates_the_cached_verdict() {
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({
                "verdict": "fail",
                "score": 40,
                "feedback": "rejudged after the baseline moved",
                "criteria": []
            }),
        }));
        let diff = "--- a/crates/x/src/lib.rs\n+++ b/crates/x/src/lib.rs\n@@ -1 +1 @@\n-a\n+b\n";
        let surface = serde_json::from_value(serde_json::json!({
            "kind": "code_tree",
            "selector": "crates",
            "adapter": "git_diff"
        }))
        .unwrap();
        let artifacts = vec![(
            "change.diff".to_string(),
            "change".to_string(),
            diff.to_string(),
        )];
        let world = cog_core::contract::observable_surface::SurfaceWorld {
            artifacts: &artifacts,
            before: None,
            after: None,
            root: None,
            task_input: &serde_json::json!({}),
        };
        let fingerprint = cog_core::contract::observable_surface::observation_fingerprint(
            &[surface],
            &world,
            &cog_core::contract::observable_surface::SurfaceAdapterRegistry::with_builtin(),
        )
        .unwrap()
        .unwrap();
        let task = cog_core::Task::new(
            "cached-baseline-task",
            cog_core::TaskType::Custom("test".into()),
            serde_json::json!({
                "goal": "change crates",
                "scope": "crates/x",
                "observable_surfaces": [{
                    "kind": "code_tree",
                    "selector": "crates/x",
                    "adapter": "git_diff"
                }],
            }),
        )
        .with_cells("the world holds the change", "old world", "missing");
        let terminal_sha = cog_core::contract::observable_surface::terminal_sha256(&task.terminal);
        let context = serde_json::json!({
            "baseline_changed_paths": ["crates/x/src/lib.rs"],
            "cached_completion_review": {
                "task_id": "cached-baseline-task",
                "verdict": "pass",
                "feedback": "stale cached judgment",
                "score": 100,
                "criteria": [],
                "terminal_sha256": terminal_sha,
                "change_fingerprint": fingerprint
            }
        });
        let plan = PlannerOutput {
            summary: "plan".into(),
            plan: serde_json::json!({}),
            sub_tasks: Vec::new(),
            acceptance_criteria: Vec::new(),
            targets: Vec::new(),
            items: vec![cog_core::contract::task_cells::TaskCells {
                id: "t1".into(),
                terminal: "the world holds the change".into(),
                now: "old world".into(),
                gap: "missing".into(),
                state: cog_core::contract::task_cells::LedgerState::Open,
            }],
            definition: None,
            design_doc_draft: None,
        };
        let generation = GeneratorOutput {
            content: diff.into(),
        };
        let verdict = PgePipeline::judge_completion(
            &evaluator,
            "change crates",
            &plan,
            &task,
            &generation,
            &context,
        )
        .await;
        assert_eq!(verdict.verdict, Verdict::Fail);
        assert!(
            verdict
                .feedback
                .contains("rejudged after the baseline moved"),
            "{}",
            verdict.feedback
        );
    }

    #[tokio::test]
    async fn pipeline_executes_three_stages_in_order() {
        let pipeline = PgePipeline::new(PgePipelineConfig {
            local_repair_max: 0,
            stall_threshold: 2,
        });
        let planner = PlannerActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({
                "summary": "test analysis",
                "definition": "这一类：打印 hello world；做完＝屏幕上出现那一行",
                "plan": {"specification": "test spec", "design": "test design"},
                "sub_tasks": [{"id": "t1", "name": "Task 1", "task_type": "generate", "input": {}, "blocked_by": []}],
                "items": [{"id": "N1", "terminal": "屏幕上出现 hello world",
                           "now": "还没有输出", "gap": "缺的是：打印那一行"}],
            }),
        }));
        let generator = GeneratorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({
                "content": {"code": "fn main() { println!(\"hello\"); }", "tests": "", "documentation": ""},
                "artifacts": [],
            }),
        }));
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({"verdict": "pass", "score": 92, "feedback": "good", "criteria": []}),
        }));

        let task = test_task("implement a hello world function");
        let result = pipeline
            .execute_task(
                &task,
                serde_json::json!({}),
                &planner,
                &generator,
                &evaluator,
            )
            .await;

        assert_eq!(result.attempts, 1);
        assert!(
            !result.final_plan.sub_tasks.is_empty(),
            "planner produced tasks"
        );
        assert!(result.passed, "pipeline should pass with stub agents");
    }

    #[tokio::test]
    async fn pipeline_records_full_history_when_failing() {
        let pipeline = PgePipeline::new(PgePipelineConfig {
            local_repair_max: 0,
            stall_threshold: 2,
        });
        let planner = PlannerActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({
                "summary": "fallback",
                "definition": "这一类：交出一份可读的改动；做完＝树上那段就是它说的样子",
                "plan": {},
                "sub_tasks": [],
                // 完成判读待办的三格；一条都没有时判词是「计划没有写出一条待办」，
                // 而这些用例要量的是重试/停滞那一侧，不是计划形状。
                "items": [{"id": "N1", "terminal": "树上那段代码就是计划说的样子",
                           "now": "还没有改动", "gap": "缺的是：那份改动"}]
            }),
        }));
        let generator = GeneratorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({"content": {"draft": "attempt output"}, "artifacts": []}),
        }));
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({"verdict": "pass", "score": 92, "feedback": "", "criteria": []}),
        }));

        let task = test_task("review code quality");
        let result = pipeline
            .execute_task(
                &task,
                serde_json::json!({}),
                &planner,
                &generator,
                &evaluator,
            )
            .await;

        assert_eq!(result.history.len(), result.attempts as usize);
        assert!(result.passed);
        assert_eq!(result.attempts, 1);
    }

    #[tokio::test]
    async fn pipeline_default_config_runs_at_least_once() {
        let pipeline = PgePipeline::new(PgePipelineConfig::default());
        let planner = PlannerActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({
                "summary": "fallback",
                "definition": "这一类：交出一份可读的改动；做完＝树上那段就是它说的样子",
                "plan": {},
                "sub_tasks": [],
                // 完成判读待办的三格；一条都没有时判词是「计划没有写出一条待办」，
                // 而这些用例要量的是重试/停滞那一侧，不是计划形状。
                "items": [{"id": "N1", "terminal": "树上那段代码就是计划说的样子",
                           "now": "还没有改动", "gap": "缺的是：那份改动"}]
            }),
        }));
        let generator = GeneratorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({"content": {"draft": "attempt output"}, "artifacts": []}),
        }));
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({"verdict": "pass", "score": 92, "feedback": "", "criteria": []}),
        }));

        let task = test_task("any goal");
        let result = pipeline
            .execute_task(
                &task,
                serde_json::json!({}),
                &planner,
                &generator,
                &evaluator,
            )
            .await;

        assert!(result.attempts >= 1);
        assert!(!result.history.is_empty());
    }

    #[tokio::test]
    async fn pipeline_zero_retries_still_runs_once() {
        let pipeline = PgePipeline::new(PgePipelineConfig {
            local_repair_max: 0,
            stall_threshold: 2,
        });
        let planner = PlannerActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({
                "summary": "fallback",
                "definition": "这一类：交出一份可读的改动；做完＝树上那段就是它说的样子",
                "plan": {},
                "sub_tasks": [],
                // 完成判读待办的三格；一条都没有时判词是「计划没有写出一条待办」，
                // 而这些用例要量的是重试/停滞那一侧，不是计划形状。
                "items": [{"id": "N1", "terminal": "树上那段代码就是计划说的样子",
                           "now": "还没有改动", "gap": "缺的是：那份改动"}]
            }),
        }));
        let generator = GeneratorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({"content": {"draft": "attempt output"}, "artifacts": []}),
        }));
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({"verdict": "pass", "score": 92, "feedback": "", "criteria": []}),
        }));

        let task = test_task("any");
        let result = pipeline
            .execute_task(
                &task,
                serde_json::json!({}),
                &planner,
                &generator,
                &evaluator,
            )
            .await;

        assert_eq!(result.attempts, 1);
    }

    #[tokio::test]
    async fn pipeline_attempts_are_numbered_sequentially() {
        let pipeline = PgePipeline::new(PgePipelineConfig {
            local_repair_max: 0,
            stall_threshold: 2,
        });
        let planner = PlannerActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({
                "summary": "fallback",
                "definition": "这一类：交出一份可读的改动；做完＝树上那段就是它说的样子",
                "plan": {},
                "sub_tasks": [],
                // 完成判读待办的三格；一条都没有时判词是「计划没有写出一条待办」，
                // 而这些用例要量的是重试/停滞那一侧，不是计划形状。
                "items": [{"id": "N1", "terminal": "树上那段代码就是计划说的样子",
                           "now": "还没有改动", "gap": "缺的是：那份改动"}]
            }),
        }));
        let generator = GeneratorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({"content": {"draft": "attempt output"}, "artifacts": []}),
        }));
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({"verdict": "pass", "score": 92, "feedback": "", "criteria": []}),
        }));

        let task = test_task("x");
        let result = pipeline
            .execute_task(
                &task,
                serde_json::json!({}),
                &planner,
                &generator,
                &evaluator,
            )
            .await;

        for (i, attempt) in result.history.iter().enumerate() {
            assert_eq!(attempt.attempt as usize, i + 1);
        }
    }

    /// Mock agent that returns responses from a sequence, advancing on each prompt.
    struct SequenceMockAgent {
        responses: std::sync::Mutex<Vec<serde_json::Value>>,
    }

    #[async_trait::async_trait]
    impl cog_core::Agent for SequenceMockAgent {
        async fn prompt(&self, input: serde_json::Value) -> cog_core::SFResult<serde_json::Value> {
            let mut responses = self.responses.lock().unwrap();
            if responses.is_empty() {
                Ok(serde_json::Value::Null)
            } else {
                Ok(as_completion_answer(&input, responses.remove(0)))
            }
        }

        async fn start(&self) {}
        async fn snapshot(
            &self,
            _task_id: String,
        ) -> cog_core::SFResult<cog_core::AgentCheckpoint> {
            Ok(cog_core::AgentCheckpoint {
                checkpoint_id: String::new(),
                task_id: String::new(),
                agent_state: serde_json::Value::Null,
                context_window: Vec::new(),
                event_offset: 0,
                timestamp: chrono::Utc::now(),
            })
        }
        async fn restore(&self, _snapshot: &cog_core::AgentCheckpoint) -> cog_core::SFResult<()> {
            Ok(())
        }
        async fn continue_(
            &self,
            _input: serde_json::Value,
        ) -> cog_core::SFResult<serde_json::Value> {
            Ok(serde_json::Value::Null)
        }
        async fn steer(&self, _instruction: String) -> cog_core::SFResult<()> {
            Ok(())
        }
        async fn abort(&self) -> cog_core::SFResult<()> {
            Ok(())
        }
        async fn reset(&self) -> cog_core::SFResult<()> {
            Ok(())
        }
        async fn state(&self) -> cog_core::SFResult<cog_core::AgentState> {
            Ok(cog_core::AgentState::Idle)
        }
        async fn wait_for_idle(&self) -> cog_core::SFResult<()> {
            Ok(())
        }
        async fn restore_from_id(&self, _checkpoint_id: &str) -> cog_core::SFResult<()> {
            Ok(())
        }
        async fn chat_stream(
            &self,
            _messages: &[cog_core::Message],
            _options: &cog_core::ChatOptions,
        ) -> cog_core::SFResult<cog_core::AssistantMessageEventStream> {
            let (stream, mut producer) = cog_core::AssistantMessageEventStream::with_capacity(1);
            producer.end(cog_core::ChatResponse::default());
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
        async fn read_board(
            &self,
            _task_id: &str,
            _field: &str,
        ) -> cog_core::SFResult<Option<String>> {
            Ok(None)
        }
        async fn write_board(
            &self,
            _task_id: &str,
            _field: &str,
            _value: &str,
        ) -> cog_core::SFResult<()> {
            Ok(())
        }
        fn subscribe(&self) -> tokio::sync::broadcast::Receiver<cog_core::AgentEvent> {
            let (_tx, rx) = tokio::sync::broadcast::channel(1);
            rx
        }
        async fn receive_message(&self, _msg: cog_core::InboxMessage) -> cog_core::SFResult<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn pipeline_local_repair_succeeds_without_global_reset() {
        let pipeline = PgePipeline::new(PgePipelineConfig {
            local_repair_max: 2,
            stall_threshold: 2,
        });
        let planner = PlannerActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({
                "summary": "test analysis",
                "plan": {"specification": "test spec"},
                // 完成判读的是三条待办（终态/现在/差距）：没有 items 时判据审
                // 什么也答不出，那一轮永远判不过——这不是本用例要判的局部修复。
                "definition": "这一类：打印出 hello world；做完＝屏幕上出现那一行",
                "items": [{
                    "id": "N1",
                    "terminal": "屏幕上出现 hello world",
                    "now": "还没有输出",
                    "gap": "缺的是：打印那一行",
                    "state": "未落"
                }],
                "sub_tasks": [],
            }),
        }));
        // Generator returns different content on repair (when repair_feedback is present).
        let generator = GeneratorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({
                "content": {"code": "fn main() {}"},
                "artifacts": [],
            }),
        }));
        // Evaluator fails once, then passes.
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(SequenceMockAgent {
            responses: std::sync::Mutex::new(vec![
                serde_json::json!({"verdict": "fail", "score": 40, "feedback": "missing print", "criteria": []}),
                serde_json::json!({"verdict": "pass", "score": 92, "feedback": "good", "criteria": []}),
            ]),
        }));

        let task = test_task("implement hello world");
        let result = pipeline
            .execute_task(
                &task,
                serde_json::json!({}),
                &planner,
                &generator,
                &evaluator,
            )
            .await;

        assert!(result.passed, "pipeline should pass after local repair");
        assert_eq!(result.attempts, 1, "should not need global reset");
        assert_eq!(
            result.history[0].local_repairs.len(),
            1,
            "one local repair cycle"
        );
        assert!(
            result.history[0].local_repairs[0]
                .feedback
                .contains("missing print"),
            "局部修复的理由应当是判据审点名的缺口：{}",
            result.history[0].local_repairs[0].feedback
        );
    }

    #[tokio::test]
    async fn pipeline_local_repair_exhausts_then_global_reset() {
        let pipeline = PgePipeline::new(PgePipelineConfig {
            local_repair_max: 1,
            stall_threshold: 2,
        });
        let planner = PlannerActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({
                "summary": "fallback",
                "definition": "这一类：交出一份可读的改动；做完＝树上那段就是它说的样子",
                "plan": {},
                "sub_tasks": [],
                // 完成判读待办的三格；一条都没有时判词是「计划没有写出一条待办」，
                // 而这些用例要量的是重试/停滞那一侧，不是计划形状。
                "items": [{"id": "N1", "terminal": "树上那段代码就是计划说的样子",
                           "now": "还没有改动", "gap": "缺的是：那份改动"}]
            }),
        }));
        let generator = GeneratorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({"content": {"draft": "attempt output"}, "artifacts": []}),
        }));
        // Evaluator always fails.
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({"verdict": "fail", "score": 30, "feedback": "bad", "criteria": []}),
        }));

        let task = test_task("unfixable");
        let result = pipeline
            .execute_task(
                &task,
                serde_json::json!({}),
                &planner,
                &generator,
                &evaluator,
            )
            .await;

        assert!(!result.passed, "pipeline should fail");
        // 第一次局部修复用完还不够；之后的整轮重来没有买到任何进展，管线在
        // 「连续两次平」上收口——不是按一个轮数到点。第 3 轮就是那条判据落下的地方。
        assert_eq!(
            result.attempts, 3,
            "local repair, then a global reset, then the trend stop"
        );
        assert_eq!(
            result.history[0].local_repairs.len(),
            1,
            "first attempt uses local_repair_max"
        );
    }

    #[tokio::test]
    async fn pipeline_stops_degenerate_loop_early() {
        let pipeline = PgePipeline::new(PgePipelineConfig {
            local_repair_max: 0,
            stall_threshold: 2,
        });
        let planner = PlannerActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({
                "summary": "fallback",
                "definition": "这一类：交出一份可读的改动；做完＝树上那段就是它说的样子",
                "plan": {},
                "sub_tasks": [],
                // 完成判读待办的三格；一条都没有时判词是「计划没有写出一条待办」，
                // 而这些用例要量的是重试/停滞那一侧，不是计划形状。
                "items": [{"id": "N1", "terminal": "树上那段代码就是计划说的样子",
                           "now": "还没有改动", "gap": "缺的是：那份改动"}]
            }),
        }));
        let generator = GeneratorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({"content": {"draft": "attempt output"}, "artifacts": []}),
        }));
        // Evaluator fails identically every attempt: flat score, flat error
        // class, no artifacts — the definition of a degenerate loop.
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({"verdict": "fail", "score": 30, "feedback": "bad", "criteria": []}),
        }));

        let task = test_task("spinning");
        let result = pipeline
            .execute_task(
                &task,
                serde_json::json!({}),
                &planner,
                &generator,
                &evaluator,
            )
            .await;

        assert!(!result.passed);
        assert_eq!(
            result.attempts, 3,
            "baseline + 2 flat attempts then stall stop, not 5 paid attempts"
        );
        assert!(
            result
                .final_evaluation
                .feedback
                .starts_with(DEGENERATE_LOOP_PREFIX),
            "stall stop must be marked for outer loops: {}",
            result.final_evaluation.feedback
        );
    }

    #[tokio::test]
    async fn pipeline_progressing_attempts_are_not_stalled() {
        let pipeline = PgePipeline::new(PgePipelineConfig {
            local_repair_max: 0,
            stall_threshold: 2,
        });
        let planner = PlannerActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({
                "summary": "fallback",
                "definition": "这一类：交出一份可读的改动；做完＝树上那段就是它说的样子",
                "plan": {},
                "sub_tasks": [],
                // 进展按待办逐条算：每轮多一条到终态，分数就抬一次。完成判的分数
                // 是「到了几条的比例」，所以进展要由**待办的判词**表达。
                "items": [
                    {"id": "N1", "terminal": "第一处按计划改了", "now": "没改", "gap": "缺的是：第一处"},
                    {"id": "N2", "terminal": "第二处按计划改了", "now": "没改", "gap": "缺的是：第二处"},
                    {"id": "N3", "terminal": "第三处按计划改了", "now": "没改", "gap": "缺的是：第三处"},
                    {"id": "N4", "terminal": "第四处按计划改了", "now": "没改", "gap": "缺的是：第四处"}
                ]
            }),
        }));
        let generator = GeneratorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({"content": {"draft": "attempt output"}, "artifacts": []}),
        }));
        // 每轮多到一条：花掉的钱买到了进展。下一轮在响应池空了之后回到零进展，
        // 那时才判停——停的原因是「进展停了」，不是某个轮数到点。
        let verdicts = |ok: usize| {
            (1..=4)
                .map(|i| {
                    serde_json::json!({"id": format!("N{i}"), "ok": i <= ok, "reason": "读到的那一段"})
                })
                .collect::<Vec<_>>()
        };
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(SequenceMockAgent {
            responses: std::sync::Mutex::new(vec![
                serde_json::json!({"verdicts": verdicts(0)}),
                serde_json::json!({"verdicts": verdicts(1)}),
                serde_json::json!({"verdicts": verdicts(2)}),
                serde_json::json!({"verdicts": verdicts(3)}),
            ]),
        }));

        let task = test_task("slow but progressing");
        let result = pipeline
            .execute_task(
                &task,
                serde_json::json!({}),
                &planner,
                &generator,
                &evaluator,
            )
            .await;

        assert!(!result.passed);
        assert!(
            result.attempts > 4,
            "每一轮都买到进展就不该判停：实得 {} 轮",
            result.attempts
        );
        for round in &result.history[..4] {
            assert!(
                !round
                    .evaluation
                    .feedback
                    .starts_with(DEGENERATE_LOOP_PREFIX),
                "进展中的轮次不会被记成退化：{}",
                round.evaluation.feedback
            );
        }
        assert!(
            result
                .final_evaluation
                .feedback
                .starts_with(DEGENERATE_LOOP_PREFIX),
            "进展停下之后才判停：{}",
            result.final_evaluation.feedback
        );
    }

    /// 空信封是失败，但**不是**终止性失败：模型答了、交付物是空的，没有任何
    /// 观测到的证据排除下一轮成功，把它记成环境故障等于按一个从没看见过的事实
    /// 结账。而且这里连评估器都不该被叫起来——没有东西可评，它唯一可能的答复
    /// 就是"没东西可评"，那一次调用只会把这一轮记在噪声底下而不是事实底下。
    #[tokio::test]
    async fn an_empty_envelope_fails_under_its_own_cause_without_evaluating() {
        let pipeline = PgePipeline::new(PgePipelineConfig {
            local_repair_max: 0,
            stall_threshold: 2,
        });
        let planner = pass_planner();
        let generator = GeneratorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({"content": null, "artifacts": []}),
        }));
        // 评估器一旦被叫到就会给通过：运行若通过，就证明它被叫过。
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({"verdict": "pass", "score": 92, "feedback": "good", "criteria": []}),
        }));

        let result = pipeline
            .execute_task(
                &test_task("produce something"),
                serde_json::json!({}),
                &planner,
                &generator,
                &evaluator,
            )
            .await;

        assert!(!result.passed, "an empty envelope cannot pass");
        // 判词读**那一轮**，不读收尾那一轮：趋势判停会用它自己的话盖住最后一次
        // 判词（「连续两次没买到进展」），而这里要量的是空信封被记成什么。
        let first = &result.history[0].evaluation;
        assert_eq!(first.criteria[0].name, "generation_is_non_empty");
        assert!(
            first.feedback.contains(EMPTY_GENERATION_PREFIX),
            "{}",
            first.feedback
        );
        assert!(
            !is_deterministic_failure(&first.feedback),
            "an empty deliverable names no observed cause, so retries must stay open"
        );
        // 停下来的原因里没有环境/协议故障：这一跑还是可以再来的。
        assert!(result.terminal_reason.is_none());
    }

    /// 空串与 null 是同一个观测：信封到了、里面是空的。分开读会让一个用空串
    /// 作答的生成器逃掉另一个会得到的病因名。
    #[tokio::test]
    async fn a_blank_string_content_is_the_same_empty_envelope() {
        let pipeline = PgePipeline::new(PgePipelineConfig {
            local_repair_max: 0,
            stall_threshold: 2,
        });
        let generator = GeneratorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({"content": "   \n", "artifacts": []}),
        }));
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({"verdict": "pass", "score": 92, "feedback": "good", "criteria": []}),
        }));

        let result = pipeline
            .execute_task(
                &test_task("produce something"),
                serde_json::json!({}),
                &pass_planner(),
                &generator,
                &evaluator,
            )
            .await;

        assert!(!result.passed);
        assert!(result
            .final_evaluation
            .feedback
            .contains(EMPTY_GENERATION_PREFIX));
    }

    /// 修复轮产出的空信封与首轮同罪：判据的理由（没有东西可评）不区分它来自
    /// 哪一轮，少修一条就等于留了一条花掉评估调用却什么也判不出的路径。
    #[tokio::test]
    async fn an_empty_repair_is_judged_under_its_own_cause_too() {
        let pipeline = PgePipeline::new(PgePipelineConfig {
            local_repair_max: 1,
            stall_threshold: 2,
        });
        // 首轮交了东西（走评估器），修复轮交了空信封。
        let generator = GeneratorActor::new(std::sync::Arc::new(SequenceMockAgent {
            responses: std::sync::Mutex::new(vec![
                serde_json::json!({"content": {"draft": "first"}, "artifacts": []}),
                serde_json::json!({"content": null, "artifacts": []}),
            ]),
        }));
        // 第一次评审判失败触发修复；第二次若被叫到会给通过，从而暴露"修复轮被送去评估"。
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(SequenceMockAgent {
            responses: std::sync::Mutex::new(vec![
                serde_json::json!({"verdict": "fail", "score": 30, "feedback": "bad", "criteria": []}),
                serde_json::json!({"verdict": "pass", "score": 92, "feedback": "good", "criteria": []}),
            ]),
        }));

        let result = pipeline
            .execute_task(
                &test_task("produce something"),
                serde_json::json!({}),
                &pass_planner(),
                &generator,
                &evaluator,
            )
            .await;

        assert!(!result.passed);
        assert_eq!(result.history[0].local_repairs.len(), 1);
        assert!(
            result.history[0].local_repairs[0]
                .evaluation
                .feedback
                .contains(EMPTY_GENERATION_PREFIX),
            "{}",
            result.history[0].local_repairs[0].evaluation.feedback
        );
    }

    fn pass_planner() -> PlannerActor {
        PlannerActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({
                "summary": "test analysis",
                "definition": "这一类：把目标分解成可执行的任务；做完＝每一片都带着验收标准，且恰好一片收口",
                "plan": {"specification": "test spec"},
                "sub_tasks": [{"id": "t1", "name": "Task 1", "task_type": "generate", "input": {}, "blocked_by": []}],
                // 完成判读的是这种活自己写的待办（终态/现在/差距）。没有一条时它答
                // 的是「计划没有写出一条待办」，管线在关门阈值为 0 的用例里会一直重来。
                "items": [{"id": "t1", "terminal": "the answer states the exact version number",
                           "now": "no answer yet", "gap": "the version number is not stated"}],
            }),
        }))
    }

    fn pass_generator() -> GeneratorActor {
        GeneratorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({
                "content": {"code": "fn main() {}"},
                "artifacts": [],
            }),
        }))
    }

    // 独立复核那两格（把同一份字节再问第二个判官）已经退场：完成判本身就是
    // 读树之后的一次判定，第二份判词只会在同一份字节上再买一次。读数换成
    // `INDEPENDENT_REVIEW_NOT_ASKED_SUPERSEDED`，接线由下面那条「关掉的闸不再
    // 问复核者」与它自己的读法断言判。

    /// A first-attempt pass is not re-asked. The authoring evaluator held no
    /// history, so the reviewer's request would be byte-identical to its own,
    /// and the second call could only re-derive an answer already paid for — or,
    /// at a sampled temperature, spend a coin flip with the power to reject a
    /// pass the run has no attempt left to retry.
    ///
    /// The reading is the pass itself: the second scripted response is a
    /// rejection, so a gate that asks anyway turns this run into a failed one,
    /// and the record then also carries a review verdict that was never earned.
    #[tokio::test]
    async fn a_first_attempt_pass_is_not_re_sampled() {
        let pipeline = PgePipeline::new(PgePipelineConfig {
            local_repair_max: 0,
            stall_threshold: 0,
        });
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(SequenceMockAgent {
            responses: std::sync::Mutex::new(vec![
                serde_json::json!({"verdict": "pass", "score": 92, "feedback": "good", "criteria": []}),
                serde_json::json!({"verdict": "fail", "score": 10, "feedback": "reviewer: I would have rejected this", "criteria": []}),
            ]),
        }));

        let result = pipeline
            .execute_task(
                &test_task("solid goal"),
                serde_json::json!({}),
                &pass_planner(),
                &pass_generator(),
                &evaluator,
            )
            .await;

        assert!(
            result.passed,
            "a first-attempt pass must stand: {}",
            result.final_evaluation.feedback
        );
        assert!(
            result
                .final_evaluation
                .details
                .as_ref()
                .and_then(|d| d.get("independent_review"))
                .is_none(),
            "nothing was reviewed, so no review verdict may be on the record"
        );
    }

    /// 复核这一问已被完成判取代：源码里那一段只记「已被取代」的读数，不再调用
    /// 第二个判者。同一份字节被问两遍，是这条流水线上最贵的重复。
    #[test]
    fn the_duplicate_review_is_replaced_by_the_completion_judgement() {
        let source = include_str!("pipeline.rs");
        let production = source
            .split("\n#[cfg(test)]\n")
            .next()
            .expect("the file always has a first segment");
        let gate = production
            .split("// 复核这一问已经并入第三段")
            .nth(1)
            .expect("复核那一段不见了");
        let block = gate
            .split("\n            let passed =")
            .next()
            .expect("那一段没有在自己的结尾前结束");
        assert!(
            block.contains("INDEPENDENT_REVIEW_NOT_ASKED_SUPERSEDED"),
            "取代没有留下读数：读面会把「没问」读成「没发生」"
        );
        assert!(
            !block.contains(".evaluate("),
            "重复的复核又回来了：同一份字节被问了两遍"
        );
    }

    /// With the gate off the reviewer is not asked even where its premise would
    /// hold, so the scripted rejection behind the second-attempt pass must never
    /// be reached. Same reading as above: a run that consults the reviewer
    /// anyway fails on a response nobody asked for.
    #[tokio::test]
    async fn a_disabled_gate_does_not_ask_the_reviewer_where_it_would_have() {
        let pipeline = PgePipeline::new(PgePipelineConfig {
            local_repair_max: 0,
            stall_threshold: 0,
        });
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(SequenceMockAgent {
            responses: std::sync::Mutex::new(vec![
                serde_json::json!({"verdict": "fail", "score": 30, "feedback": "not there yet", "criteria": []}),
                serde_json::json!({"verdict": "pass", "score": 92, "feedback": "good", "criteria": []}),
                serde_json::json!({"verdict": "fail", "score": 10, "feedback": "reviewer: I would have rejected this", "criteria": []}),
            ]),
        }));

        let result = pipeline
            .execute_task(
                &test_task("solid goal"),
                serde_json::json!({}),
                &pass_planner(),
                &pass_generator(),
                &evaluator,
            )
            .await;

        assert!(
            result.passed,
            "a disabled gate must not consult the reviewer: {}",
            result.final_evaluation.feedback
        );
    }

    /// Agent whose prompt never reaches an upstream.
    struct FailingAgent;

    #[async_trait::async_trait]
    impl cog_core::Agent for FailingAgent {
        async fn prompt(&self, _input: serde_json::Value) -> cog_core::SFResult<serde_json::Value> {
            Err(cog_core::SFError::LLM(
                "HTTP 503 upstream unavailable".into(),
            ))
        }
        async fn start(&self) {}
        async fn snapshot(
            &self,
            _task_id: String,
        ) -> cog_core::SFResult<cog_core::AgentCheckpoint> {
            Ok(cog_core::AgentCheckpoint {
                checkpoint_id: String::new(),
                task_id: String::new(),
                agent_state: serde_json::Value::Null,
                context_window: Vec::new(),
                event_offset: 0,
                timestamp: chrono::Utc::now(),
            })
        }
        async fn restore(&self, _snapshot: &cog_core::AgentCheckpoint) -> cog_core::SFResult<()> {
            Ok(())
        }
        async fn continue_(
            &self,
            _input: serde_json::Value,
        ) -> cog_core::SFResult<serde_json::Value> {
            Ok(serde_json::Value::Null)
        }
        async fn steer(&self, _instruction: String) -> cog_core::SFResult<()> {
            Ok(())
        }
        async fn abort(&self) -> cog_core::SFResult<()> {
            Ok(())
        }
        async fn reset(&self) -> cog_core::SFResult<()> {
            Ok(())
        }
        async fn state(&self) -> cog_core::SFResult<cog_core::AgentState> {
            Ok(cog_core::AgentState::Idle)
        }
        async fn wait_for_idle(&self) -> cog_core::SFResult<()> {
            Ok(())
        }
        async fn restore_from_id(&self, _checkpoint_id: &str) -> cog_core::SFResult<()> {
            Ok(())
        }
        async fn chat_stream(
            &self,
            _messages: &[cog_core::Message],
            _options: &cog_core::ChatOptions,
        ) -> cog_core::SFResult<cog_core::AssistantMessageEventStream> {
            let (stream, mut producer) = cog_core::AssistantMessageEventStream::with_capacity(1);
            producer.end(cog_core::ChatResponse::default());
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
        async fn read_board(
            &self,
            _task_id: &str,
            _field: &str,
        ) -> cog_core::SFResult<Option<String>> {
            Ok(None)
        }
        async fn write_board(
            &self,
            _task_id: &str,
            _field: &str,
            _value: &str,
        ) -> cog_core::SFResult<()> {
            Ok(())
        }
        fn subscribe(&self) -> tokio::sync::broadcast::Receiver<cog_core::AgentEvent> {
            let (_tx, rx) = tokio::sync::broadcast::channel(1);
            rx
        }
        async fn receive_message(&self, _msg: cog_core::InboxMessage) -> cog_core::SFResult<()> {
            Ok(())
        }
    }

    /// 计划侧的上游故障必须终止本次运行，并且说出真因。若 planner 把失败吞成
    /// 一个空计划，这里会看到一次成功的生成和一次对空计划的评估——一次传输故障
    /// 被静默降级成正常流程，外层也拿不到终止性标记。
    #[tokio::test]
    async fn a_planner_that_never_reached_its_upstream_ends_the_run_and_says_why() {
        let pipeline = PgePipeline::new(PgePipelineConfig {
            local_repair_max: 0,
            stall_threshold: 2,
        });
        let planner = PlannerActor::new(std::sync::Arc::new(FailingAgent));
        // 生成器若被调用会回一个可辨认的内容，用它证明这轮根本没走到生成。
        let generator = GeneratorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({"content": "SHOULD_NOT_RUN", "artifacts": []}),
        }));
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({"verdict": "pass", "score": 92, "feedback": "", "criteria": []}),
        }));

        let task = test_task("decompose a goal");
        let result = pipeline
            .execute_task(
                &task,
                serde_json::json!({}),
                &planner,
                &generator,
                &evaluator,
            )
            .await;

        let feedback = &result.final_evaluation.feedback;
        assert!(
            feedback.starts_with(cog_core::contract::outcome::TERMINAL_ENV_FAILURE_PREFIX),
            "外层按前缀识别终止性失败，实到: {feedback}"
        );
        assert!(
            feedback.contains("HTTP 503 upstream unavailable"),
            "反馈必须指向真实原因，实到: {feedback}"
        );
        assert_eq!(
            result.final_generation.content,
            serde_json::Value::Null,
            "计划侧已经失败，不该再为同一个上游买一次生成"
        );
        assert_eq!(result.attempts, 1, "环境类失败不该被重试");
    }

    /// 评委这一环没到上游，不是对作品的判决。把这次失败凭空写成一个
    /// `Verdict::Fail` 会让终止守卫看不见环境故障：本地修复与全部重试照买，
    /// 台账与共识票也会把「没人读到作品」记成「作品不合格」。
    #[tokio::test]
    async fn an_evaluator_that_never_reached_its_upstream_is_not_a_verdict_on_the_work() {
        let pipeline = PgePipeline::new(PgePipelineConfig {
            local_repair_max: 1,
            stall_threshold: 2,
        });
        let planner = PlannerActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({
                "summary": "s",
                "definition": "这一类：改出一份可读的改动；做完＝树上那段代码就是它说的样子",
                "plan": {"steps": ["edit"]},
                "sub_tasks": [],
                "acceptance_criteria": [],
                // 完成判读的是待办的三格；没有一条时它答「计划没有写出一条待办」，
                // 而这些用例要量的正是判者那一侧的结局。
                "items": [{"id": "t1", "terminal": "the workspace holds the edit the plan describes",
                           "now": "no edit yet", "gap": "the edit is not in the tree"}]
            }),
        }));
        let generator = GeneratorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({"content": {"draft": "attempt output"}, "artifacts": []}),
        }));
        // 计划与生成都答得出，只有评委这一格没到上游。
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(FailingAgent));

        let task = test_task("implement a hello world function");
        let result = pipeline
            .execute_task(
                &task,
                serde_json::json!({}),
                &planner,
                &generator,
                &evaluator,
            )
            .await;

        let reason = result
            .terminal_reason
            .as_deref()
            .expect("评委没答上话，这一跑必须以终止性原因收口，而不是照常重试");
        assert!(
            reason.contains("HTTP 503 upstream unavailable"),
            "终止原因必须指向真实的上游故障，实到: {reason}"
        );
        assert_eq!(result.attempts, 1, "环境类失败不该被重试");
        assert_ne!(
            result.final_evaluation.feedback, "Evaluation failed",
            "「没判定」不能用一句对作品的判决顶替"
        );
        assert!(
            result
                .final_evaluation
                .feedback
                .contains("HTTP 503 upstream unavailable"),
            "终止结果必须带着调用的真因，实到: {}",
            result.final_evaluation.feedback
        );
    }

    /// A generator whose ReAct loop spends its whole iteration budget still
    /// exploring comes back as the runtime's `max_iterations_reached` sentinel.
    /// Read as an ordinary empty output it buys an evaluator call, a full round
    /// of local repairs and every configured retry — all of them paid, none of
    /// them able to produce the artifact the budget never left room for.
    #[tokio::test]
    async fn a_generator_that_ran_out_of_iterations_ends_the_run_before_the_evaluator() {
        let pipeline = PgePipeline::new(PgePipelineConfig {
            local_repair_max: 2,
            stall_threshold: 2,
        });
        let planner = PlannerActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({
                "summary": "s",
                "definition": "这一类：改出一份可读的改动；做完＝树上那段代码就是它说的样子",
                "plan": {"steps": ["edit"]},
                "sub_tasks": [],
                "acceptance_criteria": [],
                // 完成判读的是待办的三格；没有一条时它答「计划没有写出一条待办」，
                // 而这些用例要量的正是判者那一侧的结局。
                "items": [{"id": "t1", "terminal": "the workspace holds the edit the plan describes",
                           "now": "no edit yet", "gap": "the edit is not in the tree"}]
            }),
        }));
        let generator = GeneratorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({
                "status": cog_core::contract::outcome::MAX_ITERATIONS_STATUS,
                "iterations": 10,
                "pending_tool_calls": 2
            }),
        }));
        // The evaluator would pass anything it is handed; its verdict must never
        // be asked for, because asking is what a spent budget must not pay for.
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({
                "verdict": "pass", "score": 100, "feedback": "", "criteria": []
            }),
        }));

        let task = test_task("edit the workspace");
        let result = pipeline
            .execute_task(
                &task,
                serde_json::json!({}),
                &planner,
                &generator,
                &evaluator,
            )
            .await;

        let feedback = &result.final_evaluation.feedback;
        assert!(
            feedback.starts_with(cog_core::contract::outcome::TERMINAL_ENV_FAILURE_PREFIX),
            "the outer loops match on the prefix, got: {feedback}"
        );
        assert!(
            feedback.contains("iteration budget"),
            "the feedback must name the budget as the real cause, got: {feedback}"
        );
        assert!(
            feedback.contains("max_iterations=10"),
            "the feedback must carry the observed numbers, got: {feedback}"
        );
        assert!(!result.passed, "an exhausted budget is not a pass");
        assert_eq!(result.attempts, 1, "an exhausted budget is not retryable");
    }

    /// The third role's version of the same trap. The evaluator's budget is
    /// smaller, so it is reached differently, but the cost is identical: an
    /// empty `Fail` sends the generator back to repair towards feedback nobody
    /// wrote, and the re-judge spends the same budget to reach the same place.
    #[tokio::test]
    async fn an_evaluator_that_ran_out_of_iterations_ends_the_run_before_repairs() {
        let pipeline = PgePipeline::new(PgePipelineConfig {
            local_repair_max: 2,
            stall_threshold: 2,
        });
        let planner = PlannerActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({
                "summary": "s",
                "definition": "这一类：改出一份可读的改动；做完＝树上那段代码就是它说的样子",
                "plan": {"steps": ["edit"]},
                "sub_tasks": [],
                "acceptance_criteria": [],
                // 完成判读的是待办的三格；没有一条时它答「计划没有写出一条待办」，
                // 而这些用例要量的正是判者那一侧的结局。
                "items": [{"id": "t1", "terminal": "the workspace holds the edit the plan describes",
                           "now": "no edit yet", "gap": "the edit is not in the tree"}]
            }),
        }));
        // A generator that did deliver: the run must stop because the judge
        // spent its budget, not because there was nothing to judge.
        let generator = GeneratorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({
                "content": {"code": "fn main() {}"},
                "artifacts": []
            }),
        }));
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({
                "status": cog_core::contract::outcome::MAX_ITERATIONS_STATUS,
                "iterations": 5,
                "pending_tool_calls": 3
            }),
        }));

        let task = test_task("edit the workspace");
        let result = pipeline
            .execute_task(
                &task,
                serde_json::json!({}),
                &planner,
                &generator,
                &evaluator,
            )
            .await;

        let feedback = &result.final_evaluation.feedback;
        assert!(
            feedback.starts_with(cog_core::contract::outcome::TERMINAL_ENV_FAILURE_PREFIX),
            "the outer loops match on the prefix, got: {feedback}"
        );
        assert!(
            feedback.contains("evaluator") && feedback.contains("iteration budget"),
            "the feedback must put the spend on the evaluator, got: {feedback}"
        );
        assert!(
            !feedback.contains("rejected"),
            "the judge never reached a verdict, so it rejected nothing: {feedback}"
        );
        assert!(!result.passed, "an exhausted budget is not a pass");
        assert_eq!(result.attempts, 1, "an exhausted budget is not retryable");
        assert!(
            result.history[0].local_repairs.is_empty(),
            "no repair can be aimed at feedback that was never written"
        );
    }

    /// 一份只活在测试进程里的阶段产物记录。
    ///
    /// 与真库同一条读写语义：同一个 `(task, generation, repair, stage)` 只留
    /// 最后写的那一份，读出来的顺序是「先修复轮次、后阶段」。
    #[derive(Default)]
    struct MemoryStageStore {
        rows: std::sync::Mutex<Vec<cog_core::PgeStageCall>>,
        outputs: std::sync::Mutex<std::collections::HashMap<u32, Vec<u8>>>,
    }

    impl MemoryStageStore {
        fn stage(
            &self,
            task_id: &str,
            generation: u32,
            stage: cog_core::PgeStage,
        ) -> Option<cog_core::PgeStageCall> {
            self.rows
                .lock()
                .unwrap()
                .iter()
                .find(|row| {
                    row.task_id == task_id && row.generation == generation && row.stage == stage
                })
                .cloned()
        }
    }

    #[async_trait::async_trait]
    impl cog_core::PgeStageStore for MemoryStageStore {
        async fn record(&self, call: &cog_core::PgeStageCall) -> cog_core::SFResult<()> {
            let mut rows = self.rows.lock().unwrap();
            rows.retain(|row| {
                !(row.task_id == call.task_id
                    && row.generation == call.generation
                    && row.repair_iteration == call.repair_iteration
                    && row.stage == call.stage)
            });
            rows.push(call.clone());
            Ok(())
        }

        async fn record_output(
            &self,
            call: &cog_core::PgeStageCall,
            output: &[u8],
        ) -> cog_core::SFResult<()> {
            let oid = (self.outputs.lock().unwrap().len() as u32) + 1;
            self.outputs.lock().unwrap().insert(oid, output.to_vec());
            let mut indexed = call.clone();
            indexed.output_oid = Some(oid);
            indexed.output_sha256 = Some(format!("sha-{}", output.len()));
            indexed.output_bytes = Some(output.len() as u64);
            self.record(&indexed).await
        }

        async fn output(
            &self,
            call: &cog_core::PgeStageCall,
        ) -> cog_core::SFResult<Option<Vec<u8>>> {
            Ok(call
                .output_oid
                .and_then(|oid| self.outputs.lock().unwrap().get(&oid).cloned()))
        }

        async fn generation(
            &self,
            task_id: &str,
            generation: u32,
        ) -> cog_core::SFResult<Vec<cog_core::PgeStageCall>> {
            let mut rows: Vec<_> = self
                .rows
                .lock()
                .unwrap()
                .iter()
                .filter(|row| row.task_id == task_id && row.generation == generation)
                .cloned()
                .collect();
            rows.sort_by_key(|row| (row.repair_iteration, row.stage.rank()));
            Ok(rows)
        }
    }

    /// 测试用事件流：身份就是响应的 JSON 文本，按它合成一条带响应正文的
    /// `llm_call`（正文仍在 LlmCall 的内存字段上，交给同一份重算逻辑）。
    struct MemoryCallStore;

    #[async_trait::async_trait]
    impl cog_core::EventStore for MemoryCallStore {
        fn writer(&self) -> &str {
            "probe"
        }

        fn next_event_id(&self) -> String {
            "E".into()
        }

        async fn append(&self, _event: cog_core::FactEvent) -> cog_core::SFResult<()> {
            Ok(())
        }

        async fn llm_call_by_id(
            &self,
            call_id: &str,
        ) -> cog_core::SFResult<Option<cog_core::LlmCall>> {
            let response = serde_json::json!({
                "content": [{"type": "text", "text": call_id}]
            });
            Ok(Some(cog_core::LlmCall {
                call_id: call_id.to_string(),
                upstream: "-".into(),
                api_style: "-".into(),
                model: "m".into(),
                result: "ok".into(),
                input_tokens: 0,
                output_tokens: 0,
                cached_tokens: 0,
                cache_created_tokens: None,
                origin: "gateway_pool".into(),
                owner: None,
                latency_ms: Some(1),
                task_id: None,
                actor: "agent:test".into(),
                cost_micros: None,
                price_book: None,
                batch_id: None,
                session: None,
                pace: None,
                tokens_reasoning: None,
                refusal_kind: None,
                retry_after_secs: None,
                usage_outcome: None,
                estimated_input: None,
                refused_scope: None,
                finish_reason: None,
                ttft_ms: None,
                prompt_manifest: None,
                prompt_dropped: None,
                request_sha256: None,
                request_bytes: None,
                response_sha256: None,
                response_bytes: None,
                response_seen_bytes: None,
                request_body_oid: None,
                response_body_oid: None,
                stage: None,
                request_body: None,
                response_body: Some(response.to_string()),
                at: chrono::Utc::now(),
            }))
        }

        async fn latest_llm_call(
            &self,
            _actor: &str,
            _task_id: Option<&str>,
        ) -> cog_core::SFResult<Option<cog_core::LlmCall>> {
            Ok(None)
        }
    }

    fn config() -> PgePipelineConfig {
        PgePipelineConfig {
            local_repair_max: 2,
            stall_threshold: 2,
        }
    }

    fn planning_agent() -> PlannerActor {
        PlannerActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({
                "summary": "s",
                "definition": "这一类：改出一份可读的改动；做完＝树上那段代码就是它说的样子",
                "plan": {"steps": ["edit"]},
                "sub_tasks": [],
                "acceptance_criteria": [],
                // 完成判读的是待办的三格；没有一条时它答「计划没有写出一条待办」，
                // 而这些用例要量的正是判者那一侧的结局。
                "items": [{"id": "t1", "terminal": "the workspace holds the edit the plan describes",
                           "now": "no edit yet", "gap": "the edit is not in the tree"}]
            }),
        }))
    }

    fn diff_generator(diff: &str) -> GeneratorActor {
        GeneratorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({ "content": diff }),
        }))
    }

    fn passing_evaluator() -> EvaluatorActor {
        EvaluatorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({
                "verdict": "pass",
                "score": 92,
                "feedback": "good",
                "criteria": [],
            }),
        }))
    }

    fn never_asked() -> MockAgent {
        MockAgent {
            response: serde_json::json!(PANIC_ON_PROMPT),
        }
    }

    #[derive(Debug)]
    struct RecordingDraftHandler {
        calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl DesignDocDraftHandler for RecordingDraftHandler {
        async fn handle(
            &self,
            draft: &crate::squad::pge::types::DesignDocDraft,
        ) -> cog_core::SFResult<bool> {
            assert_eq!(draft.doc_path, "internal-docs/2026-12-24_draft.md");
            self.calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(true)
        }
    }

    #[tokio::test]
    async fn a_planner_draft_holds_before_generation_without_asking_the_generator() {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let pipeline = PgePipeline::new(config()).with_design_doc_draft_handler(
            std::sync::Arc::new(RecordingDraftHandler {
                calls: calls.clone(),
            }),
        );
        let generator = GeneratorActor::new(std::sync::Arc::new(never_asked()));
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(never_asked()));
        let plan = PlannerOutput {
            summary: "plan".into(),
            plan: serde_json::json!({}),
            sub_tasks: Vec::new(),
            acceptance_criteria: Vec::new(),
            targets: Vec::new(),
            items: Vec::new(),
            definition: None,
            design_doc_draft: Some(crate::squad::pge::types::DesignDocDraft {
                doc_path: "internal-docs/2026-12-24_draft.md".into(),
                content: "# Terminal\n\nthe finished world".into(),
                base_rev: String::new(),
                base_sha256: String::new(),
            }),
        };
        let task = test_task("draft a terminal design doc");
        let result = pipeline
            .execute_declared_scope(&task, serde_json::json!({}), &plan, &generator, &evaluator)
            .await;
        assert_eq!(
            result.terminal_reason.as_deref(),
            Some("awaiting_design_doc_projection")
        );
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::Relaxed),
            1,
            "the draft went through the writeback handler exactly once"
        );
    }

    /// 生成在评估之前就记下来了。
    ///
    /// 一次运行要串起最多七通推理调用，任何一通因为上游配额耗尽而失败都会把
    /// 内存里那份已经付过费的 diff 一起带走——而跑不完的运行恰恰是最需要那份
    /// diff 的。这里让评估这一格直接炸掉：它能被证明的唯一方式是记录在它被
    /// 问到之前已经写下，而不是运行结束时顺手写的。
    #[tokio::test]
    async fn a_generation_is_recorded_before_the_evaluator_is_asked_for_a_verdict() {
        use futures::FutureExt;
        let store = std::sync::Arc::new(MemoryStageStore::default());
        let pipeline = PgePipeline::new(config())
            .with_stage_store(store.clone(), "change-ledger-abc")
            .with_llm_events(std::sync::Arc::new(MemoryCallStore));

        let planner = planning_agent();
        let diff =
            "diff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n@@ -1,1 +1,1 @@\n-old\n+new\n";
        let generator = diff_generator(diff);
        let evaluator = EvaluatorActor::new(std::sync::Arc::new(never_asked()));

        let task = test_task("edit x.rs");
        let outcome = std::panic::AssertUnwindSafe(pipeline.execute_task(
            &task,
            serde_json::json!({}),
            &planner,
            &generator,
            &evaluator,
        ))
        .catch_unwind()
        .await;
        assert!(
            outcome.is_err(),
            "the evaluator must have panicked, or this test proves nothing about ordering"
        );

        let plan = store
            .stage("change-ledger-abc", 1, cog_core::PgeStage::Planned)
            .expect("the plan was written before the evaluator was asked");
        assert!(
            plan.call_id.contains("\"steps\":[\"edit\"]"),
            "the index points at the planner's canonical call: {}",
            plan.call_id
        );
        let generation = store
            .stage("change-ledger-abc", 1, cog_core::PgeStage::Generated)
            .expect("the generation was written before the evaluator was asked");
        assert!(
            generation.call_id.contains("diff --git a/x.rs b/x.rs"),
            "the index points at the generator's canonical call: {}",
            generation.call_id
        );
        assert!(
            store
                .stage("change-ledger-abc", 1, cog_core::PgeStage::Evaluated)
                .is_none(),
            "the evaluator never answered, so no verdict can be on record"
        );
    }

    /// A dispatched change's stage products carry the change they belong to.
    ///
    /// The ledger recomputes a change's task id from the identity it holds, so
    /// the id alone can lead back to the change; the identity is also copied onto
    /// the row so a reader of this table alone can place the product without
    /// knowing that hash scheme. A row that lost it would make "which change
    /// produced this diff" a question only the ledger's own reader could answer.
    #[tokio::test]
    async fn a_dispatched_change_stamps_its_identity_on_every_stage_row() {
        let store = std::sync::Arc::new(MemoryStageStore::default());
        let pipeline = PgePipeline::new(config())
            .with_stage_store(store.clone(), "change-ledger-abc")
            .with_llm_events(std::sync::Arc::new(MemoryCallStore));

        let mut task = test_task("edit x.rs");
        task.input[cog_core::INPUT_CHANGE_IDENTITY] = serde_json::json!({
            "kind": "grep",
            "scope": "crates/a",
            "literal": "fn thing",
        });

        let _ = pipeline
            .execute_task(
                &task,
                serde_json::json!({}),
                &planning_agent(),
                &diff_generator("diff --git a/x.rs b/x.rs\n"),
                &passing_evaluator(),
            )
            .await;

        let rows = store.rows.lock().unwrap();
        assert!(!rows.is_empty(), "the run produced stage products");
        for row in rows.iter() {
            assert_eq!(
                row.change_identity.as_ref().and_then(|v| v.get("literal")),
                Some(&serde_json::json!("fn thing")),
                "the {} row lost the change it was produced for",
                row.stage.as_str()
            );
        }
    }

    /// 同一个目标在另一件活名下再问一次，不是同一个请求。
    ///
    /// Ralph 每一轮都换一个任务 id 把同一个目标重新问一遍——目标逐字不变，
    /// 变的是这一轮被要求换掉的重置策略。账上按「哪件活」分格，两轮只差这一
    /// 格；把这一格漏出摘要，第二轮就会接着上一轮的生成往下判：被要求做的事
    /// 一次都没做，循环在同一个 diff 上判到停滞。
    #[test]
    fn the_same_input_under_another_task_id_is_another_request() {
        let asked_once = test_task("edit x.rs");
        let mut asked_again = asked_once.clone();
        assert_eq!(
            GenerationArchive::request_sha256(&asked_once),
            GenerationArchive::request_sha256(&asked_again),
            "同一件活重问一次，还是同一个请求"
        );
        asked_again.id = format!("{}-r1", asked_once.id);
        assert_ne!(
            GenerationArchive::request_sha256(&asked_once),
            GenerationArchive::request_sha256(&asked_again),
            "另一件活问同一件事，是另一个请求"
        );
    }

    /// 第二次跑同一个任务时，上一趟买过的生成与判词接着用。
    ///
    /// 这份记录的全部意义在此：上游在半路断掉之后，再跑一趟不该第二次付钱。
    /// 这里让第二趟的三个角色都炸掉——它能跑完，唯一的原因是它们根本没说上话。
    #[tokio::test]
    async fn a_second_pass_over_the_same_task_buys_neither_plan_nor_generation_again() {
        let store = std::sync::Arc::new(MemoryStageStore::default());
        let archive = || {
            PgePipeline::new(config())
                .with_stage_store(store.clone(), "change-ledger-abc")
                .with_llm_events(std::sync::Arc::new(MemoryCallStore))
        };

        let task = test_task("edit x.rs");
        let diff =
            "diff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n@@ -1,1 +1,1 @@\n-old\n+new\n";

        let bought = archive()
            .execute_task(
                &task,
                serde_json::json!({}),
                &planning_agent(),
                &diff_generator(diff),
                &passing_evaluator(),
            )
            .await;
        assert!(
            bought.passed,
            "the first pass has to pass for the second to resume"
        );
        assert!(
            store
                .stage("change-ledger-abc", 1, cog_core::PgeStage::Evaluated)
                .is_some(),
            "the verdict is recorded under the generation it judged"
        );

        // 第二趟：三个角色都被问到就炸，跑完即证明一次上游都没打过。
        let resumed = archive()
            .execute_task(
                &task,
                serde_json::json!({}),
                &PlannerActor::new(std::sync::Arc::new(never_asked())),
                &GeneratorActor::new(std::sync::Arc::new(never_asked())),
                &EvaluatorActor::new(std::sync::Arc::new(never_asked())),
            )
            .await;

        assert!(
            resumed.passed,
            "the second pass judged what the first pass recorded, got: {:?}",
            resumed.final_evaluation.feedback
        );
        assert_eq!(
            resumed.final_generation.content,
            serde_json::json!(diff),
            "the resumed pass carries the generation the first pass paid for"
        );
    }

    /// 只买到计划的运行，下一趟只补生成，不重买计划。
    ///
    /// 计划与生成是两条独立的付款：运行死在两者之间时，上一趟买到的是计划。
    /// 把两份产物合成一条记录，会让「有生成才算买到过」变成唯一的重用条件，
    /// 于是下一趟把那份已经付过费的计划再买一次。
    #[tokio::test]
    async fn a_run_that_stopped_after_planning_resumes_without_buying_the_plan_again() {
        use futures::FutureExt;
        let store = std::sync::Arc::new(MemoryStageStore::default());
        let archive = || {
            PgePipeline::new(config())
                .with_stage_store(store.clone(), "change-ledger-abc")
                .with_llm_events(std::sync::Arc::new(MemoryCallStore))
        };

        let task = test_task("edit x.rs");
        let diff = "diff --git a/x.rs b/x.rs\n";

        // 第一趟：计划买到了，生成这一格直接炸掉。
        let stopped = std::panic::AssertUnwindSafe(archive().execute_task(
            &task,
            serde_json::json!({}),
            &planning_agent(),
            &GeneratorActor::new(std::sync::Arc::new(never_asked())),
            &passing_evaluator(),
        ))
        .catch_unwind()
        .await;
        assert!(
            stopped.is_err(),
            "the generator panicked, so the run stopped"
        );
        assert!(
            store
                .stage("change-ledger-abc", 1, cog_core::PgeStage::Planned)
                .is_some(),
            "the plan was recorded before the generator was asked"
        );
        assert!(
            store
                .stage("change-ledger-abc", 1, cog_core::PgeStage::Generated)
                .is_none(),
            "nothing generated, so nothing to record"
        );

        // 第二趟：planer 被问到就炸。跑完即证明计划是从记录里拿的。
        let resumed = archive()
            .execute_task(
                &task,
                serde_json::json!({}),
                &PlannerActor::new(std::sync::Arc::new(never_asked())),
                &diff_generator(diff),
                &passing_evaluator(),
            )
            .await;
        assert!(
            resumed.passed,
            "the second pass bought only the missing half, got: {:?}",
            resumed.final_evaluation.feedback
        );
        assert_eq!(
            resumed.final_plan.plan["steps"][0], "edit",
            "the plan handed to the generator is the one the first pass paid for"
        );
    }

    /// 同一个任务换了请求，就不许拿旧产物顶上。
    ///
    /// 任务 id 可以被重新用作另一件事的编号；上一趟那份 diff 回答的是上一个
    /// 目标，拿它当这一次的答案就是答非所问，而且这个错永远不会以失败的形式
    /// 出现——它会长成一份看起来能通过的生成。
    #[tokio::test]
    async fn a_different_request_under_the_same_task_id_buys_its_own_generation() {
        let store = std::sync::Arc::new(MemoryStageStore::default());
        let archive = || {
            PgePipeline::new(config())
                .with_stage_store(store.clone(), "change-ledger-abc")
                .with_llm_events(std::sync::Arc::new(MemoryCallStore))
        };

        let first = test_task("edit x.rs");
        let _ = archive()
            .execute_task(
                &first,
                serde_json::json!({}),
                &planning_agent(),
                &diff_generator("diff --git a/x.rs b/x.rs\n"),
                &passing_evaluator(),
            )
            .await;

        // 同一个任务 id、不同的请求：计划与生成都必须是这一趟自己的。
        let second = test_task("edit y.rs");
        let planner = PlannerActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({
                "summary": "another goal",
                "plan": {"steps": ["edit differently"]},
                "sub_tasks": [],
                "acceptance_criteria": []
            }),
        }));
        let fresh_diff = "diff --git a/y.rs b/y.rs\n";
        let resumed = archive()
            .execute_task(
                &second,
                serde_json::json!({}),
                &planner,
                &diff_generator(fresh_diff),
                &passing_evaluator(),
            )
            .await;

        assert_eq!(
            resumed.final_plan.plan["steps"][0], "edit differently",
            "the plan is the one this request bought, not the one a previous goal did"
        );
        assert_eq!(
            resumed.final_generation.content,
            serde_json::json!(fresh_diff),
            "the diff answers this request, not the previous one"
        );
    }

    /// 只把报告写在 `content` 里、`artifacts` 为空的交付，也是一份付过费的生成。
    ///
    /// 曾经这里按 `artifacts.is_empty()` 跳过落盘，于是运行时/报告类任务每重试
    /// 一次都要重新调用 Generator 与 Evaluator；第二趟三个角色都被问到就炸，
    /// 能跑完才证明它们从记录里接着用。
    #[tokio::test]
    async fn a_content_only_deliverable_is_reused_by_the_next_pass() {
        let store = std::sync::Arc::new(MemoryStageStore::default());
        let archive = || {
            PgePipeline::new(config())
                .with_stage_store(store.clone(), "change-ledger-report")
                .with_llm_events(std::sync::Arc::new(MemoryCallStore))
        };
        let task = test_task("write the terminal verification report");
        let report = GeneratorActor::new(std::sync::Arc::new(MockAgent {
            response: serde_json::json!({
                "content": {"report": "six nodes ready; every workload on the new revision"},
                "artifacts": [],
            }),
        }));

        let bought = archive()
            .execute_task(
                &task,
                serde_json::json!({}),
                &planning_agent(),
                &report,
                &passing_evaluator(),
            )
            .await;
        assert!(bought.passed, "the content-only generation passes");
        assert!(
            store
                .stage("change-ledger-report", 1, cog_core::PgeStage::Generated)
                .is_some(),
            "a content-only generation must be recorded"
        );
        assert!(
            store
                .stage("change-ledger-report", 1, cog_core::PgeStage::Evaluated)
                .is_some(),
            "the verdict on that generation must be recorded too"
        );

        let resumed = archive()
            .execute_task(
                &task,
                serde_json::json!({}),
                &PlannerActor::new(std::sync::Arc::new(never_asked())),
                &GeneratorActor::new(std::sync::Arc::new(never_asked())),
                &EvaluatorActor::new(std::sync::Arc::new(never_asked())),
            )
            .await;
        assert!(
            resumed.passed,
            "the second pass reused the content-only deliverable and its verdict"
        );
        assert_eq!(
            resumed.final_generation.content["report"],
            "six nodes ready; every workload on the new revision"
        );
    }

    /// 同一次尝试里的局部修复也是付过费的：重入时从记录接着判/接着修，不重买。
    #[tokio::test]
    async fn recorded_local_repairs_are_replayed_without_buying_them_again() {
        let store = std::sync::Arc::new(MemoryStageStore::default());
        let task = test_task("produce the report");
        let request = GenerationArchive::request_sha256(&task);
        let plan: PlannerOutput = serde_json::from_value(serde_json::json!({
            "summary": "s",
            "plan": {"steps": ["write"]},
            "items": [{
                "id": "t1",
                "terminal": "the report is delivered",
                "now": "no report yet",
                "gap": "the report is missing"
            }]
        }))
        .unwrap();
        let initial: GeneratorOutput = serde_json::from_value(serde_json::json!({
            "content": {"report": "draft"},
            "artifacts": [],
        }))
        .unwrap();
        let initial_eval: EvaluationResult = serde_json::from_value(serde_json::json!({
            "verdict": "fail",
            "feedback": "add the sampling timestamps",
            "score": 40,
            "criteria": []
        }))
        .unwrap();
        let repaired: GeneratorOutput = serde_json::from_value(serde_json::json!({
            "content": {"report": "final with timestamps"},
            "artifacts": [],
        }))
        .unwrap();
        let repaired_eval: EvaluationResult = serde_json::from_value(serde_json::json!({
            "verdict": "pass",
            "feedback": "good",
            "score": 95,
            "criteria": []
        }))
        .unwrap();

        let row = |repair_iteration, stage, product: serde_json::Value| cog_core::PgeStageCall {
            task_id: "change-ledger-repairs".into(),
            generation: 1,
            repair_iteration,
            stage,
            request_sha256: request.clone(),
            change_identity: None,
            call_id: product.to_string(),
            output_oid: None,
            output_sha256: None,
            output_bytes: None,
        };
        {
            let mut rows = store.rows.lock().unwrap();
            rows.extend([
                row(
                    0,
                    cog_core::PgeStage::Planned,
                    serde_json::to_value(&plan).unwrap(),
                ),
                row(
                    0,
                    cog_core::PgeStage::Generated,
                    serde_json::to_value(&initial).unwrap(),
                ),
                row(
                    0,
                    cog_core::PgeStage::Evaluated,
                    serde_json::to_value(&initial_eval).unwrap(),
                ),
                row(
                    1,
                    cog_core::PgeStage::Generated,
                    serde_json::to_value(&repaired).unwrap(),
                ),
                row(
                    1,
                    cog_core::PgeStage::Evaluated,
                    serde_json::to_value(&repaired_eval).unwrap(),
                ),
            ]);
        }

        let resumed = PgePipeline::new(config())
            .with_stage_store(store.clone(), "change-ledger-repairs")
            .with_llm_events(std::sync::Arc::new(MemoryCallStore))
            .execute_task(
                &task,
                serde_json::json!({}),
                &PlannerActor::new(std::sync::Arc::new(never_asked())),
                &GeneratorActor::new(std::sync::Arc::new(never_asked())),
                &EvaluatorActor::new(std::sync::Arc::new(never_asked())),
            )
            .await;

        assert!(resumed.passed, "the recorded repair pass is resumed");
        assert_eq!(
            resumed.final_generation.content["report"],
            "final with timestamps"
        );
        assert_eq!(resumed.history[0].local_repairs.len(), 1);
        assert_eq!(
            resumed.history[0].local_repairs[0].feedback,
            "add the sampling timestamps"
        );
    }
    fn stage_call_with_response(call_id: &str, response: serde_json::Value) -> cog_core::LlmCall {
        let response_body = serde_json::json!({
            "content": [{"type": "text", "text": response.to_string()}]
        })
        .to_string();
        cog_core::LlmCall {
            call_id: call_id.to_string(),
            upstream: "-".into(),
            api_style: "-".into(),
            model: "m".into(),
            result: "ok".into(),
            input_tokens: 0,
            output_tokens: 0,
            cached_tokens: 0,
            cache_created_tokens: None,
            origin: "gateway_pool".into(),
            owner: None,
            latency_ms: Some(1),
            task_id: None,
            actor: "agent:test".into(),
            cost_micros: None,
            price_book: None,
            batch_id: None,
            session: None,
            pace: None,
            tokens_reasoning: None,
            refusal_kind: None,
            retry_after_secs: None,
            usage_outcome: None,
            estimated_input: None,
            refused_scope: None,
            finish_reason: None,
            ttft_ms: None,
            prompt_manifest: None,
            prompt_dropped: None,
            request_sha256: None,
            request_bytes: None,
            response_sha256: None,
            response_bytes: None,
            response_seen_bytes: None,
            request_body_oid: None,
            response_body_oid: None,
            stage: None,
            request_body: None,
            response_body: Some(response_body),
            at: chrono::Utc::now(),
        }
    }

    struct StageCallEvents {
        calls: std::sync::Mutex<std::collections::HashMap<String, cog_core::LlmCall>>,
    }

    impl StageCallEvents {
        fn new(mut entries: Vec<(String, cog_core::LlmCall)>) -> Self {
            let mut calls = std::collections::HashMap::new();
            for (key, call) in entries.drain(..) {
                calls.insert(key, call);
            }
            Self {
                calls: std::sync::Mutex::new(calls),
            }
        }
    }

    #[async_trait::async_trait]
    impl cog_core::EventStore for StageCallEvents {
        fn writer(&self) -> &str {
            "probe"
        }

        fn next_event_id(&self) -> String {
            "E".into()
        }

        async fn append(&self, _event: cog_core::FactEvent) -> cog_core::SFResult<()> {
            Ok(())
        }

        async fn llm_call_for_stage(
            &self,
            task_id: &str,
            stage: &str,
        ) -> cog_core::SFResult<Option<cog_core::LlmCall>> {
            Ok(self
                .calls
                .lock()
                .unwrap()
                .get(&format!("{task_id}\0{stage}"))
                .cloned())
        }
    }

    #[tokio::test]
    async fn a_harvested_tree_diff_is_reused_from_the_stage_output_body() {
        let store = std::sync::Arc::new(MemoryStageStore::default());
        let task = test_task("edit x.rs");
        let request = GenerationArchive::request_sha256(&task);
        let plan_value = serde_json::json!({
            "summary": "s",
            "plan": {"steps": ["edit"]},
            "items": [{
                "id": "t1",
                "terminal": "the tree holds the edit",
                "now": "no edit yet",
                "gap": "the edit is missing"
            }]
        });
        let wrong = "diff --git a/wrong.rs b/wrong.rs\n--- a/wrong.rs\n+++ b/wrong.rs\n@@ -1 +1 @@\n-old\n+new\n";
        let tree = "diff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n@@ -1 +1 @@\n-old\n+new\n";
        let generated_call = serde_json::json!({"content": wrong}).to_string();
        let row = |stage, call_id: String, output: Option<&str>| cog_core::PgeStageCall {
            task_id: "change-ledger-abc".into(),
            generation: 1,
            repair_iteration: 0,
            stage,
            request_sha256: request.clone(),
            change_identity: None,
            call_id,
            output_oid: None,
            output_sha256: None,
            output_bytes: None,
        };
        cog_core::PgeStageStore::record(
            store.as_ref(),
            &row(cog_core::PgeStage::Planned, plan_value.to_string(), None),
        )
        .await
        .unwrap();
        cog_core::PgeStageStore::record_output(
            store.as_ref(),
            &row(cog_core::PgeStage::Generated, generated_call, None),
            tree.as_bytes(),
        )
        .await
        .unwrap();
        cog_core::PgeStageStore::record(
            store.as_ref(),
            &row(
                cog_core::PgeStage::Evaluated,
                serde_json::json!({
                    "verdict": "pass",
                    "feedback": "good",
                    "score": 100,
                    "criteria": []
                })
                .to_string(),
                None,
            ),
        )
        .await
        .unwrap();
        let resumed = PgePipeline::new(config())
            .with_stage_store(store.clone(), "change-ledger-abc")
            .with_llm_events(std::sync::Arc::new(MemoryCallStore))
            .execute_task(
                &task,
                serde_json::json!({}),
                &PlannerActor::new(std::sync::Arc::new(never_asked())),
                &GeneratorActor::new(std::sync::Arc::new(never_asked())),
                &EvaluatorActor::new(std::sync::Arc::new(never_asked())),
            )
            .await;
        assert!(resumed.passed);
        assert_eq!(
            resumed.final_generation.content,
            serde_json::json!(tree),
            "续跑必须使用工作树 harvest 的最终 diff，而不是模型原始答复"
        );
    }

    #[tokio::test]
    async fn a_stage_call_missing_its_index_row_is_found_by_the_stage_marker() {
        let store = std::sync::Arc::new(MemoryStageStore::default());
        let task = test_task("edit x.rs");
        let plan_value = serde_json::json!({
            "summary": "s",
            "plan": {"steps": ["edit"]},
            "items": [{
                "id": "t1",
                "terminal": "the tree holds the edit",
                "now": "no edit yet",
                "gap": "the edit is missing"
            }]
        });
        let diff = "diff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n@@ -1 +1 @@\n-old\n+new\n";
        let eval_value = serde_json::json!({
            "verdict": "pass",
            "feedback": "good",
            "score": 100,
            "criteria": []
        });
        let events = StageCallEvents::new(vec![
            (
                format!("{}\0{}", task.id, stage_marker(&task, 1, 0, "planned")),
                stage_call_with_response("c-plan", plan_value),
            ),
            (
                format!("{}\0{}", task.id, stage_marker(&task, 1, 0, "generated")),
                stage_call_with_response("c-gen", serde_json::json!({"content": diff})),
            ),
            (
                format!("{}\0{}", task.id, stage_marker(&task, 1, 0, "evaluated")),
                stage_call_with_response("c-eval", eval_value),
            ),
        ]);
        let resumed = PgePipeline::new(config())
            .with_stage_store(store, "change-ledger-abc")
            .with_llm_events(std::sync::Arc::new(events))
            .execute_task(
                &task,
                serde_json::json!({}),
                &PlannerActor::new(std::sync::Arc::new(never_asked())),
                &GeneratorActor::new(std::sync::Arc::new(never_asked())),
                &EvaluatorActor::new(std::sync::Arc::new(never_asked())),
            )
            .await;
        assert!(resumed.passed);
        assert_eq!(resumed.final_generation.content, serde_json::json!(diff));
        assert_eq!(resumed.final_plan.plan["steps"][0], "edit");
    }
}
