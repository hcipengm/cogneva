//! Loop 1 — Ralph Loop（Squad 外层质量控制循环）。
//! - 停止条件只有一个：**终态到了**（PGE Pass）。其余都不是「结束」：
//!   停滞是**诊断的触发**——说出根因、改一处（判据／计划／执行者／输入），
//!   然后继续；缺的若是只有属主能给的输入，则带着那个问题停下，条目仍开着。
//! - 全局重置策略（非局部修补）：Identical / Modified / Escalated。
//! - 没有迭代预算：轮数不是「停」的理由。花掉的 token 与时长作为读数可见，
//!   由人决定要不要停；由循环自己按轮数宣布结束，会把「还在收敛」的活掐死，
//!   而那一刻与「本来就不收敛」在读数上同形。

use crate::actors::{EvaluatorActor, GeneratorActor, PlannerActor};
use crate::squad::classify::{classify, declared_in, PACED_CLASS};
use crate::squad::pge::pipeline::{PgePipeline, PgePipelineResult, PlanScope};
use crate::squad::pge::stall::{made_progress, progress_signals_from_evaluation, ProgressSignals};
use crate::squad::pge::types::{CriterionVerdict, EvaluationResult, PlannerOutput, Verdict};
use cog_core::{Task, TaskType};
use std::sync::Arc;

/// Findings that actually refused a criterion. A review that never reached a
/// model is an environment failure, not a judgment on the terminal; treating it
/// as a refusal made the loop rewrite a valid plan whenever an upstream blipped.
fn refused_criteria(findings: &[CriterionVerdict]) -> Vec<&CriterionVerdict> {
    findings
        .iter()
        .filter(|verdict| !verdict.ok && !verdict.unjudged())
        .collect()
}

/// 固定批次里所有任务引用的设计文档，按身份去重并稳定排序。判据审与完成判
/// 读同一份文档集合，不因某条任务没写引用就少给另一条。
fn batch_design_docs(tasks: &[Task], request: &serde_json::Value) -> Vec<cog_core::DesignDocRef> {
    let mut docs: Vec<cog_core::DesignDocRef> = tasks
        .iter()
        .flat_map(|task| task.design_docs.iter().cloned())
        .chain(
            request
                .get("design_docs")
                .cloned()
                .and_then(|value| serde_json::from_value::<Vec<cog_core::DesignDocRef>>(value).ok())
                .unwrap_or_default(),
        )
        .collect();
    docs.sort_by(|a, b| {
        (&a.doc_path, &a.source_rev, &a.sha256).cmp(&(&b.doc_path, &b.source_rev, &b.sha256))
    });
    docs.dedup();
    docs
}

/// 分解被同一句判词连续拒了两次时的终止原因。
///
/// 与「停滞」分开命名，因为它们的知识不同：停滞说的是这一窗都没买到进展，
/// 这一条说的是**上一轮的判词原样回来了**——生产者这一轮没有被告知任何新的
/// 东西，所以下一轮不可能写出不同的计划。改名等于改读数的身份，读面按它取行。
pub const REPLAYED_REFUSAL: &str = "replayed_refusal";

/// 失败分类的稳定半段：分类学、答案的形状。
///
/// 它与被分类的失败无关，所以它必须逐字节相同地待在整个请求的最前面——
/// 系统消息就是这个位置。此前它和 `Evaluation result:` / `History` 同处一条
/// 用户消息，且**答案 schema 排在两者之后**：请求的第一个字节就已经和上一次
/// 不同，于是这段常量每次失败都重买一遍，运行得越久买得越多。剩下的用户消息
/// 只装这一次的失败本身。
const FAILURE_CLASSIFIER_SYSTEM: &str = "\
A squad of agents attempted a task but failed. \
Analyze the failure and classify it into one of the following types:\n\
\n\
- Contradiction: the plan and the generated output contradict each other. → strategy: Modified (adjust prompt/context).\n\
- SkillGap: the generator lacks the skill/tool needed to execute the plan. → strategy: Escalated (swap agent composition).\n\
- AmbiguousRequirement: the goal/requirement is unclear or contradictory. → strategy: Modified (re-analyze goal).\n\
- ResourceError: external tool/API failed (network timeout, rate limit, etc.). → strategy: Identical (simple retry).\n\
- LogicError: the generated code/reasoning contains a logical bug. → strategy: Modified (inject error hint).\n\
- Unrecoverable: the task is fundamentally impossible or requires human judgment. → strategy: Unrecoverable.\n\
\n\
Respond with **only** a JSON object matching this schema:\n\
{\"failure_type\":\"...\",\"root_cause\":\"...\",\"recommended_strategy\":\"...\",\"suggested_modifications\":\"...\"}";

/// Ralph Loop 的最终判定。
#[derive(Debug, Clone)]
pub enum RalphVerdict {
    /// PGE 通过，任务完成。
    Passed {
        result: serde_json::Value,
        iterations: u32,
        history: Vec<RalphIteration>,
    },
    /// 判定不可修复，需上报人工。
    Unrecoverable {
        reason: String,
        iterations: u32,
        history: Vec<RalphIteration>,
    },
    /// 上游池停供，这一轮**没有开始**。
    ///
    /// 与 `Unrecoverable` 分开是为了不把断供记成对这份工作的判决：同一个断言
    /// 每一轮都会得到同一个结果，而断供是环境的事，闸抬起来就该从下一轮接着
    /// 跑。合成一类，判词面就只能看到"这件活不行了"，而下一次重驱仍会撞同一
    /// 堵墙——2026-11-07 实测：池判定 15:04 落下、15:50 抬起，中间 46 分钟里
    /// 仍有约 660 轮打在同一个不通的面上，一半当场失败并各写一条事件。
    ///
    /// `iterations` 是这一任已经跑完的轮数，`history` 原样带回：调用方据此知道
    /// 工作停在哪里，而不是从零再来。
    Paused {
        /// 拒绝这件事开工的原因，类型化。调用方据此决定这笔账记在谁头上，
        /// 而不是回头去认文本里的措辞。
        cause: cog_core::contract::outcome::FailureCause,
        reason: String,
        iterations: u32,
        history: Vec<RalphIteration>,
    },
}

pub use cog_core::contract::change_ledger::{RalphIteration, ResetStrategy};

/// 失败原因分析结果。
#[derive(Debug, Clone)]
pub enum FailureAnalysis {
    /// 可修复，附带建议的重置策略。
    Recoverable(ResetStrategy),
    /// 不可修复，附带原因。
    Unrecoverable(String),
}

/// Semantic failure classification returned by LLM analysis.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct SemanticFailureAnalysis {
    /// One of: Contradiction, SkillGap, AmbiguousRequirement, ResourceError, LogicError, Unrecoverable
    pub failure_type: String,
    /// Human-readable root cause.
    pub root_cause: String,
    /// Recommended reset strategy: Identical, Modified, Escalated
    pub recommended_strategy: String,
    pub suggested_modifications: String,
}

/// Ralph Loop 配置。
#[derive(Debug, Clone, Copy)]
pub struct RalphLoopConfig {
    /// 停滞窗口：最近这么多轮不买进展即判定停滞并终止。两条判据任一命中
    /// 都算停滞——归一化反馈逐字相同（同一失败原样重放），或评估结论没有
    /// 抬升（分数与标准项都平，即换着说法重复同一个失败）。0 = 关闭
    /// 停滞检测。
    pub stagnation_window: u32,
}

// 停滞时最多换三档（同题重试 → 改上下文 → 换执行者）。这是**策略的档数**，
// 不是轮数：换完这三档仍没买到进展，缺的就是属主手里的那份输入。
// cap: fixed — 三档＝重置策略闭集的词数（Identical / Modified / Escalated）：换一处只能换这三档之一，换完就是问属主
// keep: 删掉后升级次数超过闭集档数，换完无处可换却还在升；由「三档闭集」兜住
const MAX_STALL_ESCALATIONS: u8 = 3;

impl Default for RalphLoopConfig {
    fn default() -> Self {
        // 窗口由实测导出：这套部署见过的「平了 K 轮之后才买到一次进展」里最大的 K。
        // 还没有样本时是 0——「量不到」不判停滞，否则会把还没跑够读成已经停滞。
        Self {
            stagnation_window: crate::stagnation::window_rounds(),
        }
    }
}

/// Board field under which the Ralph iteration history of a task is stored.
/// Persisting it after every iteration lets a restarted task resume with its
/// accumulated feedback instead of restarting blind.
const RALPH_HISTORY_FIELD: &str = "ralph_history";

/// Event type under which a finished iteration is appended to the cold
/// archive. The board holds the tail because that is all a restart consumes;
/// this channel is append-only and keeps the whole sequence, which is what
/// post-hoc root-cause analysis of a non-converging run needs.
/// Re-exported from the contract: the same word is read by the reading that
/// joins these rounds to the changes they belong to, and two spellings of one
/// event type disagree silently by finding no rows.
pub use cog_core::contract::change_ledger::RALPH_ITERATION_EVENT;

/// Read back a task's archived iterations, oldest first. `limit` bounds one
/// call because the event store has no streaming read, and a re-driven task
/// keeps appending to the same sequence rather than replacing it — so a caller
/// that expects more pages by raising the limit.
pub async fn archived_iterations(
    backend: &dyn cog_core::StateBackend,
    task_id: &str,
    limit: usize,
) -> cog_core::SFResult<Vec<RalphIteration>> {
    backend
        .get_events(task_id, 0, limit)
        .await?
        .into_iter()
        .filter(|event| event.event_type == RALPH_ITERATION_EVENT)
        .map(|event| {
            serde_json::from_value::<RalphIteration>(event.payload)
                .map_err(cog_core::SFError::Serialization)
        })
        .collect()
}

/// 一轮运行的名字：先说它在替谁干活，再说这是第几轮、哪一次执行。
///
/// 旧名字是 `ralph-pipeline-<uuid>`，只说了"有过一次运行"。账上 14.5 万行摊在
/// 9.96 万个这样的 id 上（每个 1.5 行），任何一行都答不出它属于哪件活——归属
/// 那时只能靠这个 id，于是成本恒读作 0。归属现在按所属任务记，这个名字补的是
/// 另一半：日志、沙箱目录、工具产物上的名字要能直接读出任务，不用回去查一次。
///
/// 没有所属任务时不编一个假任务名（编出来的会被读成一件真花过钱的任务），
/// 退回可认的 `ralph-*` 前缀。轮次隔开同一次执行里的两轮，短码隔开同一件活的
/// 两次执行——沙箱工作目录就按这个名字分。
fn iteration_run_id(owner: Option<&str>, stage: &str, iteration: u32, nonce: &str) -> String {
    match owner {
        Some(owner) => format!("{owner}-ralph-{stage}-i{iteration}-{nonce}"),
        None => format!("ralph-{stage}-i{iteration}-{nonce}"),
    }
}

/// 现在几点（Unix 秒）。读不到系统钟时退到 0：一条时刻记错的迭代好过一条
/// 因为读不到钟就写不进去的迭代（后者会让整段归档缺一轮）。
fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Ralph Loop 外层质量控制循环。
/// 确定性环境/协议失败没有对作品下判词，不能写成完成判的失败结论。
fn terminal_sha256(terminal: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(terminal.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn completion_review_is_a_work_verdict(result: &PgePipelineResult) -> bool {
    result.terminal_reason.is_none()
}

/// The edited world after a failed completion review. The reviewer's reason is
/// the new gap, so the `now` cell must stop repeating the pre-edit world: it
/// names the artifacts and changed paths the attempt actually produced, and
/// falls back to the prior reading only when there is no evidence to read.
fn edited_world_now(result: &PgePipelineResult, fallback_now: &str) -> String {
    let mut observed: Vec<String> = Vec::new();
    for artifact in &result.final_generation.artifacts {
        if artifact.content.trim().is_empty() {
            continue;
        }
        if artifact.is_change() {
            let canonical = cog_core::contract::observable_surface::normalized_diff_canonical(
                &artifact.content,
            );
            let paths: Vec<&str> = canonical
                .lines()
                .filter(|line| {
                    !line.starts_with('+') && !line.starts_with('-') && !line.trim().is_empty()
                })
                .collect();
            if paths.is_empty() {
                observed.push(format!("已产出变更 {}", artifact.name));
            } else {
                observed.push(format!("已改路径 {}", paths.join(", ")));
            }
        } else {
            observed.push(format!(
                "已产出 {} ({})",
                artifact.name, artifact.artifact_type
            ));
        }
    }
    if observed.is_empty() {
        return fallback_now.to_string();
    }
    observed.sort();
    observed.dedup();
    format!("编辑后的世界：{}", observed.join("；"))
}

fn task_change_measurement(
    task_id: &str,
    gap: &str,
    passed: bool,
) -> cog_core::contract::change_ledger::ChangeMeasurement {
    use cog_core::contract::change_ledger::{ChangeIdentity, ChangeMeasurement, ChangeState};
    let identity = ChangeIdentity::for_task(task_id);
    let mut measurement = ChangeMeasurement::new(
        identity,
        if passed {
            ChangeState::Landed
        } else {
            ChangeState::Pending
        },
    );
    if !passed {
        measurement.observation = Some(gap.to_string());
    }
    measurement
}

pub struct RalphLoop {
    config: RalphLoopConfig,
    llm_provider: Option<Arc<dyn cog_core::LlmClient>>,
    /// 跨重试累积的迭代历史，支持 Ralph Loop 跨 Squad 重试复用历史。
    ///
    /// 它是**上下文**，不是额度：每次执行的迭代都从 1 开始计数，已归档的
    /// 历史只提供两件东西——上一轮的反馈，以及"这个目标还没有买过进展"的
    /// 证据。历史曾经同时充当终身计数器，于是一个逐次成功的任务会把自己
    /// 的成功逐条记成消耗，攒满预算后永久返回"预算耗尽"且不再执行：系统
    /// 一旦失败过就再也无法用改进后的代码重试同一个目标。
    history: Vec<RalphIteration>,
    /// 这条循环替哪件活干活。两个用途共用同一个 id：历史从该任务的 context
    /// board 读进来、每轮写回去（崩掉的 Pod 由替补接着跑），以及分类器那一问
    /// 的花销记在这件活名下——账本按任务读成本时，没有这一格就少算了它。
    task_id: Option<String>,
    state_backend: Option<Arc<dyn cog_core::StateBackend>>,
    /// 这个循环对象自己这一次执行的短码，只出现在每一轮运行的名字里。
    ///
    /// 它不参与归属——账本按所属任务记。它挡的是另一件事：沙箱工作目录按运行
    /// 名字分目录，同一个任务在另一个进程里重新开跑时必须落到另一个目录里，
    /// 否则一个人半路死掉的检出就成了另一个人的起点。
    run_nonce: String,
    /// 上游池的暂停开关。
    ///
    /// 这条循环此前不看任何闸：上游断供时它照样一轮一轮地重装弹，每一轮都撞
    /// 同一个面、写一条失败。而闸本来就在（调度器按 `TaskClass::LlmDependent`
    /// 发的那一个），只是没人问它。没有闸对象时不改变任何行为——一个不认识
    /// 这道闸的进程，与从前一模一样。
    pause_gate: Option<Arc<dyn cog_core::SchedulerGate>>,
    /// 这一跑里已经为「停滞」换过几次档。换档是**改一处**的证据：同题重试 →
    /// 改上下文 → 换执行者，换完仍无进展就是缺属主那份输入。
    stall_escalations: u8,
    /// 判据的修订从哪儿读。判据只在下一次计划时定下，之后每一圈都对着同一段话
    /// 说；要换那一段话，只能发一条带理由的修订。没有读面的进程与从前一样：
    /// 计划定下之后它的判据不会变。
    terminal_revisions: Option<Arc<dyn cog_core::contract::terminal_revision::TerminalRevisions>>,
    /// 轮次事实的写口（事件流）；没有时退回旧的 git 轮书读面。
    round_events: Option<Arc<dyn cog_core::RoundEvents>>,
    /// 任务事实所在的工作区，收口写入按它定位任务行。
    workspace_id: String,
    /// 变更账：任务 gap 与测量结论投影到账上的唯一写口。
    change_ledger: Option<Arc<dyn cog_core::ChangeLedgerStore>>,
}

impl Default for RalphLoop {
    fn default() -> Self {
        Self {
            config: RalphLoopConfig::default(),
            llm_provider: None,
            history: Vec::new(),
            task_id: None,
            // cap: fixed — 计数从 0 起：它是这一任跑过的升级次数，不是容量
            // keep: 删掉后这一任跑过的升级次数没有起点，计数从别的数起；由「计数从 0 起」兜住
            stall_escalations: 0,
            state_backend: None,
            run_nonce: uuid::Uuid::new_v4().simple().to_string()[..8].to_string(),
            pause_gate: None,
            terminal_revisions: None,
            round_events: None,
            workspace_id: "default".to_string(),
            change_ledger: None,
        }
    }
}

impl RalphLoop {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_config(config: RalphLoopConfig) -> Self {
        Self {
            config,
            ..Default::default()
        }
    }

    pub fn with_llm_provider(mut self, llm: Arc<dyn cog_core::LlmClient>) -> Self {
        self.llm_provider = Some(llm);
        self
    }

    /// 让这条循环认识上游池的暂停开关。
    ///
    /// 问的是 `TaskClass::LlmDependent` 这一格，不是全局那一格：这条循环的每一
    /// 轮都要调模型，所以池停供就是它的全部依赖停供；而构建、部署、读数这些
    /// 不受池影响的活由全局闸那一侧管，不从这里过。
    pub fn with_pause_gate(mut self, gate: Arc<dyn cog_core::SchedulerGate>) -> Self {
        self.pause_gate = Some(gate);
        self
    }

    /// 让这条循环在每一轮开始前读一次判据的修订：计划只做一次，但「那一段话」
    /// 可以被一条带理由的修订换掉，之后每一圈对着新的那段说。
    pub fn with_terminal_revisions(
        mut self,
        revisions: Arc<dyn cog_core::contract::terminal_revision::TerminalRevisions>,
    ) -> Self {
        self.terminal_revisions = Some(revisions);
        self
    }

    pub fn with_round_events(mut self, events: Arc<dyn cog_core::RoundEvents>) -> Self {
        self.round_events = Some(events);
        self
    }

    pub fn with_workspace_id(mut self, workspace_id: impl Into<String>) -> Self {
        self.workspace_id = workspace_id.into();
        self
    }

    pub fn with_change_ledger(mut self, ledger: Arc<dyn cog_core::ChangeLedgerStore>) -> Self {
        self.change_ledger = Some(ledger);
        self
    }

    /// 合上这条执行自己开启的那一轮。没开过轮的路径不碰别人的轮；关闭失败
    /// 只留日志，不能把已经得到的判词改写成另一件事。
    async fn close_round(&self, round: &str) {
        let Some(events) = self.round_events.as_ref() else {
            return;
        };
        if let Err(e) = events.close(round, &self.actor_name()).await {
            tracing::warn!(round = %round, error = %e, "这一轮没在事件流里合上");
        }
    }

    /// 这一轮能不能开工。没有闸对象的进程与从前一样，永远能开工。
    fn paused_reason(&self) -> Option<(cog_core::contract::outcome::FailureCause, String)> {
        let gate = self.pause_gate.as_ref()?;
        gate.is_paused_kind(cog_core::TaskClass::LlmDependent)
            .then(|| {
                // 文案只写「为什么」，前缀由原因类型在把它渲染成错误文本时加：
                // 两边各写一次就会渲染成 `llm_pool_paused: llm_pool_paused: …`。
                (
                    cog_core::contract::outcome::FailureCause::PoolPaused,
                    "上游池当前没有可用成员，这一轮没有开始".to_string(),
                )
            })
    }

    /// Name the task this loop works on behalf of, so what it spends on the
    /// failure classifier is charged to that task rather than to no one.
    pub fn with_task(mut self, task_id: impl Into<String>) -> Self {
        self.task_id = Some(task_id.into());
        self
    }

    /// 这一轮运行挂在哪个名字下：所属任务优先，其次才是"ralph 的一次运行"。
    fn iteration_task_id(&self, stage: &str, iteration: u32) -> String {
        iteration_run_id(self.task_id.as_deref(), stage, iteration, &self.run_nonce)
    }

    /// Persist the iteration history on the owning task's context board.
    /// `task_id` must be the DAG task id so a retried/transferred execution
    /// of the same task finds the history — and so the classifier's spend
    /// lands in the same task's cost.
    pub fn with_history_store(
        mut self,
        task_id: String,
        backend: Arc<dyn cog_core::StateBackend>,
    ) -> Self {
        self = self.with_task(task_id);
        self.state_backend = Some(backend);
        self
    }

    /// How many trailing iterations are worth keeping. A later execution only
    /// consumes two things from the archive: the feedback of the most recent
    /// attempt and the evidence behind the stall verdict. Everything older is
    /// dead weight — and it used to be worse than dead weight, because the
    /// archive doubled as a lifetime counter.
    fn history_keep(&self) -> usize {
        (self.config.stagnation_window as usize).max(1)
    }

    /// The span of `history` a failure analysis is shown, and the span it is
    /// not. Same bound as [`Self::history_keep`], for the same stated reason:
    /// the earlier iterations are dead weight in a prompt exactly as they are
    /// on the board. Returned as two slices rather than a length so the caller
    /// measures what it puts in the prompt against what it left out, instead of
    /// asserting the difference.
    fn failure_prompt_history<'a>(
        &self,
        history: &'a [RalphIteration],
    ) -> (&'a [RalphIteration], &'a [RalphIteration]) {
        let keep = self.history_keep();
        if history.len() > keep {
            let (older, tail) = history.split_at(history.len() - keep);
            (tail, older)
        } else {
            (history, &history[..0])
        }
    }

    /// Load a previously persisted history, replacing the in-memory one.
    /// Only the tail is kept: the archive's job is to carry the last verdict
    /// forward, and reading back every iteration ever run made a re-drive pay
    /// for history it would never look at.
    /// Best-effort: a missing or unreadable board starts from empty.
    async fn load_history(&mut self) {
        let (Some(task_id), Some(backend)) = (&self.task_id, &self.state_backend) else {
            return;
        };
        match backend.get_board(task_id).await {
            Ok(Some(board)) => {
                if let Some(raw) = board.fields.get(RALPH_HISTORY_FIELD) {
                    match serde_json::from_str::<Vec<RalphIteration>>(raw) {
                        Ok(mut history) if !history.is_empty() => {
                            let total = history.len();
                            let keep = self.history_keep();
                            if total > keep {
                                history.drain(..total - keep);
                            }
                            tracing::info!(
                                task_id,
                                archived = total,
                                restored = history.len(),
                                "Ralph history restored from state backend"
                            );
                            self.history = history;
                        }
                        Ok(_) => {}
                        Err(e) => {
                            tracing::warn!(task_id, "Ralph history parse failed: {}", e);
                        }
                    }
                }
            }
            Ok(None) => {}
            Err(e) => {
                tracing::warn!(task_id, "Ralph history load failed: {}", e);
            }
        }
    }

    /// Persist the current history's tail. Best-effort: history loss degrades
    /// a restart to a fresh run, it must never fail the loop itself.
    async fn persist_history(&self) {
        let (Some(task_id), Some(backend)) = (&self.task_id, &self.state_backend) else {
            return;
        };
        let keep = self.history_keep();
        let start = self.history.len().saturating_sub(keep);
        match serde_json::to_string(&self.history[start..]) {
            Ok(raw) => {
                if let Err(e) = backend
                    .set_board_field(task_id, RALPH_HISTORY_FIELD, &raw)
                    .await
                {
                    tracing::warn!(task_id, "Ralph history persist failed: {}", e);
                }
            }
            Err(e) => tracing::warn!(task_id, "Ralph history serialize failed: {}", e),
        }
    }

    /// Append the iteration to the cold archive. The board keeps only the tail,
    /// so without this the earlier iterations of a non-converging run exist
    /// nowhere and the whole-sequence analysis that root-causes the ratchet has
    /// nothing to read. Best-effort: a cold archive that is down degrades
    /// forensics, it must never fail the loop.
    async fn archive_iteration(&self, iteration: &RalphIteration) {
        let (Some(task_id), Some(backend)) = (&self.task_id, &self.state_backend) else {
            return;
        };
        let payload = match serde_json::to_value(iteration) {
            Ok(payload) => payload,
            Err(e) => {
                tracing::warn!(task_id, "Ralph iteration archive serialize failed: {}", e);
                return;
            }
        };
        let event = cog_core::Event {
            // Assigned by the backend when it appends.
            offset: 0,
            task_id: task_id.clone(),
            event_type: RALPH_ITERATION_EVENT.to_string(),
            payload,
            timestamp: chrono::Utc::now(),
        };
        if let Err(e) = backend.append_event(task_id, &event).await {
            tracing::warn!(task_id, "Ralph iteration archive append failed: {}", e);
        }
    }

    /// Record one finished iteration: keep it in memory, append it to the cold
    /// archive in full, and write the board tail. The three are one step
    /// because an iteration that reaches only some of them is exactly the loss
    /// this separation is meant to prevent.
    ///
    /// 身份与时刻在这一处盖，不在三个构造点上各写一遍：归档只有一个入口，
    /// 而漏盖一处的那个轮次，恰好就是事后要靠它来定位的那一轮。
    async fn record_iteration(&mut self, mut iteration: RalphIteration) {
        iteration.run_id = Some(self.run_nonce.clone());
        iteration.finished_at = Some(now_unix());
        self.history.push(iteration);
        if let Some(latest) = self.history.last() {
            self.archive_iteration(latest).await;
        }
        self.persist_history().await;
    }

    /// 停滞判定：最近 stagnation_window 轮没有买到任何进展——继续迭代只是
    /// 原地烧钱。两条判据任一命中即成立：
    /// 1. 归一化反馈逐字相同：同一个失败原样重放；
    /// 2. 没有任何硬进展：分数未升且产物未增长。模型常把同一个失败换着说法
    ///    重写一遍（"第 18 种失败模式"、"第 6 次仍是诚实的空操作"），逐字判据
    ///    抓不到，但这类改写同样没有买到任何东西。
    ///
    /// 有重置策略变化或任一轮通过则不判停滞：前者说明还在换手段，后者说明
    /// 目标可达。纯确定性判据，不引入额外 LLM 调用。
    fn is_stagnated(&self) -> bool {
        let window = self.config.stagnation_window as usize;
        if window == 0 {
            // 窗口还没量到（新进程里是 0）时，唯一还能观测到的停滞证据是
            // **同一个失败原样回来**：这一轮没有告诉生产者任何新东西，下一轮
            // 不可能写出不同的答案。不给它这个出口，一个永远判不过的目标就没有
            // 任何停止方式——2026-11-28 实测一个测试进程因此涨到 53.9 GB 被内核
            // 杀掉。这是观测到的事实，不是一个挑出来的轮数。
            let len = self.history.len();
            if len < 2 || self.history.iter().any(|it| it.pge_passed) {
                return false;
            }
            let normalize = |s: &str| {
                let mut lines: Vec<String> = s
                    .lines()
                    .map(|line| {
                        line.split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ")
                            .to_lowercase()
                    })
                    .filter(|line| !line.is_empty())
                    .collect();
                lines.sort();
                lines.join("\n")
            };
            let tail = &self.history[len - 2..];
            return tail
                .iter()
                .all(|it| it.reset_strategy == ResetStrategy::Identical)
                && normalize(&tail[0].feedback) == normalize(&tail[1].feedback);
        }
        if self.history.len() < window {
            return false;
        }
        let tail = &self.history[self.history.len() - window..];
        if tail.iter().any(|it| it.pge_passed) {
            return false;
        }
        // 两轮算不算「同一处」看的是**缺口集合**，不是那段话的排版：逐行归一化
        // 之后排序再比，判词换了顺序不算买到进展，同一组缺口换个说法也仍然算同一处。
        let normalize = |s: &str| {
            let mut lines: Vec<String> = s
                .lines()
                .map(|line| {
                    line.split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .to_lowercase()
                })
                .filter(|line| !line.is_empty())
                .collect();
            lines.sort();
            lines.join("\n")
        };
        let first = normalize(&tail[0].feedback);
        // 「同一句失败原样重放」要求这一窗连策略都没换过；「这一窗买到进展了吗」
        // 只看读数。后者不能以「换过策略」为前提：换一处是停滞之后要做的事，不是
        // 停滞不成立的证据——按那个前提判的版本里，一个每轮都换策略、却一条读数
        // 也没抬起来的循环会永远转下去（2026-11-23 实测：圆桌的共识永远差一次时
        // 就是这样，删掉迭代预算之后它没有别的出口）。
        let identical_failure = tail
            .iter()
            .all(|it| it.reset_strategy == ResetStrategy::Identical)
            && tail.iter().all(|it| normalize(&it.feedback) == first);
        identical_failure || self.tail_bought_no_progress(tail)
    }

    /// 尾部这一窗内评估结论没有抬升过——第一个读数只立基线，之后每个读数都
    /// 必须严格超过此前的最好成绩。判据与 pipeline/roundtable 的停滞检测共用
    /// 同一个 [`made_progress`]，全链路对"什么算进展"只有一套口径。窗口内缺失
    /// 的读数（本次改动前归档的记录没有这个字段）按"未观测"处理，跳过而不是
    /// 当成零分：少于两个读数就无从比较，一律返回 false，把判断交回给逐字判据。
    /// 缺了这道下限，一个只是没被观测过的窗口会被 `all` 的空真判成"没进展"。
    fn tail_bought_no_progress(&self, tail: &[RalphIteration]) -> bool {
        let readings: Vec<ProgressSignals> =
            tail.iter().filter_map(|it| it.progress.clone()).collect();
        let Some((baseline, rest)) = readings.split_first() else {
            return false;
        };
        if rest.is_empty() {
            return false;
        }
        let mut best = baseline.clone();
        rest.iter().all(|cur| {
            if made_progress(&best, cur) {
                best = cur.clone();
                false
            } else {
                true
            }
        })
    }

    /// 不可恢复终止的统一形态（与停滞、预算同构）：Warn 日志 + 指标 +
    /// Unrecoverable 判定。分类取自 reason 前缀而不是另立判据——前缀本来就是
    /// 全链路共用的 wire 标记（squad executor 也按它决定不再升级策略），
    /// 另立一套只会在两处之间分叉。原因落进指标面之前，"分解为什么停"只存在
    /// 于日志里，告警面看不见。
    fn unrecoverable_verdict(&self, reason: String) -> RalphVerdict {
        let class = classify(&reason);
        tracing::warn!(
            reason = %reason,
            class,
            "Ralph Loop terminated without a recoverable strategy"
        );
        crate::observable::global_observable().record_ralph_termination(class);
        RalphVerdict::Unrecoverable {
            reason,
            iterations: self.history.len() as u32,
            history: self.history.clone(),
        }
    }

    /// 停滞时改的那一处：每停一次换一档——同题重试 → 改上下文 → 换执行者。
    ///
    /// 返回 `Some(根因)` 表示三档都换过了仍没买到进展：这时缺的通常不是重试
    /// 策略，而是一个只有属主能给的输入，于是带着根因去问，条目开着不关闭。
    fn change_one_thing(&mut self) -> Option<String> {
        self.stall_escalations = self.stall_escalations.saturating_add(1);
        // 换的档进读数：同一档被换第二次说明上一次并没有真的改掉那一处，
        // 而这句话只有在跨进程的计数上才读得出来。
        let tier = match self.stall_escalations {
            1 => ResetStrategy::Identical,
            2 => ResetStrategy::Modified,
            _ => ResetStrategy::Escalated,
        };
        crate::observable::global_observable().record_ralph_escalation(tier.as_str());
        let cause = self
            .history
            .last()
            .map(|it| it.feedback.clone())
            .unwrap_or_default();
        tracing::warn!(
            window = self.config.stagnation_window,
            escalation = self.stall_escalations,
            tier = tier.as_str(),
            %cause,
            "Ralph Loop bought no progress across the window; changing one thing and continuing"
        );
        if self.stall_escalations > MAX_STALL_ESCALATIONS {
            return Some(cause);
        }
        None
    }

    /// 带着根因问属主：这不是「不可修复」的判决，是一个问题。条目仍开着，
    /// 属主补上那份输入之后可以从这一轮继续。
    fn question_verdict(&self, cause: String) -> RalphVerdict {
        let iterations = self.history.len() as u32;
        crate::observable::global_observable().record_ralph_termination("stalled_asked_owner");
        RalphVerdict::Unrecoverable {
            reason: format!(
                "no progress across {} rounds and every strategy was tried; the missing piece \
                 is an input only the owner can give: {cause}",
                self.config.stagnation_window
            ),
            iterations,
            history: self.history.clone(),
        }
    }

    /// 以分解模式运行 Ralph Loop：只跑 Planner，交付物是原子任务列表。
    ///
    /// 与另外两条路径共用同一套预算、停滞判据与历史复用，区别只在"这一轮的
    /// 产物怎么判"：判据是纯结构的（[`crate::squad::plan::judge_plan`]），所以
    /// 这里不调评估器——没有产出可判，评估器能给的唯一答案就是"这里什么都没有"。
    /// 也不调失败语义分析：分解只有两种失败（没拿到任务列表，或计划侧的终止性
    /// 环境失败），两者的重试输入都是那段原因本身，一次 LLM 判读买不到新信息。
    pub async fn run_plan(
        &mut self,
        goal: &str,
        mut context: serde_json::Value,
        planner: &PlannerActor,
    ) -> RalphVerdict {
        self.load_history().await;

        // 与 Pipeline/Roundtable 同构：预算属于本次执行，历史只提供反馈与停滞证据。
        for iteration in 1.. {
            // 开一轮就是「还在动」的证据：轮与轮之间可能有很长一段不是 agent
            // 在跑（归档、判词、写库），没有这个心跳，编排侧会把一段正常的长
            // 处理判成停住。判据只管「多久没动」，不管「一共动了多久」。
            if let Some(task_id) = self.task_id.as_deref() {
                cog_core::progress::beat(task_id);
            }
            // 闸落在轮次之间，不落在轮次之内：已经跑起来的那一轮让它跑完（那
            // 一份钱已经花了、已经走到一半），下一轮不再开。`record_round` 挪到
            // 闸后面，否则"没有开始的轮"会被记成跑过一轮，读数是假的。
            if let Some((cause, reason)) = self.paused_reason() {
                return RalphVerdict::Paused {
                    cause,
                    reason,
                    iterations: iteration - 1,
                    history: self.history.clone(),
                };
            }
            crate::observable::global_observable().record_round();
            if iteration > 1 {
                context["ralph_iteration"] = serde_json::json!(iteration);
                if let Some(prev) = self.history.last() {
                    context["ralph_feedback"] = serde_json::json!(&prev.feedback);
                }
            }

            let mut input = context.clone();
            input["goal"] = serde_json::json!(goal);
            let task = Task::new(
                self.iteration_task_id("plan", iteration),
                TaskType::Custom("ralph_plan_goal".into()),
                input,
            );

            // 上一轮的失败原因直接喂回 Planner：重试的全部价值就在这段反馈里，
            // 丢掉它等于把同一轮原样重放一次。
            let previous_feedback = self.history.last().map(|h| h.feedback.clone());
            let plan = planner
                .plan_judged_downstream(
                    &task,
                    iteration,
                    previous_feedback.as_deref(),
                    None,
                    None,
                    None,
                )
                .await;

            // 计划侧的终止性失败与另外两条路径同一条闸：prompt 没到上游，重试
            // 必然同样失败。
            if let Some(reason) = plan.terminal_env_failure_reason() {
                tracing::warn!(
                    iteration,
                    "Ralph plan loop: planner reported terminal environment failure; stopping"
                );
                self.record_iteration(RalphIteration {
                    iteration,
                    reset_strategy: ResetStrategy::Identical,
                    pge_passed: false,
                    feedback: reason.clone(),
                    snapshot: serde_json::json!({ "plan": &plan, "reason": &reason }),
                    progress: None,
                    run_id: None,
                    finished_at: None,
                })
                .await;
                if sleep_through_pace(&reason).await {
                    continue;
                }
                return self.unrecoverable_verdict(reason);
            }

            let evaluation = crate::squad::plan::judge_plan(&plan);
            let passed = matches!(evaluation.verdict, Verdict::Pass);
            let feedback = evaluation.feedback.clone();
            let progress = Some(progress_signals_from_evaluation(&evaluation));

            // 这一轮到底交没交东西：空交付物与"交了却没照判词改"是两种失败，
            // 只有后者的重试是已知的原地打转。
            let produced_any = !plan.sub_tasks.is_empty();
            let run = crate::squad::plan::PlanRunResult { plan, evaluation };
            let snapshot = match serde_json::to_value(&run) {
                Ok(snapshot) => snapshot,
                Err(e) => {
                    // 交付物在手上却序列化不出来，是这一环的内部缺陷：当成
                    // "没有产出"会把它读成一次普通的空交付物，然后照着重试。
                    return self.unrecoverable_verdict(format!(
                        "Ralph plan loop could not serialize its own deliverable: {e}"
                    ));
                }
            };

            self.record_iteration(RalphIteration {
                iteration,
                reset_strategy: ResetStrategy::Identical,
                pge_passed: passed,
                feedback: feedback.clone(),
                snapshot: snapshot.clone(),
                progress,
                run_id: None,
                finished_at: None,
            })
            .await;

            if passed {
                let total_iterations = self.history.len() as u32;
                return RalphVerdict::Passed {
                    result: snapshot,
                    iterations: total_iterations,
                    history: self.history.clone(),
                };
            }

            if self.is_stagnated() {
                // 停滞不是结束：说出根因，换一处，然后继续。三档都换过还没买到
                // 进展，才带着这个根因去问属主（条目仍开着，可续跑）。
                match self.change_one_thing() {
                    Some(cause) => {
                        return self.question_verdict(cause);
                    }
                    None => {
                        context["ralph_escalation"] = serde_json::json!(self.stall_escalations);
                        continue;
                    }
                }
            }

            // 交了一份计划，被判词逐条点名之后又交了**同一份**：这一轮什么都没
            // 买到。分解的重试只有一种价值——上一轮的判词让下一轮有理由写得
            // 不一样；判词一字未变说明生产者要么没照它改、要么它已经改不动了，
            // 再问一遍拿回的仍是同一份。窗口停滞判据要等满五轮才停，而这里第五
            // 轮与第二轮已知同形，中间那几轮是付了钱的重放。
            //
            // 空交付物不走这条：那里没有"被告知却没照做"可谈，一次空响应更常见
            // 的原因是这一趟没答出来，原样重问正是它该得到的处置。
            if let Some(previous) = self.history.iter().rev().nth(1) {
                if produced_any && previous.feedback == feedback {
                    let rounds = self.history.len() as u32;
                    crate::observable::global_observable()
                        .record_ralph_termination(REPLAYED_REFUSAL);
                    return RalphVerdict::Unrecoverable {
                        reason: format!(
                            "{REPLAYED_REFUSAL}: rounds {previous_round} and {round} were refused \
                             for the same thing, so the round after them had nothing new to act \
                             on: {feedback}",
                            previous_round = rounds - 1,
                            round = rounds,
                        ),
                        iterations: rounds,
                        history: self.history.clone(),
                    };
                }
            }
        }

        // 循环没有上界，走到这里只可能是轮次计数溢出这种不可能的形态。
        // 即使如此，结局也只是「带着根因问属主」，不是「预算用完」。
        self.unrecoverable_verdict("the ralph loop ended without the terminal being reached".into())
    }

    /// 以 Pipeline 模式运行 Ralph Loop。
    pub async fn run_pipeline(
        &mut self,
        goal: &str,
        context: serde_json::Value,
        pipeline: &PgePipeline,
        planner: &PlannerActor,
        generator: &GeneratorActor,
        evaluator: &EvaluatorActor,
    ) -> RalphVerdict {
        self.run_pipeline_scoped(
            goal,
            context,
            pipeline,
            PlanScope::Planned(planner),
            generator,
            evaluator,
        )
        .await
    }

    /// 以 Pipeline 模式运行 Ralph Loop，计划由请求自己声明的范围充当——没有
    /// planner 阶段。
    ///
    /// 外层循环与 [`Self::run_pipeline`] 完全同构：预算、停滞判据、失败分析与
    /// 全局重置都照旧。省掉的只是一个阶段，不是这套循环本身——声明式范围不需要
    /// 谁来"重新计划"，所以重置只是再生成一次。
    pub async fn run_declared_scope(
        &mut self,
        goal: &str,
        context: serde_json::Value,
        pipeline: &PgePipeline,
        declared_plan: &PlannerOutput,
        generator: &GeneratorActor,
        evaluator: &EvaluatorActor,
    ) -> RalphVerdict {
        self.run_pipeline_scoped(
            goal,
            context,
            pipeline,
            PlanScope::Declared(declared_plan),
            generator,
            evaluator,
        )
        .await
    }

    async fn run_pipeline_scoped(
        &mut self,
        goal: &str,
        context: serde_json::Value,
        pipeline: &PgePipeline,
        scope: PlanScope<'_>,
        generator: &GeneratorActor,
        evaluator: &EvaluatorActor,
    ) -> RalphVerdict {
        self.load_history().await;

        // 停供时连轮都不开：没有开始的工作不该占着唯一开放轮。
        if let Some((cause, reason)) = self.paused_reason() {
            return RalphVerdict::Paused {
                cause,
                reason,
                iterations: 0,
                history: self.history.clone(),
            };
        }

        // 定批只读任务事实，并在任何模型调用之前原子开轮。拿不到固定批次就
        // 不进入 planner / generator / evaluator：没有“先跑再看做了哪几条”。
        let pinned = match crate::actors::ledger::open_round_for_workspace(
            &self.workspace_id,
            None,
            self.round_events.as_ref(),
            self.state_backend.as_deref(),
            &self.actor_name(),
        )
        .await
        {
            Ok(Some(pinned)) => pinned,
            Ok(None) => {
                return RalphVerdict::Passed {
                    result: serde_json::json!({
                        "round": null,
                        "batch": [],
                        "reason": "there are no eligible tasks in this workspace",
                    }),
                    iterations: 0,
                    history: self.history.clone(),
                };
            }
            Err(cog_core::SFError::Environment {
                cause: cog_core::contract::outcome::FailureCause::RoundBusy,
                reason,
            }) => {
                return RalphVerdict::Paused {
                    cause: cog_core::contract::outcome::FailureCause::RoundBusy,
                    reason,
                    iterations: 0,
                    history: self.history.clone(),
                };
            }
            Err(error) => {
                return self.unrecoverable_verdict(format!(
                    "this run could not pin a batch before any model call: {error}"
                ));
            }
        };

        let verdict = self
            .run_pipeline_in_round(
                goal, context, pipeline, scope, &pinned, generator, evaluator,
            )
            .await;
        self.close_round(&pinned.round).await;
        verdict
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_pipeline_in_round(
        &mut self,
        goal: &str,
        mut context: serde_json::Value,
        pipeline: &PgePipeline,
        scope: PlanScope<'_>,
        pinned: &crate::actors::ledger::PinnedBatch,
        generator: &GeneratorActor,
        evaluator: &EvaluatorActor,
    ) -> RalphVerdict {
        let mut pinned = pinned.clone();

        // 判据修订在开工时一次读进来；planner 与后续每一轮判定都对着同一份
        // 固定 cells，而不是让判词追着一个每轮都可能移动的目标。
        if let Some(revisions) = self.terminal_revisions.as_ref() {
            let ids: Vec<String> = pinned.items.iter().map(|item| item.id.clone()).collect();
            match revisions.latest_for(&ids).await {
                Ok(found) if !found.is_empty() => {
                    let changed = cog_core::contract::terminal_revision::apply_revisions(
                        &mut pinned.items,
                        &found,
                    );
                    if changed > 0 {
                        let terminals: std::collections::HashMap<String, String> = pinned
                            .items
                            .iter()
                            .map(|item| (item.id.clone(), item.terminal.clone()))
                            .collect();
                        for task in &mut pinned.tasks {
                            if let Some(terminal) = terminals.get(&task.id) {
                                task.terminal = terminal.clone();
                            }
                        }
                        tracing::info!(changed, "判据按修订换了；这一批对着新的那段话");
                    }
                }
                Ok(_) => {}
                Err(e) => tracing::warn!(
                    error = %e,
                    "判据的修订没有读到；这一批仍对着上一段话说"
                ),
            }
        }

        // 请求就是目标加上它被提出时的上下文，整个外层循环只有这一份。本轮
        // 自己的字段（轮次号、上一轮的反馈、重置策略）写在 `context` 里，随
        // `context` 走——那才是"本次尝试"该待的地方。它们曾经也被折进任务
        // 的 input，因为 input 是从**已经写过的** context 克隆出来的：于是同
        // 一个请求的两轮在请求内部就不一样了，上游缓存连那截从不变的部分也
        // 存不住。请求与尝试分开，两半才各自成立。
        let request = context.clone();
        let planned_design_docs = batch_design_docs(&pinned.tasks, &request);

        // **计划只做一次**：循环里的两拍是「生成」与「判定」。每轮重跑 planner
        // 会让终态每轮被重写，判词追着一个移动的目标——那样永远收敛不了，而且
        // 每重写一次就重买一次 planner 的 token。要改终态，只能发一条
        // `terminal_revised` 带理由，判据被换过这件事读得见。
        // 审终态是 evaluator 的角色：它与写终态的 planner、与判完成的自己都不是同一次
        // 调用，所以那两问由这个角色发起；程序在定批之后、开生成之前调它一次。
        let planner_output: Option<PlannerOutput> = match scope {
            PlanScope::Planned(planner) => {
                let plan_task = Task::new(
                    self.iteration_task_id("plan", 0),
                    TaskType::Custom("ralph_plan_goal".into()),
                    {
                        let mut seed = request.clone();
                        seed["goal"] = serde_json::json!(goal);
                        seed["fixed_batch"] = pinned.prompt_context();
                        seed
                    },
                );
                Some(
                    planner
                        .plan_judged_downstream(&plan_task, 0, None, None, None, None)
                        .await,
                )
            }
            PlanScope::Declared(_) => None,
        };
        // 计划这一侧自己没答出来（预算花光、上游不可达）：它没有对「要做什么」作出
        // 任何判断，所以后面那些「计划没写三格」的判词都不成立——缺的不是属主那份
        // 输入，是这次调用本身。与 `run_plan` 同一个闸，两条路径同一个口径。
        if let Some(plan) = &planner_output {
            if let Some(reason) = plan.terminal_env_failure_reason() {
                tracing::warn!(
                    "Ralph pipeline: the planner's own call failed; stopping before generation"
                );
                return self.unrecoverable_verdict(reason);
            }
        }
        let mut plan_owned = match scope {
            PlanScope::Declared(plan) => plan.clone(),
            PlanScope::Planned(_) => {
                planner_output.expect("a planned scope always ran the planner before reaching here")
            }
        };
        plan_owned.items = pinned.items.clone();

        // 判据审对着固定批次，而不是对着 planner 可能缩小的那一段；planner
        // 为批内条目补充的可观察面也一并校验，批外子任务不能扩大这一面。
        let mut surfaces: Vec<_> = pinned
            .tasks
            .iter()
            .flat_map(Task::observable_surfaces)
            .collect();
        for sub_task in &plan_owned.sub_tasks {
            if pinned.items.iter().any(|item| item.id == sub_task.id) {
                surfaces.extend(cog_core::contract::observable_surface::surfaces_from_input(
                    &sub_task.input,
                ));
            }
        }
        let findings = evaluator
            .review_criteria_with_surfaces(
                goal,
                &pinned.items,
                plan_owned.definition.as_deref(),
                &surfaces,
                pipeline.surface_adapters(),
                &planned_design_docs,
            )
            .await;
        self.sync_criterion_review_refusals(&findings).await;
        let refusals = refused_criteria(&findings);
        if !refusals.is_empty() {
            let refused = refusals
                .iter()
                .map(|finding| format!("{}: {}", finding.id, finding.reason))
                .collect::<Vec<_>>()
                .join("; ");
            return self.unrecoverable_verdict(format!(
                "criterion review refused {} of {} pinned batch items; the batch is not shrunk and no generation ran: {refused}",
                refusals.len(),
                pinned.items.len(),
            ));
        }
        let unjudged = findings
            .iter()
            .filter(|finding| finding.unjudged())
            .map(|finding| format!("{}: {}", finding.id, finding.reason))
            .collect::<Vec<_>>();
        if !unjudged.is_empty() {
            return self.unrecoverable_verdict(format!(
                "criterion review could not judge the pinned batch; no generation ran: {}",
                unjudged.join("; ")
            ));
        }

        // 连续多少轮没买到进展；买到一次进展时它被记成一条样本然后清零。
        let mut flat_streak: u32 = 0;

        // 本轮自己的预算：归档历史提供反馈与停滞证据，不从预算里扣。
        // 起算点跟着历史走曾让预算变成目标的终身配额——攒满之后每次重驱
        // 都瞬间"耗尽"且一轮都不跑，连已经能通过的目标也被永久判死。
        for iteration in 1.. {
            // 开一轮就是「还在动」的证据：轮与轮之间可能有很长一段不是 agent
            // 在跑（归档、判词、写库），没有这个心跳，编排侧会把一段正常的长
            // 处理判成停住。判据只管「多久没动」，不管「一共动了多久」。
            if let Some(task_id) = self.task_id.as_deref() {
                cog_core::progress::beat(task_id);
            }
            // 闸落在轮次之间，不落在轮次之内：已经跑起来的那一轮让它跑完（那
            // 一份钱已经花了、已经走到一半），下一轮不再开。`record_round` 挪到
            // 闸后面，否则"没有开始的轮"会被记成跑过一轮，读数是假的。
            if let Some((cause, reason)) = self.paused_reason() {
                return RalphVerdict::Paused {
                    cause,
                    reason,
                    iterations: iteration - 1,
                    history: self.history.clone(),
                };
            }
            crate::observable::global_observable().record_round();
            if iteration > 1 {
                context["ralph_iteration"] = serde_json::json!(iteration);
                if let Some(prev) = self.history.last() {
                    context["ralph_feedback"] = serde_json::json!(&prev.feedback);
                    context["ralph_strategy"] =
                        serde_json::json!(format!("{:?}", prev.reset_strategy));
                }
            }

            let mut input = request.clone();
            input["goal"] = serde_json::json!(goal);
            input["fixed_batch"] = pinned.prompt_context();
            // 结论缓存按任务身份绑定；多任务批没有一条单一任务结论可复用。
            if pinned.tasks.len() == 1 {
                let batch_task = &pinned.tasks[0];
                let mut cached = batch_task
                    .result
                    .as_ref()
                    .and_then(|result| result.get("completion_review"))
                    .cloned();
                if cached.is_none() {
                    if let Some(backend) = self.state_backend.as_ref() {
                        match backend
                            .latest_completion_review(&self.workspace_id, &batch_task.id)
                            .await
                        {
                            Ok(found) => cached = found,
                            Err(e) => {
                                tracing::warn!(
                                    task_id = %batch_task.id,
                                    error = %e,
                                    "could not read the completion review fact; this round re-asks the evaluator"
                                );
                            }
                        }
                    }
                }
                if let Some(review) = cached {
                    input["cached_completion_review"] = review;
                    input["_completion_task_id"] = serde_json::json!(&batch_task.id);
                    input["_completion_terminal"] = serde_json::json!(&batch_task.terminal);
                    input["_completion_terminal_sha"] =
                        serde_json::json!(terminal_sha256(&batch_task.terminal));
                }
            }
            let mut task = Task::new(
                self.iteration_task_id("pipeline", iteration),
                TaskType::Custom("ralph_pipeline_goal".into()),
                input,
            );
            task.design_docs = planned_design_docs.clone();
            let pge_result = pipeline
                .execute_declared_batch(
                    &task,
                    context.clone(),
                    &plan_owned,
                    &pinned.items,
                    &pinned.tasks,
                    generator,
                    evaluator,
                )
                .await;
            // 离开循环只看一件事：终态到了没有。管线的第三段已经是完成判（对着
            // 每条终态读这一轮的树），所以 `final_evaluation` 就是那一问的答案，
            // 这里不再另买一次调用。
            let passed = matches!(pge_result.final_evaluation.verdict, Verdict::Pass);
            // 平局轮数喂给停滞窗口：买到一次进展时，把「平了多少轮才买到」记成一条
            // 实测；下一次的窗口跟着它长。没有进这一支的轮数不算样本。
            if passed {
                crate::stagnation::record_flat_run_before_improvement(flat_streak);
                flat_streak = 0;
            } else {
                flat_streak = flat_streak.saturating_add(1);
            }
            let feedback = pge_result.final_evaluation.feedback.clone();
            if completion_review_is_a_work_verdict(&pge_result) {
                self.record_completion_review_for_batch(
                    &pinned,
                    &pge_result,
                    passed,
                    pipeline.surface_adapters(),
                    &context,
                )
                .await;
            }

            let analysis = if passed {
                FailureAnalysis::Recoverable(ResetStrategy::Identical)
            } else if crate::squad::classify::declared_in(&feedback)
                .is_some_and(|class| class == crate::squad::classify::DEGENERATE_LOOP_CLASS)
            {
                // 「这一趟没买到进展」不是终态，也不是属主那句话：它写在判词里
                // （管线把退化那一轮的 feedback 换成这句），不是 terminal_reason。
                // 交给外层的停滞判据——换一处、换完三档再问属主。
                FailureAnalysis::Recoverable(ResetStrategy::Identical)
            } else if let Some(reason) = pge_result.terminal_reason.clone() {
                if reason.starts_with(cog_core::contract::outcome::DEGENERATE_LOOP_PREFIX) {
                    // 管线停在这里说的是「这一趟没买到进展」，不是环境或协议故障：
                    // 它不是终态，也不是属主那句话。交给外层的停滞判据——换一处、
                    // 换完三档再问属主——而不是拿一次趋势判断替属主结账。
                    FailureAnalysis::Recoverable(ResetStrategy::Identical)
                } else {
                    // Deterministic environment/protocol failure: no reset
                    // strategy can fix it, stop before another paid iteration.
                    // The cause comes from the pipeline, which is the side that
                    // made the decision and knows which role failed; re-deriving
                    // it here from the generation alone puts a planner's spent
                    // budget on a generator that never ran.
                    FailureAnalysis::Unrecoverable(reason)
                }
            } else {
                self.analyze_failure(&pge_result.final_evaluation, &self.history)
                    .await
            };

            let reset_strategy = match &analysis {
                FailureAnalysis::Recoverable(s) => *s,
                FailureAnalysis::Unrecoverable(_) => ResetStrategy::Identical,
            };

            let progress = Some(progress_signals_from_evaluation(
                &pge_result.final_evaluation,
            ));
            let snapshot = serde_json::json!({
                "plan": pge_result.final_plan,
                "generation": pge_result.final_generation,
                "evaluation": pge_result.final_evaluation,
            });

            self.record_iteration(RalphIteration {
                iteration,
                reset_strategy,
                pge_passed: passed,
                feedback: feedback.clone(),
                snapshot,
                progress,
                run_id: None,
                finished_at: None,
            })
            .await;

            if passed {
                let total_iterations = self.history.len() as u32;
                return RalphVerdict::Passed {
                    result: serde_json::json!(pge_result),
                    iterations: total_iterations,
                    history: self.history.clone(),
                };
            }

            // 确定性失败的结论优先于停滞：环境/协议的失败自带"重试无用"
            // 的语义，比笼统的"没进展"更该被上层看到。
            if let FailureAnalysis::Unrecoverable(reason) = &analysis {
                if sleep_through_pace(reason).await {
                    continue;
                }
                return self.unrecoverable_verdict(reason.clone());
            }

            if self.is_stagnated() {
                // 停滞不是结束：说出根因，换一处，然后继续。三档都换过还没买到
                // 进展，才带着这个根因去问属主（条目仍开着，可续跑）。
                match self.change_one_thing() {
                    Some(cause) => return self.question_verdict(cause),
                    None => {
                        context["ralph_escalation"] = serde_json::json!(self.stall_escalations);
                        continue;
                    }
                }
            }

            if let FailureAnalysis::Recoverable(strategy) = analysis {
                context["reset_strategy"] = serde_json::json!(format!("{:?}", strategy));
            }
        }

        // 循环没有上界，走到这里只可能是轮次计数溢出这种不可能的形态。
        // 即使如此，结局也只是「带着根因问属主」，不是「预算用完」。
        self.unrecoverable_verdict("the ralph loop ended without the terminal being reached".into())
    }

    /// 编辑改完验证的收口：把这一轮判词写回任务行，通过且差距为空才收口。
    /// 缺任务行或任务不在这个工作区时不写，但每一种跳过都留下具名原因。
    /// Keep the task-fact marker `criterion_review_refused` in step with the
    /// criterion review: a refused item stays out of batches (and unclaimable)
    /// until a later review passes it, at which point the marker is removed.
    async fn sync_criterion_review_refusals(
        &self,
        verdicts: &[crate::squad::pge::types::CriterionVerdict],
    ) {
        let Some(backend) = self.state_backend.as_ref() else {
            return;
        };
        for verdict in verdicts {
            let task = match backend.dag_get_task(&self.workspace_id, &verdict.id).await {
                Ok(Some(task)) => task,
                Ok(None) => continue,
                Err(e) => {
                    tracing::warn!(task_id = %verdict.id, error = %e, "criterion review: task row unavailable; marker not synced");
                    continue;
                }
            };
            let had_marker = task
                .input
                .get("criterion_review_refused")
                .is_some_and(|value| !value.is_null());
            if verdict.ok && !had_marker {
                continue;
            }
            if verdict.unjudged() {
                // Review never reached a model: not a verdict on the criterion,
                // so do not park the row out of every batch.
                continue;
            }
            let mut updated = task;
            if verdict.ok {
                if let Some(object) = updated.input.as_object_mut() {
                    object.remove("criterion_review_refused");
                }
            } else {
                if !updated.input.is_object() {
                    updated.input = serde_json::json!({});
                }
                if let Some(object) = updated.input.as_object_mut() {
                    object.insert(
                        "criterion_review_refused".into(),
                        serde_json::json!({"reason": verdict.reason}),
                    );
                }
            }
            if let Err(e) = backend
                .dag_set_task(&self.workspace_id, &verdict.id, &updated)
                .await
            {
                tracing::warn!(task_id = %verdict.id, error = %e, "criterion review: refused marker did not land");
            }
        }
    }

    #[cfg(test)]
    async fn record_completion_review(&self, result: &PgePipelineResult, passed: bool) {
        self.record_completion_review_with(
            result,
            passed,
            &cog_core::contract::observable_surface::SurfaceAdapterRegistry::with_builtin(),
            &serde_json::json!({}),
        )
        .await;
    }

    #[cfg(test)]
    async fn record_completion_review_with(
        &self,
        result: &PgePipelineResult,
        passed: bool,
        registry: &cog_core::contract::observable_surface::SurfaceAdapterRegistry,
        context: &serde_json::Value,
    ) {
        let Some(task_id) = self.task_id.as_deref() else {
            return;
        };
        let Some(backend) = self.state_backend.as_ref() else {
            return;
        };
        let task = match backend.dag_get_task(&self.workspace_id, task_id).await {
            Ok(Some(task)) => task,
            Ok(None) => {
                tracing::debug!(task_id, workspace = %self.workspace_id, "completion review: task row not found; skipping write");
                return;
            }
            Err(e) => {
                tracing::debug!(task_id, error = %e, "completion review: task row unavailable; skipping write");
                return;
            }
        };
        let batch = crate::actors::ledger::PinnedBatch {
            workspace: self.workspace_id.clone(),
            round: String::new(),
            actor: self.actor_name(),
            items: Vec::new(),
            tasks: vec![task],
        };
        self.record_completion_review_for_batch(&batch, result, passed, registry, context)
            .await;
    }

    /// 收口按固定批次逐条写：每条任务只拿属于自己的判词、终态哈希与可观察面
    /// 指纹。多任务批里一条通过、另一条失败时，两行各自落自己的真实结果。
    async fn record_completion_review_for_batch(
        &self,
        batch: &crate::actors::ledger::PinnedBatch,
        result: &PgePipelineResult,
        passed: bool,
        registry: &cog_core::contract::observable_surface::SurfaceAdapterRegistry,
        context: &serde_json::Value,
    ) {
        let Some(backend) = self.state_backend.as_ref() else {
            return;
        };
        let artifacts: Vec<(String, String, String)> = result
            .final_generation
            .artifacts
            .iter()
            .map(|artifact| {
                (
                    artifact.name.clone(),
                    artifact.artifact_type.clone(),
                    artifact.content.clone(),
                )
            })
            .collect();
        let feedback = result.final_evaluation.feedback.trim();
        let details = result
            .final_evaluation
            .details
            .as_ref()
            .and_then(serde_json::Value::as_array);
        let single_task_batch = batch.tasks.len() == 1;

        for task in &batch.tasks {
            if task.terminal.trim().is_empty() {
                tracing::debug!(
                    task_id = %task.id,
                    "completion review: task carries no terminal cell; skipping write"
                );
                continue;
            }
            let matched = details.and_then(|rows| {
                rows.iter()
                    .find(|row| row.get("id").and_then(serde_json::Value::as_str) == Some(&task.id))
            });
            let (ok, reason, own_item) = if let Some(detail) = matched {
                let ok = detail
                    .get("ok")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                let raw_reason = detail
                    .get("reason")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .trim();
                let reason = if raw_reason.is_empty() {
                    if ok {
                        feedback.to_string()
                    } else {
                        "completion review did not establish that the terminal holds".to_string()
                    }
                } else {
                    raw_reason.to_string()
                };
                let mut own = if detail.is_object() {
                    detail.clone()
                } else {
                    serde_json::json!({})
                };
                if let Some(object) = own.as_object_mut() {
                    object.insert("id".into(), serde_json::json!(&task.id));
                    object.insert("ok".into(), serde_json::json!(ok));
                    object.insert("reason".into(), serde_json::json!(&reason));
                }
                (ok, reason, own)
            } else if single_task_batch && result.final_evaluation.details.is_none() {
                let ok = passed;
                let reason = if !feedback.is_empty() {
                    feedback.to_string()
                } else if ok {
                    "completion review established the terminal".to_string()
                } else {
                    "completion review did not establish that the terminal holds".to_string()
                };
                (
                    ok,
                    reason.clone(),
                    serde_json::json!({"id": &task.id, "ok": ok, "reason": reason}),
                )
            } else {
                let reason = if feedback.is_empty() {
                    "completion review returned no verdict for this task".to_string()
                } else {
                    format!("completion review returned no verdict for this task: {feedback}")
                };
                (
                    false,
                    reason.clone(),
                    serde_json::json!({"id": &task.id, "ok": false, "reason": reason}),
                )
            };

            let mut verdict = serde_json::to_value(&result.final_evaluation)
                .unwrap_or_else(|_| serde_json::json!({}));
            if let Some(object) = verdict.as_object_mut() {
                object.insert(
                    "verdict".into(),
                    serde_json::json!(if ok { "pass" } else { "fail" }),
                );
                object.insert("ok".into(), serde_json::json!(ok));
                object.insert("reason".into(), serde_json::json!(&reason));
                object.insert("task_id".into(), serde_json::json!(&task.id));
                object.insert(
                    "terminal_sha256".into(),
                    serde_json::json!(terminal_sha256(&task.terminal)),
                );
                object.insert("items".into(), serde_json::json!([own_item]));
            }

            let mut surfaces = task.observable_surfaces();
            for sub_task in &result.final_plan.sub_tasks {
                if single_task_batch || sub_task.id == task.id {
                    surfaces.extend(cog_core::contract::observable_surface::surfaces_from_input(
                        &sub_task.input,
                    ));
                }
            }
            let world = cog_core::contract::observable_surface::SurfaceWorld {
                artifacts: &artifacts,
                before: context.get("surface_before"),
                after: context.get("surface_after"),
                root: None,
                task_input: &task.input,
            };
            let fingerprint = if surfaces.is_empty() {
                None
            } else {
                match cog_core::contract::observable_surface::observation_fingerprint(
                    &surfaces, &world, registry,
                ) {
                    Ok(fingerprint) => fingerprint,
                    Err(reason) => {
                        tracing::warn!(task_id = %task.id, reason = %reason, "declared observable surface is unmeasured; no change fingerprint is claimed");
                        None
                    }
                }
            };
            if let (Some(fingerprint), Some(object)) = (fingerprint, verdict.as_object_mut()) {
                object.insert(
                    "change_fingerprint".into(),
                    serde_json::Value::String(fingerprint),
                );
            }

            let (now, gap) = if ok {
                (task.terminal.clone(), String::new())
            } else {
                let gap = if reason.is_empty() {
                    "completion review did not establish that the terminal holds".to_string()
                } else {
                    reason.clone()
                };
                (edited_world_now(result, &task.now), gap)
            };
            if let Err(e) = backend
                .record_edit_completion(
                    &batch.workspace,
                    &task.id,
                    &now,
                    &gap,
                    ok,
                    &verdict,
                    &batch.actor,
                )
                .await
            {
                tracing::warn!(task_id = %task.id, error = %e, "completion review write failed");
                continue;
            }
            if let Ok(Some(mut fresh)) = backend.dag_get_task(&batch.workspace, &task.id).await {
                let had_marker = fresh
                    .input
                    .as_object()
                    .is_some_and(|object| object.contains_key("baseline_changed_paths"));
                if had_marker {
                    if let Some(object) = fresh.input.as_object_mut() {
                        object.remove("baseline_changed_paths");
                    }
                    if let Err(e) = backend
                        .dag_set_task(&batch.workspace, &task.id, &fresh)
                        .await
                    {
                        tracing::warn!(
                            task_id = %task.id,
                            error = %e,
                            "completion review: could not clear the baseline move marker"
                        );
                    }
                }
            }
            if let Some(ledger) = self.change_ledger.as_ref() {
                let measurement = task_change_measurement(&task.id, &gap, ok);
                if let Err(e) = ledger.apply_measurement(&measurement).await {
                    tracing::warn!(task_id = %task.id, error = %e, "task change ledger projection failed");
                }
            }
        }
    }

    fn actor_name(&self) -> String {
        self.task_id
            .as_deref()
            .map(|id| format!("ralph:{id}"))
            .unwrap_or_else(|| "ralph".to_string())
    }

    /// 分析 Pipeline 失败原因。
    /// **Design note**: Determining whether a failure is recoverable is a
    /// semantic judgment. The control-flow rule here defaults to
    /// `Recoverable(Identical)` for all failures, with two exceptions:
    /// 1. A failure whose cause is already declared → terminal.
    /// 2. Repeated identical feedback → loop detection (pure control flow).
    ///
    /// When an LLM provider is available, `analyze_failure_with_llm` performs
    /// semantic classification (contradiction, skill gap, etc.) and returns
    /// a targeted reset strategy.
    async fn analyze_failure(
        &self,
        evaluation: &EvaluationResult,
        history: &[RalphIteration],
    ) -> FailureAnalysis {
        let observable = crate::observable::global_observable();

        // A declared cause needs no reading. Both classes say retrying cannot
        // clear this, and the text that carries them is produced next to the
        // code that knows it, so the answer is already in hand before any model
        // is asked. The class table is the single reader of that text: a bare
        // prefix match misses the markers when something wraps them — the
        // defect prepended ahead of the original feedback is one such wrapper —
        // and a miss here is not a warning, it is a paid classification call
        // plus an extra iteration for a run that had already been told to stop.
        if let Some(class) = declared_in(&evaluation.feedback) {
            observable.record_failure_route(class);
            return FailureAnalysis::Unrecoverable(evaluation.feedback.clone());
        }

        // 检测重复相同失败（循环卡住）—— 纯控制流，无需语义理解
        let recent_same_feedback = history
            .iter()
            .rev()
            .take(2)
            .all(|h| h.feedback == evaluation.feedback);
        if recent_same_feedback && history.len() >= 2 {
            observable.record_failure_route(crate::observable::FAILURE_ROUTE_REPEATED);
            return FailureAnalysis::Unrecoverable(format!(
                "Same failure repeated {} times: {}",
                history.len() + 1,
                evaluation.feedback
            ));
        }

        // If LLM provider is available, perform semantic failure analysis.
        // The two ways of not paying here are counted apart: nothing wired to
        // ask is a deployment's own choice, while a classifier that was wired
        // and errored is an upstream to look at, and one shared cell would add
        // a configuration to a fault.
        let Some(llm) = self.llm_provider.as_ref() else {
            observable.record_failure_route(crate::observable::FAILURE_ROUTE_LLM_ABSENT);
            return FailureAnalysis::Recoverable(ResetStrategy::Identical);
        };
        match self
            .analyze_failure_with_llm(evaluation, history, llm)
            .await
        {
            Ok(analysis) => {
                observable.record_failure_route(crate::observable::FAILURE_ROUTE_LLM_CLASSIFIED);
                analysis
            }
            Err(e) => {
                tracing::warn!(
                    "LLM failure analysis failed, falling back to default: {}",
                    e
                );
                observable.record_failure_route(crate::observable::FAILURE_ROUTE_LLM_FAILED);
                FailureAnalysis::Recoverable(ResetStrategy::Identical)
            }
        }
    }

    /// Semantic failure analysis powered by LLM.
    /// Constructs a prompt containing the goal, plan, generation, evaluator
    /// feedback, and history. The LLM returns a structured classification
    /// that maps to a targeted [`ResetStrategy`].
    async fn analyze_failure_with_llm(
        &self,
        evaluation: &EvaluationResult,
        history: &[RalphIteration],
        llm: &Arc<dyn cog_core::LlmClient>,
    ) -> cog_core::SFResult<FailureAnalysis> {
        // The classifier is shown the same tail the other two carriers of this
        // history are held to. Three places read this run's history — the state
        // board restore, the archive write and this prompt — and the first two
        // both trim to `history_keep()`, whose own reason is that everything
        // older buys nothing. Only the prompt grew with the run, so a long
        // non-converging run paid for the same dead weight on every failure,
        // and the later the run got the more it paid. The bound is applied to
        // what goes into the prompt, never to the slice the caller passed:
        // `analyze_failure` counts the whole history for its "same failure
        // repeated N times" verdict, and a trimmed slice would undercount it.
        let (recent, dropped) = self.failure_prompt_history(history);
        let history_json = serde_json::to_string_pretty(recent).unwrap_or_default();
        let dropped_bytes = serde_json::to_string_pretty(dropped)
            .map(|json| json.len())
            .unwrap_or(0);
        crate::observable::global_observable()
            .record_failure_history_bytes(history_json.len(), dropped_bytes);

        // The varying half: this failure, and the tail of what the run did before
        // it. The taxonomy and the answer schema are not here — they sit in
        // `FAILURE_CLASSIFIER_SYSTEM`, ahead of everything that changes.
        let prompt = format!(
            "Evaluation result:\n{evaluation:?}\n\
\n\
History of previous attempts:\n{history_json}"
        );

        let messages = vec![
            cog_core::Message::System {
                content: FAILURE_CLASSIFIER_SYSTEM.into(),
                timestamp: chrono::Utc::now(),
            },
            cog_core::Message::User {
                content: vec![cog_core::ContentBlock::text(prompt)],
                timestamp: chrono::Utc::now(),
            },
        ];

        let mut options = cog_core::ChatOptions {
            model: None,
            temperature: Some(0.2),
            // Four verbose JSON fields routinely fill ~1.5k chars; 512 tokens
            // truncated the answer mid-string ("EOF while parsing a string")
            // and every failure classification silently fell back to Identical.
            max_tokens: Some(1024),
            tools: None,
            // Use Text mode instead of Json: some OpenAI-compatible providers
            // (e.g. Kimi /coding endpoint) reject response_format=json_object
            // for certain models, and the prompt already constrains output to
            // JSON. Parsing is done manually below.
            response_format: cog_core::ResponseFormat::Text,
            ..Default::default()
        }
        .with_actor("ralph");
        // 两格都要：这一问是替某件活问的，账本按任务取行时没有这一格就把
        // 分类的钱记成无人认领的空 id。循环没有任务可报时不编一个。
        if let Some(task_id) = &self.task_id {
            options = options.with_task(task_id);
        }

        let response = llm.chat(&messages, &options).await?;
        if let Some(ref err) = response.error_message {
            return Err(cog_core::SFError::LLM(format!(
                "Failure-analysis LLM returned API error: {err}"
            )));
        }

        let text = response
            .content
            .iter()
            .filter_map(|block| match block {
                cog_core::ContentBlock::Text { text, .. } => Some(text.as_str()),
                // kimi-k2.6 sometimes returns reasoning-only output with no text
                // content. Treat reasoning blocks as text so we can still parse the
                // structured classification.
                cog_core::ContentBlock::Thinking { thinking, .. } => Some(thinking.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("");

        if text.trim().is_empty() {
            tracing::warn!(
                "Failure-analysis response has no usable text; content blocks: {:?}",
                response.content
            );
            return Err(cog_core::SFError::LLM(
                "Failure-analysis LLM returned empty content".into(),
            ));
        }

        // Robust JSON extraction — handle markdown fences.
        let json_str = if text.starts_with("```json") {
            text.trim_start_matches("```json")
                .trim_end_matches("```")
                .trim()
        } else if text.starts_with("```") {
            text.trim_start_matches("```")
                .trim_end_matches("```")
                .trim()
        } else {
            text.as_str()
        };

        // 答复拿到了、只是解不出来：内容类失败，不是上游故障。
        let semantic: SemanticFailureAnalysis =
            serde_json::from_str(json_str).map_err(cog_core::SFError::Serialization)?;

        tracing::info!(
            "Semantic failure analysis: type={}, strategy={}",
            semantic.failure_type,
            semantic.recommended_strategy
        );

        let strategy = match semantic.recommended_strategy.to_lowercase().as_str() {
            "identical" => ResetStrategy::Identical,
            "modified" => ResetStrategy::Modified,
            "escalated" => ResetStrategy::Escalated,
            _ => ResetStrategy::Identical,
        };

        if semantic.failure_type.to_lowercase() == "unrecoverable" {
            Ok(FailureAnalysis::Unrecoverable(format!(
                "{}: {}",
                semantic.root_cause, semantic.suggested_modifications
            )))
        } else {
            Ok(FailureAnalysis::Recoverable(strategy))
        }
    }
}

/// 被窗口配速拒绝时等多久，以及这个等待归谁管；返回「是否就地睡过去」。
///
/// 配速拒绝不是对目标的判词：同一份工作在窗口打开后照样能跑。等待取拒绝自己给的
/// 那个数：它是从额度与窗口直接算出来的时刻，比循环在本地猜一个退避更贴近
/// 事实。拒绝没给时刻时**不猜**——那正是调用方重试策略该管的事，这里凭空
/// 睡一觉只会把"没有依据"包装成"有依据"。
///
/// 短等待就地睡；长等待交回调度面（见 [`PACED_SLEEP_MAX_SECS`]）。两条路的区别
/// 不在「等多久」而在「谁在等」：就地睡的那一轮占着派工侧的执行槽，而回投之后
/// 任务停在队里，不占任何人的槽。所以这里的返回值为 `false` 已经不再等于
/// 「这一次记死在任务头上」——错误文本里带着自报时长，环境付账那条路会不记账地
/// 把它放回队列。
///
/// 睡着的那一轮已经记过一次迭代，也照常从预算里扣：预算是尝试次数的上界，
/// 而这次尝试确实发生了（只是没花出去 token）。
///
/// 判定与睡眠分开：睡多久是一个可以钉住的读数，睡本身在测试里没有意义。
fn pace_sleep_secs(reason: &str) -> Option<u64> {
    if classify(reason) != PACED_CLASS {
        return None;
    }
    cog_core::contract::llm::retry_after_hint_in(reason)
}

/// 就地睡过的上限。超过它的等待不是「这一轮慢」，是窗口级事件。
///
/// 睡着的那一轮占着派工侧的执行槽：订阅循环读到一条消息后先取在途许可再派发，
/// 许可满了连下一次 `XREADGROUP` 都不再发。于是睡着的任务在消费者眼里与正在
/// 执行的任务同形，而它其实什么都做不了。
///
/// 实测（2026-10-18）：窗口额度为零，拒绝自报 `retry_after_secs=35307`（9.8 小时），
/// 这个睡眠等不到它要等的时刻，只把一个执行槽按满，四条这样的任务就把
/// `CLAIM_CONCURRENCY=4` 全部占住，整条 ready 流投递停摆。执行侧不再按时钟截断
/// 之后这一点更要紧：以前占住槽的那一轮迟早会被一道时限收走，现在它只会一直睡
/// 到窗口回来。所以超过上限的等待交回调度面：错误文本里带着拒绝自报的时长，
/// `the_environment_pays` 凭它回投而不记重试，任务停在队里等那个时刻，槽立刻
/// 还给下一条。
///
/// 已知的读数代价：交回的那一轮在 ralph 面上仍记一次 `Unrecoverable` 终止
/// （`record_ralph_termination` 带的是 `classify` 出来的 `upstream_unavailable`，
/// 不是「判死」那一类），下游 hook 也会收到一次 `OnRalphUnrecoverable`。
/// 分开它们要一个新的 verdict 变体，那会牵动 squad 执行器的分支；今天先记在这里。
// cap: fixed — 超过它的等待交回调度面回投而不是就地睡：睡着的任务占着派工侧的在途许可，在消费者眼里与正在执行同形
// keep: 删掉后就地睡的长等待占着派工侧的在途许可，在消费者眼里与正在执行同形；由「超过它的等待交回调度面回投」兜住
const PACED_SLEEP_MAX_SECS: u64 = 60;

/// 这一轮的等待是在这里睡过去，还是交回调度面。
///
/// 单独成函数是为了把边界钉在测试里：睡与不睡是两种处置，不是同一个数的大小。
fn pace_sleeps_in_place(secs: u64) -> bool {
    secs <= PACED_SLEEP_MAX_SECS
}

async fn sleep_through_pace(reason: &str) -> bool {
    let Some(secs) = pace_sleep_secs(reason) else {
        return false;
    };
    if !pace_sleeps_in_place(secs) {
        tracing::warn!(
            wait_secs = secs,
            max_in_place_secs = PACED_SLEEP_MAX_SECS,
            reason = %reason,
            "Ralph Loop：拒绝自报的等待超过就地睡的上限，交回调度面回投，不占着执行槽干等"
        );
        return false;
    }
    tracing::warn!(
        wait_secs = secs,
        reason = %reason,
        "Ralph Loop：窗口配速拒绝了这一轮，睡到它自报的时刻再试，不结束本次运行"
    );
    tokio::time::sleep(std::time::Duration::from_secs(secs)).await;
    true
}

// 「产出面在哪里」只许有一份算法：自己按 `mod tests` 切一刀，会在文件中间出现
// 一个测试专用的项时把后面的产出整段丢掉，而「那里没有」与「那里没读」在判词上
// 是同一句话。共享的那份在测试夹具里，这里按路径挂进来。
#[cfg(test)]
#[path = "../../../../cogneva/tests/common/rust_production.rs"]
mod rust_production;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::squad::pge::{PgePipeline, PgePipelineConfig};
    use std::sync::Arc;

    /// 停滞窗口由实测导出：默认值读那一份读数，字段里不写裸数字。
    ///
    /// 还没有样本时它是 0——「量不到」不判停滞。源码面 `impl Default` 的字段里
    /// 不能有数字（下一笔写回裸字面量就红）。
    #[test]
    fn the_ralph_default_reads_its_window() {
        let cfg = RalphLoopConfig::default();
        assert_eq!(cfg.stagnation_window, crate::stagnation::window_rounds());

        let source = include_str!("ralph_loop.rs");
        let body = source
            .split("impl Default for RalphLoopConfig")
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
                    !field.is_empty()
                        && field.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                        && value.trim().starts_with(|c: char| c.is_ascii_digit())
                })
            })
            .collect();
        assert!(bare.is_empty(), "默认值要读具名常量：{bare:?}");
    }

    /// 分类提示词不替模型指定身份。
    ///
    /// 这是整段里唯一被同一次失败反复复用的文本：它逐字节相同地待在最前面。
    /// 一旦开头是「你是谁」，这条设定就随每一次分类一起被复用，而写下它的是
    /// 平台、不是智能体自己。判据只看句首——「你接到的这次失败」这类句子不是
    /// 身份指派，不能一网打尽。
    #[test]
    fn the_classifier_does_not_tell_the_model_who_it_is() {
        for sentence in FAILURE_CLASSIFIER_SYSTEM.split_inclusive(['.', '!', '?', '\n']) {
            let lower = sentence.trim_start().to_ascii_lowercase();
            for lead in ["you are the ", "you are a ", "you are an "] {
                assert!(
                    !lower.starts_with(lead),
                    "the classifier prompt assigns an identity: {:?}",
                    sentence.trim()
                );
            }
        }
        // 分类学与答案形状仍然在里面：去掉身份不等于去掉契约。
        assert!(FAILURE_CLASSIFIER_SYSTEM.contains("Contradiction"));
        assert!(FAILURE_CLASSIFIER_SYSTEM.contains("\"failure_type\""));
    }

    /// 一轮运行的名字要说出它在替哪件活干活，同时轮与轮、执行与执行都撞不上。
    #[test]
    fn an_iteration_run_names_the_task_it_serves() {
        let owner = "change-ledger-d0e09fc7e1c368e2";
        let first = iteration_run_id(Some(owner), "pipeline", 1, "1a2b3c4d");
        assert!(first.starts_with(owner), "{first}");
        assert!(first.ends_with("-i1-1a2b3c4d"), "{first}");
        // 两轮之间不是同一个运行。
        assert_ne!(
            first,
            iteration_run_id(Some(owner), "pipeline", 2, "1a2b3c4d")
        );
        // 同一件活在另一个进程里重新开跑时，沙箱工作目录不能是同一个。
        assert_ne!(
            first,
            iteration_run_id(Some(owner), "pipeline", 1, "5e6f7a8b")
        );
        // 三条循环各用各的 stage，彼此也撞不上。
        assert_ne!(first, iteration_run_id(Some(owner), "plan", 1, "1a2b3c4d"));
        // 没有所属任务时不编一个假任务名，退回可认的 ralph-* 前缀。
        let orphan = iteration_run_id(None, "roundtable", 7, "1a2b3c4d");
        assert!(orphan.starts_with("ralph-roundtable-i7-"), "{orphan}");
        // 沙箱工作目录路由只接受这些字节，长度也有上限。
        assert!(first
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')));
        assert!(first.len() <= 128, "{first}");
        assert!(orphan.len() <= 128, "{orphan}");
    }

    /// 本文件造出来的每一件任务都必须从所属任务那里取名。
    ///
    /// 只测取名函数管不住"有没有人绕过它"：多出一条自己拿 uuid 起名的循环路径，
    /// 账本就又变回 2026-10-26 之前那样——每一行都看不出属于哪件活。
    #[test]
    fn every_task_this_loop_mints_is_named_after_its_task() {
        let production = rust_production::production_text(include_str!("ralph_loop.rs"));
        assert_eq!(
            production.matches("Task::new(").count(),
            production.matches("self.iteration_task_id(").count(),
            "有一条造任务的路径没从所属任务取名"
        );
    }

    /// 被配速拒绝时睡多久：取拒绝自报的那个数，不再在本地按斜坡重算一遍。
    /// 窗口花光后旧算式给的是 41 分钟（稳态放行间隔），而真正能再花的时刻在
    /// 11.5 小时后——按前者醒来的每一轮都只是再撞一次同一堵墙。
    #[test]
    fn a_paced_refusal_sleeps_for_the_wait_it_states() {
        use cog_core::contract::outcome::UPSTREAM_UNAVAILABLE_PREFIX;

        let refused = |secs: u64| {
            format!(
                "{UPSTREAM_UNAVAILABLE_PREFIX}: environment_error: \
                 LLM upstream refused (rate_limited): HTTP 429 [retry_after_secs={secs}]"
            )
        };
        // 拒绝自报的数原样使用。
        assert_eq!(pace_sleep_secs(&refused(600)), Some(600));
        // 自由文本里读出的等待有上限；超过上限就先睡到上限，醒来再问一次
        // 拒绝，而不是相信一段散文能把任务停任意长。
        assert_eq!(
            pace_sleep_secs(&refused(41_400)),
            Some(cog_core::MAX_RECOVERED_RETRY_AFTER_SECS)
        );
    }

    /// 窗口级的等待不在这里睡：睡着的任务占着派工侧的执行槽，而消费者分不出
    /// 「睡着」与「在跑」。实测四条这样的任务把 4 个在途许可占满，整条 ready
    /// 流投递停摆 20 分钟以上。
    #[test]
    fn a_window_scale_wait_is_handed_back_instead_of_slept_through() {
        // 短等待照旧睡过去：回投一次要重新入队、重新派发，比等一分钟贵。
        assert!(pace_sleeps_in_place(1));
        assert!(pace_sleeps_in_place(PACED_SLEEP_MAX_SECS));
        // 边界之上交回调度面——错误文本里带着自报时长，环境付账、不记重试。
        assert!(!pace_sleeps_in_place(PACED_SLEEP_MAX_SECS + 1));
        // 真实读数：窗口额度为零时拒绝自报 35307 秒，被钳到 21600 秒，
        // 就地睡永远等不到那个时刻，只占槽。
        assert!(!pace_sleeps_in_place(21_600));
    }

    /// 接不住的情况必须落到 `None`，让调用方照原样终止：额度成墙要走这一跳，
    /// 上游坏掉与没有依据的等待都不走。
    #[test]
    fn only_a_paced_refusal_with_a_stated_wait_is_slept_through() {
        use cog_core::contract::outcome::UPSTREAM_UNAVAILABLE_PREFIX;

        // 配速拒绝但没说自己要等多久：不猜，交给调用方的重试策略。
        assert_eq!(
            pace_sleep_secs(&format!(
                "{UPSTREAM_UNAVAILABLE_PREFIX}: environment_error: \
                 LLM upstream refused (rate_limited): HTTP 429"
            )),
            None
        );
        // 同前缀下的服务端故障不是额度在工作，睡多久都等不到它自己好。
        assert_eq!(
            pace_sleep_secs(&format!(
                "{UPSTREAM_UNAVAILABLE_PREFIX}: environment_error: \
                 LLM upstream refused (server_error): HTTP 503 [retry_after_secs=30]"
            )),
            None
        );
        assert_eq!(pace_sleep_secs("Ralph Loop stagnated"), None);
    }

    /// Test-only mock implementing the object-level [`cog_core::Agent`] trait.
    struct MockAgent {
        response: serde_json::Value,
        seen: std::sync::Mutex<Vec<serde_json::Value>>,
    }

    impl MockAgent {
        fn new(response: serde_json::Value) -> Self {
            Self {
                response,
                seen: std::sync::Mutex::new(Vec::new()),
            }
        }

        fn seen(&self) -> Vec<serde_json::Value> {
            self.seen.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl cog_core::Agent for MockAgent {
        async fn prompt(&self, input: serde_json::Value) -> cog_core::SFResult<serde_json::Value> {
            self.seen.lock().unwrap().push(input.clone());
            // 夹具脚本里写着「这一侧自己失败了」（预算对象、确定性成因）时原样交回：
            // 合成只该模拟「判了」，不该把一次失败的调用改写成一句判词——那样预算
            // 花光的用例会在替身上就被答成通过，真实现里的终止守卫永远看不到它。
            if let Some(answer) =
                crate::squad::pge::types::answer_names_its_own_cause(&self.response)
            {
                return Ok(answer);
            }
            // 判据审问的是另一件事：这段终态立不立得住。夹具按**被问到的那个问题**答，
            // 而不是把「这一次判定通过」原样丢回去——那一份里面没有 `verdicts`，
            // 审读它等于每条终态都不成立，于是每一次计划都被判回属主。
            let instructions = input
                .get("contract")
                .and_then(|contract| contract.get("instructions"))
                .or_else(|| input.get("instructions"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let asks_about_terminals =
                instructions.contains("Judge against this run's working tree");
            // 夹具自己写了判词的（审不过的那几条反例），照它写的答。
            let has_own_verdicts = self.response.get("verdicts").is_some();
            let asks_completion =
                instructions.contains("Judge whether each terminal description is true");
            if asks_completion && !has_own_verdicts {
                // 完成判：夹具按它脚本里的 verdict 答「到没到」。
                let ok = self
                    .response
                    .get("verdict")
                    .and_then(|v| v.as_str())
                    .map(|v| v.eq_ignore_ascii_case("pass"))
                    .unwrap_or(true);
                let reason = self
                    .response
                    .get("feedback")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let verdicts: Vec<serde_json::Value> = input
                    .get("items")
                    .and_then(|v| v.as_array())
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|i| i.get("id"))
                            .map(|id| serde_json::json!({"id": id, "ok": ok, "reason": reason}))
                            .collect()
                    })
                    .unwrap_or_default();
                return Ok(serde_json::json!({ "verdicts": verdicts }));
            }
            if asks_about_terminals && !has_own_verdicts {
                let verdicts: Vec<serde_json::Value> = input
                    .get("items")
                    .and_then(|v| v.as_array())
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|i| i.get("id"))
                            .map(|id| {
                                serde_json::json!({
                                    "id": id,
                                    "ok": true,
                                    "reason": "a finished state a reader can check",
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                return Ok(serde_json::json!({ "verdicts": verdicts }));
            }
            Ok(self.response.clone())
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

        fn subscribe(&self) -> tokio::sync::broadcast::Receiver<cog_core::AgentEvent> {
            let (_tx, rx) = tokio::sync::broadcast::channel(1);
            rx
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

        async fn receive_message(&self, _msg: cog_core::InboxMessage) -> cog_core::SFResult<()> {
            Ok(())
        }
    }

    fn pass_planner() -> MockAgent {
        MockAgent::new(serde_json::json!({
            "summary": "test analysis",
            // 判据的第一条就是「这类活是什么、怎样算做完」：没有 definition 的
            // 计划在 `check_plan` 里是一条缺陷（PLAN_NO_DEFINITION），而计划循环
            // 在停滞读数还没量到时没有别的出口——2026-11-28 实测这样的夹具会把
            // 测试进程转到 53.9G 匿名页被内核杀掉。通过用的夹具必须交齐判据要的。
            "definition": "这一类：把目标分解成可执行的任务；做完＝每一片都带着验收标准，且恰好一片收口",
            "plan": {"specification": "test spec", "design": "test design"},
            "sub_tasks": [{"id": "t1", "name": "Task 1", "task_type": "generate", "input": {}, "blocked_by": [],
                           "acceptance": ["the output states the exact version number"]}],
            // 完成判读的是这种活自己写的待办（终态/现在/差距），不是子任务的
            // 验收：管线与圆桌的判词走 `completion_evaluation`，没有一条待办时
            // 它答的是「计划没有写出一条待办」，一轮就判失败。
            "items": [{"id": "t1", "terminal": "the answer states the exact version number",
                       "now": "no answer yet", "gap": "the version number is not stated"}],
        }))
    }

    fn pass_generator() -> MockAgent {
        MockAgent::new(serde_json::json!({
            "content": {"code": "fn main() {}", "tests": "", "documentation": ""},
            "artifacts": [],
        }))
    }

    fn pass_evaluator() -> MockAgent {
        // 计划里写了验收，判词就必须逐条落下来：只给一个「通过」而不给任何一条
        // 判据的答复会被 `enforce_criteria_evidence` 降级成失败——那是它在守
        // 「声明的门有没有真的被看一眼」，不是夹具的噪音。
        MockAgent::new(serde_json::json!({
            "verdict": "pass",
            "score": 92,
            "feedback": "good",
            "criteria": [{
                "name": "the output states the exact version number",
                "score": 92,
                "comment": "the answer names the version",
            }],
            // 完成判按 id 逐条收判词（`review_completed` 读的是 `verdicts`）：
            // 只给 criteria 时每条待办都读作「判者没答」，一分不落地判失败。
            "verdicts": [{
                "id": "t1",
                "ok": true,
                "reason": "the answer names the exact version number",
            }],
        }))
    }

    /// 只认得"上游池停供"这一格的闸，把两个方向都记下来。
    ///
    /// 真实那道闸在调度侧，这里只需要它答得对一件事：问的是
    /// `TaskClass::LlmDependent`，答出来的是不是"停着"。
    struct PoolSwitch(std::sync::atomic::AtomicBool);

    impl cog_core::SchedulerGate for PoolSwitch {
        fn is_paused(&self) -> bool {
            false
        }
        fn pause(&self) -> bool {
            false
        }
        fn resume(&self) -> bool {
            false
        }
        fn is_paused_kind(&self, _class: cog_core::TaskClass) -> bool {
            self.0.load(std::sync::atomic::Ordering::SeqCst)
        }
        fn pause_kind(&self, _class: cog_core::TaskClass) -> bool {
            self.0.swap(true, std::sync::atomic::Ordering::SeqCst)
        }
        fn resume_kind(&self, _class: cog_core::TaskClass) -> bool {
            self.0.swap(false, std::sync::atomic::Ordering::SeqCst)
        }
    }

    /// 闸落下时一轮都不开。
    ///
    /// 没有这道闸时，这条循环在上游停供的 46 分钟里照样一轮一轮地重装弹：
    /// 2026-11-07 实测每 10 分钟 100～174 轮，一半当场失败并各写一条事件。
    /// 断言的是"一轮都没跑"，不是"最后一轮判词是什么"——后者在循环照跑时
    /// 也可能碰巧是同一个字符串。
    #[tokio::test]
    async fn a_paused_pool_keeps_the_loop_from_starting_a_round() {
        let gate = Arc::new(PoolSwitch(std::sync::atomic::AtomicBool::new(true)));
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            ..Default::default()
        })
        .with_pause_gate(gate.clone());
        let planner = PlannerActor::new(Arc::new(pass_planner()));

        let verdict = ralph
            .run_plan("decompose the goal", serde_json::json!({}), &planner)
            .await;

        match verdict {
            RalphVerdict::Paused { iterations, .. } => assert_eq!(
                iterations, 0,
                "闸落下时一轮都不该跑：跑过的轮数会被记成轮次事件"
            ),
            other => panic!("停供不该被读成对这份工作的判决，实际是 {:?}", other),
        }
    }

    /// 闸抬起来之后同一条循环照常开工——暂停不是终局判定。
    #[tokio::test]
    async fn the_same_loop_runs_again_once_the_pool_comes_back() {
        let gate = Arc::new(PoolSwitch(std::sync::atomic::AtomicBool::new(true)));
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            ..Default::default()
        })
        .with_pause_gate(gate.clone());
        let planner = PlannerActor::new(Arc::new(pass_planner()));

        let paused = ralph
            .run_plan("decompose the goal", serde_json::json!({}), &planner)
            .await;
        assert!(matches!(paused, RalphVerdict::Paused { .. }));

        // 抬闸走 trait 方法，而这一层只用全限定名实现过 trait，名字不在作用域里。
        cog_core::SchedulerGate::resume_kind(gate.as_ref(), cog_core::TaskClass::LlmDependent);
        let resumed = ralph
            .run_plan("decompose the goal", serde_json::json!({}), &planner)
            .await;
        match resumed {
            RalphVerdict::Passed { iterations, .. } => assert_eq!(iterations, 1),
            other => panic!("闸抬起后该照常通过，实际是 {:?}", other),
        }
    }

    #[tokio::test]
    async fn ralph_pipeline_passes_on_first_attempt() {
        let backend = runnable_backend();
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            ..Default::default()
        })
        .with_round_events(Arc::new(RecordingRoundEvents::new()));
        ralph.state_backend = Some(backend);
        let pipeline = PgePipeline::new(PgePipelineConfig {
            local_repair_max: 0,
            stall_threshold: 2,
        });
        let planner = PlannerActor::new(Arc::new(pass_planner()));
        let generator = GeneratorActor::new(Arc::new(pass_generator()));
        let evaluator = EvaluatorActor::new(Arc::new(pass_evaluator()));

        let verdict = ralph
            .run_pipeline(
                "test goal",
                serde_json::json!({}),
                &pipeline,
                &planner,
                &generator,
                &evaluator,
            )
            .await;

        match verdict {
            RalphVerdict::Passed { iterations, .. } => {
                assert_eq!(iterations, 1);
            }
            other => panic!("Expected Passed, got {:?}", other),
        }
    }

    /// 没有任务事实或事件流时，必须在任何模型调用之前停下。
    #[tokio::test]
    async fn a_run_without_task_facts_or_round_stream_makes_no_model_calls() {
        let planner_agent = Arc::new(pass_planner());
        let generator_agent = Arc::new(pass_generator());
        let evaluator_agent = Arc::new(pass_evaluator());
        let pipeline = PgePipeline::new(PgePipelineConfig::default());
        let mut ralph = RalphLoop::new();
        let verdict = ralph
            .run_pipeline(
                "goal",
                serde_json::json!({}),
                &pipeline,
                &PlannerActor::new(planner_agent.clone()),
                &GeneratorActor::new(generator_agent.clone()),
                &EvaluatorActor::new(evaluator_agent.clone()),
            )
            .await;

        match verdict {
            RalphVerdict::Unrecoverable {
                reason, history, ..
            } => {
                assert!(
                    reason.contains("could not pin a batch before any model call"),
                    "{reason}"
                );
                assert!(history.is_empty());
            }
            other => panic!("expected Unrecoverable, got {other:?}"),
        }
        assert!(planner_agent.seen().is_empty());
        assert!(generator_agent.seen().is_empty());
        assert!(evaluator_agent.seen().is_empty());
    }

    #[tokio::test]
    async fn an_empty_batch_makes_no_model_calls_and_opens_no_round() {
        let backend = Arc::new(BoardMockBackend::new());
        let rounds = Arc::new(RecordingRoundEvents::new());
        let planner_agent = Arc::new(pass_planner());
        let generator_agent = Arc::new(pass_generator());
        let evaluator_agent = Arc::new(pass_evaluator());
        let pipeline = PgePipeline::new(PgePipelineConfig::default());
        let mut ralph = RalphLoop::new().with_round_events(rounds.clone());
        ralph.state_backend = Some(backend);
        let verdict = ralph
            .run_pipeline(
                "goal",
                serde_json::json!({}),
                &pipeline,
                &PlannerActor::new(planner_agent.clone()),
                &GeneratorActor::new(generator_agent.clone()),
                &EvaluatorActor::new(evaluator_agent.clone()),
            )
            .await;

        match verdict {
            RalphVerdict::Passed {
                iterations, result, ..
            } => {
                assert_eq!(iterations, 0);
                assert_eq!(result["batch"], serde_json::json!([]));
            }
            other => panic!("expected Passed, got {other:?}"),
        }
        assert!(rounds.opened().is_empty());
        assert!(planner_agent.seen().is_empty());
        assert!(generator_agent.seen().is_empty());
        assert!(evaluator_agent.seen().is_empty());
    }

    #[tokio::test]
    async fn the_pinned_batch_is_the_same_batch_for_planner_generator_and_evaluator() {
        let backend = Arc::new(BoardMockBackend::new());
        let mut first = runnable_task("t1");
        first.design_docs = vec![
            cog_core::DesignDocRef {
                doc_path: "docs/b.md".into(),
                source_rev: "rev-1".into(),
                sha256: "b".repeat(64),
            },
            cog_core::DesignDocRef {
                doc_path: "docs/shared.md".into(),
                source_rev: "rev-1".into(),
                sha256: "s".repeat(64),
            },
        ];
        backend.put_task(first);
        let mut second = runnable_task("t2");
        second.terminal = "the second terminal holds".into();
        second.now = "the second now".into();
        second.gap = "the second gap".into();
        second.design_docs = vec![
            cog_core::DesignDocRef {
                doc_path: "docs/a.md".into(),
                source_rev: "rev-1".into(),
                sha256: "a".repeat(64),
            },
            cog_core::DesignDocRef {
                doc_path: "docs/shared.md".into(),
                source_rev: "rev-1".into(),
                sha256: "s".repeat(64),
            },
        ];
        backend.put_task(second);

        let rounds = Arc::new(RecordingRoundEvents::new());
        let planner_agent = Arc::new(ScriptedPlanner::new(vec![serde_json::json!({
            "summary": "plan",
            "definition": "the batch is one unit of work",
            "plan": {"specification": "s", "design": "d"},
            "sub_tasks": [],
            "items": [
                {"id": "t2", "terminal": "the second terminal holds", "now": "the second now", "gap": "the second gap"},
                {"id": "t1", "terminal": "the answer states the exact version number", "now": "no answer yet", "gap": "the version number is not stated"}
            ]
        })]));
        let generator_agent = Arc::new(pass_generator());
        let evaluator_agent = Arc::new(MockAgent::new(serde_json::json!({
            "verdict": "pass",
            "score": 100,
            "feedback": "both held",
            "criteria": [],
            "verdicts": [
                {"id": "t1", "ok": true, "reason": "t1 held"},
                {"id": "t2", "ok": true, "reason": "t2 held"}
            ]
        })));
        let pipeline = PgePipeline::new(PgePipelineConfig {
            local_repair_max: 0,
            stall_threshold: 2,
        });
        let mut ralph = RalphLoop::new().with_round_events(rounds.clone());
        ralph.state_backend = Some(backend);
        let verdict = ralph
            .run_pipeline(
                "goal",
                serde_json::json!({}),
                &pipeline,
                &PlannerActor::new(planner_agent.clone()),
                &GeneratorActor::new(generator_agent.clone()),
                &EvaluatorActor::new(evaluator_agent.clone()),
            )
            .await;
        assert!(matches!(
            verdict,
            RalphVerdict::Passed { iterations: 1, .. }
        ));

        let ids = |items: Option<&serde_json::Value>| -> Vec<String> {
            items
                .and_then(serde_json::Value::as_array)
                .map(|rows| {
                    rows.iter()
                        .filter_map(|row| row.get("id").and_then(serde_json::Value::as_str))
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default()
        };
        let batch_ids = |input: &serde_json::Value| {
            ids(input
                .get("context")
                .and_then(|context| context.get("fixed_batch"))
                .and_then(|batch| batch.get("items")))
        };
        let plan_item_ids = |input: &serde_json::Value| {
            ids(input
                .get("context")
                .and_then(|context| context.get("plan"))
                .and_then(|plan| plan.get("items")))
        };
        let doc_paths = |docs: Option<&serde_json::Value>| -> Vec<String> {
            docs.and_then(serde_json::Value::as_array)
                .map(|rows| {
                    rows.iter()
                        .filter_map(|row| row.get("doc_path").and_then(serde_json::Value::as_str))
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default()
        };
        let expected_docs = vec![
            "docs/a.md".to_string(),
            "docs/b.md".to_string(),
            "docs/shared.md".to_string(),
        ];
        let planner_input = &planner_agent.seen()[0];
        assert_eq!(
            batch_ids(planner_input),
            vec!["t1", "t2"],
            "planner must receive the pinned order"
        );
        let generator_input = &generator_agent.seen()[0];
        assert_eq!(
            batch_ids(generator_input),
            vec!["t1", "t2"],
            "generator must receive the pinned order"
        );
        assert_eq!(
            plan_item_ids(generator_input),
            vec!["t1", "t2"],
            "planner cannot replace the pinned cells before generation"
        );
        assert_eq!(
            doc_paths(
                generator_input
                    .get("task")
                    .and_then(|task| task.get("design_docs"))
            ),
            expected_docs,
            "generator must receive the deduplicated design docs of the whole pinned batch"
        );
        let evaluator_calls = evaluator_agent.seen();
        assert_eq!(
            evaluator_calls.len(),
            2,
            "criterion review then completion review"
        );
        for call in evaluator_calls {
            assert_eq!(ids(call.get("items")), vec!["t1", "t2"]);
            assert_eq!(
                doc_paths(call.get("design_docs")),
                expected_docs,
                "both evaluator roles must read the same batch design docs"
            );
        }
        let opened = rounds.opened();
        assert_eq!(opened.len(), 1);
        assert_eq!(opened[0].batch, vec!["t1", "t2"]);
        assert_eq!(rounds.closed(), vec![opened[0].round.clone()]);
    }

    #[tokio::test]
    async fn a_refused_criterion_does_not_shrink_the_batch_or_reach_the_generator() {
        let backend = Arc::new(BoardMockBackend::new());
        backend.put_task(runnable_task("t1"));
        let mut second = runnable_task("t2");
        second.terminal = "bad terminal".into();
        backend.put_task(second);
        let rounds = Arc::new(RecordingRoundEvents::new());
        let generator_agent = Arc::new(pass_generator());
        let evaluator_agent = Arc::new(MockAgent::new(serde_json::json!({
            "verdicts": [
                {"id": "t1", "ok": true, "reason": "t1 holds"},
                {"id": "t2", "ok": false, "reason": "terminal names an activity"}
            ]
        })));
        let pipeline = PgePipeline::new(PgePipelineConfig::default());
        let mut ralph = RalphLoop::new().with_round_events(rounds.clone());
        ralph.state_backend = Some(backend.clone());
        let verdict = ralph
            .run_pipeline(
                "goal",
                serde_json::json!({}),
                &pipeline,
                &PlannerActor::new(Arc::new(pass_planner())),
                &GeneratorActor::new(generator_agent.clone()),
                &EvaluatorActor::new(evaluator_agent),
            )
            .await;
        match verdict {
            RalphVerdict::Unrecoverable { reason, .. } => {
                assert!(reason.contains("no generation ran"), "{reason}");
                assert!(reason.contains("t2"), "{reason}");
            }
            other => panic!("expected Unrecoverable, got {other:?}"),
        }
        assert!(generator_agent.seen().is_empty());
        assert!(backend.task("t2").unwrap().is_blocked_out_of_batch());
        assert_eq!(rounds.closed().len(), 1);
    }

    #[tokio::test]
    async fn a_busy_round_pauses_without_stealing_or_closing_it() {
        let backend = runnable_backend();
        let rounds = Arc::new(RecordingRoundEvents::new());
        cog_core::RoundEvents::open(
            rounds.as_ref(),
            &cog_core::RoundOpened {
                round: "foreign-round".into(),
                ledger_rev: String::new(),
                code_rev: String::new(),
                batch: vec!["other-task".into()],
                actor: "other".into(),
                at: chrono::Utc::now(),
            },
        )
        .await
        .unwrap();
        let planner_agent = Arc::new(pass_planner());
        let generator_agent = Arc::new(pass_generator());
        let evaluator_agent = Arc::new(pass_evaluator());
        let pipeline = PgePipeline::new(PgePipelineConfig::default());
        let mut ralph = RalphLoop::new().with_round_events(rounds.clone());
        ralph.state_backend = Some(backend);
        let verdict = ralph
            .run_pipeline(
                "goal",
                serde_json::json!({}),
                &pipeline,
                &PlannerActor::new(planner_agent.clone()),
                &GeneratorActor::new(generator_agent.clone()),
                &EvaluatorActor::new(evaluator_agent.clone()),
            )
            .await;
        match verdict {
            RalphVerdict::Paused {
                cause, iterations, ..
            } => {
                assert_eq!(cause, cog_core::contract::outcome::FailureCause::RoundBusy);
                assert_eq!(iterations, 0);
            }
            other => panic!("expected Paused, got {other:?}"),
        }
        assert_eq!(
            cog_core::RoundEvents::current(rounds.as_ref())
                .await
                .unwrap()
                .unwrap()
                .round,
            "foreign-round"
        );
        assert!(rounds.closed().is_empty());
        assert!(planner_agent.seen().is_empty());
        assert!(generator_agent.seen().is_empty());
        assert!(evaluator_agent.seen().is_empty());
    }

    /// 分解拿到任务列表就是通过：这条路径上没有生成器也没有评估器，判据是结构性的。
    #[tokio::test]
    async fn ralph_plan_passes_when_the_planner_returns_tasks() {
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            ..Default::default()
        });
        let planner = PlannerActor::new(Arc::new(pass_planner()));

        let verdict = ralph
            .run_plan("decompose the goal", serde_json::json!({}), &planner)
            .await;

        match verdict {
            RalphVerdict::Passed {
                iterations, result, ..
            } => {
                assert_eq!(iterations, 1);
                assert_eq!(
                    result["plan"]["sub_tasks"].as_array().map(Vec::len),
                    Some(1),
                    "the deliverable must be the task list itself: {result}"
                );
            }
            other => panic!("Expected Passed, got {:?}", other),
        }
    }

    /// 按轮次换答案的规划器：每轮取一条，同时记下这一轮收到的输入。
    struct ScriptedPlanner {
        responses: std::sync::Mutex<std::collections::VecDeque<serde_json::Value>>,
        seen: std::sync::Mutex<Vec<serde_json::Value>>,
        /// 自审被买了几次。计划循环自己判这份计划，所以这一格该是零；没有它，
        /// 「没买」与「买了但没人记」在替身上完全同形。
        reviews: std::sync::atomic::AtomicUsize,
    }

    impl ScriptedPlanner {
        fn new(responses: Vec<serde_json::Value>) -> Self {
            Self {
                responses: std::sync::Mutex::new(responses.into_iter().collect()),
                seen: std::sync::Mutex::new(Vec::new()),
                reviews: std::sync::atomic::AtomicUsize::new(0),
            }
        }

        fn seen(&self) -> Vec<serde_json::Value> {
            self.seen.lock().unwrap().clone()
        }

        fn reviews(&self) -> usize {
            self.reviews.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    #[async_trait::async_trait]
    impl cog_core::Agent for ScriptedPlanner {
        async fn prompt(&self, input: serde_json::Value) -> cog_core::SFResult<serde_json::Value> {
            self.seen.lock().unwrap().push(input);
            Ok(self.responses.lock().unwrap().pop_front().unwrap_or_else(
                || serde_json::json!({"summary": "n/a", "plan": {}, "sub_tasks": []}),
            ))
        }

        /// 一次真的自审要付的账：记一笔，然后把原文原样交回。
        async fn review_and_revise_for_task(
            &self,
            output: &str,
            _config: &cog_core::SelfReviewConfig,
            _task_id: &str,
        ) -> cog_core::SFResult<(String, cog_core::SelfReviewResult)> {
            self.reviews
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok((
                output.to_string(),
                cog_core::SelfReviewResult::Pass {
                    score: 1.0,
                    summary: "scripted".into(),
                },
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
            Ok(serde_json::json!({"summary": "n/a", "plan": {}, "sub_tasks": []}))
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

        fn subscribe(&self) -> tokio::sync::broadcast::Receiver<cog_core::AgentEvent> {
            let (_tx, rx) = tokio::sync::broadcast::channel(1);
            rx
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

        async fn receive_message(&self, _msg: cog_core::InboxMessage) -> cog_core::SFResult<()> {
            Ok(())
        }
    }

    /// 计划的结构缺陷必须回到**下一轮的提示**里，并且那一轮因此能改好。
    ///
    /// 这是把判据搬到分解循环里的全部理由：判词留在原地，生产者才有机会照它改；
    /// 搬到入图那一刻再判，同一份缺陷只会变成一次整份打回，生产者从头问一遍，
    /// 而两轮之间的输入除了轮次号没有任何差别。
    #[tokio::test]
    async fn a_plan_defect_reaches_the_next_round_and_gets_fixed_there() {
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 0,
        });
        let scripted = Arc::new(ScriptedPlanner::new(vec![
            serde_json::json!({
                "summary": "first attempt",
                "definition": "这一类：把目标分解成可执行的任务；做完＝每一片都带着验收标准，且恰好一片收口",
                "plan": {"specification": "s", "design": "d"},
                "sub_tasks": [{"id": "t1", "name": "Task 1", "task_type": "generate", "input": {}, "blocked_by": []}],
            }),
            serde_json::json!({
                "summary": "second attempt",
                "definition": "这一类：把目标分解成可执行的任务；做完＝每一片都带着验收标准，且恰好一片收口",
                "plan": {"specification": "s", "design": "d"},
                "sub_tasks": [{"id": "t1", "name": "Task 1", "task_type": "generate", "input": {}, "blocked_by": [],
                               "acceptance": ["the answer names the file it changed"]}],
            }),
        ]));
        let planner = PlannerActor::new(scripted.clone());

        let verdict = ralph
            .run_plan("decompose the goal", serde_json::json!({}), &planner)
            .await;

        match verdict {
            RalphVerdict::Passed { iterations, .. } => assert_eq!(iterations, 2),
            other => panic!("Expected Passed on the second round, got {:?}", other),
        }
        let seen = scripted.seen();
        assert_eq!(seen.len(), 2, "two rounds must have reached the planner");
        let second = seen[1].to_string();
        assert!(
            second.contains(crate::squad::plan::PLAN_NO_ACCEPTANCE),
            "the defect has to be in the second round's prompt, otherwise the round \
             is a verbatim replay: {second}"
        );
        assert!(second.contains("`t1`"), "{second}");
        assert!(
            !seen[0]
                .to_string()
                .contains(crate::squad::plan::PLAN_NO_ACCEPTANCE),
            "the first round cannot have been told about a defect that did not exist yet"
        );
    }

    /// 计划在这条循环里已经由程序判据逐条判过，就不再买第二个判官。
    ///
    /// `judge_plan` 读的是 PlannerOutput，判词逐条回到下一轮——它与自审读的是
    /// 同一份字节，而自审改写出来的文本又要再过一次这道程序门。同一份产物判两次，
    /// 买到的是第二份判断，不是第二道门。跳过必须记在具名理由上：没有这一格，
    /// 「省下的调用」与「调用根本没接上」在读数上同形。
    #[tokio::test]
    async fn the_plan_loop_does_not_buy_a_second_judge_for_the_plan_it_judges_itself() {
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 0,
        });
        let scripted = Arc::new(ScriptedPlanner::new(vec![
            serde_json::json!({
                "summary": "first attempt",
                "definition": "这一类：把目标分解成可执行的任务；做完＝每一片都带着验收标准，且恰好一片收口",
                "plan": {"specification": "s", "design": "d"},
                "sub_tasks": [{"id": "t1", "name": "Task 1", "task_type": "generate", "input": {}, "blocked_by": []}],
            }),
            serde_json::json!({
                "summary": "second attempt",
                "definition": "这一类：把目标分解成可执行的任务；做完＝每一片都带着验收标准，且恰好一片收口",
                "plan": {"specification": "s", "design": "d"},
                "sub_tasks": [{"id": "t1", "name": "Task 1", "task_type": "generate", "input": {}, "blocked_by": [],
                               "acceptance": ["the answer names the file it changed"]}],
            }),
        ]));
        let planner = PlannerActor::new(scripted.clone());

        let verdict = ralph
            .run_plan("decompose the goal", serde_json::json!({}), &planner)
            .await;

        match verdict {
            RalphVerdict::Passed { iterations, .. } => assert_eq!(
                iterations, 2,
                "the program gate still has to run and still has to reach the next round"
            ),
            other => panic!("Expected Passed on the second round, got {:?}", other),
        }
        assert_eq!(
            scripted.reviews(),
            0,
            "a review was bought for a plan the loop already judges"
        );
    }

    /// 同一句判词第二次回来就收摊，不等五轮窗口。
    ///
    /// 判词一样＝这一轮没有告诉生产者任何新东西，下一轮不可能写出不同的计划。
    /// 窗口停滞判据要等满五轮才停，而第五轮与第二轮已知同形：中间那几轮是付了
    /// 钱的逐字重放。这条用例量的是"它几轮停"。
    #[tokio::test]
    async fn a_refusal_that_comes_back_word_for_word_stops_at_the_second_round() {
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 5,
        });
        let blind = serde_json::json!({
            "summary": "same attempt",
            "plan": {"specification": "s", "design": "d"},
            "sub_tasks": [{"id": "t1", "name": "Task 1", "task_type": "generate", "input": {}, "blocked_by": []}],
        });
        let planner = PlannerActor::new(Arc::new(ScriptedPlanner::new(vec![
            blind.clone(),
            blind.clone(),
            blind.clone(),
            blind,
        ])));

        let verdict = ralph
            .run_plan("decompose the goal", serde_json::json!({}), &planner)
            .await;

        match verdict {
            RalphVerdict::Unrecoverable {
                reason, iterations, ..
            } => {
                assert_eq!(iterations, 2, "two rounds are enough to know: {reason}");
                assert!(reason.contains(REPLAYED_REFUSAL), "{reason}");
                assert!(
                    reason.contains(crate::squad::plan::PLAN_NO_ACCEPTANCE),
                    "{reason}"
                );
            }
            other => panic!("Expected Unrecoverable, got {:?}", other),
        }
    }

    /// 空分解不是终止性失败：没有任何观测到的证据排除下一轮成功，第一轮就收摊
    /// 等于按一个从没看见过的事实结账。这里量的是"它到底有没有接着试"。
    ///
    /// 迭代预算删掉之后，这个循环没有任何"跑够几轮就停"的出口：它只在终态到了、
    /// 或者停滞换满三档之后带着根因去问属主时停下。这条用例用后者给一个可判的
    /// 结尾——窗口取 1，于是每一轮同样空洞的分解都算一次没买到进展。
    #[tokio::test]
    async fn an_empty_decomposition_retries_instead_of_terminating() {
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 1,
        });
        let planner = PlannerActor::new(Arc::new(MockAgent::new(
            serde_json::json!({"summary": "n/a", "plan": {}, "sub_tasks": []}),
        )));

        let verdict = ralph
            .run_plan("decompose the goal", serde_json::json!({}), &planner)
            .await;

        match verdict {
            RalphVerdict::Unrecoverable {
                reason,
                iterations,
                history,
            } => {
                assert!(
                    iterations > 1,
                    "an empty deliverable must be retried, not terminated on the first attempt \
                     (stopped after {iterations} round(s))"
                );
                assert!(
                    !cog_core::contract::outcome::is_deterministic_failure(&reason),
                    "{reason}"
                );
                assert!(
                    reason.contains("input only the owner can give"),
                    "停下来时必须说清缺的是属主那份输入：{reason}"
                );
                assert!(
                    !history.is_empty()
                        && history.iter().all(|it| it
                            .feedback
                            .contains(crate::squad::plan::EMPTY_DECOMPOSITION_PREFIX)),
                    "every retry must carry the cause it is retrying on: {history:?}"
                );
            }
            other => panic!("Expected the loop to ask the owner, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn ralph_detects_repeated_failure_as_unrecoverable() {
        let fail_eval = EvaluationResult {
            verdict: Verdict::Fail,
            score: Some(30),
            feedback: "Code needs improvement".into(),
            criteria: vec![],
            details: None,
        };

        let history = vec![
            RalphIteration {
                iteration: 1,
                reset_strategy: ResetStrategy::Identical,
                pge_passed: false,
                feedback: "Code needs improvement".into(),
                snapshot: serde_json::Value::Null,
                progress: None,
                run_id: None,
                finished_at: None,
            },
            RalphIteration {
                iteration: 2,
                reset_strategy: ResetStrategy::Identical,
                pge_passed: false,
                feedback: "Code needs improvement".into(),
                snapshot: serde_json::Value::Null,
                progress: None,
                run_id: None,
                finished_at: None,
            },
        ];

        let ralph = RalphLoop::new();
        let analysis = ralph.analyze_failure(&fail_eval, &history).await;
        assert!(
            matches!(analysis, FailureAnalysis::Unrecoverable(_)),
            "repeated identical failure should be unrecoverable"
        );
    }

    #[tokio::test]
    async fn ralph_defaults_to_recoverable_for_single_failure() {
        // Without LLM, a single failure defaults to Recoverable(Identical).
        // Semantic classification (contradiction, skill gap, etc.) belongs
        // in an LLM-powered path, not in code heuristics.
        let fail_eval = EvaluationResult {
            verdict: Verdict::Fail,
            score: Some(0),
            feedback: "The requirements contain a contradiction".into(),
            criteria: vec![],
            details: None,
        };

        let ralph = RalphLoop::new();
        let analysis = ralph.analyze_failure(&fail_eval, &[]).await;
        assert!(
            matches!(
                analysis,
                FailureAnalysis::Recoverable(ResetStrategy::Identical)
            ),
            "single failure should default to Identical retry"
        );
    }

    // -----------------------------------------------------------------

    fn failed_iteration(iteration: u32, strategy: ResetStrategy, feedback: &str) -> RalphIteration {
        RalphIteration {
            iteration,
            reset_strategy: strategy,
            pge_passed: false,
            feedback: feedback.to_string(),
            snapshot: serde_json::json!({}),
            progress: None,
            // 这些夹具判的是停滞窗口，不是身份：照加列之前归档的条目来贴。
            run_id: None,
            finished_at: None,
        }
    }

    // -----------------------------------------------------------------

    /// 这条循环**没有**迭代预算：轮数不是「停」的理由。
    ///
    /// 判的是源码面，因为要证的是「那个旋钮不存在」：类型上没有字段、配置面
    /// 上没有键、循环上没有上界。三条任一条回来，都会让一条还在收敛的活被
    /// 一个拍出来的数掐死，而那一刻与「本来就不收敛」在读数上同形。
    #[test]
    fn the_loop_carries_no_iteration_budget() {
        let source = include_str!("ralph_loop.rs");
        // 判的词在这里拼出来，不写字面量：写出来的话，这条断言会先命中它自己。
        let banned = [
            ["self.config.max_", "iterations"].concat(),
            ["pub max_", "iterations: u32"].concat(),
            ["RALPH_MAX_", "ITERATIONS"].concat(),
        ];
        for word in &banned {
            assert!(
                !source.contains(word.as_str()),
                "迭代预算又回来了（{word}）：轮数不是停的理由，停的理由只有终态到了"
            );
        }
        let unbounded = ["for iteration in 1.. ", "{"].concat();
        assert!(
            source.matches(unbounded.as_str()).count() >= 3,
            "至少三个入口都该是无上界的循环"
        );
    }

    /// 停滞先改一处，改满三档仍无进展才带着根因去问属主。
    ///
    /// 三档是重置策略闭集的词数，不是轮数：`Identical`（同题重试）、
    /// `Modified`（改上下文）、`Escalated`（换执行者）。这条用例钉的是顺序——
    /// 每一停都必须先换一处，而不是直接宣布结束。
    #[tokio::test]
    async fn stalling_changes_one_thing_before_asking_the_owner() {
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 2,
        });
        ralph.history.push(failed_iteration(
            1,
            ResetStrategy::Identical,
            "same failure",
        ));
        ralph.history.push(failed_iteration(
            2,
            ResetStrategy::Identical,
            "same failure",
        ));
        for attempt in 1..=MAX_STALL_ESCALATIONS {
            assert!(
                ralph.change_one_thing().is_none(),
                "第 {attempt} 次停滞就该先换一处，而不是直接问属主"
            );
        }
        let cause = ralph
            .change_one_thing()
            .expect("三档都换过仍无进展，才轮到问属主");
        assert!(
            cause.contains("same failure"),
            "问属主的那句话要带上根因，实到：{cause}"
        );
    }

    /// 判据审：终态不是「做完的样子」时，判词必须说不成立并点名哪一问。
    #[tokio::test]
    async fn a_terminal_that_is_not_a_finished_state_is_refused() {
        use cog_core::contract::task_cells::{LedgerState, TaskCells};
        let evaluator = EvaluatorActor::new(Arc::new(MockAgent::new(serde_json::json!({
            "verdicts": [{"id": "N1", "ok": false, "reason": "describes an activity, not a finished state"}]
        }))));
        let items = vec![TaskCells {
            id: "N1".into(),
            terminal: "继续改进这个模块".into(),
            now: String::new(),
            gap: String::new(),
            state: LedgerState::Open,
        }];
        let out = evaluator.review_criteria("把它做对", &items, None).await;
        assert_eq!(out.len(), 1);
        assert!(
            !out[0].ok,
            "一段「继续改进」不是做完的样子，判词必须说不成立"
        );
        assert!(
            out[0].reason.contains("activity"),
            "判词要点名是哪一问不成立，实到：{}",
            out[0].reason
        );
    }

    /// 判据审答不出某一条时，那一条按**不成立**读：判不了不是通过。
    #[tokio::test]
    async fn a_review_that_answers_nothing_is_not_a_pass() {
        use cog_core::contract::task_cells::{LedgerState, TaskCells};
        let evaluator = EvaluatorActor::new(Arc::new(MockAgent::new(
            serde_json::json!({ "verdicts": [] }),
        )));
        let items = vec![TaskCells {
            id: "N2".into(),
            terminal: "三本账都只从事件流重建，删掉表能重建".into(),
            now: String::new(),
            gap: String::new(),
            state: LedgerState::Open,
        }];
        let out = evaluator.review_criteria("统一正本", &items, None).await;
        assert_eq!(out.len(), 1);
        assert!(!out[0].ok, "没答的条目按不成立读，而不是默认通过");
    }

    /// 完成判：编辑之后对着终态再读一次树。判不说「到了」时，这一轮不能离开循环。
    #[tokio::test]
    async fn a_completion_review_that_did_not_read_done_is_not_done() {
        use cog_core::contract::task_cells::{LedgerState, TaskCells};
        let evaluator = EvaluatorActor::new(Arc::new(MockAgent::new(serde_json::json!({
            "verdicts": [{"id": "N3", "ok": false, "reason": "read crates/a/src/lib.rs; the branch is not there"}]
        }))));
        let items = vec![TaskCells {
            id: "N3".into(),
            terminal: "那个分支在 crates/a/src/lib.rs 里，且两处调用都走它".into(),
            now: "分支还没有".into(),
            gap: "缺那个分支".into(),
            state: LedgerState::Open,
        }];
        let out = evaluator
            .review_completed("把它接上", &items, None)
            .await
            .expect("有可判的条目就该有判词");
        assert_eq!(out.len(), 1);
        assert!(!out[0].ok, "判者说没到，就不能读成到了");
        assert!(out[0].reason.contains("lib.rs"));
    }

    /// 没有可判的条目时是 `None`，不是「全部到了」。
    #[tokio::test]
    async fn an_empty_plan_has_no_completion_verdict_to_read_as_done() {
        let evaluator = EvaluatorActor::new(Arc::new(MockAgent::new(
            serde_json::json!({ "verdicts": [] }),
        )));
        assert!(evaluator
            .review_completed("随便", &[], None)
            .await
            .is_none());
    }

    /// 批次在模型调用前从任务事实钉住，planner 只做一次，循环里每一轮都拿
    /// 同一批固定 cells 进生成与完成判。
    #[test]
    fn the_plan_is_made_once_before_the_loop() {
        let source = include_str!("ralph_loop.rs");
        let scoped = source
            .split("async fn run_pipeline_scoped")
            .nth(1)
            .expect("run_pipeline_scoped is in this file");
        let opened_at = scoped
            .find("open_round_for_workspace")
            .expect("批次开轮不见了");
        let in_round_at = scoped
            .find("run_pipeline_in_round(")
            .expect("固定批次的执行段不见了");
        assert!(
            opened_at < in_round_at,
            "必须先读任务事实定批并开轮，再进入任何模型调用"
        );

        let in_round = source
            .split("async fn run_pipeline_in_round")
            .nth(1)
            .expect("run_pipeline_in_round is in this file");
        let planned_at = in_round
            .find("plan_judged_downstream")
            .expect("planner 的那一次调用不见了");
        let loop_at = in_round
            .find("for iteration in 1.. {")
            .expect("无上界的循环不见了");
        assert!(
            planned_at < loop_at,
            "planner 又回到循环里了：终态会每轮被重写一次"
        );
        let before_loop = &in_round[planned_at..loop_at];
        assert!(
            before_loop.contains("review_criteria_with_surfaces"),
            "判据审要在循环之前跑：终态写得对不对先问一次，再开始生成"
        );
        assert!(
            before_loop.contains("plan_owned.items = pinned.items.clone()"),
            "planner 不能靠改写 plan.items 把批次缩成子集"
        );
        assert!(
            !in_round.contains("revised.items.retain"),
            "审不过时不能静默缩批"
        );
        let loop_body = &in_round[loop_at..];
        assert!(
            loop_body.contains("pinned.prompt_context()"),
            "固定批次必须注入每一轮的会话上下文"
        );
        assert!(
            loop_body.contains("execute_declared_batch("),
            "每轮生成与完成判都必须走固定批次入口"
        );
        assert!(
            !loop_body.contains("plan_judged_downstream"),
            "循环里不能再重跑 planner"
        );
    }

    /// 失败分析的提示词只带归档同一条界内的尾部，不带整段历史。
    ///
    /// 这条界决定了分类器的提示词会不会随一次已经注定不收敛的运行一直长；
    /// 没有它，每一次失败都要重新为「循环自己已经认定是死重」的那些迭代
    /// 付费，而且越到后面付得越多。两端都断言：只裁到空的界会用零证据
    /// 回答同一个问题。
    #[test]
    fn the_failure_prompt_carries_only_the_tail_the_archive_keeps() {
        let ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 3,
        });
        let history: Vec<RalphIteration> = (1..=10)
            .map(|i| failed_iteration(i, ResetStrategy::Identical, &format!("failure {i}")))
            .collect();

        let (shown, left_out) = ralph.failure_prompt_history(&history);

        assert_eq!(shown.len(), 3, "一个窗口，不是十轮");
        assert_eq!(shown[0].iteration, 8, "留下的是尾部");
        assert_eq!(shown[2].iteration, 10);
        assert_eq!(left_out.len(), 7);
        assert_eq!(left_out[0].iteration, 1);
    }

    /// 比窗口短的历史一条不裁：这条界是上限，不是配额。
    #[test]
    fn a_run_shorter_than_the_window_is_shown_in_full() {
        let ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 5,
        });
        let history: Vec<RalphIteration> = (1..=2)
            .map(|i| failed_iteration(i, ResetStrategy::Identical, &format!("failure {i}")))
            .collect();

        let (shown, left_out) = ralph.failure_prompt_history(&history);

        assert_eq!(shown.len(), 2);
        assert!(left_out.is_empty());
    }

    /// 裁下来的量落成读数：`dropped` 是这条界真的省掉的字节，`fed` 是真正
    /// 进了提示词的那部分。只发布 `fed` 说不出省了多少，而一个恒为 0 的
    /// `dropped` 说明这条界从没生效过——那不是坏了，是没被用到。
    #[tokio::test]
    async fn the_failure_prompt_records_what_the_bound_left_out() {
        let llm = Arc::new(MockSemanticLlm::new(
            r#"{"failure_type":"LogicError","root_cause":"x","recommended_strategy":"Modified","suggested_modifications":"y"}"#,
        ));
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 2,
        })
        .with_llm_provider(llm);
        for i in 1..=5 {
            // 反馈各不相同：逐字相同的反馈会被纯控制流提前判成不可恢复，
            // 那条路上根本不建提示词，也就没有这条读数可言。
            ralph.history.push(failed_iteration(
                i,
                ResetStrategy::Identical,
                &format!("failure {i}"),
            ));
        }
        let eval = EvaluationResult {
            verdict: Verdict::Fail,
            score: Some(0),
            feedback: "the newest failure".into(),
            criteria: vec![],
            details: None,
        };

        let before = prompt_bytes().await;
        let history = ralph.history.clone();
        let _ = ralph.analyze_failure(&eval, &history).await;
        let after = prompt_bytes().await;

        assert!(
            after.1 > before.1,
            "被裁掉的字节要记成读数：before={:?} after={:?}",
            before,
            after
        );
        assert!(after.0 > before.0, "喂进去的那段也要记");
    }

    /// 分类学的稳定半段逐字节待在请求最前面，且不许有第二个持有者。
    ///
    /// 判据是「每轮都要重发的内容必须逐字节相同地待在请求最前面」。这段文本
    /// （角色、六个分类、答案 schema）与这一次的失败无关，此前它和
    /// `Evaluation result:` / `History` 同处一条用户消息、schema 还排在两者
    /// **之后**，于是一次运行里每失败一次就重买一遍，历史越长它越靠后。
    ///
    /// 两次失败读**同一份**系统消息，才分得开「常量在最前」与「常量这次恰好
    /// 写对了」；只看一次调用的话，一条把本次失败也塞进系统消息的实现在这条
    /// 断言下同样绿。
    #[tokio::test]
    async fn the_classifier_keeps_its_stable_half_ahead_of_what_changes() {
        let double = Arc::new(MockSemanticLlm::new(
            r#"{"failure_type":"LogicError","root_cause":"x","recommended_strategy":"Modified","suggested_modifications":"y"}"#,
        ));
        let llm: Arc<dyn cog_core::LlmClient> = double.clone();
        let ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 3,
        });

        for failure in ["the first failure", "the second failure"] {
            let eval = EvaluationResult {
                verdict: Verdict::Fail,
                score: Some(0),
                feedback: failure.into(),
                criteria: vec![],
                details: None,
            };
            // 历史也各不相同：两份请求的易变半段必须真的不同，否则下面
            // 「稳定半段相同」这条比较证明不了任何事。
            let history = vec![failed_iteration(1, ResetStrategy::Identical, failure)];
            ralph
                .analyze_failure_with_llm(&eval, &history, &llm)
                .await
                .expect("mock 的答复是一个合法的分类");
        }

        let calls = double.calls();
        assert_eq!(calls.len(), 2, "两次失败要读两次");

        for (i, msgs) in calls.iter().enumerate() {
            assert_eq!(
                msgs.len(),
                2,
                "分类请求只该有系统消息与用户消息两条（第 {i} 次）"
            );
            assert_eq!(
                msgs[0].role(),
                "system",
                "稳定半段必须待在整个请求的最前面（第 {i} 次）"
            );
            assert_eq!(msgs[1].role(), "user", "易变半段在用户消息里（第 {i} 次）");
        }

        let stable = calls[0][0].content();
        assert_eq!(
            stable,
            calls[1][0].content(),
            "两次失败的系统消息不同，说明它带了本次失败，缓存不了"
        );
        for word in [
            "Contradiction",
            "SkillGap",
            "AmbiguousRequirement",
            "ResourceError",
            "LogicError",
            "Unrecoverable",
            "failure_type",
            "recommended_strategy",
        ] {
            assert!(
                stable.contains(word),
                "系统消息漏了 {word:?}，模型只能猜；系统消息是：{stable}"
            );
        }

        for (i, msgs) in calls.iter().enumerate() {
            let varying = msgs[1].content();
            for word in [
                "Contradiction",
                "SkillGap",
                "AmbiguousRequirement",
                "ResourceError",
                "LogicError",
                "Unrecoverable",
                "matching this schema",
            ] {
                assert!(
                    !varying.contains(word),
                    "稳定半段在用户消息里还有第二个持有者（{word:?}，第 {i} 次）：{varying}"
                );
            }
            assert!(
                varying.contains("Evaluation result:"),
                "用户消息要把这次的失败本身带进去（第 {i} 次）"
            );
        }

        assert!(calls[0][1].content().contains("the first failure"));
        assert!(calls[1][1].content().contains("the second failure"));
        assert_ne!(
            calls[0][1].content(),
            calls[1][1].content(),
            "两次的易变半段一样，这条测试什么也没证明"
        );
    }

    /// 失败分析提示词的两端读数（fed, dropped），取自全局观测面。
    async fn prompt_bytes() -> (f64, f64) {
        use cog_core::observability::Observable;
        let metrics = crate::observable::global_observable()
            .collect_metrics("D8")
            .await
            .unwrap();
        let cell = |part: &str| {
            metrics
                .iter()
                .find(|m| {
                    m.name == "ralph_failure_prompt_bytes_total"
                        && m.labels.get("part").map(String::as_str) == Some(part)
                })
                .map(|m| m.value)
                .unwrap_or(0.0)
        };
        (
            cell(crate::observable::RALPH_HISTORY_FED),
            cell(crate::observable::RALPH_HISTORY_DROPPED),
        )
    }

    #[test]
    fn stagnation_detected_on_identical_repeated_failures() {
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 3,
        });
        for i in 1..=3 {
            ralph.history.push(failed_iteration(
                i,
                ResetStrategy::Identical,
                "Evaluator rejected: missing tests",
            ));
        }
        assert!(ralph.is_stagnated());
    }

    #[test]
    fn stagnation_ignores_whitespace_and_case_drift() {
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 2,
        });
        ralph.history.push(failed_iteration(
            1,
            ResetStrategy::Identical,
            "Missing  Tests",
        ));
        ralph.history.push(failed_iteration(
            2,
            ResetStrategy::Identical,
            "missing tests",
        ));
        assert!(ralph.is_stagnated());
    }

    #[test]
    fn no_stagnation_when_feedback_varies() {
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 2,
        });
        ralph.history.push(failed_iteration(
            1,
            ResetStrategy::Identical,
            "missing tests",
        ));
        ralph.history.push(failed_iteration(
            2,
            ResetStrategy::Identical,
            "wrong return type",
        ));
        assert!(!ralph.is_stagnated());
    }

    /// 缺口集合相同、行的顺序不同：仍是同一处，判停滞。
    #[test]
    fn stagnation_reads_the_gap_set_not_the_line_order() {
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 2,
        });
        ralph.history.push(failed_iteration(
            1,
            ResetStrategy::Identical,
            "N1: 缺 A\nN2: 缺 B",
        ));
        ralph.history.push(failed_iteration(
            2,
            ResetStrategy::Identical,
            "N2: 缺 B\nN1: 缺 A",
        ));
        assert!(ralph.is_stagnated());
    }

    /// 缺口少了一条：这一轮买到了进展，不算停滞。
    #[test]
    fn losing_a_gap_is_progress() {
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 2,
        });
        ralph.history.push(failed_iteration(
            1,
            ResetStrategy::Identical,
            "N1: 缺 A\nN2: 缺 B",
        ));
        ralph
            .history
            .push(failed_iteration(2, ResetStrategy::Identical, "N2: 缺 B"));
        assert!(!ralph.is_stagnated());
    }

    #[test]
    fn no_stagnation_when_strategy_changes() {
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 2,
        });
        ralph.history.push(failed_iteration(
            1,
            ResetStrategy::Identical,
            "missing tests",
        ));
        ralph.history.push(failed_iteration(
            2,
            ResetStrategy::Modified,
            "missing tests",
        ));
        assert!(!ralph.is_stagnated());
    }

    #[test]
    fn stagnation_window_zero_disables_detection() {
        // 0 = 窗口还没量到：**按窗口**的停滞判断不成立（反馈每轮不同，没有趋势
        // 可看）。逐字重放是另一件事，见下一条。
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 0,
        });
        for i in 1..=5 {
            ralph.history.push(failed_iteration(
                i,
                ResetStrategy::Identical,
                &format!("same failure, reworded for round {i}"),
            ));
        }
        assert!(!ralph.is_stagnated());
    }

    /// 没有窗口读数时，逐字重放仍是观测得到的出口：同一个失败原样回来两轮，
    /// 下一轮不可能写出不同的答案。没有这一条，量不到窗口的一跑就没有任何停止
    /// 方式（2026-11-28 实测：测试进程涨到 53.9 GB）。
    #[test]
    fn a_verbatim_replay_stops_a_run_with_no_measured_window() {
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 0,
        });
        for i in 1..=2 {
            ralph
                .history
                .push(failed_iteration(i, ResetStrategy::Identical, "same"));
        }
        assert!(ralph.is_stagnated());
    }

    #[test]
    fn stagnation_needs_full_window() {
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 5,
        });
        for i in 1..=4 {
            ralph
                .history
                .push(failed_iteration(i, ResetStrategy::Identical, "same"));
        }
        assert!(!ralph.is_stagnated());
    }

    fn failed_iteration_with_readings(
        iteration: u32,
        feedback: &str,
        progress: ProgressSignals,
    ) -> RalphIteration {
        RalphIteration {
            iteration,
            reset_strategy: ResetStrategy::Identical,
            pge_passed: false,
            feedback: feedback.to_string(),
            snapshot: serde_json::json!({}),
            progress: Some(progress),
            run_id: None,
            finished_at: None,
        }
    }

    /// 读数只有评估器给出的分数与标准项，产物大小不在其中——这正是本次要
    /// 消灭的代理量：把产物堆大并不能换来窗口内的"买到进展"。
    fn readings(score: u32) -> ProgressSignals {
        ProgressSignals {
            score: Some(score),
            criteria: Vec::new(),
        }
    }

    /// 换着说法重复同一个失败同样算停滞：逐字判据抓不到改写，但这一窗在分数
    /// 和产物上都没有抬升，继续迭代只是原地烧钱。
    #[test]
    fn stagnation_detected_when_window_buys_no_hard_progress() {
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 3,
        });
        for (i, feedback) in [
            "第 16 种失败模式",
            "第 17 次仍是诚实的空操作",
            "换个说法：依然没有任何产出",
        ]
        .iter()
        .enumerate()
        {
            ralph.history.push(failed_iteration_with_readings(
                i as u32 + 1,
                feedback,
                readings(30),
            ));
        }
        assert!(ralph.is_stagnated());
    }

    /// 只有一个读数无从比较：本次改动前归档的记录没有读数，重驱的第一轮会
    /// 让窗口里只出现一个读数。空真会把"没观测过"判成"没进展"，第一轮就
    /// 掐掉整个目标。
    #[test]
    fn single_reading_is_not_evidence_of_no_progress() {
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 3,
        });
        ralph.history.push(failed_iteration(
            1,
            ResetStrategy::Identical,
            "stale entry without readings",
        ));
        ralph.history.push(failed_iteration(
            2,
            ResetStrategy::Identical,
            "another stale entry",
        ));
        ralph.history.push(failed_iteration_with_readings(
            3,
            "first observed",
            readings(30),
        ));
        assert!(!ralph.is_stagnated());
    }

    /// 既无分又无标准项不是"不可判定"：读数全零就是确定的"这一轮什么都没
    /// 买到"，同样要判停滞。若把它当作未观测而跳过，这类链条（不产出也不被
    /// 评分）会绕过停滞判据、每轮烧满预算——正是本次修复要消灭的形态。
    #[test]
    fn zero_readings_are_no_progress_not_undecidable() {
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 2,
        });
        for i in 1..=2 {
            ralph.history.push(failed_iteration_with_readings(
                i,
                "nothing produced, nothing scored",
                ProgressSignals {
                    score: Some(0),
                    criteria: Vec::new(),
                },
            ));
        }
        assert!(ralph.is_stagnated());
    }

    /// 窗口里评估分数真的抬过就不算停滞：读数语义化不等于把判据变严，
    /// 只是把"进展"的锚点从代理量换成评估器自己的判断。
    #[test]
    fn a_higher_evaluation_score_in_the_window_is_progress() {
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 3,
        });
        for (i, (score, feedback)) in [
            (10u32, "missing tests"),
            (10, "return type wrong"),
            (85, "one case still red"),
        ]
        .iter()
        .enumerate()
        {
            ralph.history.push(failed_iteration_with_readings(
                i as u32 + 1,
                feedback,
                readings(*score),
            ));
        }
        assert!(!ralph.is_stagnated());
    }

    /// A debate that ended without anyone judging anything, carrying the cause
    /// the round itself composed.

    #[tokio::test]
    async fn unrecoverable_stop_is_counted_on_the_metric_plane() {
        use cog_core::contract::outcome::TERMINAL_ENV_FAILURE_PREFIX;
        use cog_core::Observable;

        let ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 2,
        });
        let verdict = ralph.unrecoverable_verdict(format!(
            "{TERMINAL_ENV_FAILURE_PREFIX}: upstream unavailable"
        ));
        match verdict {
            RalphVerdict::Unrecoverable { reason, .. } => {
                assert!(reason.starts_with(TERMINAL_ENV_FAILURE_PREFIX));
            }
            other => panic!("expected Unrecoverable, got {other:?}"),
        }
        let metrics = crate::observable::global_observable()
            .collect_metrics("D8")
            .await
            .unwrap();
        assert!(
            metrics.iter().any(|m| m.name == "ralph_terminations_total"
                && m.labels.get("reason").map(String::as_str) == Some("terminal_env_failure")),
            "terminal env failures must be visible as ralph_terminations_total{{reason=...}}"
        );
    }

    /// 停滞换档进读数：第一档是 identical、第二档是 modified。只看终止原因
    /// 看不出「同一档被换过两次」这件事。
    #[tokio::test]
    async fn each_stalled_round_is_counted_under_the_tier_it_changed() {
        use cog_core::Observable;

        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 2,
        });
        assert!(ralph.change_one_thing().is_none());
        assert!(ralph.change_one_thing().is_none());

        let metrics = crate::observable::global_observable()
            .collect_metrics("D8")
            .await
            .unwrap();
        let tiers: Vec<&str> = metrics
            .iter()
            .filter(|m| m.name == "ralph_stall_escalations_total")
            .filter_map(|m| m.labels.get("tier").map(String::as_str))
            .collect();
        assert!(tiers.contains(&"identical"), "第一档没有进读数：{tiers:?}");
        assert!(tiers.contains(&"modified"), "第二档没有进读数：{tiers:?}");
    }

    /// 有真进展就不判停滞——哪怕措辞一轮比一轮难听。
    #[test]
    fn no_stagnation_when_hard_progress_appears() {
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 3,
        });
        ralph.history.push(failed_iteration_with_readings(
            1,
            "missing tests",
            readings(30),
        ));
        ralph.history.push(failed_iteration_with_readings(
            2,
            "return type wrong",
            readings(30),
        ));
        ralph.history.push(failed_iteration_with_readings(
            3,
            "one test still red",
            readings(60),
        ));
        assert!(!ralph.is_stagnated());
    }

    // -----------------------------------------------------------------
    // Mock LLM provider for semantic failure analysis tests
    // -----------------------------------------------------------------
    struct MockSemanticLlm {
        response_json: String,
        /// Every message list this double was asked to answer, so a test can read
        /// what the classifier actually sent instead of what it was meant to send.
        seen: std::sync::Mutex<Vec<Vec<cog_core::Message>>>,
        /// 每次调用请求上的 `(actor, task)` 两格头，按发出的顺序记。
        seen_headers: std::sync::Mutex<Vec<(Option<String>, Option<String>)>>,
    }

    impl MockSemanticLlm {
        fn new(response_json: impl Into<String>) -> Self {
            Self {
                response_json: response_json.into(),
                seen: std::sync::Mutex::new(Vec::new()),
                seen_headers: std::sync::Mutex::new(Vec::new()),
            }
        }

        fn calls(&self) -> Vec<Vec<cog_core::Message>> {
            self.seen.lock().unwrap_or_else(|e| e.into_inner()).clone()
        }

        fn headers(&self) -> Vec<(Option<String>, Option<String>)> {
            self.seen_headers
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        }
    }

    #[async_trait::async_trait]
    impl cog_core::LlmClient for MockSemanticLlm {
        async fn chat_stream(
            &self,
            _messages: &[cog_core::Message],
            _options: &cog_core::ChatOptions,
        ) -> cog_core::SFResult<cog_core::AssistantMessageEventStream> {
            let (stream, mut producer) = cog_core::EventStream::with_capacity(4);
            let response = cog_core::ChatResponse {
                content: vec![cog_core::ContentBlock::Text {
                    text: self.response_json.clone(),
                    text_signature: None,
                }],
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
            producer.end(response);
            Ok(stream)
        }

        async fn complete_stream(
            &self,
            _prompt: &str,
            _options: &cog_core::CompleteOptions,
        ) -> cog_core::SFResult<cog_core::AssistantMessageEventStream> {
            unimplemented!()
        }

        async fn chat(
            &self,
            messages: &[cog_core::Message],
            options: &cog_core::ChatOptions,
        ) -> cog_core::SFResult<cog_core::ChatResponse> {
            self.seen
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(messages.to_vec());
            self.seen_headers
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((
                    options.headers.get(cog_core::LLM_ACTOR_HEADER).cloned(),
                    options.headers.get(cog_core::LLM_TASK_HEADER).cloned(),
                ));
            Ok(cog_core::ChatResponse {
                content: vec![cog_core::ContentBlock::Text {
                    text: self.response_json.clone(),
                    text_signature: None,
                }],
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

        async fn health_check(&self) -> bool {
            true
        }
    }

    fn make_ralph_with_mock(response_json: &str) -> RalphLoop {
        let llm = Arc::new(MockSemanticLlm::new(response_json));
        RalphLoop::new().with_llm_provider(llm)
    }

    /// 分类器的花销记在这条循环替它干活的那件活名下。
    ///
    /// 账本按两格取行：`actor` 答「哪个角色在花」，`task_id` 答「哪件活花的」。
    /// 只贴角色时，这一族 2026-11-02 实测 6 次成功调用在按任务读成本的那一面
    /// 全是空 id——一件活的成本里就少了它自己失败诊断的那一问。没有任务可报
    /// 的那几次不编一个 id：编出来的会读成一件真花过钱的任务。
    #[tokio::test]
    async fn the_failure_classifier_is_charged_to_the_task_it_works_on() {
        let verdict = r#"{"failure_type":"LogicError","root_cause":"bug","recommended_strategy":"Modified","suggested_modifications":"fix"}"#;
        let eval = EvaluationResult {
            verdict: Verdict::Fail,
            score: Some(0),
            feedback: "the tests did not run".into(),
            criteria: vec![],
            details: None,
        };

        let llm = Arc::new(MockSemanticLlm::new(verdict));
        let _ = RalphLoop::new()
            .with_llm_provider(llm.clone())
            .with_task("change-ledger-abc")
            .analyze_failure(&eval, &[])
            .await;

        let headers = llm.headers();
        assert!(!headers.is_empty(), "the classifier was asked");
        for (actor, task) in headers {
            assert_eq!(actor.as_deref(), Some("ralph"));
            assert_eq!(
                task.as_deref(),
                Some("change-ledger-abc"),
                "this classification's cost would not be part of its task's cost"
            );
        }

        let bare = Arc::new(MockSemanticLlm::new(verdict));
        let _ = RalphLoop::new()
            .with_llm_provider(bare.clone())
            .analyze_failure(&eval, &[])
            .await;
        for (_, task) in bare.headers() {
            assert_eq!(task, None, "a loop with no task invented a task id");
        }
    }

    #[tokio::test]
    async fn ralph_semantic_contradiction_maps_to_modified() {
        let ralph = make_ralph_with_mock(
            r#"{"failure_type":"Contradiction","root_cause":"plan vs output mismatch","recommended_strategy":"Modified","suggested_modifications":"align plan"}"#,
        );
        let eval = EvaluationResult {
            verdict: Verdict::Fail,
            score: Some(0),
            feedback: "Contradiction detected".into(),
            criteria: vec![],
            details: None,
        };
        let analysis = ralph.analyze_failure(&eval, &[]).await;
        assert!(
            matches!(
                analysis,
                FailureAnalysis::Recoverable(ResetStrategy::Modified)
            ),
            "Contradiction should map to Modified, got {:?}",
            analysis
        );
    }

    #[tokio::test]
    async fn ralph_semantic_skill_gap_maps_to_escalated() {
        let ralph = make_ralph_with_mock(
            r#"{"failure_type":"SkillGap","root_cause":"missing tool","recommended_strategy":"Escalated","suggested_modifications":"swap agent"}"#,
        );
        let eval = EvaluationResult {
            verdict: Verdict::Fail,
            score: Some(0),
            feedback: "Missing skill".into(),
            criteria: vec![],
            details: None,
        };
        let analysis = ralph.analyze_failure(&eval, &[]).await;
        assert!(
            matches!(
                analysis,
                FailureAnalysis::Recoverable(ResetStrategy::Escalated)
            ),
            "SkillGap should map to Escalated, got {:?}",
            analysis
        );
    }

    #[tokio::test]
    async fn ralph_semantic_resource_error_maps_to_identical() {
        let ralph = make_ralph_with_mock(
            r#"{"failure_type":"ResourceError","root_cause":"rate limit","recommended_strategy":"Identical","suggested_modifications":"retry"}"#,
        );
        let eval = EvaluationResult {
            verdict: Verdict::Fail,
            score: Some(0),
            feedback: "API rate limited".into(),
            criteria: vec![],
            details: None,
        };
        let analysis = ralph.analyze_failure(&eval, &[]).await;
        assert!(
            matches!(
                analysis,
                FailureAnalysis::Recoverable(ResetStrategy::Identical)
            ),
            "ResourceError should map to Identical, got {:?}",
            analysis
        );
    }

    #[tokio::test]
    async fn ralph_semantic_unrecoverable_maps_to_unrecoverable() {
        let ralph = make_ralph_with_mock(
            r#"{"failure_type":"Unrecoverable","root_cause":"impossible task","recommended_strategy":"Unrecoverable","suggested_modifications":"human review"}"#,
        );
        let eval = EvaluationResult {
            verdict: Verdict::Fail,
            score: Some(0),
            feedback: "Task impossible".into(),
            criteria: vec![],
            details: None,
        };
        let analysis = ralph.analyze_failure(&eval, &[]).await;
        assert!(
            matches!(analysis, FailureAnalysis::Unrecoverable(_)),
            "Unrecoverable should map to Unrecoverable, got {:?}",
            analysis
        );
    }

    #[tokio::test]
    async fn ralph_semantic_unknown_strategy_falls_back_to_identical() {
        let ralph = make_ralph_with_mock(
            r#"{"failure_type":"LogicError","root_cause":"bug","recommended_strategy":"UnknownStrategy","suggested_modifications":"fix"}"#,
        );
        let eval = EvaluationResult {
            verdict: Verdict::Fail,
            score: Some(0),
            feedback: "Logic bug".into(),
            criteria: vec![],
            details: None,
        };
        let analysis = ralph.analyze_failure(&eval, &[]).await;
        assert!(
            matches!(
                analysis,
                FailureAnalysis::Recoverable(ResetStrategy::Identical)
            ),
            "Unknown strategy should fallback to Identical, got {:?}",
            analysis
        );
    }

    /// A failure whose text already declares its class is answered from that
    /// text, and the classifier is never asked.
    ///
    /// The call-count assertion is the point: the classifier is the retry
    /// path's only paid call, and the reason strings below are shapes the wire
    /// actually produces — an error type wrapping the marker, and a defect
    /// prepended ahead of the original feedback. Read as "nothing declared",
    /// each of them costs a classification call plus the extra iteration the
    /// answer buys, for a run that had already been told retrying cannot help.
    #[tokio::test]
    async fn a_declared_class_is_answered_without_asking_the_classifier() {
        use cog_core::contract::outcome::DEGENERATE_LOOP_PREFIX;
        use cog_core::Observable;

        let llm = Arc::new(MockSemanticLlm::new(
            r#"{"failure_type":"LogicError","root_cause":"bug","recommended_strategy":"Modified","suggested_modifications":"fix"}"#,
        ));
        let ralph = RalphLoop::new().with_llm_provider(llm.clone());

        for feedback in [
            format!(
                "Agent execution error: {DEGENERATE_LOOP_PREFIX}: 3 iterations bought no progress"
            ),
            format!("missing deliverable; original feedback: {DEGENERATE_LOOP_PREFIX}: flat"),
        ] {
            let eval = EvaluationResult {
                verdict: Verdict::Fail,
                score: Some(0),
                feedback: feedback.clone(),
                criteria: vec![],
                details: None,
            };
            let analysis = ralph.analyze_failure(&eval, &[]).await;
            assert!(
                matches!(analysis, FailureAnalysis::Unrecoverable(_)),
                "a declared class is terminal however the text was wrapped: {feedback:?} → {analysis:?}"
            );
        }
        assert!(
            llm.calls().is_empty(),
            "a declared class must not cost a classification call, got {} call(s)",
            llm.calls().len()
        );

        let metrics = crate::observable::global_observable()
            .collect_metrics("D8")
            .await
            .unwrap();
        assert!(
            metrics.iter().any(|m| m.name == "ralph_failure_route_total"
                && m.labels.get(crate::LABEL_ROUTE).map(String::as_str) == Some("degenerate_loop")
                && m.value > 0.0),
            "the route must be readable as ralph_failure_route_total{{route=\"degenerate_loop\"}}"
        );
    }

    /// The same door for the other declared class: a terminal environment or
    /// protocol failure is terminal because the text says so, not because a
    /// model agreed.
    #[tokio::test]
    async fn a_terminal_marker_is_answered_without_asking_the_classifier() {
        use cog_core::contract::outcome::TERMINAL_ENV_FAILURE_PREFIX;

        let llm = Arc::new(MockSemanticLlm::new(
            r#"{"failure_type":"ResourceError","root_cause":"rate limit","recommended_strategy":"Identical","suggested_modifications":"retry"}"#,
        ));
        let ralph = RalphLoop::new().with_llm_provider(llm.clone());

        let eval = EvaluationResult {
            verdict: Verdict::Fail,
            score: Some(0),
            feedback: format!("Agent execution error: {TERMINAL_ENV_FAILURE_PREFIX}: upstream 503"),
            criteria: vec![],
            details: None,
        };
        let analysis = ralph.analyze_failure(&eval, &[]).await;
        assert!(
            matches!(analysis, FailureAnalysis::Unrecoverable(_)),
            "terminal env failures are terminal without a classifier: {analysis:?}"
        );
        assert!(
            llm.calls().is_empty(),
            "a terminal marker must not cost a classification call, got {} call(s)",
            llm.calls().len()
        );
    }

    /// A failure that declares nothing still goes to the classifier and still
    /// gets its answer, so the guard above cannot quietly become a run that
    /// never classifies anything.
    #[tokio::test]
    async fn an_undeclared_failure_still_reaches_the_classifier() {
        let llm = Arc::new(MockSemanticLlm::new(
            r#"{"failure_type":"Contradiction","root_cause":"plan vs output mismatch","recommended_strategy":"Modified","suggested_modifications":"align plan"}"#,
        ));
        let ralph = RalphLoop::new().with_llm_provider(llm.clone());

        let eval = EvaluationResult {
            verdict: Verdict::Fail,
            score: Some(0),
            feedback: "the plan contradicts the deliverable".into(),
            criteria: vec![],
            details: None,
        };
        let analysis = ralph.analyze_failure(&eval, &[]).await;
        assert!(
            matches!(
                analysis,
                FailureAnalysis::Recoverable(ResetStrategy::Modified)
            ),
            "an undeclared failure must still get the classified answer: {analysis:?}"
        );
        assert_eq!(
            llm.calls().len(),
            1,
            "the undeclared route must still be paid for exactly once"
        );
    }

    type CompletionWrite = (String, String, String, bool, serde_json::Value, String);

    /// In-memory board + append-only event store for history persistence tests.
    struct BoardMockBackend {
        fields: std::sync::Mutex<std::collections::HashMap<(String, String), String>>,
        events: std::sync::Mutex<std::collections::HashMap<String, Vec<cog_core::Event>>>,
        /// When set, every append fails, so a test can hold the loop to its
        /// promise that a dead cold archive never fails the run.
        reject_appends: bool,
        /// The task rows this backend serves for batch and completion tests.
        tasks: std::sync::Mutex<std::collections::HashMap<String, cog_core::Task>>,
        /// Completion writes observed through the single-writer door.
        completions: std::sync::Mutex<Vec<CompletionWrite>>,
    }

    impl BoardMockBackend {
        fn new() -> Self {
            Self {
                fields: std::sync::Mutex::new(std::collections::HashMap::new()),
                events: std::sync::Mutex::new(std::collections::HashMap::new()),
                reject_appends: false,
                tasks: std::sync::Mutex::new(std::collections::HashMap::new()),
                completions: std::sync::Mutex::new(Vec::new()),
            }
        }

        fn put_task(&self, task: cog_core::Task) {
            self.tasks.lock().unwrap().insert(task.id.clone(), task);
        }

        fn task(&self, id: &str) -> Option<cog_core::Task> {
            self.tasks.lock().unwrap().get(id).cloned()
        }

        fn rejecting_appends() -> Self {
            Self {
                reject_appends: true,
                ..Self::new()
            }
        }
    }

    #[async_trait::async_trait]
    impl cog_core::StateBackend for BoardMockBackend {
        async fn get_agent_state(
            &self,
            _agent_id: &str,
        ) -> cog_core::SFResult<Option<cog_core::AgentState>> {
            Ok(None)
        }

        async fn set_agent_state(
            &self,
            _agent_id: &str,
            _state: &cog_core::AgentState,
        ) -> cog_core::SFResult<()> {
            Ok(())
        }

        async fn cas_agent_state(
            &self,
            _agent_id: &str,
            _expected: &cog_core::AgentState,
            _new: &cog_core::AgentState,
        ) -> cog_core::SFResult<bool> {
            Ok(false)
        }

        async fn get_checkpoint(
            &self,
            _task_id: &str,
        ) -> cog_core::SFResult<Option<cog_core::TaskCheckpoint>> {
            Ok(None)
        }

        async fn save_checkpoint(
            &self,
            _checkpoint: &cog_core::TaskCheckpoint,
        ) -> cog_core::SFResult<()> {
            Ok(())
        }

        async fn append_event(
            &self,
            task_id: &str,
            event: &cog_core::Event,
        ) -> cog_core::SFResult<u64> {
            if self.reject_appends {
                return Err(cog_core::SFError::Agent("event store unavailable".into()));
            }
            let mut events = self.events.lock().unwrap();
            let list = events.entry(task_id.to_string()).or_default();
            list.push(event.clone());
            Ok(list.len() as u64)
        }

        async fn get_events(
            &self,
            task_id: &str,
            offset: u64,
            limit: usize,
        ) -> cog_core::SFResult<Vec<cog_core::Event>> {
            let events = self.events.lock().unwrap();
            let Some(list) = events.get(task_id) else {
                return Ok(Vec::new());
            };
            let start = (offset as usize).min(list.len());
            let end = (start + limit).min(list.len());
            Ok(list[start..end].to_vec())
        }

        async fn get_board(
            &self,
            task_id: &str,
        ) -> cog_core::SFResult<Option<cog_core::ContextBoard>> {
            let fields = self.fields.lock().unwrap();
            let mut board = cog_core::ContextBoard {
                task_id: task_id.to_string(),
                ..Default::default()
            };
            for ((tid, field), value) in fields.iter() {
                if tid == task_id {
                    board.fields.insert(field.clone(), value.clone());
                }
            }
            if board.fields.is_empty() {
                Ok(None)
            } else {
                Ok(Some(board))
            }
        }

        async fn set_board_field(
            &self,
            task_id: &str,
            field: &str,
            value: &str,
        ) -> cog_core::SFResult<()> {
            self.fields
                .lock()
                .unwrap()
                .insert((task_id.to_string(), field.to_string()), value.to_string());
            Ok(())
        }

        async fn dag_get_task(
            &self,
            _workspace_id: &str,
            task_id: &str,
        ) -> cog_core::SFResult<Option<cog_core::Task>> {
            Ok(self.tasks.lock().unwrap().get(task_id).cloned())
        }

        async fn dag_set_task(
            &self,
            _workspace_id: &str,
            task_id: &str,
            task: &cog_core::Task,
        ) -> cog_core::SFResult<()> {
            self.tasks
                .lock()
                .unwrap()
                .insert(task_id.to_string(), task.clone());
            Ok(())
        }

        async fn dag_get_all_tasks(
            &self,
            _workspace_id: &str,
        ) -> cog_core::SFResult<Vec<cog_core::Task>> {
            let mut tasks: Vec<_> = self.tasks.lock().unwrap().values().cloned().collect();
            tasks.sort_by(|a, b| a.id.cmp(&b.id));
            Ok(tasks)
        }

        async fn record_edit_completion(
            &self,
            _workspace_id: &str,
            task_id: &str,
            now: &str,
            gap: &str,
            ok: bool,
            verdict: &serde_json::Value,
            actor: &str,
        ) -> cog_core::SFResult<()> {
            self.completions.lock().unwrap().push((
                task_id.to_string(),
                now.to_string(),
                gap.to_string(),
                ok,
                verdict.clone(),
                actor.to_string(),
            ));
            Ok(())
        }

        async fn delete_checkpoint(&self, _task_id: &str) -> cog_core::SFResult<()> {
            Ok(())
        }

        async fn delete_board(&self, task_id: &str) -> cog_core::SFResult<()> {
            self.fields
                .lock()
                .unwrap()
                .retain(|(tid, _), _| tid != task_id);
            Ok(())
        }

        async fn remove_board_field(&self, task_id: &str, field: &str) -> cog_core::SFResult<()> {
            self.fields
                .lock()
                .unwrap()
                .remove(&(task_id.to_string(), field.to_string()));
            Ok(())
        }
    }

    /// Round facts in memory: one open round at a time, the same invariant the
    /// Postgres store enforces in a transaction.
    #[derive(Default)]
    struct RecordingRoundEvents {
        current: std::sync::Mutex<Option<cog_core::RoundOpened>>,
        opened: std::sync::Mutex<Vec<cog_core::RoundOpened>>,
        closed: std::sync::Mutex<Vec<String>>,
    }

    impl RecordingRoundEvents {
        fn new() -> Self {
            Self::default()
        }

        fn opened(&self) -> Vec<cog_core::RoundOpened> {
            self.opened.lock().unwrap().clone()
        }

        fn closed(&self) -> Vec<String> {
            self.closed.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl cog_core::RoundEvents for RecordingRoundEvents {
        fn writer(&self) -> &str {
            "test-rounds"
        }

        async fn open(&self, round: &cog_core::RoundOpened) -> cog_core::SFResult<()> {
            let mut current = self.current.lock().unwrap();
            if let Some(open) = current.as_ref() {
                if open.round != round.round {
                    return Err(cog_core::SFError::Environment {
                        cause: cog_core::contract::outcome::FailureCause::RoundBusy,
                        reason: format!(
                            "round {} is still open; close it before opening {}",
                            open.round, round.round
                        ),
                    });
                }
                return Ok(());
            }
            *current = Some(round.clone());
            self.opened.lock().unwrap().push(round.clone());
            Ok(())
        }

        async fn current(&self) -> cog_core::SFResult<Option<cog_core::RoundOpened>> {
            Ok(self.current.lock().unwrap().clone())
        }

        async fn close(&self, round: &str, _actor: &str) -> cog_core::SFResult<()> {
            let mut current = self.current.lock().unwrap();
            match current.as_ref() {
                Some(open) if open.round != round => Err(cog_core::SFError::Validation(format!(
                    "cannot close round {round}: round {} is the one still open",
                    open.round
                ))),
                Some(_) => {
                    *current = None;
                    self.closed.lock().unwrap().push(round.to_string());
                    Ok(())
                }
                None => Ok(()),
            }
        }
    }

    fn runnable_task(id: &str) -> cog_core::Task {
        let mut task = cog_core::Task::new(
            id,
            cog_core::TaskType::Custom("ralph_pipeline_goal".into()),
            serde_json::json!({
                "goal": "finish the work",
                "touches": ["crates/x/src/lib.rs"]
            }),
        );
        task.terminal = "the answer states the exact version number".into();
        task.now = "no answer yet".into();
        task.gap = "the version number is not stated".into();
        task
    }

    fn runnable_backend() -> Arc<BoardMockBackend> {
        let backend = Arc::new(BoardMockBackend::new());
        backend.put_task(runnable_task("t1"));
        backend
    }

    #[test]
    fn an_environment_failure_is_not_recorded_as_a_work_completion_verdict() {
        let mut result = PgePipelineResult {
            attempts: 1,
            passed: false,
            final_plan: PlannerOutput {
                summary: String::new(),
                plan: serde_json::json!({}),
                sub_tasks: Vec::new(),
                acceptance_criteria: Vec::new(),
                targets: Vec::new(),
                items: Vec::new(),
                definition: None,
                design_doc_draft: None,
            },
            final_generation: crate::squad::pge::types::GeneratorOutput::none(),
            final_evaluation: EvaluationResult {
                verdict: Verdict::Fail,
                feedback: "upstream unavailable".into(),
                score: Some(0),
                criteria: Vec::new(),
                details: None,
            },
            history: Vec::new(),
            terminal_reason: None,
        };
        assert!(completion_review_is_a_work_verdict(&result));
        result.terminal_reason = Some("upstream_unavailable: HTTP 503".into());
        assert!(!completion_review_is_a_work_verdict(&result));
    }

    #[test]
    fn a_completion_projects_the_task_identity_into_the_change_ledger() {
        use cog_core::contract::change_ledger::ChangeState;
        let done = task_change_measurement("task-7", "", true);
        assert_eq!(done.identity.kind, "task");
        assert_eq!(done.identity.scope, "task-7");
        assert_eq!(done.identity.literal, "");
        assert_eq!(done.identity.task_id.as_deref(), Some("task-7"));
        assert_eq!(done.state, ChangeState::Landed);
        assert_eq!(done.observation, None);

        let failed = task_change_measurement("task-7", "the change is missing", false);
        assert_eq!(failed.state, ChangeState::Pending);
        assert_eq!(failed.observation.as_deref(), Some("the change is missing"));
    }

    #[tokio::test]
    async fn criterion_review_refusals_mark_tasks_and_clear_when_a_later_review_passes() {
        use crate::squad::pge::types::CriterionVerdict;
        let backend = Arc::new(BoardMockBackend::new());
        let task = Task::new(
            "item-1",
            TaskType::Custom("ralph_pipeline_goal".into()),
            serde_json::json!({"goal": "finish the work"}),
        );
        backend.put_task(task);
        let loop_ = RalphLoop::new()
            .with_workspace_id("ws")
            .with_history_store("root".into(), backend.clone());
        let refused = |ok: bool| CriterionVerdict {
            id: "item-1".into(),
            ok,
            reason: if ok {
                String::new()
            } else {
                "the terminal names an activity, not a finished state".into()
            },
            design_docs_read: Vec::new(),
        };

        loop_
            .sync_criterion_review_refusals(&[refused(false)])
            .await;
        {
            let task = backend.task("item-1").unwrap();
            assert_eq!(
                task.input["criterion_review_refused"]["reason"],
                "the terminal names an activity, not a finished state"
            );
            assert!(task.is_blocked_out_of_batch());
        }

        loop_.sync_criterion_review_refusals(&[refused(true)]).await;
        {
            let task = backend.task("item-1").unwrap();
            assert!(
                !task.is_blocked_out_of_batch(),
                "a later passing review must release the task from the batch block"
            );
        }

        let unjudged = CriterionVerdict {
            id: "item-1".into(),
            ok: false,
            reason: format!(
                "{} process_shutting_down",
                cog_core::contract::outcome::CRITERION_REVIEW_UNJUDGED_PREFIX
            ),
            design_docs_read: Vec::new(),
        };
        loop_.sync_criterion_review_refusals(&[unjudged]).await;
        let task = backend.task("item-1").unwrap();
        assert!(
            !task.is_blocked_out_of_batch(),
            "a review that could not reach a model must not park the task out of every batch"
        );
    }

    #[test]
    fn an_unjudged_review_is_not_a_criterion_refusal() {
        let unjudged = CriterionVerdict {
            id: "item-1".into(),
            ok: false,
            reason: format!(
                "{} upstream unavailable",
                cog_core::contract::outcome::CRITERION_REVIEW_UNJUDGED_PREFIX
            ),
            design_docs_read: Vec::new(),
        };
        let refused = CriterionVerdict {
            id: "item-2".into(),
            ok: false,
            reason: "the terminal names an activity".into(),
            design_docs_read: Vec::new(),
        };
        let passed = CriterionVerdict {
            id: "item-3".into(),
            ok: true,
            reason: String::new(),
            design_docs_read: Vec::new(),
        };
        let verdicts = [unjudged, refused, passed];
        let refusals = refused_criteria(&verdicts);
        assert_eq!(refusals.len(), 1);
        assert_eq!(refusals[0].id, "item-2");
    }

    #[tokio::test]
    async fn a_task_without_a_terminal_cell_is_not_rewritten_by_completion_review() {
        let backend = Arc::new(BoardMockBackend::new());
        let task = Task::new(
            "plain-task",
            TaskType::Custom("ralph_pipeline_goal".into()),
            serde_json::json!({"goal": "answer a question"}),
        );
        backend.put_task(task);
        let loop_ = RalphLoop::new()
            .with_task("plain-task")
            .with_history_store("plain-task".into(), backend.clone());
        let result = PgePipelineResult {
            attempts: 1,
            passed: false,
            final_plan: PlannerOutput {
                summary: "plan".into(),
                plan: serde_json::json!({}),
                sub_tasks: Vec::new(),
                acceptance_criteria: Vec::new(),
                targets: Vec::new(),
                items: Vec::new(),
                definition: None,
                design_doc_draft: None,
            },
            final_generation: crate::squad::pge::types::GeneratorOutput::none(),
            final_evaluation: EvaluationResult {
                verdict: Verdict::Fail,
                feedback: "not done".into(),
                score: Some(0),
                criteria: Vec::new(),
                details: None,
            },
            history: Vec::new(),
            terminal_reason: None,
        };
        loop_.record_completion_review(&result, false).await;
        assert!(backend.completions.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_completion_review_writes_the_task_through_the_single_writer() {
        let backend = Arc::new(BoardMockBackend::new());
        let mut task = Task::new(
            "task-completion",
            TaskType::Custom("ralph_pipeline_goal".into()),
            serde_json::json!({"goal": "finish the work"}),
        );
        task.terminal = "the world holds the change".into();
        task.now = "the world does not hold it yet".into();
        task.gap = "the change is missing".into();
        backend.put_task(task);
        let loop_ = RalphLoop::new()
            .with_task("task-completion")
            .with_history_store("task-completion".into(), backend.clone());
        let result = PgePipelineResult {
            attempts: 1,
            passed: true,
            final_plan: PlannerOutput {
                summary: "plan".into(),
                plan: serde_json::json!({}),
                sub_tasks: Vec::new(),
                acceptance_criteria: Vec::new(),
                targets: Vec::new(),
                items: Vec::new(),
                definition: None,
                design_doc_draft: None,
            },
            final_generation: crate::squad::pge::types::GeneratorOutput {
                content: serde_json::json!("done"),
                artifacts: Vec::new(),
            },
            final_evaluation: EvaluationResult {
                verdict: Verdict::Pass,
                feedback: "read the tree and saw the change".into(),
                score: Some(100),
                criteria: Vec::new(),
                details: None,
            },
            history: Vec::new(),
            terminal_reason: None,
        };
        loop_.record_completion_review(&result, true).await;
        let writes = backend.completions.lock().unwrap();
        assert_eq!(writes.len(), 1);
        let (task_id, now, gap, ok, verdict, actor) = &writes[0];
        assert_eq!(task_id, "task-completion");
        assert_eq!(now, "the world holds the change");
        assert_eq!(gap, "");
        assert!(*ok);
        assert_eq!(verdict["verdict"], "pass");
        assert_eq!(verdict["ok"], true);
        assert_eq!(verdict["reason"], "read the tree and saw the change");
        assert_eq!(
            verdict["terminal_sha256"],
            terminal_sha256("the world holds the change")
        );
        assert_eq!(actor, "ralph:task-completion");
    }

    #[tokio::test]
    async fn a_multi_task_batch_writes_each_task_its_own_verdict() {
        let backend = Arc::new(BoardMockBackend::new());
        let first = runnable_task("t1");
        let mut second = runnable_task("t2");
        second.terminal = "the second terminal holds".into();
        let batch = crate::actors::ledger::PinnedBatch {
            workspace: "ws".into(),
            round: "round-1".into(),
            actor: "ralph:test".into(),
            items: Vec::new(),
            tasks: vec![first.clone(), second.clone()],
        };
        let result = PgePipelineResult {
            attempts: 1,
            passed: false,
            final_plan: PlannerOutput {
                summary: "plan".into(),
                plan: serde_json::json!({}),
                sub_tasks: Vec::new(),
                acceptance_criteria: Vec::new(),
                targets: Vec::new(),
                items: Vec::new(),
                definition: None,
                design_doc_draft: None,
            },
            final_generation: crate::squad::pge::types::GeneratorOutput {
                content: serde_json::json!("partial"),
                artifacts: Vec::new(),
            },
            final_evaluation: EvaluationResult {
                verdict: Verdict::Fail,
                feedback: "t2 is still missing".into(),
                score: Some(50),
                criteria: Vec::new(),
                details: Some(serde_json::json!([
                    {"id": "t1", "ok": true, "reason": "t1 held"},
                    {"id": "t2", "ok": false, "reason": "t2 is still missing"}
                ])),
            },
            history: Vec::new(),
            terminal_reason: None,
        };
        let mut loop_ = RalphLoop::new().with_workspace_id("ws");
        loop_.state_backend = Some(backend.clone());
        loop_
            .record_completion_review_for_batch(
                &batch,
                &result,
                false,
                &cog_core::contract::observable_surface::SurfaceAdapterRegistry::with_builtin(),
                &serde_json::json!({}),
            )
            .await;

        let writes = backend.completions.lock().unwrap();
        assert_eq!(writes.len(), 2);
        let one = writes.iter().find(|row| row.0 == "t1").unwrap();
        let two = writes.iter().find(|row| row.0 == "t2").unwrap();
        assert!(one.3, "t1's own verdict is a pass");
        assert_eq!(one.2, "");
        assert_eq!(one.4["items"].as_array().unwrap().len(), 1);
        assert_eq!(one.4["items"][0]["id"], "t1");
        assert!(!two.3, "t2's own verdict is a fail");
        assert_eq!(two.2, "t2 is still missing");
        assert_eq!(two.4["items"].as_array().unwrap().len(), 1);
        assert_eq!(two.4["items"][0]["id"], "t2");
        assert_eq!(two.4["terminal_sha256"], terminal_sha256(&second.terminal));
        assert_eq!(batch.actor, "ralph:test");
    }

    #[tokio::test]
    async fn completion_review_uses_the_pipeline_surface_registry() {
        use cog_core::contract::observable_surface::{
            ObservableSurface, SurfaceAdapter, SurfaceAdapterRegistry, SurfaceObservation,
            SurfaceWorld,
        };
        #[derive(Debug)]
        struct CustomAdapter;
        impl SurfaceAdapter for CustomAdapter {
            fn name(&self) -> &str {
                "custom"
            }
            fn observe(
                &self,
                _surface: &ObservableSurface,
                _world: &SurfaceWorld<'_>,
            ) -> Result<SurfaceObservation, String> {
                Ok(SurfaceObservation {
                    canonical: "after".into(),
                    fingerprint: "fp".into(),
                    changed: true,
                    changed_in_scope: true,
                    detail: None,
                })
            }
        }
        let backend = Arc::new(BoardMockBackend::new());
        let mut task = Task::new(
            "task-custom-surface",
            TaskType::Custom("ralph_pipeline_goal".into()),
            serde_json::json!({
                "goal": "finish the work",
                "observable_surfaces": [{
                    "kind": "object",
                    "selector": "key",
                    "adapter": "custom"
                }]
            }),
        );
        task.terminal = "the object holds key".into();
        backend.put_task(task);
        let loop_ = RalphLoop::new()
            .with_task("task-custom-surface")
            .with_history_store("task-custom-surface".into(), backend.clone());
        let result = PgePipelineResult {
            attempts: 1,
            passed: true,
            final_plan: PlannerOutput {
                summary: "plan".into(),
                plan: serde_json::json!({}),
                sub_tasks: Vec::new(),
                acceptance_criteria: Vec::new(),
                targets: Vec::new(),
                items: Vec::new(),
                definition: None,
                design_doc_draft: None,
            },
            final_generation: crate::squad::pge::types::GeneratorOutput {
                content: serde_json::json!("done"),
                artifacts: Vec::new(),
            },
            final_evaluation: EvaluationResult {
                verdict: Verdict::Pass,
                feedback: "read the object".into(),
                score: Some(100),
                criteria: Vec::new(),
                details: None,
            },
            history: Vec::new(),
            terminal_reason: None,
        };
        let mut registry = SurfaceAdapterRegistry::empty();
        registry.register(Arc::new(CustomAdapter));
        loop_
            .record_completion_review_with(&result, true, &registry, &serde_json::json!({}))
            .await;
        let writes = backend.completions.lock().unwrap();
        let expected =
            cog_core::contract::observable_surface::combined_fingerprint(&[SurfaceObservation {
                canonical: "after".into(),
                fingerprint: "fp".into(),
                changed: true,
                changed_in_scope: true,
                detail: None,
            }]);
        assert_eq!(
            writes[0].4["change_fingerprint"], expected,
            "a custom adapter registered on the pipeline must be usable by the completion fact too"
        );
    }

    #[tokio::test]
    async fn a_failed_completion_review_moves_now_to_the_edited_world() {
        let backend = Arc::new(BoardMockBackend::new());
        let mut task = Task::new(
            "task-failed-review",
            TaskType::Custom("ralph_pipeline_goal".into()),
            serde_json::json!({"goal": "finish the work"}),
        );
        task.terminal = "the world holds the change".into();
        task.now = "the world does not hold it yet".into();
        task.gap = "the change is missing".into();
        backend.put_task(task);
        let loop_ = RalphLoop::new()
            .with_task("task-failed-review")
            .with_history_store("task-failed-review".into(), backend.clone());
        let result = PgePipelineResult {
            attempts: 1,
            passed: false,
            final_plan: PlannerOutput {
                summary: "plan".into(),
                plan: serde_json::json!({}),
                sub_tasks: Vec::new(),
                acceptance_criteria: Vec::new(),
                targets: Vec::new(),
                items: Vec::new(),
                definition: None,
                design_doc_draft: None,
            },
            final_generation: crate::squad::pge::types::GeneratorOutput {
                content: serde_json::json!("partial"),
                artifacts: vec![crate::squad::pge::types::Artifact {
                    name: "changes.diff".into(),
                    artifact_type: "change".into(),
                    content: "diff --git a/crates/x/src/lib.rs b/crates/x/src/lib.rs\n--- a/crates/x/src/lib.rs\n+++ b/crates/x/src/lib.rs\n@@ -1 +1 @@\n-old\n+new\n".into(),
                }],
            },
            final_evaluation: EvaluationResult {
                verdict: Verdict::Fail,
                feedback: "crates/y still misses the wiring".into(),
                score: Some(50),
                criteria: Vec::new(),
                details: None,
            },
            history: Vec::new(),
            terminal_reason: None,
        };
        loop_.record_completion_review(&result, false).await;
        let writes = backend.completions.lock().unwrap();
        assert_eq!(writes.len(), 1);
        let (_, now, gap, ok, _, _) = &writes[0];
        assert!(!*ok);
        assert!(
            now.contains("crates/x/src/lib.rs") && !now.contains("does not hold it yet"),
            "now must describe the edited world, got {now:?}"
        );
        assert_eq!(gap, "crates/y still misses the wiring");
    }

    fn fail_evaluator() -> MockAgent {
        MockAgent::new(
            serde_json::json!({"verdict": "fail", "score": 10, "feedback": "still bad", "criteria": []}),
        )
    }

    #[tokio::test]
    async fn ralph_history_persists_across_loop_instances() {
        let backend = runnable_backend();
        let pipeline = PgePipeline::new(PgePipelineConfig {
            local_repair_max: 0,
            stall_threshold: 2,
        });
        let planner = PlannerActor::new(Arc::new(pass_planner()));
        let generator = GeneratorActor::new(Arc::new(pass_generator()));

        // First run: one failing iteration, history persisted on the board.
        //
        // 窗口显式给值：默认值读的是进程级读数（`stagnation::window_rounds()`），
        // 新进程里是 0——「量不到就不判停滞」。而这条用例的评估器**每轮都失败**，
        // 判据只有停滞这一处出口，0 就等于没有出口：2026-11-28 实测这样一条用例
        // 把一个 cog-collaboration 测试进程涨到 53.9G 匿名页，被内核 OOM 杀掉。
        // 用例不能把「停不停」寄托在别的用例恰好把那个读数抬高。
        let mut first = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 2,
        })
        .with_history_store("task-1".into(), backend.clone())
        .with_round_events(Arc::new(RecordingRoundEvents::new()));
        let verdict = first
            .run_pipeline(
                "goal",
                serde_json::json!({}),
                &pipeline,
                &planner,
                &generator,
                &EvaluatorActor::new(Arc::new(fail_evaluator())),
            )
            .await;
        let history = match verdict {
            RalphVerdict::Unrecoverable { history, .. } => history,
            other => panic!("expected Unrecoverable, got {:?}", other),
        };
        // 预算没了以后，第一任跑几轮由循环自己的重复失败判据决定；这条用例判的是
        // 「它留下了历史、而且历史能被下一任读回来」。
        assert!(!history.is_empty(), "第一任失败之后要在板上留下历史");

        // Restart: a fresh loop on the same task resumes from persisted history.
        let mut second = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 2,
        })
        .with_history_store("task-1".into(), backend.clone())
        .with_round_events(Arc::new(RecordingRoundEvents::new()));
        let verdict = second
            .run_pipeline(
                "goal",
                serde_json::json!({}),
                &pipeline,
                &planner,
                &generator,
                &EvaluatorActor::new(Arc::new(fail_evaluator())),
            )
            .await;
        let history = match verdict {
            RalphVerdict::Unrecoverable { history, .. } => history,
            other => panic!("expected Unrecoverable, got {:?}", other),
        };
        // 重启的这一轮跑它自己的轮次，此前那些只是作为上下文被恢复，不从中扣除。
        // iteration 是各轮自己的序号，跨轮重复是正常的；能分开两任的是 run_id，
        // 不是轮次号（这也是下面那几条断言的意义）。历史的首条因此可能是**上任**
        // 留下的尾窗（序号不是 1），判断新一任的起算点看 run_id，不看下标。
        let restart_at = history
            .iter()
            .position(|it| it.run_id.as_deref() == Some(second.run_nonce.as_str()))
            .expect("重启那一任的条目必须在历史里");
        assert!(
            restart_at >= 1,
            "第一任至少要留下一条被恢复的条目，实得 {restart_at}"
        );
        assert_eq!(
            history[restart_at].iteration, 1,
            "重启的编号从 1 起算，不接着上一任数"
        );
        // 重启之后跑几轮不由这条用例定：恢复出来的那几条会立刻落进「同一个失败
        // 原样重放」的判据——那正是「接着上一手做」而不是「从头瞎跑」的样子。
        assert!(
            history.len() > restart_at,
            "重启之后至少要留下一条自己的条目"
        );
        let own: Vec<u32> = history[restart_at..]
            .iter()
            .map(|it| it.iteration)
            .collect();
        assert_eq!(
            own.first().copied(),
            Some(1),
            "自己的轮次从 1 起算：{own:?}"
        );
        assert!(
            own.windows(2).all(|w| w[1] == w[0] + 1),
            "自己的轮次连续编号：{own:?}"
        );

        // 板上只有尾窗（`history_keep` 条）：它是下一任读回来当上下文的那一段，
        // 不是全量；全量在归档里。这一格以前读作「板上就是全量」，那在两任各自
        // 只跑两轮时恰好成立。
        let raw = backend
            .fields
            .lock()
            .unwrap()
            .get(&("task-1".to_string(), RALPH_HISTORY_FIELD.to_string()))
            .cloned()
            .expect("history field must be persisted");
        let stored: Vec<RalphIteration> = serde_json::from_str(&raw).unwrap();
        let keep = second.history_keep();
        assert_eq!(stored.len(), keep, "board keeps only the stagnation window");
        assert_eq!(
            stored
                .iter()
                .map(|it| it.run_id.clone())
                .collect::<Vec<_>>(),
            history[history.len() - keep..]
                .iter()
                .map(|it| it.run_id.clone())
                .collect::<Vec<_>>(),
            "the board holds exactly the tail of this run's history"
        );

        // 归档要能回答「这是第几任 ralph 在跑」。轮次号答不了：它每次执行都从
        // 1 重数。身份才是那一半；序号按它在这一列里第几次出现算，不跨进程对齐
        // 任何状态，所以从全量历史里数，不从尾窗里数。
        let mut seen: Vec<&str> = Vec::new();
        let mut ordinals = Vec::new();
        for it in &history {
            let id = it.run_id.as_deref().expect("每一轮都要带身份");
            match seen.iter().position(|s| *s == id) {
                Some(pos) => ordinals.push(pos as u32 + 1),
                None => {
                    seen.push(id);
                    ordinals.push(seen.len() as u32);
                }
            }
        }
        // 第一任是第 1 任；重启之后每一条都是第 2 任——不论各自跑了几轮。
        assert_eq!(ordinals[0], 1, "第一任的序号：{ordinals:?}");
        assert!(
            ordinals[restart_at..].iter().all(|o| *o == 2),
            "重启之后的每一条都该是第 2 任：{ordinals:?}"
        );

        // 绝对序号读的是归档、不是 board：board 只留尾窗，一件活被跑过很多任
        // 之后，尾窗里数出来的「第 1 任」其实是第 N 任。归档按 offset 读全量。
        let archived = archived_iterations(backend.as_ref(), "task-1", 100)
            .await
            .expect("cold archive must be readable");
        // 归档是**跨任**的全序：上一任被板上尾窗挤掉的条目也在里面，所以它比
        // 这一任内存里的历史长；两者对得上的是尾部这一段。
        assert!(
            archived.len() >= history.len(),
            "the archive holds at least the rounds this run still carries: {} < {}",
            archived.len(),
            history.len()
        );
        let tail = &archived[archived.len() - history.len()..];
        for (a, h) in tail.iter().zip(history.iter()) {
            assert_eq!(a.run_id, h.run_id, "归档按同一顺序保存每一任的条目");
            assert_eq!(a.iteration, h.iteration);
        }

        // 每一轮都带时刻：board 上这段历史没有别的地方能问出它跨了多久。
        let now = now_unix();
        for it in &history {
            let at = it.finished_at.expect("每一轮都要带时刻");
            assert!(at > 1_700_000_000 && at <= now, "{at} not in {now}'s past");
        }
        assert!(
            history[0].finished_at <= history[history.len() - 1].finished_at,
            "each round is stamped in the order it ran"
        );
    }

    /// 加列之前归档的条目照旧读得出来：没记过身份就是 `None`，不补一个假的，
    /// 那样下一次归档时它会被读成"另一任 ralph"。
    #[test]
    fn a_legacy_iteration_record_without_identity_still_loads() {
        let legacy = serde_json::json!({
            "iteration": 4,
            "reset_strategy": "Modified",
            "pge_passed": false,
            "feedback": "still bad",
            "snapshot": {"plan": {}},
        });
        let it: RalphIteration = serde_json::from_value(legacy).unwrap();
        assert_eq!(it.iteration, 4);
        assert!(it.run_id.is_none());
        assert!(it.finished_at.is_none());
    }

    /// 冷归档要留住 board 不再留的那部分。一轮不收敛的执行在 board 上只剩
    /// 尾窗——重启只消费这些——但根因分析要的正是被删掉的那些轮次。
    #[tokio::test]
    async fn every_iteration_is_archived_even_when_the_board_keeps_only_the_tail() {
        let backend = runnable_backend();
        let pipeline = PgePipeline::new(PgePipelineConfig {
            local_repair_max: 0,
            stall_threshold: 2,
        });
        let planner = PlannerActor::new(Arc::new(pass_planner()));
        let generator = GeneratorActor::new(Arc::new(pass_generator()));

        // 每轮都换重置策略：判据是"还在换手段就不算停滞"，循环于是不会在
        // 第 1 轮就被停滞判据截停；它最终停在第 3 轮——评估器每次报同一个
        // 失败，控制流判据在那里认定"同一失败重复"。
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 1,
        })
        .with_llm_provider(Arc::new(MockSemanticLlm::new(
            r#"{"failure_type":"Contradiction","root_cause":"plan vs output","recommended_strategy":"Modified","suggested_modifications":"align"}"#,
        )))
        .with_history_store("task-archive".into(), backend.clone())
        .with_round_events(Arc::new(RecordingRoundEvents::new()));

        let verdict = ralph
            .run_pipeline(
                "goal",
                serde_json::json!({}),
                &pipeline,
                &planner,
                &generator,
                &EvaluatorActor::new(Arc::new(fail_evaluator())),
            )
            .await;
        let history = match verdict {
            RalphVerdict::Unrecoverable { history, .. } => history,
            other => panic!("expected Unrecoverable, got {:?}", other),
        };
        // 停在三档换完之后（第一轮加上换满的三档）：换代是「换一处再试」，
        // 三处都换过仍没买到进展，才带着根因去问属主——不是按一个数到点收摊。
        assert_eq!(
            history.len(),
            4,
            "the run stops after the escalation tiers are spent"
        );

        let archived = archived_iterations(backend.as_ref(), "task-archive", 64)
            .await
            .unwrap();
        assert_eq!(
            archived.len(),
            4,
            "every iteration reaches the cold archive"
        );
        assert_eq!(
            archived.iter().map(|it| it.iteration).collect::<Vec<_>>(),
            vec![1, 2, 3, 4],
            "the archive keeps the order the loop produced"
        );

        let raw = backend
            .fields
            .lock()
            .unwrap()
            .get(&("task-archive".to_string(), RALPH_HISTORY_FIELD.to_string()))
            .cloned()
            .expect("history field must be persisted");
        let stored: Vec<RalphIteration> = serde_json::from_str(&raw).unwrap();
        assert_eq!(
            stored.len(),
            1,
            "the board still holds only the stagnation window"
        );
    }

    /// 冷归档是尽力而为：它挂了只能让取证少一份，绝不能把循环本身带下去。
    #[tokio::test]
    async fn an_archive_that_cannot_be_written_does_not_fail_the_loop() {
        let backend = Arc::new(BoardMockBackend::rejecting_appends());
        backend.put_task(runnable_task("t1"));
        let pipeline = PgePipeline::new(PgePipelineConfig {
            local_repair_max: 0,
            stall_threshold: 2,
        });
        let planner = PlannerActor::new(Arc::new(pass_planner()));
        let generator = GeneratorActor::new(Arc::new(pass_generator()));

        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 2,
        })
        .with_history_store("task-archive-down".into(), backend.clone())
        .with_round_events(Arc::new(RecordingRoundEvents::new()));

        let verdict = ralph
            .run_pipeline(
                "goal",
                serde_json::json!({}),
                &pipeline,
                &planner,
                &generator,
                &EvaluatorActor::new(Arc::new(fail_evaluator())),
            )
            .await;
        assert!(
            matches!(verdict, RalphVerdict::Unrecoverable { .. }),
            "a dead cold archive must not change what the loop decides"
        );

        // The board is a separate write and still lands.
        let raw = backend
            .fields
            .lock()
            .unwrap()
            .get(&(
                "task-archive-down".to_string(),
                RALPH_HISTORY_FIELD.to_string(),
            ))
            .cloned()
            .expect("board persistence is independent of the archive");
        let stored: Vec<RalphIteration> = serde_json::from_str(&raw).unwrap();
        assert_eq!(stored.len(), 2);
    }

    /// 回归：历史很长时，重驱照样跑它自己的轮次。曾经的起算点跟着
    /// `history.len()` 走，于是轮数预算退化成目标的终身配额——攒满之后每次
    /// 重驱都在第一轮之前就"耗尽"，一轮都不执行，连已经能通过的目标也被永久判死。
    ///
    /// 预算本身已经不在了（停的理由只有终态到了，或停滞换满三档去问属主）；
    /// 这条钉的是剩下那一半：本轮自己的编号从 1 起算，历史只决定留多少上下文。
    #[tokio::test]
    async fn ralph_history_is_context_not_a_lifetime_quota() {
        let backend = runnable_backend();
        // 旧账法下攒满的目标：历史饱和在 50 条。
        let saturated: Vec<RalphIteration> = (1..=50)
            .map(|i| failed_iteration(i, ResetStrategy::Modified, &format!("attempt {}", i)))
            .collect();
        backend.fields.lock().unwrap().insert(
            ("task-quota".to_string(), RALPH_HISTORY_FIELD.to_string()),
            serde_json::to_string(&saturated).unwrap(),
        );

        let pipeline = PgePipeline::new(PgePipelineConfig {
            local_repair_max: 0,
            stall_threshold: 2,
        });
        let planner = PlannerActor::new(Arc::new(pass_planner()));
        let generator = GeneratorActor::new(Arc::new(pass_generator()));

        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            // 窗口显式给值：这条用例断言的是"保留多少条上下文、本轮跑几轮"，
            // 用默认值会让窗口默认值一改就红，那是锁实现细节而不是锁行为。
            stagnation_window: 3,
        })
        .with_history_store("task-quota".into(), backend.clone())
        .with_round_events(Arc::new(RecordingRoundEvents::new()));
        let verdict = ralph
            .run_pipeline(
                "goal",
                serde_json::json!({}),
                &pipeline,
                &planner,
                &generator,
                &EvaluatorActor::new(Arc::new(fail_evaluator())),
            )
            .await;

        let history = match verdict {
            RalphVerdict::Unrecoverable { history, .. } => history,
            other => panic!("expected Unrecoverable, got {:?}", other),
        };
        // 50 条饱和历史只保留最后一窗作为上下文，本轮自己的轮次照跑、编号从 1 起：
        // 起算点若仍跟着历史走，本轮一条都跑不出来（那正是旧 `max_iterations` 的
        // 终身配额）。这里不钉本轮跑了几轮——没有预算之后，跑几轮由停滞判据决定。
        assert_eq!(ralph.history_keep(), 3);
        let first_new = history
            .iter()
            .position(|it| it.iteration == 1)
            .expect("本轮自己的轮次要从 1 起算");
        assert!(
            first_new >= 3,
            "饱和历史只该作为上下文被带进来，不能变成本轮之前的轮次：{first_new}"
        );
        assert!(
            history.len() - first_new >= 2,
            "本轮至少跑了两轮，实得 {}",
            history.len() - first_new
        );
    }

    /// 生成器报出确定性环境/协议失败时，终止原因是那条失败本身，而不是
    /// "停滞"。两者都是 Unrecoverable，但语义不同：环境失败自带"重试无用"，
    /// 会被上层按前缀跳过策略升级；停滞只是"这一轮没买到东西"。窗口取 1 让
    /// 停滞判据在同一次迭代后必然成立，于是"谁优先"是可判的——把终止顺序
    /// 换回去，reason 就会变成 "Ralph Loop stagnated: ..."。
    #[tokio::test]
    async fn a_terminal_environment_failure_outranks_stagnation() {
        let backend = runnable_backend();
        let pipeline = PgePipeline::new(PgePipelineConfig {
            local_repair_max: 0,
            stall_threshold: 0,
        });
        let planner = PlannerActor::new(Arc::new(pass_planner()));
        let generator = GeneratorActor::new(Arc::new(MockAgent::new(serde_json::json!({
            "content": "environment_error: HTTP 503 upstream unavailable",
            "artifacts": [],
        }))));

        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 1,
        })
        .with_round_events(Arc::new(RecordingRoundEvents::new()));
        ralph.state_backend = Some(backend);
        let verdict = ralph
            .run_pipeline(
                "goal",
                serde_json::json!({}),
                &pipeline,
                &planner,
                &generator,
                &EvaluatorActor::new(Arc::new(fail_evaluator())),
            )
            .await;

        match verdict {
            RalphVerdict::Unrecoverable { reason, .. } => {
                assert!(
                    reason.starts_with(cog_core::contract::outcome::TERMINAL_ENV_FAILURE_PREFIX),
                    "the environment failure must be reported, not the stall: {reason}"
                );
                assert!(
                    reason.contains("HTTP 503 upstream unavailable"),
                    "the reason must carry the generator's own cause: {reason}"
                );
            }
            other => panic!("expected Unrecoverable, got {other:?}"),
        }
    }

    /// 计划侧耗尽迭代预算时，终止因必须指向计划器的预算，而不是某个生成器缺陷。
    /// 计划侧一坏 pipeline 就收口，生成器根本没被调用——它留下的那个空生成是
    /// 合成出来的证据，不是证据。外层若改从 final_generation 重新推导，就会把
    /// 责任记在一个从未运行的角色头上：实证里 github-issue-62 报的正是
    /// "generator produced no artifacts"，而日志里一次生成器调用都没有。
    #[tokio::test]
    async fn a_planner_that_spent_its_budget_is_not_reported_as_a_generator_defect() {
        let backend = runnable_backend();
        let pipeline = PgePipeline::new(PgePipelineConfig {
            local_repair_max: 0,
            stall_threshold: 0,
        });
        let planner = PlannerActor::new(Arc::new(MockAgent::new(serde_json::json!({
            "status": cog_core::contract::outcome::MAX_ITERATIONS_STATUS,
            "iterations": 10,
            "pending_tool_calls": 1,
        }))));
        // 若生成器真被调用会回一个可辨认的内容，用它证明这一轮没走到生成。
        let generator = GeneratorActor::new(Arc::new(MockAgent::new(
            serde_json::json!({"content": "SHOULD_NOT_RUN", "artifacts": []}),
        )));

        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 1,
        })
        .with_round_events(Arc::new(RecordingRoundEvents::new()));
        ralph.state_backend = Some(backend);
        let verdict = ralph
            .run_pipeline(
                "goal",
                serde_json::json!({}),
                &pipeline,
                &planner,
                &generator,
                &EvaluatorActor::new(Arc::new(pass_evaluator())),
            )
            .await;

        match verdict {
            RalphVerdict::Unrecoverable { reason, .. } => {
                assert_eq!(
                    classify(&reason),
                    crate::squad::classify::TERMINAL_ENV_FAILURE_CLASS,
                    "外层按分类前缀跳过策略升级，实到: {reason}"
                );
                assert!(
                    reason.contains(cog_core::contract::outcome::ITERATION_BUDGET_EXHAUSTED_MARKER),
                    "真因是计划器的预算耗尽，实到: {reason}"
                );
                assert!(
                    reason.contains("max_iterations=10"),
                    "原因必须带上实测数字，实到: {reason}"
                );
                assert!(
                    !reason.contains("generator produced no artifacts"),
                    "生成器从未运行，不能被报成生成器缺陷: {reason}"
                );
            }
            other => panic!("expected Unrecoverable, got {other:?}"),
        }
    }

    /// 同一件事在 Roundtable 上的镜像：评审器耗尽预算的那一轮，真因是评审器，
    /// 而它的生成是正常交付的。从 final_generation 推导在这里会得出相反的结论。

    #[tokio::test]
    async fn ralph_without_history_store_runs_in_memory_only() {
        let backend = runnable_backend();
        // 窗口显式给值，理由同 `ralph_history_persists_across_loop_instances`：
        // 默认值在新进程里是 0（不判停滞），而这里的评估器永远失败——没有出口。
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: 2,
        })
        .with_round_events(Arc::new(RecordingRoundEvents::new()));
        ralph.state_backend = Some(backend);
        let pipeline = PgePipeline::new(PgePipelineConfig {
            local_repair_max: 0,
            stall_threshold: 2,
        });
        let verdict = ralph
            .run_pipeline(
                "goal",
                serde_json::json!({}),
                &pipeline,
                &PlannerActor::new(Arc::new(pass_planner())),
                &GeneratorActor::new(Arc::new(pass_generator())),
                &EvaluatorActor::new(Arc::new(fail_evaluator())),
            )
            .await;
        match verdict {
            RalphVerdict::Unrecoverable { history, .. } => {
                // 预算没了以后，同样的失败重放到第几次才停是循环自己的判据
                // （「同一个失败原样重放」那一族），不是这里的 1 或 3。这条用例
                // 只判一件事：没有板可写时，历史仍在内存里累积、结局仍是判词。
                assert!(!history.is_empty(), "内存里也要有历史");
                assert!(
                    history.iter().all(|it| it.feedback.contains("still bad")),
                    "每一条都该带着它重试的那个原因：{history:?}"
                );
            }
            other => panic!("expected Unrecoverable, got {:?}", other),
        }
    }
}
