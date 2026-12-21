//! 晋升侧 eval A/B 门的**当次重跑**驱动，以及两处 eval 门共用的读数词汇。
//!
//! 晋升门原先读 `EvolutionResult.eval_summary`——一个**存量判词**。生产上没有任何
//! 东西给它写 `Some`（变更从盘上重建成 `None`），于是那道门从来没触发过，而它与
//! 「门跑了、判词不可用」在读数上同形。这里把它换成**当次重跑**：晋级前让沙盒
//! agent 在提交所在的 git 目录里对 `(rev, rev^)` 各建一棵工作树、各跑一遍固定评估
//! 集，控制器只对报回来的两组结果跑确定性 z 检验。
//!
//! 同一份评估也在基线移植侧跑（[`crate::baseline_port`]）。两处共用这一格的词汇
//! （[`EvalGateOutcome`]）与写点（[`report_eval_gate_outcome`]），用
//! [`EvalGateSite`] 分开——「门跑没跑」在两个站点上不是同一条读数：一个站点的门
//! 停摆，不代表另一个站点也在动。

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cog_core::{
    ActionPlannerMeta, ActionPlannerSource, OrchestratorControl, SFError, SFResult, Task,
    TaskStatus, TaskType,
};
use tracing::{debug, info, warn};

use crate::auto_promoter::PromotionSource;
use crate::eval_harness::{compare as eval_compare, EvalComparison, EvalOutcome, EvalVerdict};

/// 这道 eval A/B 门在哪个站点跑，闭集。
///
/// 同一条门（解析两组结果 + z 检验）有两个入口：基线移植侧与晋升侧。两个入口的
/// **拦截策略不同**（移植侧只拦统计显著回归，晋升侧拦 `blocks_promotion()` 全集），
/// 所以把它们的结局混进一条无标签的序列，会让「哪个站点的门在动、按什么策略在动」
/// 读不出来。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EvalGateSite {
    /// 基线移植侧（[`crate::baseline_port::BaselinePorter`] 的质量门）。
    Port,
    /// 晋升侧（晋级前的当次重跑）。
    Promotion,
}

impl EvalGateSite {
    /// 读数标签的取值。闭集。
    fn as_cell(self) -> &'static str {
        match self {
            EvalGateSite::Port => "port",
            EvalGateSite::Promotion => "promotion",
        }
    }
}

/// 这次 eval A/B 门判成了哪一种结局。
///
/// 判据来自被判方——沙盒 agent 自己跑两遍评估集、自己报 `success` 布尔，控制器
/// 只对报回来的两组数跑 z 检验。所以「门测过并放行」与「门没测」是两件不同的事实，
/// 这几格就是那道区别。
///
/// `Inconclusive` 单列一格：z 检验判「无统计显著差异」既不是通过也不是回归。
/// 把它记成 `passed`，会让一个「没测出差异」的结论冒充「通过」——那正是这棵树最
/// 忌的假绿：读数读成了它不是的东西。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EvalGateOutcome {
    /// 跑了 z 检验，显著更好（`Adopt`）。
    Passed,
    /// 跑了 z 检验，显著更差（`Reject`）：回归。
    Rejected,
    /// 跑了 z 检验，无统计显著差异（`Inconclusive`）。
    Inconclusive,
    /// 被判方自报没有评估套件可跑。门没有测量。
    NotApplicable,
    /// 被判方返回的东西读不成两组结果集。门没有测量。
    Unreadable,
    /// 根本没走到判词：无编排器、或评估任务没跑成。
    Unavailable,
}

impl EvalGateOutcome {
    /// 读数标签的取值。闭集，读的人按这一格把「测过且通过」与几种「没测」分开。
    pub(crate) fn as_cell(self) -> &'static str {
        match self {
            EvalGateOutcome::Passed => "passed",
            EvalGateOutcome::Rejected => "rejected",
            EvalGateOutcome::Inconclusive => "inconclusive",
            EvalGateOutcome::NotApplicable => "not_applicable",
            EvalGateOutcome::Unreadable => "unreadable",
            EvalGateOutcome::Unavailable => "unavailable",
        }
    }

    /// 闭集全集，供开机播种用。
    pub(crate) const ALL: [EvalGateOutcome; 6] = [
        EvalGateOutcome::Passed,
        EvalGateOutcome::Rejected,
        EvalGateOutcome::Inconclusive,
        EvalGateOutcome::NotApplicable,
        EvalGateOutcome::Unreadable,
        EvalGateOutcome::Unavailable,
    ];
}

/// 发布一次门的结局。站点由 `site` 分开。
///
/// 与各站点的 tick 结局读数同形：门有多处提前返回，写点逐一排在每个返回点之前，
/// 让「每轮都写」按构造成立。
pub(crate) async fn report_eval_gate_outcome(
    metrics: &Option<Arc<dyn cog_core::MetricsBackend>>,
    outcome: EvalGateOutcome,
    site: EvalGateSite,
) {
    let Some(metrics) = metrics else {
        return;
    };
    let mut labels = HashMap::new();
    labels.insert(
        crate::LABEL_OUTCOME.to_string(),
        outcome.as_cell().to_string(),
    );
    labels.insert(crate::LABEL_SITE.to_string(), site.as_cell().to_string());
    if let Err(e) = metrics
        .record_counter(
            cog_core::metric_names::EVAL_GATE_OUTCOMES_TOTAL,
            1.0,
            labels,
        )
        .await
    {
        warn!(error = %e, "eval gate outcome emit failed");
    }
}

/// 开机把**一个站点**的六格按 0 摆出来。
///
/// 这格只在 eval A/B 门被走到时才写，而门走的是「有变更可移植 / 有变更待晋级」那条
/// 路径：没有变更在途时整条路一次都不进，于是**门没跑过**与**读数没接线**在
/// `/metrics` 上是同一个样子——一条序列都不出现。播种之后「本进程起来后门一次都没跑」
/// 是一排可读的 0，而不是一片缺席；缺席只留给「这个二进制根本没有这条读数」。
///
/// 按**站点**分，不一次摆两站：两站的门由不同的接线驱动（移植门在移植循环里、晋升门
/// 在晋级器里），一个站点的开关关掉不该让另一个站点的「0 而不缺席」跟着消失——那正是
/// `site` 这一维存在的理由。每个站点的写者播自己那六格。
pub(crate) async fn seed_eval_gate_site(
    metrics: &Option<Arc<dyn cog_core::MetricsBackend>>,
    site: EvalGateSite,
) {
    let Some(metrics) = metrics else {
        return;
    };
    for outcome in EvalGateOutcome::ALL {
        let mut labels = HashMap::new();
        labels.insert(
            crate::LABEL_OUTCOME.to_string(),
            outcome.as_cell().to_string(),
        );
        labels.insert(crate::LABEL_SITE.to_string(), site.as_cell().to_string());
        if let Err(e) = metrics
            .record_counter(
                cog_core::metric_names::EVAL_GATE_OUTCOMES_TOTAL,
                0.0,
                labels,
            )
            .await
        {
            warn!(error = %e, "eval gate outcome seed failed");
        }
    }
}

/// 一次评估任务结果的解析结论。两处站点共用这一份解析，只把**策略**留给调用方。
pub(crate) enum CompareOutcome {
    /// 被判方自报没有套件（`applicable=false`）。门没有测量。
    NotApplicable,
    /// 返回的东西读不成两组结果集。门没有测量，`String` 是原因。
    Unreadable(String),
    /// 测出来了：完整对比报告（判词、z、两组摘要）＋原始 after 条目
    /// （调用方用它点名失败的任务写进判词）。
    Measured(EvalComparison, Vec<EvalOutcome>),
}

/// 对一次评估任务的结果跑解析 + z 检验。**只有这一处**把 agent 报回来的 JSON
/// 变成判词；两处站点的拦截策略不同，但读的是同一份判词。
pub(crate) fn compare_result(result: &serde_json::Value) -> CompareOutcome {
    let applicable = result
        .get("applicable")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    if !applicable {
        return CompareOutcome::NotApplicable;
    }
    let parse = |key: &str| -> Result<Vec<EvalOutcome>, String> {
        let raw = result
            .get(key)
            .ok_or_else(|| format!("eval result missing `{key}` outcomes"))?;
        serde_json::from_value(raw.clone())
            .map_err(|e| format!("eval result `{key}` outcomes unparseable: {e}"))
    };
    let before = match parse("before") {
        Ok(v) => v,
        Err(e) => return CompareOutcome::Unreadable(e),
    };
    let after = match parse("after") {
        Ok(v) => v,
        Err(e) => return CompareOutcome::Unreadable(e),
    };
    if before.is_empty() || after.is_empty() {
        return CompareOutcome::Unreadable("eval result returned empty outcome sets".into());
    }
    let comparison = eval_compare(&before, &after);
    CompareOutcome::Measured(comparison, after)
}

/// 把一次 A/B 结论压成一句可落台账的摘要：判词、z、两组成功率、失败的任务名。
/// 台账里只留这一句，所以失败任务要**点名**——只写「回归了」事后说不出是哪几条挂了。
pub(crate) fn comparison_summary(cmp: &EvalComparison, after: &[EvalOutcome]) -> String {
    let failing: Vec<&str> = after
        .iter()
        .filter(|o| !o.success)
        .map(|o| o.task_id.as_str())
        .collect();
    format!(
        "{:?} z={:.2}, success {}/{} -> {}/{}; failing tasks: {}",
        cmp.verdict,
        cmp.z_score,
        cmp.before.succeeded,
        cmp.before.total,
        cmp.after.succeeded,
        cmp.after.total,
        if failing.is_empty() {
            "none".to_string()
        } else {
            failing.join(", ")
        }
    )
}

/// 晋升侧的 A/B 求值器：晋级前对一条待发布提交的 `(rev, rev^)` 各跑一遍固定评估集。
///
/// 它只对**提交所在的 git 目录 + 两个 rev** 说话（从 [`PromotionSource`] 取），
/// 不假定调用方站在哪个状态——这与移植侧那道门相反：移植侧的门假定调用方已经在
/// after 态、只让 agent 建前态那棵，所以只有「解析 + z 检验」那半边可复用。
///
/// 评估执行本身是智能步骤（沙盒双构建），打包成主流程任务；本驱动只提交、等待、
/// 对返回的两组数跑确定性 z 检验。
pub(crate) struct PromotionEval {
    orchestrator: Arc<dyn OrchestratorControl>,
    /// A/B 任务的等待上限（秒，含沙盒双构建）。
    timeout_secs: u64,
    /// 轮询任务结果的间隔（秒）。
    poll_interval_secs: u64,
    /// 结局读数的产出面。
    metrics: Option<Arc<dyn cog_core::MetricsBackend>>,
    /// 到达与接手事实的写口；没有时照常提交。
    events: Option<Arc<dyn cog_core::EventStore>>,
}

/// 晋升侧 A/B 门的求值面。
///
/// 抽成 trait 是为了让晋级器只依赖「跑一次 A/B 得到结局」这个契约，而不是那台
/// 具体的沙盒双构建机器——测试据此注入一个返回固定结局的求值器，考的是**门本身**
/// （拦不拦、记哪一格），不必连真编排器一起搭起来。
#[async_trait::async_trait]
pub(crate) trait PromotionEvaluator: Send + Sync {
    /// 跑一次当次 A/B，返回结局。
    async fn evaluate(
        &self,
        change_id: &str,
        source: Option<&PromotionSource>,
    ) -> PromotionEvalOutcome;
}

#[async_trait::async_trait]
impl PromotionEvaluator for PromotionEval {
    async fn evaluate(
        &self,
        change_id: &str,
        source: Option<&PromotionSource>,
    ) -> PromotionEvalOutcome {
        PromotionEval::evaluate(self, change_id, source).await
    }
}

/// 一次晋升侧 A/B 的结论：调用方据此决定拦不拦。
pub(crate) enum PromotionEvalOutcome {
    /// 测出来了：判词 ＋ 一句可落台账的摘要（z、两组成功率、失败任务名）。
    Measured(EvalVerdict, String),
    /// 被判方自报没有套件可跑。
    NotApplicable,
    /// 读不成两组结果。
    Unreadable(String),
    /// 根本没测：无来源、无编排器、或任务没跑成。
    Unavailable,
}

impl PromotionEvalOutcome {
    /// 这一刻度落在哪一格。
    fn cell(&self) -> EvalGateOutcome {
        match self {
            PromotionEvalOutcome::Measured(EvalVerdict::Adopt, _) => EvalGateOutcome::Passed,
            PromotionEvalOutcome::Measured(EvalVerdict::Reject, _) => EvalGateOutcome::Rejected,
            PromotionEvalOutcome::Measured(EvalVerdict::Inconclusive, _) => {
                EvalGateOutcome::Inconclusive
            }
            PromotionEvalOutcome::NotApplicable => EvalGateOutcome::NotApplicable,
            PromotionEvalOutcome::Unreadable(_) => EvalGateOutcome::Unreadable,
            PromotionEvalOutcome::Unavailable => EvalGateOutcome::Unavailable,
        }
    }

    /// 这次结论是否应当拦下晋级。
    ///
    /// 只由 `blocks_promotion()` 在契约层定义一处：`Reject` 与 `Inconclusive` 拦，
    /// `Adopt` 放行。没测到（不适用 / 读不出 / 不可用）不是拦——否则全仓没有套件
    /// 时整条晋升线会停住，而那不是「回归」。
    pub(crate) fn blocks_promotion(&self) -> bool {
        match self {
            PromotionEvalOutcome::Measured(v, _) => v.blocks_promotion(),
            _ => false,
        }
    }

    /// 拦下时要落进台账的理由。只有 `blocks_promotion()` 为真时才有意义。
    pub(crate) fn block_reason(&self) -> String {
        match self {
            PromotionEvalOutcome::Measured(_, summary) => {
                format!("eval A/B gate blocked promotion: {summary}")
            }
            PromotionEvalOutcome::NotApplicable => "eval A/B gate: no suite applicable".into(),
            PromotionEvalOutcome::Unreadable(reason) => {
                format!("eval A/B gate unreadable: {reason}")
            }
            PromotionEvalOutcome::Unavailable => "eval A/B gate unavailable".into(),
        }
    }
}

/// A/B 任务的默认等待上限（秒，含沙盒双构建）。
///
/// 与基线移植侧 eval 门同一量级（`baseline_port::BaselinePorter::eval_timeout_secs`
/// 默认 3600）：同样是「把一棵工作树建起来 + 跑固定评估集」这件最贵的事。两个数
/// 目前各自写在构造点、没有共同的配置位——值一致是因为它们量的是同一件事，不是因为
/// 有一处领它们；真要分开调时这两处就是覆盖点。
// cap: fixed — 两处构造点值一致是因为它们量的是同一件事，没有共同配置位；真要分开调时这两处就是覆盖点
// keep: 删掉后两处构造点各写一个数，同一件事的墙迟早分开；由「两处量的是同一件事」兜住
// wall: 等=一次晋级评测跑完 / 等不到=这一次评测按失败收尾，不产出「通过」——没有判词不等于判词是通过 / 续跑=能，重来是一次新的评测
pub(crate) const DEFAULT_EVAL_TIMEOUT_SECS: u64 = 3600;

/// 轮询任务结果的默认间隔（秒），与基线移植侧一致（默认 5）。
// cap: fixed — 与基线移植侧的轮询间隔一致
// keep: 删掉后评估轮询与基线移植侧各拍一个数，两边看到的进度不同步；由「与基线移植侧一致」兜住
pub(crate) const DEFAULT_EVAL_POLL_INTERVAL_SECS: u64 = 5;

impl PromotionEval {
    pub(crate) fn new(
        orchestrator: Arc<dyn OrchestratorControl>,
        timeout_secs: u64,
        poll_interval_secs: u64,
        metrics: Option<Arc<dyn cog_core::MetricsBackend>>,
        events: Option<Arc<dyn cog_core::EventStore>>,
    ) -> Self {
        Self {
            orchestrator,
            timeout_secs,
            poll_interval_secs,
            metrics,
            events,
        }
    }

    async fn record_triage(&self, arrival: Option<&str>, task_id: &str) {
        let (Some(events), Some(arrival)) = (self.events.as_ref(), arrival) else {
            return;
        };
        for event in cog_core::intent_triaged_events(
            std::slice::from_ref(&arrival.to_string()),
            "task",
            "promotion eval A/B submitted as a task",
            task_id,
            "promotion-eval",
            chrono::Utc::now(),
        ) {
            if let Err(e) = events.append(event).await {
                warn!(task_id, error = %e, "promotion eval triage fact did not land");
                break;
            }
        }
    }

    /// 对一条待晋升变更跑当次 A/B，并把结局写进读数面。
    ///
    /// 没有来源（不知道提交在哪个 git 目录、是哪个 rev）就没有可重跑的对象，
    /// 记 `Unavailable` 而不拦——这一格是「门没测」，不是「门判了回归」。
    pub(crate) async fn evaluate(
        &self,
        change_id: &str,
        source: Option<&PromotionSource>,
    ) -> PromotionEvalOutcome {
        let Some(source) = source else {
            let outcome = PromotionEvalOutcome::Unavailable;
            self.report(&outcome).await;
            return outcome;
        };
        let goal = format!(
            "Run the fixed evaluation suite twice to check whether change `{change_id}` \
             (commit {rev}) improves or regresses behavior against its parent commit.\n\n\
             Working git repository (contains both commits): {repo}\n\n\
             Procedure:\n\
             1. Create a temporary git worktree at the PARENT commit {rev}^, build there, \
             and run the project's standard fixed eval task set; record outcomes as `before`. \
             Remove the temporary worktree afterwards.\n\
             2. Create a temporary git worktree at {rev}, build there, and run the SAME eval \
             task set; record outcomes as `after`. Remove it afterwards.\n\
             Do NOT commit anything in either worktree.\n\
             3. If no eval suite exists for this component, report applicable=false.\n\n\
             Return ONLY a JSON object:\n\
             {{\"applicable\": true, \"before\": [{{\"task_id\": \"...\", \"success\": \
             true, \"latency_ms\": 0, \"cost_tokens\": 0}}], \"after\": [...], \
             \"note\": \"\"}}",
            repo = source.repo.display(),
            rev = source.rev,
        );
        let mut task = promotion_eval_task(change_id, &source.rev, &source.repo, self.timeout_secs);
        task.action_planner_meta = Some(verified_meta(
            "Promotion eval A/B; route to the sandbox evolution agent",
        ));
        let task_id = task.id.clone();
        let mut arrival: Option<String> = None;
        if let Some(events) = self.events.as_ref() {
            let event_id = events.next_event_id();
            let row = cog_core::IntentRow::new("promotion-eval", "promotion-eval", "", &goal, None);
            if events
                .append(cog_core::intent_received_event(&row, &event_id))
                .await
                .is_ok()
            {
                task.input["intent_id"] = serde_json::json!(event_id);
                arrival = Some(event_id);
            }
        }

        let submitted =
            submit_and_wait(&self.orchestrator, self.poll_interval_secs, task, goal).await;
        if let Ok(_) = &submitted {
            self.record_triage(arrival.as_deref(), &task_id).await;
        }
        let completed = match submitted {
            Ok(Ok(t)) => t,
            Ok(Err(reason)) => {
                debug!(change_id = %change_id, reason = %reason, "promotion eval task did not complete");
                let outcome = PromotionEvalOutcome::Unavailable;
                self.report(&outcome).await;
                return outcome;
            }
            Err(e) => {
                warn!(change_id = %change_id, error = %e, "promotion eval submit failed");
                let outcome = PromotionEvalOutcome::Unavailable;
                self.report(&outcome).await;
                return outcome;
            }
        };

        let result = completed.result.unwrap_or_else(|| serde_json::json!({}));
        let outcome = match compare_result(&result) {
            CompareOutcome::NotApplicable => PromotionEvalOutcome::NotApplicable,
            CompareOutcome::Unreadable(r) => PromotionEvalOutcome::Unreadable(r),
            CompareOutcome::Measured(cmp, after) => {
                PromotionEvalOutcome::Measured(cmp.verdict, comparison_summary(&cmp, &after))
            }
        };
        self.report(&outcome).await;
        outcome
    }

    /// 把这道门交上去、如今已经没人等的行收回来，答收起几条。
    ///
    /// 等待超时的那条路自己会收回行；收不回的只有一种：等它的进程在等待结束前就
    /// 没了，于是那行留在 `Pending` 上，没有第二处会再来读它。这道门是那个 id 前缀
    /// 唯一的写者，所以清点这个命名空间是它自己的事，不该留给人在库里找。
    ///
    /// 走的是循环而不是启动那一趟：一次重启可能落在行还年轻的时候，那一趟会正确地
    /// 放过它，而下一次重启也许要几天之后——中间这段时间里，那行既没人等、也没人清。
    pub(crate) async fn withdraw_abandoned(&self) -> SFResult<usize> {
        let now = chrono::Utc::now();
        let mut withdrawn = 0usize;
        // 读不到图时这一趟不能答「收走 0 条」：那句与「图上真没有孤儿」逐字同形，
        // 而孤儿行不会自己消失，下一拍还得再清。把错误交出去，让调用方说出来。
        let tasks = self
            .orchestrator
            .get_all_tasks_checked()
            .await
            .map_err(|e| {
                SFError::Internal(format!(
                    "the task graph could not be read, so no abandoned A/B row was withdrawn \
                 this pass: {e}"
                ))
            })?;
        for task in tasks {
            if !is_abandoned_promotion_eval(&task, now) {
                continue;
            }
            match self.orchestrator.cancel_task(&task.id).await {
                Ok(_) => {
                    withdrawn += 1;
                    // 默认可见级别：收走一行是个罕见的、属于运维面的事件，而它同时
                    // 解释了「图上少了一行」——只在 debug 留痕，读日志的人分不出
                    // 「这行被收回去了」与「它从来没存在过」。
                    info!(
                        task_id = %task.id,
                        since = %task.updated_at,
                        "promotion eval: withdrew an A/B row whose wait is over; nothing was \
                         reading it"
                    );
                }
                Err(e) => warn!(
                    task_id = %task.id,
                    error = %e,
                    "promotion eval: an abandoned A/B row could not be withdrawn"
                ),
            }
        }
        if withdrawn > 0 {
            info!(withdrawn, "promotion eval: abandoned A/B rows withdrawn");
        }
        Ok(withdrawn)
    }

    async fn report(&self, outcome: &PromotionEvalOutcome) {
        report_eval_gate_outcome(&self.metrics, outcome.cell(), EvalGateSite::Promotion).await;
    }
}

/// 提交任务给主流程并轮询至终态。`Completed` 返回任务本身（带 result），
/// `Failed`/`Cancelled`/超时返回原因文本。移植侧与晋升侧共用这一份提交等待。
/// 这道门给自己那行起的 id 前缀。
///
/// 这个命名空间只有这道门往里写，所以也只有它能把里面的行收回来：一行还挂在
/// 图上、而等它的那次等待已经不在了，图上没有任何别的读者分得出来。
pub const PROMOTION_EVAL_ID_PREFIX: &str = "promotion-eval-";

/// The row whose run is this change's A/B, as filed.
///
/// Public so a contract test can put it in front of the dispatcher's own
/// question. The row has to state what would close it: a work package that does
/// not is never started (`ready_queue::is_dispatchable_work`), which keeps it
/// safely pending and visible on the board — and also means this gate never
/// runs while its outcome keeps reading `Unavailable`, the same word written
/// when the gate was never asked at all. Two very different facts, one cell.
pub fn promotion_eval_task(change_id: &str, rev: &str, repo: &Path, timeout_secs: u64) -> Task {
    let mut task = Task::new(
        format!("{PROMOTION_EVAL_ID_PREFIX}{}", sanitize_ref(change_id)),
        TaskType::Custom("promotion_eval".into()),
        serde_json::json!({
            (cog_core::INPUT_EVOLUTION_MODE): "promotion",
            (cog_core::INPUT_TASK_KIND): "promotion_eval",
            "change_id": change_id,
            "rev": rev,
            "repo": repo.display().to_string(),
        }),
    );
    task.declared_duration_seconds = timeout_secs;
    task.add_how_it_ends(promotion_eval_acceptance(change_id, rev));
    task
}

/// 一行从没被认领过的门行，多久算孤儿。
///
/// 这里用一个钟是**可以的**，因为它收的不是一件活：`Pending`/`Scheduled` 上没有
/// 任何进程在跑，收掉它不杀任何正在干的事，丢的只是那一行。它也不再用等待方的
/// 上限来算——等待方已经不再有上限了（等的人等到终态为止），所以「等了多久」这
/// 个读数在这个进程里已经不存在；留下的问题只是「这一行是不是被丢下了」，而这
/// 与一件活跑了多久无关。
// cap: fixed — 只收从没被认领过的行，收掉不杀任何在跑的活；这个数只回答「放这么久还没人认领就是孤儿」
// keep: 删掉后从没被认领的行永远占着队列，孤儿没有被收掉的时刻；由「放这么久没人认领就是孤儿」兜住
pub const ABANDONED_PROMOTION_EVAL_GRACE: Duration = Duration::from_secs(7200);

/// 这一行是不是这道门交上去、而再没有人会来读的行。
///
/// 判据只剩一条：它从没被认领过，而且比 [孤儿宽限] 更久没动过。
pub fn is_abandoned_promotion_eval(task: &Task, now: chrono::DateTime<chrono::Utc>) -> bool {
    if !task.id.starts_with(PROMOTION_EVAL_ID_PREFIX) {
        return false;
    }
    if !matches!(task.status, TaskStatus::Pending | TaskStatus::Scheduled) {
        return false;
    }
    let grace = chrono::Duration::from_std(ABANDONED_PROMOTION_EVAL_GRACE)
        .unwrap_or_else(|_| chrono::Duration::seconds(i64::MAX / 1000));
    task.updated_at + grace < now
}

/// What closes one promotion-eval row.
///
/// The requirement belongs to the change, not to this run: it is met when the
/// answer is on the record in a shape the gate can read back — both sides of the
/// A/B, or a stated `applicable: false`. A run that ends having said neither
/// leaves the gate with nothing to judge, and a row read by status cannot tell
/// that apart from a change that was never measured.
pub fn promotion_eval_acceptance(change_id: &str, rev: &str) -> String {
    format!(
        "变更 {change_id} 在 {rev} 上的 A/B 结局落成一条可取的判决：交回来的 JSON 里 \
         applicable=false 时写清这个组件没有可跑的固定评测集，否则 before 与 after 各是一组\
         带 task_id 与 success 的用例记录——而不是这次运行自己报完成"
    )
}

pub(crate) async fn submit_and_wait(
    orch: &Arc<dyn OrchestratorControl>,
    poll_interval_secs: u64,
    task: Task,
    goal: String,
) -> SFResult<Result<Task, String>> {
    let task_id = task.id.clone();
    // 图里同 id 的旧行会吃掉这一次提交：`add_tasks_batch` 撞上已有的 id 一律跳过，
    // 不读新交上去的那一份。上一次尝试留下的终态行（超时被收回、或失败）说的正是
    // 「那次没有答案」；让它挡在这里，同一个变更就再也跑不成 A/B，而且读起来是
    // 「门没跑」而不是「门被一行旧记录挡住了」。
    // 读不到时不能当成「没有旧行挡着」：那一行可能还在，而提交撞上已有 id 会被
    // 当重投跳过——这一次 A/B 就静默地没跑，读起来像「门没跑」。
    let held = orch.get_task_checked(&task_id).await.map_err(|e| {
        SFError::Internal(format!(
            "the row that might hold {task_id} could not be read: {e}"
        ))
    })?;
    if let Some(held) = held {
        if matches!(held.status, TaskStatus::Cancelled | TaskStatus::Failed) {
            if let Err(e) = orch.delete_task(&task_id).await {
                warn!(
                    task_id = %task_id,
                    error = %e,
                    "promotion eval: an attempt that already ended is holding this id; \
                     the new run will be skipped as a redelivery"
                );
            }
        }
    }
    let ids = orch
        .submit_goal_auto(&goal, vec![task])
        .await
        .map_err(|e| SFError::Internal(format!("submit task {task_id} failed: {e}")))?;
    let id = ids.into_iter().next().unwrap_or(task_id);

    // 等到这一行有终态为止，不设等待上限：一件活结不结束由它自己（回收判据读的
    // 是持有者租约与它上次动的时间）回答。等待方按秒数把它收走，收的是一件可能
    // 正在干活的活——那正是这里删掉的那个东西。
    loop {
        // 等待方没有钟：把「读不到」当成「还在跑」就是无上限地等下去，而那条
        // 活可能早就结束了。读不到就当场按读不到回去。
        let polled = orch.get_task_checked(&id).await.map_err(|e| {
            SFError::Internal(format!("promotion eval row {id} could not be read: {e}"))
        })?;
        if let Some(t) = polled {
            match t.status {
                TaskStatus::Completed => return Ok(Ok(t)),
                TaskStatus::Failed => {
                    return Ok(Err(format!("failed: {}", t.error.unwrap_or_default())))
                }
                TaskStatus::Cancelled => return Ok(Err("cancelled".into())),
                _ => {}
            }
        }
        tokio::time::sleep(Duration::from_secs(poll_interval_secs)).await;
    }
}

fn verified_meta(note: &str) -> ActionPlannerMeta {
    ActionPlannerMeta {
        verified: true,
        version: Some("1.0.0".into()),
        note: Some(note.into()),
        source: Some(ActionPlannerSource::UserProvided),
        confidence: None,
        timestamp: Some(chrono::Utc::now()),
    }
}

/// 任务 id / 文件名安全化：只留 [A-Za-z0-9-_]。
fn sanitize_ref(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// 图里只放这道门自己交上去的行；答得出「那行现在什么样」，并记下每一次收回。
    #[derive(Default)]
    struct GateGraph {
        tasks: Mutex<HashMap<String, Task>>,
        cancelled: Mutex<Vec<String>>,
        deleted: Mutex<Vec<String>>,
        /// 读第一次之后把这一行推到终态：模拟「活自己结束了」。等待方不再有钟，
        /// 所以测试里让它结束的必须是活本身，而不是等待方的耐心。
        finish_on_first_read: Mutex<Option<TaskStatus>>,
        /// 图读失败：问什么都答「读不到」，与「图上没有这一行」分开。
        unreadable: Mutex<bool>,
        /// 这一次提交落图之后把图推成读不到：模拟提交与轮询之间库坏掉。
        unreadable_after_submit: Mutex<bool>,
    }

    fn pending_row(id: &str, since: chrono::DateTime<chrono::Utc>) -> Task {
        let mut task = Task::new(
            id.to_string(),
            TaskType::Custom("promotion_eval".into()),
            serde_json::json!({}),
        );
        task.status = TaskStatus::Pending;
        task.created_at = since;
        task.updated_at = since;
        task
    }

    #[async_trait::async_trait]
    impl OrchestratorControl for GateGraph {
        async fn submit_goal(&self, _goal: &str, _tasks: Vec<Task>) -> SFResult<()> {
            Ok(())
        }
        async fn submit_goal_auto(&self, _goal: &str, tasks: Vec<Task>) -> SFResult<Vec<String>> {
            let mut ids = Vec::new();
            for task in tasks {
                // 与真编排器同一条规矩：已有的 id 一律当重投跳过，新交的那份不读。
                let mut held = self.tasks.lock().unwrap();
                if held.contains_key(&task.id) {
                    continue;
                }
                ids.push(task.id.clone());
                held.insert(task.id.clone(), task);
            }
            if *self.unreadable_after_submit.lock().unwrap() {
                *self.unreadable.lock().unwrap() = true;
            }
            Ok(ids)
        }
        async fn assign_task(&self, _task_id: &str, _agent_id: &str) -> SFResult<()> {
            unimplemented!()
        }
        async fn add_task(&self, _task: Task) -> SFResult<()> {
            unimplemented!()
        }
        async fn crew_can_retry(&self, _task_ids: &[String]) -> bool {
            false
        }
        async fn crew_retry_all(&self, _task_ids: &[String]) -> usize {
            0
        }
        async fn get_ready_tasks(&self) -> Vec<Task> {
            vec![]
        }
        async fn get_all_tasks(&self) -> Vec<Task> {
            self.tasks.lock().unwrap().values().cloned().collect()
        }
        async fn get_all_tasks_checked(&self) -> SFResult<Vec<Task>> {
            if *self.unreadable.lock().unwrap() {
                return Err(SFError::Database("mock graph cannot be read".into()));
            }
            Ok(self.get_all_tasks().await)
        }
        async fn push_to_dlq(&self, _task_id: &str, _error: String) -> SFResult<bool> {
            unimplemented!()
        }
        async fn retry_task(&self, _task_id: &str) -> SFResult<()> {
            unimplemented!()
        }
        async fn dlq_len(&self) -> SFResult<usize> {
            unimplemented!()
        }
        async fn start_task(&self, _task_id: &str) -> SFResult<()> {
            unimplemented!()
        }
        async fn complete_task(
            &self,
            _task_id: &str,
            _result: serde_json::Value,
        ) -> SFResult<Vec<String>> {
            unimplemented!()
        }
        async fn fail_task(
            &self,
            _task_id: &str,
            _error: String,
            _cause: Option<cog_core::UpstreamFailure>,
        ) -> SFResult<(bool, Vec<String>, bool)> {
            unimplemented!()
        }
        async fn fail_task_after(
            &self,
            _task_id: &str,
            _error: String,
            _cause: Option<cog_core::UpstreamFailure>,
            _retry_after_secs: Option<u64>,
        ) -> SFResult<(bool, Vec<String>, bool)> {
            unimplemented!()
        }
        async fn cancel_task(&self, task_id: &str) -> SFResult<Vec<String>> {
            self.cancelled.lock().unwrap().push(task_id.to_string());
            if let Some(task) = self.tasks.lock().unwrap().get_mut(task_id) {
                task.status = TaskStatus::Cancelled;
            }
            Ok(vec![])
        }
        async fn get_task(&self, task_id: &str) -> Option<Task> {
            let mut held = self.tasks.lock().unwrap();
            let task = held.get_mut(task_id)?;
            // 只推还没到终态的行：提交前那次「旧行挡没挡住 id」的读不该把这一次
            // 的结局提前用掉。
            if matches!(task.status, TaskStatus::Pending | TaskStatus::Scheduled) {
                let mut knob = self.finish_on_first_read.lock().unwrap();
                if let Some(status) = *knob {
                    task.status = status;
                    *knob = None;
                }
            }
            Some(task.clone())
        }
        async fn get_task_checked(&self, task_id: &str) -> SFResult<Option<Task>> {
            if *self.unreadable.lock().unwrap() {
                return Err(SFError::Database(format!(
                    "mock graph cannot answer for {task_id}"
                )));
            }
            Ok(self.get_task(task_id).await)
        }
        async fn schedule_task(&self, _task_id: &str) -> SFResult<()> {
            unimplemented!()
        }
        async fn check_timeouts(&self) -> Vec<(String, bool, Vec<String>, bool)> {
            vec![]
        }
        async fn get_dependents(&self, _task_id: &str) -> Option<Vec<Task>> {
            None
        }
        async fn get_dependencies(&self, _task_id: &str) -> Option<Vec<Task>> {
            None
        }
        async fn get_graph(&self) -> (Vec<Task>, Vec<(String, String)>) {
            (self.get_all_tasks().await, vec![])
        }
        async fn delete_task(&self, task_id: &str) -> SFResult<()> {
            self.deleted.lock().unwrap().push(task_id.to_string());
            self.tasks.lock().unwrap().remove(task_id);
            Ok(())
        }
        async fn all_completed(&self) -> bool {
            false
        }
        async fn replay_dlq(&self, _task_id: &str) -> SFResult<bool> {
            unimplemented!()
        }
    }

    /// 等待方不再有钟：活怎么结束由活自己回答，等待方只把它读回来，不把还在跑的
    /// 那一行收走。收走一条正在干活的活，丢掉的是它已经付过的全部功夫。
    #[tokio::test]
    async fn a_wait_ends_on_the_rows_own_ending_and_takes_nothing_back() {
        let graph = Arc::new(GateGraph::default());
        *graph.finish_on_first_read.lock().unwrap() = Some(TaskStatus::Cancelled);
        let row = promotion_eval_task(
            "change-ledger-abc",
            "deadbeef",
            Path::new("/workspace/cogneva"),
            900,
        );

        let orch: Arc<dyn OrchestratorControl> = graph.clone();
        let outcome = submit_and_wait(&orch, 0, row.clone(), "goal".into()).await;

        assert!(
            matches!(outcome, Ok(Err(_))),
            "终态行要以理由回来，不是以一条任务回来"
        );
        assert!(
            graph.cancelled.lock().unwrap().is_empty(),
            "等待方把一行收走了：那一行可能还在干活"
        );
    }

    /// 上一次尝试已经终态的行会占住这个 id：提交撞上已有 id 一律跳过，于是这一次
    /// 提交什么都没交上去，等的还是那条旧行。它得先让开。
    #[tokio::test]
    async fn an_attempt_that_already_ended_does_not_hold_the_id_against_the_next_one() {
        let graph = Arc::new(GateGraph::default());
        let row = promotion_eval_task(
            "change-ledger-abc",
            "deadbeef",
            Path::new("/workspace/cogneva"),
            900,
        );
        let mut ended = row.clone();
        ended.status = TaskStatus::Cancelled;
        graph.tasks.lock().unwrap().insert(ended.id.clone(), ended);
        *graph.finish_on_first_read.lock().unwrap() = Some(TaskStatus::Cancelled);

        let orch: Arc<dyn OrchestratorControl> = graph.clone();
        cog_core::ignore_lost!(submit_and_wait(&orch, 0, row.clone(), "goal".into()).await);

        assert_eq!(
            *graph.deleted.lock().unwrap(),
            vec![row.id.clone()],
            "旧行没让开，这一次提交会被当成重投跳过"
        );
        // 让开之后这一次真的交上去了，图上才会又出现这一行。
        assert!(
            graph.tasks.lock().unwrap().contains_key(&row.id),
            "这一次的提交没有落到图上"
        );
    }

    /// 生产上那条真的行：2026-11-01 交上去，等它的进程在等待结束前就没了，
    /// 于是它一直停在 `Pending`。
    #[test]
    fn a_row_left_by_a_wait_that_is_gone_reads_as_abandoned() {
        let now = chrono::Utc::now();
        let row = pending_row(
            "promotion-eval-change-ledger-ec0fc6a8c301bbf3-6862a991a1ff",
            now - chrono::Duration::hours(20),
        );
        assert!(
            is_abandoned_promotion_eval(&row, now),
            "孤儿宽限 7200 秒，而这行已经在图上没人认领地停了 20 小时"
        );
    }

    /// 三条反例：还在等的、已经终态的、别人的行，都不许被收走。
    #[test]
    fn only_rows_this_gate_filed_and_no_longer_waits_on_are_abandoned() {
        let now = chrono::Utc::now();
        let fresh = pending_row("promotion-eval-change-ledger-new", now);
        assert!(
            !is_abandoned_promotion_eval(&fresh, now),
            "刚落地的行还在孤儿宽限之内"
        );

        let mut done = pending_row(
            "promotion-eval-change-ledger-old",
            now - chrono::Duration::hours(20),
        );
        done.status = TaskStatus::Completed;
        assert!(
            !is_abandoned_promotion_eval(&done, now),
            "终态的行不是没人等，是已经等到了"
        );

        let foreign = pending_row("some-other-work", now - chrono::Duration::hours(20));
        assert!(
            !is_abandoned_promotion_eval(&foreign, now),
            "不是这道门交上去的行，轮不到这道门来收"
        );
    }

    /// 这一趟只收没人等的，别的一行都不碰。
    #[tokio::test]
    async fn the_sweep_withdraws_only_the_rows_no_one_is_waiting_on() {
        let graph = Arc::new(GateGraph::default());
        let now = chrono::Utc::now();
        let stale = pending_row(
            "promotion-eval-change-ledger-ec0fc6a8c301bbf3-6862a991a1ff",
            now - chrono::Duration::hours(20),
        );
        let fresh = pending_row("promotion-eval-change-ledger-new", now);
        let foreign = pending_row("some-other-work", now - chrono::Duration::hours(20));
        for row in [&stale, &fresh, &foreign] {
            graph
                .tasks
                .lock()
                .unwrap()
                .insert(row.id.clone(), row.clone());
        }

        let orch: Arc<dyn OrchestratorControl> = graph.clone();
        let eval = PromotionEval::new(orch, DEFAULT_EVAL_TIMEOUT_SECS, 1, None, None);
        let withdrawn = eval.withdraw_abandoned().await.unwrap();

        assert_eq!(withdrawn, 1, "收走的条数不对");
        assert_eq!(*graph.cancelled.lock().unwrap(), vec![stale.id.clone()]);
    }

    /// 清扫读不到图时不能答「收走 0 条」：那句与「图上真没有孤儿」逐字同形，而
    /// 孤儿行不会自己消失，下一拍还得再清。
    #[tokio::test]
    async fn a_sweep_that_cannot_read_the_graph_withdraws_nothing_and_says_so() {
        let graph = Arc::new(GateGraph::default());
        let stale = pending_row(
            "promotion-eval-change-ledger-ec0fc6a8c301bbf3-6862a991a1ff",
            chrono::Utc::now() - chrono::Duration::hours(20),
        );
        graph.tasks.lock().unwrap().insert(stale.id.clone(), stale);
        *graph.unreadable.lock().unwrap() = true;

        let orch: Arc<dyn OrchestratorControl> = graph.clone();
        let eval = PromotionEval::new(orch, DEFAULT_EVAL_TIMEOUT_SECS, 1, None, None);
        let outcome = eval.withdraw_abandoned().await;

        assert!(outcome.is_err(), "读不到图被答成了「这一趟收走 0 条」");
        assert!(
            graph.cancelled.lock().unwrap().is_empty(),
            "图都没读到，却动了行"
        );
    }

    /// 提交前那一读读不到时，别把一行可能还在的旧记录当成没有：交上去撞上已有
    /// id 会被当重投跳过，这一次 A/B 就静默地没跑。
    #[tokio::test]
    async fn an_attempt_that_cannot_be_read_is_not_submitted_over() {
        let graph = Arc::new(GateGraph::default());
        *graph.unreadable.lock().unwrap() = true;
        let row = promotion_eval_task(
            "change-ledger-abc",
            "deadbeef",
            Path::new("/workspace/cogneva"),
            900,
        );

        let orch: Arc<dyn OrchestratorControl> = graph.clone();
        let outcome = submit_and_wait(&orch, 0, row.clone(), "goal".into()).await;

        assert!(outcome.is_err(), "读不到却照样提交了");
        assert!(
            graph.tasks.lock().unwrap().is_empty(),
            "读不到的那一行可能还在，却又交了一次"
        );
    }

    /// 轮询里读不到时当场按读不到回去：等待方没有钟，把读失败当成「还在跑」
    /// 就是无上限地等下去。
    #[tokio::test]
    async fn a_poll_that_cannot_read_the_row_answers_instead_of_waiting() {
        let graph = Arc::new(GateGraph::default());
        *graph.unreadable_after_submit.lock().unwrap() = true;
        let row = promotion_eval_task(
            "change-ledger-abc",
            "deadbeef",
            Path::new("/workspace/cogneva"),
            900,
        );

        let orch: Arc<dyn OrchestratorControl> = graph.clone();
        let outcome = submit_and_wait(&orch, 0, row.clone(), "goal".into()).await;

        assert!(outcome.is_err(), "读不到那一行，却把它继续当成还在跑");
    }
}

/// 判词与落地结果的分歧：**evaluator 说行、落地却否**（以及反过来）各有多少。
///
/// 只看分歧率没有用——它把「evaluator 太松」与「evaluator 太严」加成一个数，而两者
/// 要做的活相反。所以这里成对给出，并且把「判过、落地结果还不知道」的那一档单独
/// 列出来：它既不是分歧，也不是一致，把它算进分母会让率随未完成的比例漂移。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Disagreement {
    /// 两处都说行。
    pub agreed_pass: u64,
    /// evaluator 说行、落地判否。
    pub evaluator_looser: u64,
    /// evaluator 说否、落地判行。
    pub evaluator_stricter: u64,
    /// 判过、落地结果还不知道：不进分母。
    pub undecided: u64,
}

impl Disagreement {
    /// 分歧率的分母：两处都有结论的那些。
    pub fn decided(&self) -> u64 {
        self.agreed_pass + self.evaluator_looser + self.evaluator_stricter
    }

    /// 分歧率；没有已决的样本时是 `None`——「一个都没判过」和「一个都没分歧」不是
    /// 同一个数，前者用 0 表示会让判据在空样本上永远绿。
    pub fn rate(&self) -> Option<f64> {
        let decided = self.decided();
        if decided == 0 {
            return None;
        }
        Some((self.evaluator_looser + self.evaluator_stricter) as f64 / decided as f64)
    }
}

#[cfg(test)]
mod disagreement_tests {
    use super::*;

    /// 两个方向分开数：率一样、要做的事不同。
    #[test]
    fn the_two_directions_are_counted_apart() {
        let loose = Disagreement {
            agreed_pass: 8,
            evaluator_looser: 2,
            evaluator_stricter: 0,
            undecided: 0,
        };
        let strict = Disagreement {
            agreed_pass: 8,
            evaluator_looser: 0,
            evaluator_stricter: 2,
            undecided: 0,
        };
        assert_eq!(loose.rate(), strict.rate());
        assert_ne!(loose, strict);
    }

    /// 没结论的那些不进分母：进的话，率会随「还没落地」的比例漂移。
    #[test]
    fn undecided_rows_stay_out_of_the_denominator() {
        let d = Disagreement {
            agreed_pass: 1,
            evaluator_looser: 1,
            evaluator_stricter: 0,
            undecided: 98,
        };
        assert_eq!(d.decided(), 2);
        assert_eq!(d.rate(), Some(0.5));
    }

    /// 空样本没有率：0 会让判据在没东西可判时永远是绿的。
    #[test]
    fn an_empty_sample_has_no_rate() {
        assert_eq!(Disagreement::default().rate(), None);
    }
}
