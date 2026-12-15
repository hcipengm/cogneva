//! Observable implementation for cog-collaboration.
//! Exposes D8 (Multi-Agent Collaboration) raw metrics.

use crate::squad::classify;
use async_trait::async_trait;
use cog_core::observability::{DimensionSpec, Observable, RawMetric, TraceFragment};
use cog_core::SFResult;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

/// The chart rule that reads the routing series this module publishes.
///
/// Named here, next to the producer, so the gate that checks the rule selects on
/// tiers this build actually writes has one place to find the name — a rule
/// renamed in the chart and not here would silently stop being checked.
pub const ROUTING_DECLARATION_FACE_GONE_RULE: &str = "routing_declaration_face_gone";

static GLOBAL: OnceLock<Arc<CollaborationObservable>> = OnceLock::new();

/// 自审的判定取值域。四个值都是结局，不是过程，而且**每一份产物都落进其中一格**：
/// 有没有花钱调用模型是 `decided_by` 说的，不是这一格说的。
///
/// `pass`：这一笔原样交回调用方。可能是模型判过（`decided_by="model"`），也可能
/// 是第一段固定程序在花调用之前就判过的（`decided_by` 写着那条理由）。合在一格
/// 里，是因为对调用方而言它们是同一个结局——**不审即过也是自审下的一个判**，
/// 分成两族就得由读的人自己把两族加起来，而加漏一族的那张面板看不出自己漏了。
/// `need_revision`：模型判过，有条目没满足，判词交回调用方自己的重做路径。
/// `not_judged`：没有可判的产物。`failed` 是一次都答不上来的自审——只按成功发布
/// 结局的族没有失败面，它会与「没有自审」在读数上完全同形。
///
/// **`upstream_unavailable` 记 `not_judged`，不记 `pass`**：把它算成通过，会让上游
/// 挂掉的那一小时在「通过率」上变好，而读数在系统更坏时变好是最坏的一种读错。
pub const SELF_REVIEW_VERDICT_PASS: &str = "pass";
pub const SELF_REVIEW_VERDICT_NEED_REVISION: &str = "need_revision";
pub const SELF_REVIEW_VERDICT_FAILED: &str = "failed";
pub const SELF_REVIEW_VERDICT_NOT_JUDGED: &str = "not_judged";

/// 判据面：自审这次比对有没有外部判据（配置里的 spec、best_practices，或调用点
/// 交上来的任务说明）。`absent` 不是错误态，是「这次打分的输入只有它自己上一步
/// 写出来的文本」——分数能不能被反驳，全看这一格。`not_asked`：没有问模型，
/// 判据面没被使用——它与 `absent` 不同，后者是问了、但没有外部判据可给。
pub const SELF_REVIEW_CRITERIA_DECLARED: &str = "declared";
pub const SELF_REVIEW_CRITERIA_ABSENT: &str = "absent";
pub const SELF_REVIEW_CRITERIA_NOT_ASKED: &str = "not_asked";

/// 判决是谁下的。`model` 是唯一花了调用的那一格；其余四格都是第一段固定程序
/// 在花调用之前就下了结论，四个理由各自成闭集取值，因为它们要求四种不同的处置
/// （上游要看、开关是人开的、自进化按记录不审、程序判据已经判过同一份产物）。
///
/// `upstream_unavailable`：actor 自己都没到上游，输出是占位符——省下的是两次
/// 注定无效的调用（判据：输出来自 fallback 分支）。`disabled`：这段输出整个
/// 不属于自审覆盖的面（配置没开）。`self_evolution`：自进化产出按记录在案的
/// 理由不审（推理型模型会吐自然语言，改写步会挂满超时）。`program_judged`：
/// 这份产物在它被交给的那条循环里已经由程序判据逐条判过，判词还会回到下一轮；
/// 同一个产物用第二个模型再判一遍，买到的是同一份判断。
///
/// 这四个字符串同时是持久化省单（`cog_llm_skip.reason`）的取值：同一笔省下的
/// 调用，实时面与落库面用同一个词命名。
pub const SELF_REVIEW_DECIDED_BY_MODEL: &str = "model";
pub const SELF_REVIEW_DECIDED_BY_UPSTREAM_UNAVAILABLE: &str = "upstream_unavailable";
pub const SELF_REVIEW_DECIDED_BY_DISABLED: &str = "disabled";
pub const SELF_REVIEW_DECIDED_BY_SELF_EVOLUTION: &str = "self_evolution";
pub const SELF_REVIEW_DECIDED_BY_PROGRAM_JUDGED: &str = "program_judged";

/// The two ends of a revision step inside a self-review that did run. Both
/// cells answer a question the verdict cannot: a review that ended in
/// `need_revision` with the text unchanged is a review the loop could stop at,
/// and the pair (a revision that rewrote the text, one that rewrote nothing)
/// is what separates "the loop stops when rewriting buys nothing" from "the
/// loop never reached its second iteration".
pub const SELF_REVIEW_REVISION_CHANGED: &str = "changed";
pub const SELF_REVIEW_REVISION_UNCHANGED: &str = "unchanged";

/// A review configured judge-only reached `need_revision` and bought no rewrite.
///
/// Its own cell rather than `unchanged`: that one counts a rewrite that handed
/// the text back as it found it, which is a call that was paid for. Folding the
/// two together would make the saving this mode exists to make read as a
/// rewrite that kept failing to rewrite.
pub const SELF_REVIEW_REVISION_JUDGED_ONLY: &str = "judged_only";

/// How the pipeline's independent-review gate ended for one authoring verdict.
///
/// The gate is a second evaluator call asked to confirm a `Pass`, and it is the
/// fattest prompt in the chain. Two of these cells are verdicts, two are
/// savings, and one is the failure face of the call itself. All five are needed
/// together: a `rejected` count on its own says nothing about how often the
/// second call was not spent, and a series with only the two verdicts cannot be
/// told from a deleted call site, because a call that never happens writes no
/// cell at all.
///
/// `not_asked_no_prior_verdict` is the saving: the gate asks a fresh judge to
/// confirm a verdict the authoring evaluator reached while holding no history at
/// all, and in that case the reviewer's request would be byte-identical to the
/// author's — same task, plan, generation, criteria and (empty) history. A
/// verdict cannot be independent of a question that was never asked differently.
/// `not_asked_disabled` is the same skip for the other reason: the gate is
/// configured off in this deployment.
///
/// `not_answered` is what the call itself bought when it failed: the reviewer
/// was paid and returned no verdict, so the `Pass` it was asked to confirm
/// stands with nothing behind it. It is neither a verdict nor a saving, and
/// without it that call would be visible only as a run that ended early.
///
/// Both PGE executors hold this gate (the retry pipeline and the roundtable) and
/// both write here. The cells name the outcome, not the executor: a deployment
/// runs one of the two for a given task, and the count of times the fat call was
/// not spent is the same question either way. What they cover is the gate's own
/// decisions, taken where its premise holds — a `Pass` in hand. An attempt or a
/// round that never produced one does not reach the gate and writes nothing
/// here; those are counted by the attempt and round readings, and summing these
/// cells is not a count of attempts.
pub const INDEPENDENT_REVIEW_AGREED: &str = "agreed";
pub const INDEPENDENT_REVIEW_REJECTED: &str = "rejected";
pub const INDEPENDENT_REVIEW_NOT_ANSWERED: &str = "not_answered";
pub const INDEPENDENT_REVIEW_NOT_ASKED_NO_PRIOR_VERDICT: &str = "not_asked_no_prior_verdict";
pub const INDEPENDENT_REVIEW_NOT_ASKED_DISABLED: &str = "not_asked_disabled";
/// 复核这一问已经被完成判取代：管线的第三段本身就是“对着终态读树”的另一次
/// 调用，再买一次同题复核对同一份字节再答一遍，答的还是同一件事。
pub const INDEPENDENT_REVIEW_NOT_ASKED_SUPERSEDED: &str = "not_asked_superseded";

/// Every cell of the independent-review outcome, published at zero as well. See
/// [`INDEPENDENT_REVIEW_AGREED`].
pub const INDEPENDENT_REVIEW_OUTCOMES: [&str; 6] = [
    INDEPENDENT_REVIEW_AGREED,
    INDEPENDENT_REVIEW_REJECTED,
    INDEPENDENT_REVIEW_NOT_ANSWERED,
    INDEPENDENT_REVIEW_NOT_ASKED_NO_PRIOR_VERDICT,
    INDEPENDENT_REVIEW_NOT_ASKED_DISABLED,
    INDEPENDENT_REVIEW_NOT_ASKED_SUPERSEDED,
];

/// What the roundtable's moderator was asked, and what it decided.
///
/// The moderator is consulted at the end of every round that did not reach
/// consensus, and it is the one role handed the whole debate: one full
/// iteration per round, so the document it reads grows with the run. Four of
/// these cells are its decisions. `not_asked_disabled` counts the rounds where
/// no moderator was configured at all, and `unreadable` counts the rounds where
/// one was asked and no decision came back — the call failed, or it answered
/// in words the parser does not recognise as one of the four. Both are the
/// reason the decision cells are readable: a deployment without a moderator and
/// a moderator that answered nothing write no decision cell, which is
/// indistinguishable from a round the moderator chose to continue unless the
/// two skips have cells of their own.
///
/// `unreadable` is not `continue`. A round that carried on because nobody could
/// read the answer is not a round the moderator approved; filing it under
/// `continue` would report a decision nobody made, and would hide a moderator
/// that is failing or ignoring its contract behind the cell that means "keep
/// going".
///
/// Summed over a debate, the cells also count rounds: every round the moderator
/// was consulted for lands in exactly one of them. A round that stopped before
/// reaching it — a deterministic failure, a stalled loop, or a second
/// consecutive `Pass` — leaves none of these cells, and must not look like one:
/// each of those endings is already carried by its own reading, and folding
/// them in here would put four different causes in one cell.
pub const MODERATOR_CONTINUE: &str = "continue";
pub const MODERATOR_CHANGE_STRATEGY: &str = "change_strategy";
pub const MODERATOR_ACCEPT_PARTIAL: &str = "accept_partial";
pub const MODERATOR_ESCALATE: &str = "escalate";
pub const MODERATOR_NOT_ASKED_DISABLED: &str = "not_asked_disabled";
pub const MODERATOR_UNREADABLE: &str = "unreadable";

/// Every cell of the moderator consultation, published at zero as well. See
/// [`MODERATOR_CONTINUE`].
pub const MODERATOR_OUTCOMES: [&str; 6] = [
    MODERATOR_CONTINUE,
    MODERATOR_CHANGE_STRATEGY,
    MODERATOR_ACCEPT_PARTIAL,
    MODERATOR_ESCALATE,
    MODERATOR_NOT_ASKED_DISABLED,
    MODERATOR_UNREADABLE,
];

/// What one round's judgement contributed to consensus: the configured
/// threshold applied to it as a deterministic floor.
///
/// Consensus is two consecutive rounds whose judgement is a `Pass` clearing
/// `consensus_threshold` (a fraction of 100). Three of these cells are the
/// floor's answers about a `Pass`: the score clears it, the score is below it,
/// or the evaluator passed without reporting a score at all — which cannot be
/// shown to clear anything, so it does not, and it is kept apart from the other
/// two because a reading that is missing and a reading that is low are not the
/// same fact. The fourth is a judgement that was not a `Pass`, and the fifth is
/// a round that reached no judgement: both leave consensus unconfirmed, but
/// only one of them had a judgement at all.
///
/// Every round that gets as far as the consensus check lands in exactly one
/// cell, which is what makes an all-zero family readable as "no round ever got
/// that far" instead of as a debate whose rounds all passed.
pub const CONSENSUS_FLOOR_MET: &str = "met";
pub const CONSENSUS_FLOOR_NOT_MET: &str = "not_met";
pub const CONSENSUS_FLOOR_SCORE_ABSENT: &str = "score_absent";
pub const CONSENSUS_FLOOR_NOT_A_PASS: &str = "not_a_pass";
pub const CONSENSUS_FLOOR_NOT_JUDGED: &str = "not_judged";

/// Every cell of the consensus floor, published at zero as well. See
/// [`CONSENSUS_FLOOR_MET`].
pub const CONSENSUS_FLOOR_OUTCOMES: [&str; 5] = [
    CONSENSUS_FLOOR_MET,
    CONSENSUS_FLOOR_NOT_MET,
    CONSENSUS_FLOOR_SCORE_ABSENT,
    CONSENSUS_FLOOR_NOT_A_PASS,
    CONSENSUS_FLOOR_NOT_JUDGED,
];

/// The two ends of the board mirror a role is shown, summed in bytes.
///
/// `dropped` is what the de-duplication removed: a round the role already reads
/// through a field of its own — the evaluator's history, the planner's previous
/// generation, the moderator's debate — which the board was carrying a second
/// time. `kept` is the other case: the board's copy was *not* that round (a
/// board shared with another writer holds someone else's), so it is the only
/// copy and stays. Reading both is what keeps "nothing was ever a duplicate"
/// apart from "the guard never recognised one".
pub const BOARD_MIRROR_DROPPED: &str = "dropped";
pub const BOARD_MIRROR_KEPT: &str = "kept";

/// Both ends of the board mirror, published even at zero. See
/// [`BOARD_MIRROR_DROPPED`].
pub const BOARD_MIRROR_PARTS: [&str; 2] = [BOARD_MIRROR_DROPPED, BOARD_MIRROR_KEPT];

/// The two ends of the history a failure analysis is shown, summed in bytes of
/// the serialized prompt section. `dropped` is what the bound removed: a
/// zero there means the bound never bound (not that it is broken), while a
/// zero on `fed` would mean the classifier was asked to classify with no
/// history at all.
pub const RALPH_HISTORY_FED: &str = "fed";
pub const RALPH_HISTORY_DROPPED: &str = "dropped";

/// Both ends of the failure-analysis history, published even at zero. See
/// [`RALPH_HISTORY_FED`].
pub const RALPH_HISTORY_PARTS: [&str; 2] = [RALPH_HISTORY_FED, RALPH_HISTORY_DROPPED];

/// The two ends of the section an evaluator is shown, summed in bytes of the
/// serialized history it is handed.
///
/// Every round rebuilds that section from the whole run so far, resending each
/// earlier round's full product; `history` sums the section actually sent and
/// `latest` sums the newest entry alone — one round's own product. The gap
/// between the two is what resending the earlier rounds costs, which a single
/// total cannot show: even on the first round, where there is no earlier round,
/// the sent section is the empty list, so `history` runs a couple of bytes
/// ahead of `latest` there. Both cells publish at zero, so "no evaluation has
/// run yet" reads differently from a ruler that was never wired.
pub const PGE_EVAL_DOC_HISTORY: &str = "history";
pub const PGE_EVAL_DOC_LATEST: &str = "latest";

/// Both ends of the evaluator document, published even at zero. See
/// [`PGE_EVAL_DOC_HISTORY`].
pub const PGE_EVAL_DOC_PARTS: [&str; 2] = [PGE_EVAL_DOC_HISTORY, PGE_EVAL_DOC_LATEST];

/// The byte ends of an evaluator's history section: the serialized size of
/// every entry, and of the newest entry alone.
///
/// A pure function so the sequential and the parallel evaluator paths, and the
/// tests, all take the same measurement of the same list — the ruler is the
/// arithmetic, not the call site.
pub fn eval_doc_byte_ends(history: &[serde_json::Value]) -> (usize, usize) {
    let total = serde_json::to_string(history).map(|s| s.len()).unwrap_or(0);
    let latest = history
        .last()
        .and_then(|v| serde_json::to_string(v).ok())
        .map(|s| s.len())
        .unwrap_or(0);
    (total, latest)
}

/// How a decomposition left the boundary gate.
///
/// Three cells rather than two, because "the rules were read and the plan
/// stayed inside them" and "there was no hard rule to read" are different
/// facts that a pass/fail pair renders as one. The second is the shape a
/// configuration mistake takes: a rule set that is empty, disabled or soft-only
/// leaves nothing to violate, and on a counter that only reports violations it
/// looks exactly like a plan that was checked and cleared.
///
/// `violated` is the refusal itself, so the cell that matters when reading
/// whether a declared budget is doing anything is the one that must be able to
/// stay at zero without the gate being dead: a zero here next to a rising
/// `passed` says the rules were read and the plans fitted; the same zero next
/// to a rising `no_rules` says the rules were never reached.
pub const BOUNDARY_NO_HARD_RULES: &str = "no_hard_rules";
pub const BOUNDARY_PASSED: &str = "passed";
pub const BOUNDARY_VIOLATED: &str = "violated";

/// Every cell of the boundary verdict, published at zero as well. See
/// [`BOUNDARY_NO_HARD_RULES`].
pub const BOUNDARY_OUTCOMES: [&str; 3] =
    [BOUNDARY_NO_HARD_RULES, BOUNDARY_PASSED, BOUNDARY_VIOLATED];

/// The dimensions a hard rule can name.
///
/// A closed set on purpose: the evaluator produces a violation only for the
/// names it has a check for, and a rule declaring anything else is skipped, so
/// the label's value domain is these five whatever a configuration says. The
/// cells are published at zero too, which is what keeps "this dimension never
/// fired" apart from "this dimension was renamed out from under the reader".
pub const BOUNDARY_DIMENSIONS: [&str; 5] = [
    "TokenBudget",
    "SkillBoundary",
    "TimeBoundary",
    "StateBoundary",
    "DataBoundary",
];

/// The name of the yield family.
///
/// One name for the producer and for the rules that read it: a reader holding
/// its own copy is how a rename leaves a rule selecting a series that no longer
/// exists, which is the silence these rules are written against. It is the
/// registered name rather than a literal, because this family is written to
/// the metrics backend -- a name outside the closed set would make the store's
/// held names and this build's writers disagree about whether anyone still
/// produces it.
pub const CHANGE_YIELD_METRIC: &str =
    cog_core::metric_names::SELF_EVOLUTION_CHANGE_YIELD_TOTAL.as_str();

/// The name of the change-diff-source family.
pub const CHANGE_DIFF_SOURCE_METRIC: &str =
    cog_core::metric_names::COLLAB_CHANGE_DIFF_SOURCE_TOTAL.as_str();

/// A diff read out of the checkout the run edited.
///
/// git derived its headers and context from the files themselves, so this end
/// is what the apply gate can compare against the file rather than against what
/// the model said the file would be.
pub const CHANGE_DIFF_SOURCE_TREE: &str = "tree";

/// The text the model wrote out, kept when the checkout had nothing to offer.
///
/// This is what the apply gate refuses when it disagrees with the file, and it
/// is the end that has to keep being countable on its own: "the harvest never
/// fired" and "the model's diff was taken" are the same single count otherwise.
pub const CHANGE_DIFF_SOURCE_MODEL: &str = "model";

/// Where the diff of a generation round's change artifact came from.
///
/// Closed set: the label names a producer, and a third value would mean a
/// producer nobody wrote down. The two members are constants rather than
/// literals because these strings are the metric's label values: a rename at
/// the writing end and not here would count one fact under two cells, and the
/// ratio a reader takes across them would be over two different populations.
pub const CHANGE_DIFF_SOURCES: [&str; 2] = [CHANGE_DIFF_SOURCE_TREE, CHANGE_DIFF_SOURCE_MODEL];

/// The cells of a self-evolution change's verdict, and what each one says about
/// the plan that steered it.
///
/// Closed set, and a partition: every judged change lands in exactly one of
/// these five, so the five counts are the number of judgments. That is what
/// makes the face readable as a rate rather than as five unrelated numbers.
///
/// The question this answers is the one nothing answered before: a plan on this
/// path produces one thing a machine can read — the set of paths it names — and
/// a judge with no notion of "right" can only compare that set against the diff.
/// So "did the plan help get it right first time" is, measurably, how often a
/// well-formed diff aimed at the declared targets, against how often it was
/// well-formed and aimed somewhere else. Without these cells the planner's cost
/// is a line in the ledger with no output to weigh against it, which is why the
/// only defensible answer to "does the planner earn its call" was "unmeasured".
///
/// `no_targets_declared` is its own cell rather than folded into the pass: a
/// well-formed diff under a plan that named nothing passes *vacuously*, and a
/// reader that added it to `well_formed` would report a planner doing its job on
/// the strength of plans that did nothing at all.
pub const SELF_EVOLUTION_VERDICT_NO_ARTIFACT: &str = "no_artifact";
pub const SELF_EVOLUTION_VERDICT_UNPARSEABLE: &str = "unparseable";
pub const SELF_EVOLUTION_VERDICT_NO_TARGETS_DECLARED: &str = "no_targets_declared";
pub const SELF_EVOLUTION_VERDICT_AIMED_ELSEWHERE: &str = "aimed_elsewhere";
pub const SELF_EVOLUTION_VERDICT_WELL_FORMED: &str = "well_formed";

/// Every cell of [`SELF_EVOLUTION_VERDICT_*`], so the exposition publishes the
/// zeros and a gate can check each one reaches a rule.
pub const SELF_EVOLUTION_VERDICT_CAUSES: [&str; 5] = [
    SELF_EVOLUTION_VERDICT_NO_ARTIFACT,
    SELF_EVOLUTION_VERDICT_UNPARSEABLE,
    SELF_EVOLUTION_VERDICT_NO_TARGETS_DECLARED,
    SELF_EVOLUTION_VERDICT_AIMED_ELSEWHERE,
    SELF_EVOLUTION_VERDICT_WELL_FORMED,
];

/// Closed set of score bands for self-evolution verdicts.
pub const SELF_EVOLUTION_SCORE_BANDS: [&str; 5] = ["0-19", "20-59", "60-84", "85-100", "none"];

pub(crate) fn self_evolution_score_band(score: Option<u32>) -> &'static str {
    match score {
        None => "none",
        Some(score) if score < 20 => "0-19",
        Some(score) if score < 60 => "20-59",
        Some(score) if score < 85 => "60-84",
        Some(_) => "85-100",
    }
}

/// Where a self-evolution run's yield ended, and why.
///
/// Closed set: the metric labels it, and an outcome nobody named would be
/// counted under a label that lies about what it means. The family exists
/// because a run that finishes successfully and produces nothing to land is
/// otherwise indistinguishable from one that produced a change -- the task
/// reports success either way -- so a loop that silently stopped evolving was
/// a state nothing could count. What it must not do is count as one cell. A
/// reader handed a payload it cannot read, a pipeline that genuinely produced
/// nothing, and a run that answered with something other than a diff are three
/// different readers with three different repairs, and folding them together
/// gives all three the same alert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeYieldOutcome {
    /// The run produced a diff and a sink took it.
    Submitted,
    /// A diff was produced and every sink refused it.
    SubmitFailed,
    /// The run is self-evolution but this deployment has no sink to hand a
    /// change to, so nothing it produces can ever be landed.
    NoSink,
    /// The squad reported success without a result payload to read at all.
    PayloadMissing,
    /// A payload came back in neither shape this build knows: the envelope
    /// contract moved and this reader did not move with it.
    PayloadUnreadable,
    /// The run's own answer carried no artifacts.
    NoArtifacts,
    /// Artifacts came back and not one of them was a diff: the run answered
    /// the question with something else.
    NonChangeArtifacts,
}

impl ChangeYieldOutcome {
    /// Every outcome, so a gate can check that each one reaches a rule.
    pub const ALL: [Self; 7] = [
        Self::Submitted,
        Self::SubmitFailed,
        Self::NoSink,
        Self::PayloadMissing,
        Self::PayloadUnreadable,
        Self::NoArtifacts,
        Self::NonChangeArtifacts,
    ];

    /// The metric label. Stable: alert rules read these.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Submitted => "submitted",
            Self::SubmitFailed => "submit_failed",
            Self::NoSink => "no_sink",
            Self::PayloadMissing => "payload_missing",
            Self::PayloadUnreadable => "payload_unreadable",
            Self::NoArtifacts => "no_artifacts",
            Self::NonChangeArtifacts => "non_change_artifacts",
        }
    }
}

/// Routes that reach a failure analysis answer without paying for one.
///
/// A failure's cause can be declared by the reason itself (the two class names
/// below, which live in `squad::classify`), or read off the run's own history
/// when the same failure has already come back. Both are answers the run
/// already holds, so asking a model to re-derive them buys a second opinion on
/// a settled question at the price of a call.
pub const FAILURE_ROUTE_REPEATED: &str = "repeated_failure";

/// Routes that did pay, and the two different reasons a paid route was not
/// taken. Apart because they have different fixes: nothing is wired to ask is a
/// configuration the deployment chose, while a wired classifier that failed is
/// an upstream that needs looking at, and one `llm_fallback` cell would add
/// them together.
pub const FAILURE_ROUTE_LLM_CLASSIFIED: &str = "llm_classified";
pub const FAILURE_ROUTE_LLM_ABSENT: &str = "llm_absent";
pub const FAILURE_ROUTE_LLM_FAILED: &str = "llm_failed";

/// Every cell of the failure-analysis decision, published at zero as well.
///
/// The classifier is the retry path's most expensive step — a system
/// instruction, the failing evaluation and the run's history tail go out, and
/// up to 1024 tokens come back — and before this face existed the only way to
/// tell a run that answered from the reason from one that paid for the answer
/// was to read the source. A zero in the first three cells therefore says
/// something on its own: which of the deterministic doors the run is no longer
/// reaching, rather than that failures of that class stopped happening.
///
/// The two class cells are the names from `squad::classify`, not copies of
/// them, so this face and the termination face count the same event under the
/// same word. Keyed by a `&'static str` so the cells are exactly these six and
/// a typo cannot open a seventh.
///
/// Deliberately absent: the roundtable path. It decides from the round's own
/// outcome (a failed verdict, a repeated verdict) and has no classifier call to
/// avoid, so a cell for it here would count a saving that was never available.
pub const FAILURE_ROUTES: [&str; 6] = [
    crate::squad::classify::TERMINAL_ENV_FAILURE_CLASS,
    crate::squad::classify::DEGENERATE_LOOP_CLASS,
    FAILURE_ROUTE_REPEATED,
    FAILURE_ROUTE_LLM_CLASSIFIED,
    FAILURE_ROUTE_LLM_ABSENT,
    FAILURE_ROUTE_LLM_FAILED,
];

pub fn global_observable() -> Arc<CollaborationObservable> {
    GLOBAL
        .get_or_init(|| Arc::new(CollaborationObservable::new()))
        .clone()
}

use tokio::sync::Mutex;

/// 自审判定的单元：(stage, criteria, verdict, decided_by)。四段都取自闭集，
/// 所以单元数有界。
type SelfReviewCell = (String, String, String, String);

/// Collaboration-layer observable state.
#[derive(Default)]
pub struct CollaborationObservable {
    agent_message_count: AtomicU64,
    agent_turnaround_ms: Arc<Mutex<HashMap<String, Vec<u64>>>>,
    /// 名册上每位员工接走的 `platform_agent_task` 件数。
    ///
    /// 场景把活交给名册、谁来接由轮转决定，于是「这活谁在干」只有这一处读得到：
    /// 任务行上记的是场景写的 id，接活的人只写在结果的 `metadata` 里。没有这一
    /// 面，「轮转把活均分了」与「名册上其余的人只是名单上的一行」在读数上同形。
    /// 键是员工 id，不是角色：同一个角色可以有几个人。
    work_items_taken: Arc<std::sync::Mutex<HashMap<String, u64>>>,
    round_count: AtomicU64,
    /// Ralph Loop 终止计数，按终止原因分类。
    /// 这里**不列原因清单**：原因有两个产生处——分类器从文本声明的类别给一个、
    /// 环自己止损时给一个——列在这里就是第二份定义，改一处漏一处，而读者会拿
    /// 它当全集去读（实际发生过的那一类反而没人提）。清单要权威就只留一处。
    /// 不收敛链被有界止损是核心健康信号，必须可观测。
    /// 同步锁而非 `try_lock`：这是分类可达性自查的记录端，一次丢失会被
    /// 读成「这个分类从没被记录过」而报出并不存在的分叉。
    ralph_terminations: Arc<std::sync::Mutex<HashMap<String, u64>>>,
    /// 停滞时换的那一处，按档计数（`Identical` / `Modified` / `Escalated`）。
    ///
    /// 没有它时，`change_one_thing` 那句 warn 随 Pod 一起消失：下一次只看得到
    /// 「又停了」，看不出是不是又换在同一档上——而「同一处换两次」与「三档轮着
    /// 换」是两种完全不同的病（前者说明那一档没被真正改掉）。
    ralph_escalations: Arc<std::sync::Mutex<HashMap<String, u64>>>,
    /// The durability sink for the two families below, installed once at
    /// plugin init.
    ///
    /// Both families are counters and both are written through it rather than
    /// kept in a map here, because a count that lives in the process cannot
    /// answer a question asked after the process is replaced: every rollout
    /// restarts the count at zero, so "this has never happened" and "this
    /// happened before the last rollout" are the same reading. The backend is
    /// the shared store, so the count also stops being per-pod.
    ///
    /// `None` is a wiring failure, not a mode: the writing methods say so
    /// rather than dropping the count silently.
    metrics: OnceLock<Arc<dyn cog_core::MetricsBackend>>,
    /// Set once the first write finds no backend, so the warning is a
    /// transition rather than a line per event.
    uninstalled_backend_reported: AtomicBool,
    /// The durable home of the savings below, installed once at plugin init.
    ///
    /// Deliberately not [`Self::metrics`]: that backend's names come from a
    /// compile-time registry of metric families, and a saving is not a counter
    /// to be scraped. It is the other half of the spend account — the half a
    /// usage ledger cannot hold, because a call that is not made writes no row
    /// — and it is joined against the ledger by `(stage, window)`, not summed.
    ///
    /// `None` is a wiring failure, not a mode: the writing method says so
    /// rather than dropping the saving in silence, since a saving that was
    /// never recorded is indistinguishable from a call site that never skipped
    /// anything.
    skip_sink: OnceLock<Arc<dyn cog_core::LlmSkipSink>>,
    /// Set once the first write finds no sink, so the warning is a transition
    /// rather than a line per skip.
    uninstalled_skip_sink_reported: AtomicBool,
    /// 分类声明的计数（产生端：写出带前缀 reason/feedback 时记一次）。
    /// 与 [`Self::ralph_terminations`]（记录端）构成分类可达性自查的两端。
    /// 用同步锁而非 `try_lock` 丢弃：这一端是「有没有声明」的证据本身，
    /// 计数漏记只会让矛盾看不见——自查建在会丢证据的计数上就没有意义。
    announced_classes: Arc<std::sync::Mutex<HashMap<String, u64>>>,
    /// 已报过的不可达分类。日志只在不成立→成立的那一刻报一次（矛盾是状态，
    /// 不是事件），gauge 则每轮照常打——序列恒 0 的事实必须一直看得见。
    unreachable_reported: Arc<Mutex<HashSet<String>>>,
    /// Route decisions, keyed by (stage, mode). The stage says which rule
    /// decided: the deterministic scale verdict, a keyword, the complexity
    /// score, the Agent, or the fallback. Without the stage, "the shortcut is
    /// running" and "nothing declares a scope" are the same reading — both
    /// leave the `direct` cell flat.
    route_decisions: Arc<std::sync::Mutex<HashMap<(String, String), u64>>>,
    /// Declared scales, over the closed set of tier names (unknown / none /
    /// shortcut / deep). This face answers whether the verdict still has an
    /// input: tiering reads the files and the diff the request declares itself,
    /// so a day when no request declares anything retires the whole rule — and
    /// it looks exactly like a day with no small changes.
    declared_scales: Arc<std::sync::Mutex<HashMap<String, u64>>>,
    /// Which declarations the routed requests actually carried. The tier face
    /// says what was decided; this says which inputs could have decided it, so
    /// a declaration no caller sends is visible as a cell that never moves
    /// rather than as an inference from reading the tiering's source.
    declaration_inputs: Arc<std::sync::Mutex<HashMap<String, u64>>>,
    /// Where the class a decomposition was retrieved under came from (carried
    /// with the goal, or the host task's own type). The two are the same string
    /// only as long as every caller that re-hosts a goal carries the class
    /// along; when one stops, the rows still come back and only this face says
    /// they now name the run instead of the work.
    goal_class_sources: Arc<std::sync::Mutex<HashMap<String, u64>>>,
    /// Self-review verdicts, keyed by (stage, criteria, verdict, decided_by).
    ///
    /// One cell per (stage, outcome, who decided, what it was held to). The
    /// `decided_by` leg is what keeps the gate's pass — an outcome reached
    /// before any call was made — countable beside the model's pass without the
    /// two becoming the same number: the saving is the difference between them,
    /// and a pass rate that must not move when the upstream goes down is read
    /// from `decided_by="model"` alone.
    ///
    /// The three faces answer three different questions a review's log line
    /// cannot: which stages review at all, how often the gate said no (the
    /// count of iterations, and therefore of LLM calls, follows from it), and
    /// whether the comparison had anything outside the review to compare
    /// against. That last one is the only way to tell a reviewing stage from a
    /// stage that reviews its own text with no standard — the two look
    /// identical from the score alone, which is why the score alone was never
    /// enough to decide whether the gate was doing anything.
    self_review_verdicts: Arc<std::sync::Mutex<HashMap<SelfReviewCell, u64>>>,
    /// The two ends of a self-review's revision step, keyed by (stage, outcome).
    ///
    /// See [`SELF_REVIEW_REVISION_CHANGED`]: the saving this face measures is the
    /// rest of the loop — a review whose revision rewrote nothing has nothing
    /// left to ask, and the iterations it does not run are two calls each.
    self_review_revisions: Arc<std::sync::Mutex<HashMap<(String, String), u64>>>,
    /// Bytes of serialized history handed to the failure-analysis classifier,
    /// keyed by [`RALPH_HISTORY_PARTS`].
    ///
    /// A prompt the loop pays for by the byte: without this face the bound that
    /// keeps it from growing with the run is indistinguishable from the bound
    /// never being reached, and both look like a classifier that works.
    ralph_history_bytes: Arc<std::sync::Mutex<HashMap<&'static str, u64>>>,
    /// Bytes of the board mirror removed or kept for the roles that already read
    /// that round through a field of their own, keyed by [`BOARD_MIRROR_PARTS`].
    ///
    /// The saving and its guard are one reading: `dropped` is what one round's
    /// copy cost, and a `kept` that is not zero is the case the de-duplication
    /// deliberately left alone, which is why the two cannot share a cell.
    board_mirror_bytes: Arc<std::sync::Mutex<HashMap<&'static str, u64>>>,
    /// Bytes of the history section handed to an evaluator, keyed by
    /// [`PGE_EVAL_DOC_PARTS`].
    ///
    /// The evaluator is the one stage that is shown the whole run so far; that
    /// section is the part of its document that grows with the round count, and
    /// it is bounded only by `max_iterations`. Without this face the growth is
    /// invisible until someone measures one round by hand, which cannot say
    /// whether a bound would help — the accumulated size and one round's size
    /// have to be readable side by side.
    pge_eval_doc_bytes: Arc<std::sync::Mutex<HashMap<&'static str, u64>>>,
    /// Resume outcomes, over the closed set in [`crate::resume::RESUME_OUTCOMES`].
    /// The chain whose absence this measures is silent by construction: a task
    /// whose progress was never resumed simply starts again, which is what a
    /// first run looks like. Both cells are published so "no resume ever
    /// happened" and "nothing needed resuming" stay different readings.
    resume_outcomes: Arc<std::sync::Mutex<HashMap<String, u64>>>,
    /// How each decomposition left the boundary gate, over
    /// [`BOUNDARY_OUTCOMES`].
    ///
    /// The configured hard rules are the only place a task-size budget is
    /// declared, and until this face existed nothing said whether they were
    /// ever read: a rule set nobody consults and a plan that never broke one
    /// both left the same trace, which was none. Keyed by a `&'static str` so
    /// the three cells are the constants above and a typo cannot open a fourth.
    boundary_evaluations: Arc<std::sync::Mutex<HashMap<&'static str, u64>>>,
    /// Boundary violations by dimension, over [`BOUNDARY_DIMENSIONS`].
    ///
    /// Separate from the verdict above because the verdict says the gate
    /// refused and this says what it refused over — the difference between one
    /// dimension misconfigured and every plan coming in oversized.
    boundary_violations: Arc<std::sync::Mutex<HashMap<String, u64>>>,
    /// How the pipeline's independent-review gate ended, over
    /// [`INDEPENDENT_REVIEW_OUTCOMES`].
    ///
    /// The gate spends a whole evaluator call on a second opinion about a
    /// verdict already reached, and the two things a reader has to tell apart
    /// are a gate that buys independence from one that re-samples the same
    /// question. Neither the accepted verdict nor the log line separates them;
    /// only these cells and their zeros do. Keyed by a `&'static str` so the
    /// cells are the constants above and a typo cannot open a fifth.
    independent_reviews: Arc<std::sync::Mutex<HashMap<&'static str, u64>>>,
    /// What the roundtable's moderator decided, over [`MODERATOR_OUTCOMES`].
    ///
    /// The moderator is the only role in a debate that is asked the whole
    /// debate, so it is the one call whose document grows with the run, and it
    /// is consulted on rounds — one iteration each — that no other reading
    /// covers. Without these cells "the moderator had nothing to say", "no
    /// moderator is configured" and "the round never got that far" are the same
    /// absence. Keyed by a `&'static str` so a typo cannot open a sixth cell.
    moderators: Arc<std::sync::Mutex<HashMap<&'static str, u64>>>,
    /// How the debate's own threshold fell on each round's judgement, over
    /// [`CONSENSUS_FLOOR_OUTCOMES`].
    ///
    /// The threshold decides when a debate stops early, and until this face
    /// existed it was only ever a line in the moderator's prompt — a number no
    /// code read. The reading that has to survive is which of the two the
    /// debates were actually decided by, so a round whose `Pass` does not clear
    /// the floor is counted, not quietly ignored. Keyed by a `&'static str` so
    /// the cells are the constants above and a typo cannot open a sixth.
    consensus_floors: Arc<std::sync::Mutex<HashMap<&'static str, u64>>>,
    /// How each failure analysis reached its answer, over [`FAILURE_ROUTES`].
    ///
    /// The classifier is the retry path's only paid call and its answer is
    /// always one of a few words, but the reason a run stopped paying is what a
    /// reader needs: a run whose classes are all zero is not a run without
    /// declared failures, it is a run whose declared failures are no longer
    /// recognised — which is the exact shape a drifted marker leaves behind. The
    /// four undecided cells are the ones that separate that from an upstream
    /// that failed. Keyed by a `&'static str` so the cells are exactly the
    /// constants above and a typo cannot open a seventh.
    failure_routes: Arc<std::sync::Mutex<HashMap<&'static str, u64>>>,
    /// How each self-evolution change's verdict landed, over
    /// [`SELF_EVOLUTION_VERDICT_CAUSES`].
    ///
    /// The one face on this path that can say whether the plan earned its call.
    /// Keyed by a `&'static str` from that array so the reading cannot grow a
    /// sixth cell, and published at zero for the same reason the failure routes
    /// are: a cell that stops moving is a rule that stopped firing, and that is
    /// a different fact from a cell nobody ever wrote.
    self_evolution_verdicts: Arc<std::sync::Mutex<HashMap<&'static str, u64>>>,
    /// Self-evolution verdicts by cause and score band, so the planner's
    /// 20-point partial-coverage judgments can be counted against the pass.
    self_evolution_verdict_scores:
        Arc<std::sync::Mutex<HashMap<(&'static str, &'static str), u64>>>,
}

impl CollaborationObservable {
    pub fn new() -> Self {
        Self::default()
    }

    /// Take the sink the yield and diff-source counters are written through.
    ///
    /// Called once, from the plugin that already publishes this observable.
    /// The backend is what makes those two families outlive the process; the
    /// first caller wins, which is what a second plugin init should be.
    pub fn install_metrics_backend(&self, backend: Arc<dyn cog_core::MetricsBackend>) {
        let _ = self.metrics.set(backend);
    }

    /// Take the durable home of the savings the skipping call sites state.
    ///
    /// Called once, from the plugin that already publishes this observable. The
    /// first caller wins, which is what a second plugin init should be. A
    /// deployment with no store connected leaves this unset, and the writing
    /// method says so on the first skip rather than dropping savings quietly —
    /// an unrecorded saving and a call site that never skipped anything are the
    /// same reading otherwise.
    pub fn install_skip_sink(&self, sink: Arc<dyn cog_core::LlmSkipSink>) {
        let _ = self.skip_sink.set(sink);
    }

    /// Write one counter cell, naming the wiring when there is no sink.
    ///
    /// A missing backend would otherwise drop the count in silence, and a
    /// counter that stops being written is indistinguishable from one whose
    /// cause stopped happening -- the exact confusion these families exist to
    /// remove. The warning is a transition rather than one line per event.
    async fn count(&self, name: cog_core::MetricName, label: (&'static str, &str)) {
        let Some(backend) = self.metrics.get() else {
            if !self
                .uninstalled_backend_reported
                .swap(true, Ordering::Relaxed)
            {
                tracing::warn!(
                    metric = name.as_str(),
                    "no metrics backend installed; counting this family in-process \
                     would not survive the next rollout"
                );
            }
            return;
        };
        let mut labels = HashMap::new();
        labels.insert(label.0.to_string(), label.1.to_string());
        if let Err(e) = backend.record_counter(name, 1.0, labels).await {
            tracing::warn!(metric = name.as_str(), error = %e, "counter write failed");
        }
    }

    pub fn record_message(&self) {
        self.agent_message_count.fetch_add(1, Ordering::Relaxed);
    }

    pub async fn record_turnaround(&self, agent_id: impl Into<String>, ms: u64) {
        self.agent_turnaround_ms
            .lock()
            .await
            .entry(agent_id.into())
            .or_default()
            .push(ms);
    }

    pub fn record_round(&self) {
        self.round_count.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_ralph_termination(&self, reason: &str) {
        let mut map = self
            .ralph_terminations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *map.entry(reason.to_string()).or_insert(0) += 1;
    }

    /// 一轮停滞之后换的是哪一档：`Identical` / `Modified` / `Escalated`。
    ///
    /// 按档计数而不是只打一行日志：日志随 Pod 消失，而「同一档被换过两次」
    /// ——那一档其实没改掉——只有跨进程的计数看得出来。
    pub fn record_ralph_escalation(&self, tier: &str) {
        let mut map = self
            .ralph_escalations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *map.entry(tier.to_string()).or_insert(0) += 1;
    }

    /// 一位员工接走了一件 `platform_agent_task`。
    ///
    /// 记在接活的那一刻，不记在完成时：走了之后才失败的那一件同样占了这个
    /// 人的一次轮转，按结局记会让「他接了很多都没做完」读成「他没接活」。
    pub fn record_work_item_taken(&self, agent_id: &str) {
        let mut map = self
            .work_items_taken
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *map.entry(agent_id.to_string()).or_insert(0) += 1;
    }

    /// Record where one self-evolution run's yield ended.
    ///
    /// Takes the closed set rather than a `&str`: the metric labels the
    /// outcome, so a free string would let a new cause be counted under a name
    /// no reader was ever told about, and no gate could tell that apart from a
    /// cause that stopped happening.
    ///
    /// The count goes to the store, not to a map here: a run of the loop is
    /// exactly the thing a rollout interrupts, so a per-process count would
    /// restart at zero every hour and "nothing has ever yielded" would be
    /// re-asserted after every rollout.
    pub async fn record_change_yield(&self, outcome: ChangeYieldOutcome) {
        self.count(
            cog_core::metric_names::SELF_EVOLUTION_CHANGE_YIELD_TOTAL,
            ("outcome", outcome.as_str()),
        )
        .await;
    }

    /// Record one self-review verdict reached by the model.
    ///
    /// A synchronous lock: this counter is the evidence of how often the quality
    /// gate said no — and a dropped count would read as a gate that never
    /// objected, which is precisely the state the counter exists to rule out.
    pub fn record_self_review_verdict(
        &self,
        stage: &str,
        config: &cog_core::SelfReviewConfig,
        verdict: &str,
    ) {
        let criteria = if config.has_external_criterion() {
            SELF_REVIEW_CRITERIA_DECLARED
        } else {
            SELF_REVIEW_CRITERIA_ABSENT
        };
        let mut map = self
            .self_review_verdicts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *map.entry((
            stage.to_string(),
            criteria.to_string(),
            verdict.to_string(),
            SELF_REVIEW_DECIDED_BY_MODEL.to_string(),
        ))
        .or_insert(0) += 1;
    }

    /// Record a verdict the first stage settled before any call was made.
    ///
    /// This is a pass, not the absence of a review: the fixed program looked at
    /// the facts and concluded the artifact goes through as it is. It lands in
    /// the same family as the model's verdict with `decided_by` naming the
    /// reason, so "self-review decided" is one sum and "what did the model say"
    /// is a filter on it. `upstream_unavailable` is the one reason that is not
    /// a pass — nothing was produced, so nothing was passed — and it is written
    /// as `not_judged` to keep an outage out of the pass rate.
    ///
    /// Two faces, written together. The in-process cell is the realtime one a
    /// panel scrapes, and it is written under a synchronous lock for the same
    /// reason as the model's: a dropped count would read as reviews that were
    /// run, and the calls they cost, coming back. The durable ledger is the
    /// other half of the spend account — the saving survives the process that
    /// made it, so a window with no spend can be read as a decision rather than
    /// as a hole. Both carry the same `stage` and the same word, so they name
    /// one cell read on two clocks.
    ///
    /// The reason is a `&'static str` rather than free text: it is a cell of a
    /// closed vocabulary, and a value built at run time could open a cell no
    /// reader was ever told about while looking exactly like a reason that
    /// stopped happening.
    pub async fn record_self_review_settled_without_a_call(
        &self,
        stage: &str,
        reason: &'static str,
        task_id: Option<&str>,
    ) {
        let verdict = if reason == SELF_REVIEW_DECIDED_BY_UPSTREAM_UNAVAILABLE {
            SELF_REVIEW_VERDICT_NOT_JUDGED
        } else {
            SELF_REVIEW_VERDICT_PASS
        };
        {
            let mut map = self
                .self_review_verdicts
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *map.entry((
                stage.to_string(),
                SELF_REVIEW_CRITERIA_NOT_ASKED.to_string(),
                verdict.to_string(),
                reason.to_string(),
            ))
            .or_insert(0) += 1;
        }
        let Some(sink) = self.skip_sink.get() else {
            if !self
                .uninstalled_skip_sink_reported
                .swap(true, Ordering::Relaxed)
            {
                tracing::warn!(
                    stage,
                    reason,
                    "no saved-call sink installed; this saving will not outlive \
                     the process, and the window it was saved in will read as no \
                     spend at all"
                );
            }
            return;
        };
        let record = cog_core::LlmSkipRecord {
            stage: stage.to_string(),
            reason,
            task_id: task_id.map(str::to_string),
        };
        if let Err(e) = sink.record_skip(&record).await {
            tracing::warn!(stage, reason, error = %e, "saved-call write failed");
        }
    }

    /// Record how one self-review's revision step ended. Synchronous for the
    /// same reason as the verdict counter: the count is the evidence that the
    /// loop stopped where it did, and a dropped count reads as a loop that kept
    /// iterating.
    pub fn record_self_review_revision(&self, stage: &str, outcome: &str) {
        let mut map = self
            .self_review_revisions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *map.entry((stage.to_string(), outcome.to_string()))
            .or_insert(0) += 1;
    }

    /// Record how the independent-review gate ended for one authoring verdict.
    ///
    /// Synchronous for the same reason as the review counters above: a dropped
    /// count reads as a gate that was never asked, and the saving this family
    /// exists to show would then be indistinguishable from the gate being gone.
    pub fn record_independent_review(&self, outcome: &'static str) {
        let mut map = self
            .independent_reviews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *map.entry(outcome).or_insert(0) += 1;
    }

    /// Record how one round of debate ended for the moderator: what it decided,
    /// or that there was no moderator to ask.
    ///
    /// Synchronous because the cells are the only witness that the moderator ran
    /// at all: a dropped count would read as rounds the moderator never saw.
    pub fn record_moderator_consulted(&self, outcome: &'static str) {
        let mut map = self
            .moderators
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *map.entry(outcome).or_insert(0) += 1;
    }

    /// Record what one round's judgement contributed to consensus, over
    /// [`CONSENSUS_FLOOR_OUTCOMES`].
    ///
    /// Synchronous for the same reason as the moderator's cells: a dropped
    /// count would read as a round the floor never saw, which is the one thing
    /// an all-zero family is supposed to mean.
    pub fn record_consensus_floor(&self, outcome: &'static str) {
        let mut map = self
            .consensus_floors
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *map.entry(outcome).or_insert(0) += 1;
    }

    /// Record one board prepared for a role that also reads the debate history:
    /// the bytes of the mirrored round removed as a duplicate, and the bytes a
    /// board that held a *different* round kept.
    pub fn record_board_mirror_bytes(&self, dropped: usize, kept: usize) {
        let mut map = self
            .board_mirror_bytes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *map.entry(BOARD_MIRROR_DROPPED).or_insert(0) += dropped as u64;
        *map.entry(BOARD_MIRROR_KEPT).or_insert(0) += kept as u64;
    }

    /// Record the size of the history a failure analysis was shown: the bytes
    /// fed, and the bytes the bound kept out.
    pub fn record_failure_history_bytes(&self, fed: usize, dropped: usize) {
        let mut map = self
            .ralph_history_bytes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *map.entry(RALPH_HISTORY_FED).or_insert(0) += fed as u64;
        *map.entry(RALPH_HISTORY_DROPPED).or_insert(0) += dropped as u64;
    }

    /// Record the size of the history section one evaluator was shown: the
    /// accumulated bytes across every round so far, and the newest entry's bytes
    /// on their own.
    pub fn record_eval_doc_bytes(&self, history: usize, latest: usize) {
        let mut map = self
            .pge_eval_doc_bytes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *map.entry(PGE_EVAL_DOC_HISTORY).or_insert(0) += history as u64;
        *map.entry(PGE_EVAL_DOC_LATEST).or_insert(0) += latest as u64;
    }

    /// Record one route decision. A synchronous lock, because the cell is the
    /// evidence that a rule decided anything at all: a dropped count makes a
    /// live rule look like one that never decided.
    pub fn record_route_decision(&self, stage: &str, mode: &str) {
        let mut map = self
            .route_decisions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *map.entry((stage.to_string(), mode.to_string()))
            .or_insert(0) += 1;
    }

    /// Record how one decomposition left the boundary gate. Takes one of
    /// [`BOUNDARY_OUTCOMES`] by type, so the reading cannot grow a cell that is
    /// not one of the three.
    pub fn record_boundary_evaluation(&self, outcome: &'static str) {
        let mut map = self
            .boundary_evaluations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *map.entry(outcome).or_insert(0) += 1;
    }

    /// Record one boundary violation under the dimension that produced it. The
    /// name is the rule's own, which is why the published set is the closed
    /// [`BOUNDARY_DIMENSIONS`] rather than whatever a configuration declared.
    pub fn record_boundary_violation(&self, dimension: &str) {
        let mut map = self
            .boundary_violations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *map.entry(dimension.to_string()).or_insert(0) += 1;
    }

    /// Record which route one failure analysis took. Takes one of
    /// [`FAILURE_ROUTES`] by type, so the reading cannot grow a cell that is not
    /// one of the six. A synchronous lock, like the boundary face it shares its
    /// shape with: these counts are the only evidence that a run answered
    /// without a call, and a dropped count reads as a run that never stopped
    /// paying.
    pub fn record_failure_route(&self, route: &'static str) {
        let mut map = self
            .failure_routes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *map.entry(route).or_insert(0) += 1;
    }

    /// Record how one self-evolution change's verdict landed. Takes one of
    /// [`SELF_EVOLUTION_VERDICT_CAUSES`] by type, so the reading cannot grow a
    /// cell that is not one of the five.
    ///
    /// A synchronous lock: these counts are the only evidence of what the plan
    /// bought on this path, and a dropped count reads as a judgment that never
    /// happened — the exact state the face exists to rule out.
    pub fn record_self_evolution_verdict(&self, cause: &'static str) {
        let mut map = self
            .self_evolution_verdicts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *map.entry(cause).or_insert(0) += 1;
    }

    /// Record the score band of a self-evolution verdict beside its cause.
    pub fn record_self_evolution_verdict_score(&self, cause: &'static str, score: Option<u32>) {
        let band = self_evolution_score_band(score);
        let mut map = self
            .self_evolution_verdict_scores
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *map.entry((cause, band)).or_insert(0) += 1;
    }

    /// Record one resume outcome. A synchronous lock: this counter is the only
    /// evidence that a resumed task was resumed at all, so a dropped count
    /// would read as a chain that never ran.
    pub fn record_resume(&self, outcome: &str) {
        let mut map = self
            .resume_outcomes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *map.entry(outcome.to_string()).or_insert(0) += 1;
    }

    /// Record one declared scale, counted by tier name. The tiers published for
    /// it are the ones a `DeclaredScale` can be labelled with, never a name
    /// taken from the caller.
    pub fn record_declared_scale(&self, tier: &str) {
        let mut map = self
            .declared_scales
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *map.entry(tier.to_string()).or_insert(0) += 1;
    }

    /// Record one declaration a routed request carried. Counted per request, so
    /// a request that both names files and attaches a diff counts on both
    /// cells: the reading is "how many requests carried this input", which is
    /// the question asked of it.
    pub fn record_declaration_input(&self, input: &str) {
        let mut map = self
            .declaration_inputs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *map.entry(input.to_string()).or_insert(0) += 1;
    }

    /// Record where one planner's goal class came from.
    pub fn record_goal_class_source(&self, source: &str) {
        let mut map = self
            .goal_class_sources
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *map.entry(source.to_string()).or_insert(0) += 1;
    }

    /// Record which end one generation round's change artifact came from.
    ///
    /// Written to the store for the reason the yield counter is: the ratio of
    /// the two cells is read across rollouts, and a count that resets every
    /// rollout can only ever show the current one.
    pub async fn record_change_diff_source(&self, source: &'static str) {
        self.count(
            cog_core::metric_names::COLLAB_CHANGE_DIFF_SOURCE_TOTAL,
            ("source", source),
        )
        .await;
    }

    /// 记一次分类声明（产生端调用）。临界区只有一次 map 插入，同步加锁
    /// 换取不丢证据。
    pub fn announce_class(&self, class: &str) {
        let mut map = self
            .announced_classes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *map.entry(class.to_string()).or_insert(0) += 1;
    }
}

#[async_trait]
impl Observable for CollaborationObservable {
    async fn collect_metrics(&self, dimension: &str) -> SFResult<Vec<RawMetric>> {
        let mut metrics = Vec::new();
        if dimension == "D8" {
            metrics.push(RawMetric::new(
                "collab_message_count",
                self.agent_message_count.load(Ordering::Relaxed) as f64,
            ));
            metrics.push(RawMetric::new(
                "collab_round_count",
                self.round_count.load(Ordering::Relaxed) as f64,
            ));
            let turnarounds = self.agent_turnaround_ms.lock().await;
            for (agent_id, latencies) in turnarounds.iter() {
                if !latencies.is_empty() {
                    let avg = latencies.iter().sum::<u64>() as f64 / latencies.len() as f64;
                    metrics.push(
                        RawMetric::new("collab_agent_turnaround_ms", avg)
                            .with_label(crate::LABEL_AGENT_ID, agent_id),
                    );
                }
            }
            // 谁在接活：每个员工一行，按接走的件数。缺席的员工是「这一轮没轮
            // 到他」，不是零——这里不补零，因为名册的成员集合不在这张表里，
            // 补出来的零会把「走了的那个人」写成「一个还在但不干活的人」。
            let taken = self
                .work_items_taken
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            for (agent_id, count) in taken.iter() {
                metrics.push(
                    RawMetric::new("collab_work_items_taken_total", *count as f64)
                        .with_label(crate::LABEL_AGENT_ID, agent_id),
                );
            }
            // 同步锁取一份快照即放：临时 guard 在语句结束就释放，不会跨
            // `.await` 持有，也不会把记录端挡在门外。
            let recorded = self
                .ralph_terminations
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            for (reason, count) in recorded.iter() {
                metrics.push(
                    RawMetric::new("ralph_terminations_total", *count as f64)
                        .with_label(crate::LABEL_REASON, reason),
                );
            }
            // 停滞换档的次数，按档。这个读数回答的是「同一档是不是被换了两次」：
            // 只看终止原因看不出这一层。
            let escalations = self
                .ralph_escalations
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            for (tier, count) in escalations.iter() {
                metrics.push(
                    RawMetric::new("ralph_stall_escalations_total", *count as f64)
                        .with_label(crate::LABEL_TIER, tier),
                );
            }
            // Which door each failure analysis left by, zeros included. The two
            // declared classes are the same words the termination face above
            // counts, so a run whose classes stop appearing here while still
            // appearing there is a reader that stopped recognising them, not a
            // run that stopped having them.
            let routes = self
                .failure_routes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            for route in FAILURE_ROUTES {
                let count = routes.get(route).copied().unwrap_or(0);
                metrics.push(
                    RawMetric::new("ralph_failure_route_total", count as f64)
                        .with_label(crate::LABEL_ROUTE, route),
                );
            }
            // How each self-evolution verdict landed, zeros included. The five
            // cells partition the judgments, so their sum is how many changes
            // were judged — and `aimed_elsewhere` against `well_formed` is the
            // measurement of whether the plan steered the change at all.
            let verdicts = self
                .self_evolution_verdicts
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            for cause in SELF_EVOLUTION_VERDICT_CAUSES {
                let count = verdicts.get(cause).copied().unwrap_or(0);
                metrics.push(
                    RawMetric::new("self_evolution_verdict_total", count as f64)
                        .with_label(crate::LABEL_CAUSE, cause),
                );
            }
            let verdict_scores = self
                .self_evolution_verdict_scores
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            for cause in SELF_EVOLUTION_VERDICT_CAUSES {
                for band in SELF_EVOLUTION_SCORE_BANDS {
                    let count = verdict_scores.get(&(cause, band)).copied().unwrap_or(0);
                    metrics.push(
                        RawMetric::new("self_evolution_verdict_score_total", count as f64)
                            .with_label(crate::LABEL_CAUSE, cause)
                            .with_label(crate::LABEL_BAND, band),
                    );
                }
            }
            // Every cell of the yield, published at zero once one run has
            // finished. The cells partition the runs, so after the first one
            // the zeros are measurements rather than claims; before it the
            // family is absent, because no run has ended and a zero would
            // claim one that never did. Reading the cells is what tells "this
            // cause stopped happening" from "the label was renamed out from
            // under the reader" -- both are the same absence otherwise.
            //
            // The yield family is not here: it is written to the metrics
            // backend, which the exposition renders alongside this rollup.
            // Publishing it from both faces would put the same series in one
            // scrape twice, and an aggregate over the scrape would then count
            // every run twice.
            let reviews = self
                .self_review_verdicts
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            for ((stage, criteria, verdict, decided_by), count) in reviews.iter() {
                metrics.push(
                    RawMetric::new("self_review_verdict_total", *count as f64)
                        .with_label(crate::LABEL_STAGE, stage)
                        .with_label(crate::LABEL_CRITERIA, criteria)
                        .with_label(crate::LABEL_VERDICT, verdict)
                        .with_label(crate::LABEL_DECIDED_BY, decided_by),
                );
            }

            let revisions = self
                .self_review_revisions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            for ((stage, outcome), count) in revisions.iter() {
                metrics.push(
                    RawMetric::new("self_review_revision_total", *count as f64)
                        .with_label(crate::LABEL_STAGE, stage)
                        .with_label(crate::LABEL_OUTCOME, outcome),
                );
            }

            // The independent-review gate's face, every cell published. The
            // savings cells are the reason: "the gate was never asked" and "the
            // call site that asks it is gone" write the same (no) series, and
            // the second is exactly what a deleted guard looks like.
            let independent = self
                .independent_reviews
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            for outcome in INDEPENDENT_REVIEW_OUTCOMES {
                let count = independent.get(outcome).copied().unwrap_or(0);
                metrics.push(
                    RawMetric::new("pge_independent_review_total", count as f64)
                        .with_label(crate::LABEL_OUTCOME, outcome),
                );
            }

            // The moderator's face, every cell published. Without them the
            // decision leaves no trace at all: whether the moderator continued,
            // was never configured, or was never reached are the same absence.
            let moderators = self
                .moderators
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            for outcome in MODERATOR_OUTCOMES {
                let count = moderators.get(outcome).copied().unwrap_or(0);
                metrics.push(
                    RawMetric::new("pge_moderator_consulted_total", count as f64)
                        .with_label(crate::LABEL_OUTCOME, outcome),
                );
            }

            // The consensus floor, every cell published. The threshold decides
            // whether a debate stops early, and the rounds it refused are the
            // ones a reader has to see: without the cells, a floor that denies
            // every consensus and a floor nothing ever consulted are the same
            // absence.
            let consensus_floors = self
                .consensus_floors
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            for outcome in CONSENSUS_FLOOR_OUTCOMES {
                let count = consensus_floors.get(outcome).copied().unwrap_or(0);
                metrics.push(
                    RawMetric::new("pge_consensus_floor_total", count as f64)
                        .with_label(crate::LABEL_OUTCOME, outcome),
                );
            }

            // The failure-analysis prompt's own size, both ends published.
            let history_bytes = self
                .ralph_history_bytes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            for part in RALPH_HISTORY_PARTS {
                let count = history_bytes.get(part).copied().unwrap_or(0);
                metrics.push(
                    RawMetric::new("ralph_failure_prompt_bytes_total", count as f64)
                        .with_label(crate::LABEL_PART, part),
                );
            }

            // The board mirror, both ends published. A saving nobody could
            // distinguish from "this board never had a mirror" is not a saving
            // anyone can check.
            let mirror_bytes = self
                .board_mirror_bytes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            for part in BOARD_MIRROR_PARTS {
                let count = mirror_bytes.get(part).copied().unwrap_or(0);
                metrics.push(
                    RawMetric::new("pge_board_mirror_bytes_total", count as f64)
                        .with_label(crate::LABEL_PART, part),
                );
            }

            // The evaluator's history section, both ends published. Two zeros
            // say no evaluation has run since this process started, which has to
            // read differently from a ruler that was never wired.
            let eval_doc_bytes = self
                .pge_eval_doc_bytes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            for part in PGE_EVAL_DOC_PARTS {
                let count = eval_doc_bytes.get(part).copied().unwrap_or(0);
                metrics.push(
                    RawMetric::new("pge_eval_doc_bytes_total", count as f64)
                        .with_label(crate::LABEL_PART, part),
                );
            }

            // The routing face: every cell of the (stage, mode) cross product is
            // published, zeros included. A missing series and "this stage never
            // decided" are the same thing to a scraper, and a missing series is
            // what a de-wired recorder looks like — so that has to read as a
            // cell stuck at zero, never as a series that does not exist.
            let decisions = self
                .route_decisions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            for stage in crate::profile::RouteStage::ALL {
                for mode in crate::profile::PgeMode::ALL {
                    let key = (stage.as_str().to_string(), mode.as_str().to_string());
                    let count = decisions.get(&key).copied().unwrap_or(0);
                    metrics.push(
                        RawMetric::new("collab_route_decisions_total", count as f64)
                            .with_label(crate::LABEL_STAGE, stage.as_str())
                            .with_label(crate::LABEL_MODE, mode.as_str()),
                    );
                }
            }

            // The tier face. Tiering reads what the request declares itself, so
            // "the declaration face is gone" and "no small changes today" have
            // to be separable readings: the first is the change that retires the
            // whole rule, and its only symptom would be the shortcut cell going
            // flat.
            let scales = self
                .declared_scales
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            for label in crate::profile::SCALE_LABELS {
                let count = scales.get(label).copied().unwrap_or(0);
                metrics.push(
                    RawMetric::new("collab_declared_scale_total", count as f64)
                        .with_label(crate::LABEL_TIER, label),
                );
            }

            // And which declarations those scales were read from. Without this
            // the tier face cannot tell "nobody declares any more" from "one
            // declaration has no producer": both leave the tier cells that only
            // that declaration feeds sitting at zero, and telling them apart
            // otherwise means reading the tiering's source.
            let inputs = self
                .declaration_inputs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            for input in crate::profile::DeclarationInput::ALL {
                let count = inputs.get(input.as_str()).copied().unwrap_or(0);
                metrics.push(
                    RawMetric::new("collab_declaration_inputs_total", count as f64)
                        .with_label(crate::LABEL_INPUT, input.as_str()),
                );
            }

            // Which of the two readings the planner's goal class came from.
            // Both cells are published: a class always carried and a class
            // never carried have to look different, and the second is what a
            // forgotten producer of the field looks like.
            let sources = self
                .goal_class_sources
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            for source in cog_core::GoalClassSource::ALL {
                let count = sources.get(source.as_str()).copied().unwrap_or(0);
                metrics.push(
                    RawMetric::new("collab_goal_class_source_total", count as f64)
                        .with_label(crate::LABEL_SOURCE, source.as_str()),
                );
            }

            // Which end a generation round's diff came from is written to the
            // metrics backend, not published here: a harvest that never fires
            // and a model that never needed one have to look different, and the
            // `model` cell is what the second looks like when it is the first.
            // That reading is worth more across rollouts than within one, so it
            // belongs on the durable face -- and putting it on both would put
            // the same series in one scrape twice.

            // The boundary gate's verdict and the dimensions it refused over.
            // Both faces are published in full, zeros included: reporting only
            // the violations leaves "the rules were read and the plan fitted"
            // and "there was no hard rule to read" as the same number, and the
            // second is what a misconfigured rule set looks like.
            let verdicts = self
                .boundary_evaluations
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            for outcome in BOUNDARY_OUTCOMES {
                let count = verdicts.get(outcome).copied().unwrap_or(0);
                metrics.push(
                    RawMetric::new("collab_boundary_evaluation_total", count as f64)
                        .with_label(crate::LABEL_OUTCOME, outcome),
                );
            }
            let violations = self
                .boundary_violations
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            for dimension in BOUNDARY_DIMENSIONS {
                let count = violations.get(dimension).copied().unwrap_or(0);
                metrics.push(
                    RawMetric::new("collab_boundary_violation_total", count as f64)
                        .with_label(crate::LABEL_DIMENSION, dimension),
                );
            }

            // 续跑链的恢复端：每个结局都发布，零也发布。
            let resumes = self
                .resume_outcomes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            for outcome in crate::resume::RESUME_OUTCOMES {
                let count = resumes.get(outcome).copied().unwrap_or(0);
                metrics.push(
                    RawMetric::new("collab_task_resume_total", count as f64)
                        .with_label(crate::LABEL_OUTCOME, outcome),
                );
            }

            // 分类可达性自查：某个已声明的分类在产生端声明过，却在记录端从未
            // 落成终止——事件在日志里不断发生而指标序列恒为 0，说明中间边界
            // 把分类丢了。这一层必须自己说出来，不能等外部拿日志和指标对账。
            let announced = self
                .announced_classes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            for class in classify::unreachable_classes(&announced, &recorded) {
                let mut reported = self.unreachable_reported.lock().await;
                if reported.insert(class.to_string()) {
                    tracing::warn!(
                        class,
                        "declared failure class was announced but never recorded; \
                         its series stays at zero while the events keep happening"
                    );
                }
                metrics.push(
                    RawMetric::new("collab_classification_unreachable", 1.0)
                        .with_label(crate::LABEL_CLASS, class),
                );
            }
        }
        Ok(metrics)
    }

    async fn collect_trace(&self, _task_id: &str) -> SFResult<Vec<TraceFragment>> {
        Ok(Vec::new())
    }

    fn available_dimensions(&self) -> Vec<DimensionSpec> {
        vec![DimensionSpec::bounded("D8")]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checkout::repo_root;
    use cog_core::observability::Observable;

    fn metric(metrics: &[RawMetric], name: &str) -> Option<RawMetric> {
        metrics.iter().find(|m| m.name == name).cloned()
    }

    /// One row as the store boundary sees it: series name, value, label set.
    ///
    /// Spelled once and named: the boundary's shape is the whole point of this
    /// store, and repeating the tuple in three signatures buries it.
    type RecordedRow = (String, f64, HashMap<String, String>);

    /// A store that keeps what it was handed.
    ///
    /// The durable families have no map to read after the call — that is what
    /// moved — so the only place an assertion can sit is the store boundary.
    #[derive(Default)]
    struct RecordingBackend {
        counters: std::sync::Mutex<Vec<RecordedRow>>,
    }

    impl RecordingBackend {
        fn counters(&self) -> Vec<RecordedRow> {
            self.counters.lock().unwrap().clone()
        }

        fn cell(&self, label: &str, value: &str) -> f64 {
            self.counters()
                .iter()
                .filter(|(_, _, labels)| labels.get(label).map(String::as_str) == Some(value))
                .map(|(_, written, _)| *written)
                .sum()
        }
    }

    #[async_trait]
    impl cog_core::MetricsBackend for RecordingBackend {
        async fn record_gauge(
            &self,
            _name: cog_core::MetricName,
            _value: f64,
            _labels: HashMap<String, String>,
        ) -> SFResult<()> {
            Ok(())
        }

        async fn record_counter(
            &self,
            name: cog_core::MetricName,
            value: f64,
            labels: HashMap<String, String>,
        ) -> SFResult<()> {
            self.counters
                .lock()
                .unwrap()
                .push((name.as_str().to_string(), value, labels));
            Ok(())
        }

        async fn record_histogram(
            &self,
            _name: cog_core::MetricName,
            _value: f64,
            _labels: HashMap<String, String>,
        ) -> SFResult<()> {
            Ok(())
        }

        async fn query_gauge_range(
            &self,
            _name: &str,
            _start: chrono::DateTime<chrono::Utc>,
            _end: chrono::DateTime<chrono::Utc>,
        ) -> SFResult<Vec<cog_core::MetricSample>> {
            Ok(Vec::new())
        }

        async fn query_gauge_latest(&self, _name: &str) -> SFResult<Vec<cog_core::MetricSample>> {
            Ok(Vec::new())
        }

        async fn query_counter_range(
            &self,
            _name: &str,
            _start: chrono::DateTime<chrono::Utc>,
            _end: chrono::DateTime<chrono::Utc>,
        ) -> SFResult<Vec<cog_core::MetricSample>> {
            Ok(Vec::new())
        }

        async fn query_counter_totals(&self, _name: &str) -> SFResult<Vec<cog_core::MetricSample>> {
            Ok(Vec::new())
        }

        async fn query_histogram_range(
            &self,
            _name: &str,
            _start: chrono::DateTime<chrono::Utc>,
            _end: chrono::DateTime<chrono::Utc>,
        ) -> SFResult<Vec<cog_core::MetricSample>> {
            Ok(Vec::new())
        }

        async fn query_histogram_totals(
            &self,
            _name: &str,
        ) -> SFResult<Vec<cog_core::HistogramTotals>> {
            Ok(Vec::new())
        }

        async fn list_metric_names(
            &self,
            _metric_type: cog_core::MetricType,
        ) -> SFResult<Vec<String>> {
            Ok(self
                .counters()
                .into_iter()
                .map(|(name, _, _)| name)
                .collect())
        }

        async fn health_check(&self) -> SFResult<()> {
            Ok(())
        }
    }

    /// 判据面与判定面一起发布。一次「有外部判据」的自审和一次「只有自己上一步
    /// 写出来的文本」的自审，在分数、日志、调用次数上完全同形；只有这一格能把
    /// 它们分开，而这一步是不是在给东西打分，全看它。
    #[tokio::test]
    async fn a_review_is_counted_by_the_standard_it_was_held_to() {
        let obs = CollaborationObservable::new();
        let held_to_a_standard = cog_core::SelfReviewConfig {
            spec: Some("the task's own words".into()),
            ..Default::default()
        };
        obs.record_self_review_verdict("planner", &held_to_a_standard, SELF_REVIEW_VERDICT_PASS);
        obs.record_self_review_verdict(
            "moderator",
            &cog_core::SelfReviewConfig::default(),
            SELF_REVIEW_VERDICT_NEED_REVISION,
        );

        let metrics = obs.collect_metrics("D8").await.unwrap();
        let reviews: Vec<&RawMetric> = metrics
            .iter()
            .filter(|m| m.name == "self_review_verdict_total")
            .collect();
        assert_eq!(reviews.len(), 2);
        let cell = |stage: &str, criteria: &str, verdict: &str, decided_by: &str| {
            reviews
                .iter()
                .find(|m| {
                    m.labels.get(crate::LABEL_STAGE).map(String::as_str) == Some(stage)
                        && m.labels.get(crate::LABEL_CRITERIA).map(String::as_str) == Some(criteria)
                        && m.labels.get(crate::LABEL_VERDICT).map(String::as_str) == Some(verdict)
                        && m.labels.get(crate::LABEL_DECIDED_BY).map(String::as_str)
                            == Some(decided_by)
                })
                .map(|m| m.value)
                .unwrap_or_else(|| panic!("{stage}/{criteria}/{verdict}/{decided_by} is reported"))
        };
        assert_eq!(
            cell(
                "planner",
                SELF_REVIEW_CRITERIA_DECLARED,
                "pass",
                SELF_REVIEW_DECIDED_BY_MODEL
            ),
            1.0
        );
        assert_eq!(
            cell(
                "moderator",
                SELF_REVIEW_CRITERIA_ABSENT,
                "need_revision",
                SELF_REVIEW_DECIDED_BY_MODEL
            ),
            1.0
        );
    }

    /// 不审即过也是自审下的一格判定，而「上游没接住」不是过。
    ///
    /// 两件事钉在同一个族里：读「自审判了多少笔」的那张面板只要求一次 sum，
    /// 不必记得再去找第二族；而通过率用 `decided_by="model"` 取，上游挂掉的
    /// 那一小时因此不会把通过率抬起来——读数在系统更坏时变好的那种错法。
    #[tokio::test]
    async fn a_pass_settled_without_a_call_is_the_same_family_and_an_outage_is_not_a_pass() {
        let obs = CollaborationObservable::new();
        obs.record_self_review_settled_without_a_call(
            "planner",
            SELF_REVIEW_DECIDED_BY_PROGRAM_JUDGED,
            None,
        )
        .await;
        obs.record_self_review_settled_without_a_call(
            "generator",
            SELF_REVIEW_DECIDED_BY_UPSTREAM_UNAVAILABLE,
            None,
        )
        .await;

        let metrics = obs.collect_metrics("D8").await.unwrap();
        let verdict_of = |stage: &str| -> (String, String) {
            let row = metrics
                .iter()
                .find(|m| {
                    m.name == "self_review_verdict_total"
                        && m.labels.get(crate::LABEL_STAGE).map(String::as_str) == Some(stage)
                })
                .unwrap_or_else(|| panic!("{stage} has a verdict row"));
            assert_eq!(
                row.labels.get(crate::LABEL_CRITERIA).map(String::as_str),
                Some(SELF_REVIEW_CRITERIA_NOT_ASKED),
                "no model was asked, so no standard was applied"
            );
            (
                row.labels
                    .get(crate::LABEL_VERDICT)
                    .cloned()
                    .unwrap_or_default(),
                row.labels
                    .get(crate::LABEL_DECIDED_BY)
                    .cloned()
                    .unwrap_or_default(),
            )
        };

        assert_eq!(
            verdict_of("planner"),
            (
                SELF_REVIEW_VERDICT_PASS.to_string(),
                SELF_REVIEW_DECIDED_BY_PROGRAM_JUDGED.to_string()
            ),
            "the gate decided this artifact goes through, and says who decided"
        );
        assert_eq!(
            verdict_of("generator"),
            (
                SELF_REVIEW_VERDICT_NOT_JUDGED.to_string(),
                SELF_REVIEW_DECIDED_BY_UPSTREAM_UNAVAILABLE.to_string()
            ),
            "nothing was produced, so nothing passed: an outage must not read as quality"
        );
    }

    /// 失败分析提示词的两端按字节发布，零也发布。
    #[tokio::test]
    async fn both_ends_of_the_failure_prompt_history_are_published() {
        let obs = CollaborationObservable::new();
        obs.record_failure_history_bytes(120, 0);

        let metrics = obs.collect_metrics("D8").await.unwrap();
        let bytes = |part: &str| {
            metrics
                .iter()
                .find(|m| {
                    m.name == "ralph_failure_prompt_bytes_total"
                        && m.labels.get("part").map(String::as_str) == Some(part)
                })
                .map(|m| m.value)
                .unwrap_or_else(|| panic!("{part} 这一格在没裁过时也要在"))
        };
        assert_eq!(bytes(RALPH_HISTORY_FED), 120.0);
        assert_eq!(bytes(RALPH_HISTORY_DROPPED), 0.0);
    }

    /// 字节算术独立可断言：累计段与单轮段的算法脱离进程级计数器也能验，
    /// 第一轮的空列表是「历史为空」而不是「没有这格」。
    #[test]
    fn eval_doc_byte_ends_separate_the_section_from_one_round() {
        let empty: Vec<serde_json::Value> = Vec::new();
        assert_eq!(eval_doc_byte_ends(&empty), (2, 0));

        let one = vec![serde_json::json!({"iteration": 1, "plan": "p"})];
        assert_eq!(
            eval_doc_byte_ends(&one).0,
            serde_json::to_string(&one).unwrap().len()
        );
        assert_eq!(
            eval_doc_byte_ends(&one).1,
            serde_json::to_string(&one[0]).unwrap().len()
        );

        let two = vec![
            serde_json::json!({"iteration": 1, "plan": "p"}),
            serde_json::json!({"iteration": 2, "plan": "pp"}),
        ];
        let (total_two, latest_two) = eval_doc_byte_ends(&two);
        let (total_one, latest_one) = eval_doc_byte_ends(&one);
        // The section grows with the round count, and it always exceeds its own
        // newest entry (the brackets and separators alone).
        assert!(total_two > total_one);
        assert!(total_two > latest_two);
        // The second entry is the longer one, so `latest` follows the newest
        // entry rather than staying at the first.
        assert!(latest_two > latest_one);
    }

    /// 评测器文档的两端按字节发布：累计的那段与单轮那段分开，才分得出
    /// 「随轮次增长」与「只有一轮可看」。
    #[tokio::test]
    async fn both_ends_of_the_evaluator_document_are_published() {
        let obs = CollaborationObservable::new();
        obs.record_eval_doc_bytes(14240, 4301);

        let metrics = obs.collect_metrics("D8").await.unwrap();
        let bytes = |part: &str| {
            metrics
                .iter()
                .find(|m| {
                    m.name == "pge_eval_doc_bytes_total"
                        && m.labels.get("part").map(String::as_str) == Some(part)
                })
                .map(|m| m.value)
                .unwrap_or_else(|| panic!("{part} 这一格没跑过时也要在"))
        };
        assert_eq!(bytes(PGE_EVAL_DOC_HISTORY), 14240.0);
        assert_eq!(bytes(PGE_EVAL_DOC_LATEST), 4301.0);
    }

    /// 没记录过时两格都按零摆出——「还没有评测跑过」不能被读成「尺子没接线」。
    #[tokio::test]
    async fn the_evaluator_document_ruler_publishes_zero_before_any_run() {
        let obs = CollaborationObservable::new();
        let metrics = obs.collect_metrics("D8").await.unwrap();
        let cells: Vec<f64> = metrics
            .iter()
            .filter(|m| m.name == "pge_eval_doc_bytes_total")
            .map(|m| m.value)
            .collect();
        assert_eq!(cells.len(), PGE_EVAL_DOC_PARTS.len());
        assert!(cells.iter().all(|v| *v == 0.0));
    }

    /// board 镜像的两端各成一格，零也发布。两头分开正是因为它们不是同一件事：
    /// `dropped` 是省下来的那份重复，`kept` 是守卫故意没动的那种（board 里那份
    /// 与历史不同，是唯一一份）。并成一格就再也分不出「没有重复」与「守卫没认出来」。
    #[tokio::test]
    async fn both_ends_of_the_board_mirror_are_published() {
        let obs = CollaborationObservable::new();

        async fn bytes(obs: &CollaborationObservable, part: &str) -> f64 {
            obs.collect_metrics("D8")
                .await
                .unwrap()
                .iter()
                .find(|m| {
                    m.name == "pge_board_mirror_bytes_total"
                        && m.labels.get("part").map(String::as_str) == Some(part)
                })
                .map(|m| m.value)
                .unwrap_or_else(|| panic!("{part} 这一格在没省过时也要在"))
        }

        assert_eq!(bytes(&obs, BOARD_MIRROR_DROPPED).await, 0.0);
        assert_eq!(bytes(&obs, BOARD_MIRROR_KEPT).await, 0.0);

        obs.record_board_mirror_bytes(4301, 0);
        assert_eq!(bytes(&obs, BOARD_MIRROR_DROPPED).await, 4301.0);
        assert_eq!(bytes(&obs, BOARD_MIRROR_KEPT).await, 0.0);

        obs.record_board_mirror_bytes(0, 512);
        assert_eq!(bytes(&obs, BOARD_MIRROR_DROPPED).await, 4301.0);
        assert_eq!(bytes(&obs, BOARD_MIRROR_KEPT).await, 512.0);
    }

    /// 改写这一步的两种结局各自成格：改写买到了新文本、改写什么都没改。
    /// 「循环从没走到改写」与「每次改写都重写了文本」不能读成同一件事。
    #[tokio::test]
    async fn a_revision_is_counted_by_what_it_rewrote() {
        let obs = CollaborationObservable::new();
        obs.record_self_review_revision("evaluator", SELF_REVIEW_REVISION_UNCHANGED);
        obs.record_self_review_revision("planner", SELF_REVIEW_REVISION_CHANGED);

        let metrics = obs.collect_metrics("D8").await.unwrap();
        let revisions: Vec<&RawMetric> = metrics
            .iter()
            .filter(|m| m.name == "self_review_revision_total")
            .collect();
        let cell = |stage: &str, outcome: &str| {
            revisions
                .iter()
                .find(|m| {
                    m.labels.get(crate::LABEL_STAGE).map(String::as_str) == Some(stage)
                        && m.labels.get(crate::LABEL_OUTCOME).map(String::as_str) == Some(outcome)
                })
                .map(|m| m.value)
                .unwrap_or_else(|| panic!("{stage}/{outcome} 这一格要在"))
        };
        assert_eq!(cell("evaluator", SELF_REVIEW_REVISION_UNCHANGED), 1.0);
        assert_eq!(cell("planner", SELF_REVIEW_REVISION_CHANGED), 1.0);
    }

    #[tokio::test]
    async fn a_yield_is_counted_by_the_cell_it_ended_in() {
        let backend = Arc::new(RecordingBackend::default());
        let obs = CollaborationObservable::new();
        obs.install_metrics_backend(backend.clone());
        obs.record_change_yield(ChangeYieldOutcome::NoArtifacts)
            .await;
        obs.record_change_yield(ChangeYieldOutcome::NoArtifacts)
            .await;
        obs.record_change_yield(ChangeYieldOutcome::Submitted).await;

        let written = backend.counters();
        assert!(
            written
                .iter()
                .all(|(name, _, _)| name == CHANGE_YIELD_METRIC),
            "the count leaves under the registered name: {written:?}"
        );
        assert_eq!(
            backend.cell("outcome", ChangeYieldOutcome::NoArtifacts.as_str()),
            2.0
        );
        assert_eq!(
            backend.cell("outcome", ChangeYieldOutcome::Submitted.as_str()),
            1.0
        );
        // A cause that did not happen is absent, not zero. Both read as no
        // increase over a window, and only one of them is also what a cause
        // this build cannot name would leave behind.
        for outcome in ChangeYieldOutcome::ALL {
            if matches!(
                outcome,
                ChangeYieldOutcome::NoArtifacts | ChangeYieldOutcome::Submitted
            ) {
                continue;
            }
            assert!(
                !written.iter().any(|(_, _, labels)| labels
                    .get(crate::LABEL_OUTCOME)
                    .map(String::as_str)
                    == Some(outcome.as_str())),
                "{} must not be written before it happens",
                outcome.as_str()
            );
        }
    }

    /// The move, not an append: the same series rendered out of two segments of
    /// `/metrics` would be summed twice by any rule that reads it.
    #[tokio::test]
    async fn the_durable_families_no_longer_ride_the_observable_segment() {
        let backend = Arc::new(RecordingBackend::default());
        let obs = CollaborationObservable::new();
        obs.install_metrics_backend(backend.clone());
        obs.record_change_yield(ChangeYieldOutcome::Submitted).await;
        obs.record_change_diff_source(CHANGE_DIFF_SOURCE_TREE).await;

        let metrics = obs.collect_metrics("D8").await.unwrap();
        assert!(metric(&metrics, CHANGE_YIELD_METRIC).is_none());
        assert!(metric(&metrics, CHANGE_DIFF_SOURCE_METRIC).is_none());
        // And they did leave: the rollup is silent about them because they went
        // to the store, not because the call was dropped.
        assert_eq!(backend.counters().len(), 2);
    }

    /// The other half of the same wiring: with no sink the count cannot be
    /// kept anywhere durable, so the failure has to be said out loud — a
    /// counter that quietly stops being written is exactly the reading these
    /// families exist to replace.
    #[tokio::test]
    async fn a_missing_sink_is_reported_once_rather_than_dropped_in_silence() {
        let obs = CollaborationObservable::new();
        obs.record_change_yield(ChangeYieldOutcome::Submitted).await;
        obs.record_change_diff_source(CHANGE_DIFF_SOURCE_MODEL)
            .await;
        assert!(
            obs.uninstalled_backend_reported.load(Ordering::Relaxed),
            "the first write with no backend has to report the wiring"
        );
    }

    /// The label is what an alert rule selects on, so two outcomes sharing one
    /// would make a rule that names either of them read both.
    #[test]
    fn every_declared_yield_outcome_has_its_own_label() {
        let mut seen = std::collections::BTreeSet::new();
        for outcome in ChangeYieldOutcome::ALL {
            let label = outcome.as_str();
            assert!(!label.is_empty(), "{outcome:?} has no label");
            assert!(seen.insert(label), "two outcomes share the label {label}");
        }
    }

    fn unreachable(metrics: &[RawMetric]) -> Vec<String> {
        metrics
            .iter()
            .filter(|m| m.name == "collab_classification_unreachable")
            .filter_map(|m| m.labels.get(crate::LABEL_CLASS).cloned())
            .collect()
    }

    #[tokio::test]
    async fn a_declared_class_that_was_never_recorded_is_reported() {
        let obs = CollaborationObservable::new();
        obs.announce_class(classify::DEGENERATE_LOOP_CLASS);
        obs.record_ralph_termination(classify::UNCLASSIFIED_CLASS);

        let metrics = obs.collect_metrics("D8").await.unwrap();
        assert_eq!(
            unreachable(&metrics),
            vec![classify::DEGENERATE_LOOP_CLASS.to_string()],
            "a class declared but never recorded is the contradiction the plane must surface"
        );
    }

    #[tokio::test]
    async fn a_class_recorded_after_being_declared_clears_the_contradiction() {
        let obs = CollaborationObservable::new();
        obs.announce_class(classify::DEGENERATE_LOOP_CLASS);
        let metrics = obs.collect_metrics("D8").await.unwrap();
        assert_eq!(unreachable(&metrics).len(), 1);

        obs.record_ralph_termination(classify::DEGENERATE_LOOP_CLASS);
        let metrics = obs.collect_metrics("D8").await.unwrap();
        assert!(unreachable(&metrics).is_empty());
    }

    #[tokio::test]
    async fn nothing_declared_reports_no_unreachable_class() {
        let obs = CollaborationObservable::new();
        obs.record_ralph_termination("stagnated");
        let metrics = obs.collect_metrics("D8").await.unwrap();
        assert!(unreachable(&metrics).is_empty());
    }

    fn route_cells(metrics: &[RawMetric]) -> Vec<(String, String, f64)> {
        metrics
            .iter()
            .filter(|m| m.name == "collab_route_decisions_total")
            .map(|m| {
                (
                    m.labels
                        .get(crate::LABEL_STAGE)
                        .cloned()
                        .unwrap_or_default(),
                    m.labels.get(crate::LABEL_MODE).cloned().unwrap_or_default(),
                    m.value,
                )
            })
            .collect()
    }

    fn scale_cells(metrics: &[RawMetric]) -> Vec<(String, f64)> {
        metrics
            .iter()
            .filter(|m| m.name == "collab_declared_scale_total")
            .map(|m| {
                (
                    m.labels.get(crate::LABEL_TIER).cloned().unwrap_or_default(),
                    m.value,
                )
            })
            .collect()
    }

    fn input_cells(metrics: &[RawMetric]) -> Vec<(String, f64)> {
        metrics
            .iter()
            .filter(|m| m.name == "collab_declaration_inputs_total")
            .map(|m| {
                (
                    m.labels
                        .get(crate::LABEL_INPUT)
                        .cloned()
                        .unwrap_or_default(),
                    m.value,
                )
            })
            .collect()
    }

    /// 谁在接活，按员工分开读。合成一个总数的话，「轮转把活均分了」与「名册上
    /// 其余的人只是名单上的一行」在读数上同形。
    #[tokio::test]
    async fn work_items_are_counted_per_employee() {
        let obs = CollaborationObservable::new();
        obs.record_work_item_taken("agent-a");
        obs.record_work_item_taken("agent-a");
        obs.record_work_item_taken("agent-b");

        let metrics = obs.collect_metrics("D8").await.unwrap();
        let cell = |who: &str| {
            metrics
                .iter()
                .filter(|m| m.name == "collab_work_items_taken_total")
                .find(|m| m.labels.get(crate::LABEL_AGENT_ID) == Some(&who.to_string()))
                .map(|m| m.value)
        };
        assert_eq!(cell("agent-a"), Some(2.0));
        assert_eq!(cell("agent-b"), Some(1.0));
        // 没接过活的人不出现在这一面：名册的成员集合不在这张表里，补出来的
        // 零会把「走了的那个人」写成「一个还在但不干活的人」。
        assert_eq!(cell("agent-c"), None);
    }

    /// Counting by stage is the point: the mode alone cannot say whether the
    /// shortcut is still being taken or whether every request now falls through
    /// to the static score.
    #[tokio::test]
    async fn route_decisions_are_counted_per_stage_and_mode() {
        let obs = CollaborationObservable::new();
        obs.record_route_decision("declared_scale", "direct");
        obs.record_route_decision("declared_scale", "direct");
        obs.record_route_decision("score", "roundtable");

        let metrics = obs.collect_metrics("D8").await.unwrap();
        let cells = route_cells(&metrics);
        let find = |stage: &str, mode: &str| {
            cells
                .iter()
                .find(|(s, m, _)| s == stage && m == mode)
                .map(|(_, _, v)| *v)
                .unwrap_or_default()
        };
        assert_eq!(find("declared_scale", "direct"), 2.0);
        assert_eq!(find("score", "roundtable"), 1.0);
        assert_eq!(find("keyword", "pipeline"), 0.0);
    }

    /// The whole cross product is published, zeros included. A stage that never
    /// fired and a stage whose instrumentation was removed would otherwise be
    /// the same reading — an absent series.
    #[tokio::test]
    async fn every_route_cell_exists_before_anything_is_routed() {
        let obs = CollaborationObservable::new();
        let metrics = obs.collect_metrics("D8").await.unwrap();
        let cells = route_cells(&metrics);
        assert_eq!(
            cells.len(),
            crate::profile::RouteStage::ALL.len() * crate::profile::PgeMode::ALL.len(),
            "one cell per (stage, mode): {cells:?}"
        );
        assert!(cells.iter().all(|(_, _, v)| *v == 0.0), "{cells:?}");
    }

    /// The tiering reads what a request declares, so "no request declared
    /// anything" has to be readable. If the declaration face went away, every
    /// cell would be zero — and that is exactly the state this series makes
    /// distinguishable from "no prose-only request arrived", which is also all
    /// zeros in the shortcut cell.
    #[tokio::test]
    async fn the_declaration_face_is_published_before_anything_declares() {
        let obs = CollaborationObservable::new();
        obs.record_declared_scale("unknown");
        let metrics = obs.collect_metrics("D8").await.unwrap();
        let cells = scale_cells(&metrics);
        assert_eq!(cells.len(), crate::profile::SCALE_LABELS.len(), "{cells:?}");
        let unknown = cells
            .iter()
            .find(|(tier, _)| tier == "unknown")
            .expect("unknown is published");
        assert_eq!(unknown.1, 1.0);
        let shortcut = cells
            .iter()
            .find(|(tier, _)| tier == "shortcut")
            .expect("the shortcut cell is published even at zero");
        assert_eq!(shortcut.1, 0.0);
    }

    /// Each declaration the tiering reads has a cell before any traffic.
    ///
    /// This is the reading that separates "no request declares any more" from
    /// "one declaration has no producer". Both leave the tier cells that only
    /// that declaration feeds at zero; only this series says which input went
    /// missing, and a cell that is absent instead of zero reads as a declaration
    /// that never existed.
    #[tokio::test]
    async fn every_declaration_the_tiering_reads_has_a_cell() {
        let obs = CollaborationObservable::new();
        obs.record_declaration_input(crate::profile::DeclarationInput::Diff.as_str());
        let metrics = obs.collect_metrics("D8").await.unwrap();
        let cells = input_cells(&metrics);
        assert_eq!(
            cells.len(),
            crate::profile::DeclarationInput::ALL.len(),
            "{cells:?}"
        );
        let diff = cells
            .iter()
            .find(|(input, _)| input == "diff")
            .expect("diff is published");
        assert_eq!(diff.1, 1.0);
        let goal_paths = cells
            .iter()
            .find(|(input, _)| input == "goal_paths")
            .expect("an input nothing carried is published as a zero cell");
        assert_eq!(goal_paths.1, 0.0);
    }

    /// The chart's rule selects on label values this build produces.
    ///
    /// A rule that names a tier nothing publishes never fires and never says so,
    /// which is the silent half of the defect it was written to catch. Read from
    /// the chart rather than from a list kept here: the two sides are maintained
    /// in different files, and only one of them is compiled.
    #[test]
    fn the_routing_rule_selects_on_tiers_this_build_publishes() {
        const RULE: &str = ROUTING_DECLARATION_FACE_GONE_RULE;
        const METRIC: &str = "collab_declared_scale_total";

        let config = std::fs::read_to_string(repo_root().join("deploy/assets/files/cogneva.json"))
            .expect("read the chart's cogneva.json");
        let parsed: serde_json::Value = serde_json::from_str(&config).expect("chart JSON parses");
        let rule = parsed["observability"]["infra_watch"]["rules"]
            .as_array()
            .expect("rules array")
            .iter()
            .find(|r| r["name"].as_str() == Some(RULE))
            .unwrap_or_else(|| panic!("the chart is missing rule {RULE}"));

        let promql = rule["promql"].as_str().unwrap_or_default();
        assert!(
            promql.contains(METRIC),
            "the rule must read the series this crate publishes: {promql}"
        );
        let tiers = tier_label_values(promql);
        assert!(
            !tiers.is_empty(),
            "the rule must select tiers, not the whole series: {promql}"
        );
        for tier in &tiers {
            assert!(
                crate::profile::SCALE_LABELS.contains(&tier.as_str()),
                "rule {RULE} selects tier=\"{tier}\", which nothing publishes: {:?}",
                crate::profile::SCALE_LABELS
            );
        }
        // The rule is about the tiering's input face, so it must select the
        // measured tiers. Selecting `unknown` instead would read "requests
        // declared nothing", which is also true of a deployment where the
        // selector was never handed a profile — a different fault that the
        // routing count already covers.
        for tiers_measured in ["shortcut", "deep", "none"] {
            assert!(
                tiers.contains(&tiers_measured.to_string()),
                "rule {RULE} must select tier=\"{tiers_measured}\": {tiers:?}"
            );
        }
    }

    /// Every `tier="x"` and `tier=~"x|y"` value in a promql expression.
    fn tier_label_values(promql: &str) -> Vec<String> {
        let mut values = Vec::new();
        let mut rest = promql;
        while let Some(at) = rest.find("tier=") {
            rest = &rest[at + "tier=".len()..];
            rest = rest.strip_prefix('~').unwrap_or(rest);
            let Some(quoted) = rest.strip_prefix('"') else {
                continue;
            };
            let Some(end) = quoted.find('"') else { break };
            for value in quoted[..end].split('|') {
                if !value.is_empty() {
                    values.push(value.to_string());
                }
            }
            rest = &quoted[end..];
        }
        values
    }

    /// The boundary gate's three verdicts and its five dimensions are all on
    /// the wire before anything has happened, and each cell counts only what
    /// was recorded into it. The zero cells are the point: `no_rules` has to be
    /// readable as a cell, because a rule set that was never reached is a
    /// configuration fault that a violations-only counter reports as silence.
    #[tokio::test]
    async fn every_boundary_cell_is_published_and_counted_apart() {
        let obs = CollaborationObservable::new();
        let metrics = obs.collect_metrics("D8").await.unwrap();
        let cell = |metrics: &[RawMetric], name: &str, label: &str, value: &str| {
            metrics
                .iter()
                .find(|m| {
                    m.name == name
                        && m.labels.get(label).map(String::as_str) == Some(value)
                })
                .map(|m| m.value)
                .unwrap_or_else(|| {
                    panic!("{name}{{{label}=\"{value}\"}} must be published, at 0 when nothing was recorded")
                })
        };

        for outcome in BOUNDARY_OUTCOMES {
            assert_eq!(
                cell(
                    &metrics,
                    "collab_boundary_evaluation_total",
                    "outcome",
                    outcome
                ),
                0.0,
                "{outcome} must be published even with nothing recorded into it"
            );
        }
        for dimension in BOUNDARY_DIMENSIONS {
            assert_eq!(
                cell(
                    &metrics,
                    "collab_boundary_violation_total",
                    "dimension",
                    dimension
                ),
                0.0
            );
        }

        obs.record_boundary_evaluation(BOUNDARY_NO_HARD_RULES);
        obs.record_boundary_evaluation(BOUNDARY_PASSED);
        obs.record_boundary_evaluation(BOUNDARY_VIOLATED);
        obs.record_boundary_violation("TokenBudget");
        obs.record_boundary_violation("TokenBudget");
        obs.record_boundary_violation("DataBoundary");

        let metrics = obs.collect_metrics("D8").await.unwrap();
        assert_eq!(
            cell(
                &metrics,
                "collab_boundary_evaluation_total",
                "outcome",
                BOUNDARY_NO_HARD_RULES
            ),
            1.0
        );
        assert_eq!(
            cell(
                &metrics,
                "collab_boundary_evaluation_total",
                "outcome",
                BOUNDARY_PASSED
            ),
            1.0
        );
        assert_eq!(
            cell(
                &metrics,
                "collab_boundary_evaluation_total",
                "outcome",
                BOUNDARY_VIOLATED
            ),
            1.0
        );
        assert_eq!(
            cell(
                &metrics,
                "collab_boundary_violation_total",
                "dimension",
                "TokenBudget"
            ),
            2.0
        );
        assert_eq!(
            cell(
                &metrics,
                "collab_boundary_violation_total",
                "dimension",
                "DataBoundary"
            ),
            1.0
        );
        assert_eq!(
            cell(
                &metrics,
                "collab_boundary_violation_total",
                "dimension",
                "TimeBoundary"
            ),
            0.0,
            "counting one dimension twice must not move another"
        );
    }

    /// Five verdict cells on the wire before anything is judged, and each counts
    /// only what was recorded into it.
    ///
    /// The zeros are the reading: a cell that stays at zero is a verdict this
    /// build never reaches, which is a different fact from a verdict nobody
    /// looked for. Publishing only the cells that have counts would make a
    /// renamed or dead branch invisible on the one face that exists to price
    /// the plan.
    #[tokio::test]
    async fn every_self_evolution_verdict_cell_is_published_and_counted_apart() {
        let obs = CollaborationObservable::new();
        let metrics = obs.collect_metrics("D8").await.unwrap();
        let cell = |metrics: &[RawMetric], name: &str, label: &str, value: &str| {
            metrics
                .iter()
                .find(|m| m.name == name && m.labels.get(label).map(String::as_str) == Some(value))
                .map(|m| m.value)
                .unwrap_or_else(|| {
                    panic!("{name}{{{label}=\"{value}\"}} must be published, at 0 when nothing was recorded")
                })
        };

        for cause in SELF_EVOLUTION_VERDICT_CAUSES {
            assert_eq!(
                cell(&metrics, "self_evolution_verdict_total", "cause", cause),
                0.0,
                "{cause} must be published even with nothing recorded into it"
            );
        }

        obs.record_self_evolution_verdict(SELF_EVOLUTION_VERDICT_AIMED_ELSEWHERE);
        obs.record_self_evolution_verdict(SELF_EVOLUTION_VERDICT_AIMED_ELSEWHERE);
        obs.record_self_evolution_verdict(SELF_EVOLUTION_VERDICT_WELL_FORMED);

        let metrics = obs.collect_metrics("D8").await.unwrap();
        assert_eq!(
            cell(
                &metrics,
                "self_evolution_verdict_total",
                "cause",
                SELF_EVOLUTION_VERDICT_AIMED_ELSEWHERE
            ),
            2.0
        );
        assert_eq!(
            cell(
                &metrics,
                "self_evolution_verdict_total",
                "cause",
                SELF_EVOLUTION_VERDICT_WELL_FORMED
            ),
            1.0
        );
        assert_eq!(
            cell(
                &metrics,
                "self_evolution_verdict_total",
                "cause",
                SELF_EVOLUTION_VERDICT_NO_ARTIFACT
            ),
            0.0,
            "counting one verdict twice must not move another"
        );
    }

    #[tokio::test]
    async fn self_evolution_verdict_scores_are_counted_by_cause_and_band() {
        let obs = CollaborationObservable::new();
        obs.record_self_evolution_verdict_score(SELF_EVOLUTION_VERDICT_AIMED_ELSEWHERE, Some(20));
        obs.record_self_evolution_verdict_score(SELF_EVOLUTION_VERDICT_AIMED_ELSEWHERE, Some(46));
        obs.record_self_evolution_verdict_score(SELF_EVOLUTION_VERDICT_WELL_FORMED, Some(85));
        let metrics = obs.collect_metrics("D8").await.unwrap();
        let score_cell = |cause: &str, band: &str| {
            metrics
                .iter()
                .find(|m| {
                    m.name == "self_evolution_verdict_score_total"
                        && m.labels.get("cause").map(String::as_str) == Some(cause)
                        && m.labels.get("band").map(String::as_str) == Some(band)
                })
                .map(|m| m.value)
                .unwrap_or_else(|| panic!("missing score cell cause={cause} band={band}"))
        };
        assert_eq!(
            score_cell(SELF_EVOLUTION_VERDICT_AIMED_ELSEWHERE, "20-59"),
            2.0
        );
        assert_eq!(
            score_cell(SELF_EVOLUTION_VERDICT_AIMED_ELSEWHERE, "85-100"),
            0.0
        );
        assert_eq!(
            score_cell(SELF_EVOLUTION_VERDICT_WELL_FORMED, "85-100"),
            1.0
        );
    }

    /// All six failure-analysis routes are on the wire before any failure has
    /// been analysed, and each counts only what was recorded into it.
    ///
    /// The two class cells are the ones a reader joins against
    /// `ralph_terminations_total`: a class this face has never counted while
    /// the termination face has is a reader that stopped recognising the
    /// marker, which is the failure this face exists to make visible. A test
    /// that only checked the four paid cells would pass in exactly that
    /// situation.
    #[tokio::test]
    async fn every_failure_route_is_published_and_counted_apart() {
        let obs = CollaborationObservable::new();
        let metrics = obs.collect_metrics("D8").await.unwrap();
        let cell = |metrics: &[RawMetric], name: &str, label: &str, value: &str| {
            metrics
                .iter()
                .find(|m| {
                    m.name == name
                        && m.labels.get(label).map(String::as_str) == Some(value)
                })
                .map(|m| m.value)
                .unwrap_or_else(|| {
                    panic!("{name}{{{label}=\"{value}\"}} must be published, at 0 when nothing was recorded")
                })
        };

        for route in FAILURE_ROUTES {
            assert_eq!(
                cell(&metrics, "ralph_failure_route_total", "route", route),
                0.0,
                "{route} must be published even with nothing recorded into it"
            );
        }
        // The two class cells are read against the termination face by name, so
        // this test would keep passing if someone re-spelled them here only.
        assert!(FAILURE_ROUTES.contains(&crate::squad::classify::DEGENERATE_LOOP_CLASS));
        assert!(FAILURE_ROUTES.contains(&crate::squad::classify::TERMINAL_ENV_FAILURE_CLASS));

        obs.record_failure_route(FAILURE_ROUTE_REPEATED);
        obs.record_failure_route(FAILURE_ROUTE_REPEATED);
        obs.record_failure_route(crate::squad::classify::DEGENERATE_LOOP_CLASS);
        obs.record_failure_route(FAILURE_ROUTE_LLM_FAILED);

        let metrics = obs.collect_metrics("D8").await.unwrap();
        assert_eq!(
            cell(
                &metrics,
                "ralph_failure_route_total",
                "route",
                FAILURE_ROUTE_REPEATED
            ),
            2.0,
            "the same route recorded twice is two, not one"
        );
        assert_eq!(
            cell(
                &metrics,
                "ralph_failure_route_total",
                "route",
                FAILURE_ROUTE_LLM_FAILED
            ),
            1.0
        );
        assert_eq!(
            cell(
                &metrics,
                "ralph_failure_route_total",
                "route",
                crate::squad::classify::DEGENERATE_LOOP_CLASS
            ),
            1.0
        );
        // The three cells nothing was recorded into must have stayed at zero:
        // a face that published a total instead of the cells would move all of
        // them together and read as every route being taken at once.
        for untouched in [
            crate::squad::classify::TERMINAL_ENV_FAILURE_CLASS,
            FAILURE_ROUTE_LLM_CLASSIFIED,
            FAILURE_ROUTE_LLM_ABSENT,
        ] {
            assert_eq!(
                cell(&metrics, "ralph_failure_route_total", "route", untouched),
                0.0,
                "{untouched} must not move when other routes are recorded"
            );
        }
    }

    /// All four independent-review cells are on the wire before the gate has
    /// been asked anything, and each counts only what was recorded into it.
    ///
    /// The two `not_asked_*` cells are the reason the family exists at all: they
    /// are the saving (one evaluator call, the fattest prompt in the chain) and
    /// they are written by a branch that spends nothing, so on a series that
    /// only counts what it bought they would be silence — the same silence a
    /// deleted call site leaves.
    #[tokio::test]
    async fn every_independent_review_cell_is_published_and_counted_apart() {
        let obs = CollaborationObservable::new();
        let cell = |metrics: &[RawMetric], outcome: &str| {
            metrics
                .iter()
                .find(|m| {
                    m.name == "pge_independent_review_total"
                        && m.labels.get(crate::LABEL_OUTCOME).map(String::as_str) == Some(outcome)
                })
                .map(|m| m.value)
                .unwrap_or_else(|| {
                    panic!("pge_independent_review_total{{outcome=\"{outcome}\"}} must be published, at 0 when nothing was recorded")
                })
        };

        let metrics = obs.collect_metrics("D8").await.unwrap();
        for outcome in INDEPENDENT_REVIEW_OUTCOMES {
            assert_eq!(
                cell(&metrics, outcome),
                0.0,
                "{outcome} must be published even with nothing recorded into it"
            );
        }

        obs.record_independent_review(INDEPENDENT_REVIEW_NOT_ASKED_NO_PRIOR_VERDICT);
        obs.record_independent_review(INDEPENDENT_REVIEW_NOT_ASKED_NO_PRIOR_VERDICT);
        obs.record_independent_review(INDEPENDENT_REVIEW_NOT_ANSWERED);
        obs.record_independent_review(INDEPENDENT_REVIEW_AGREED);
        obs.record_independent_review(INDEPENDENT_REVIEW_REJECTED);

        let metrics = obs.collect_metrics("D8").await.unwrap();
        assert_eq!(
            cell(&metrics, INDEPENDENT_REVIEW_NOT_ASKED_NO_PRIOR_VERDICT),
            2.0
        );
        assert_eq!(cell(&metrics, INDEPENDENT_REVIEW_AGREED), 1.0);
        assert_eq!(cell(&metrics, INDEPENDENT_REVIEW_REJECTED), 1.0);
        assert_eq!(
            cell(&metrics, INDEPENDENT_REVIEW_NOT_ANSWERED),
            1.0,
            "a reviewer that was paid and answered nothing is not a saving and not a verdict"
        );
        assert_eq!(
            cell(&metrics, INDEPENDENT_REVIEW_NOT_ASKED_DISABLED),
            0.0,
            "a saving for one reason must not be counted as a saving for another"
        );
    }

    /// Every cell of the moderator's face is published, and each counts its own
    /// outcome. The `not_asked_disabled` cell is the reason the others are
    /// readable: without it, "the moderator was never configured" and "the
    /// moderator decided Continue every round" are the same absence.
    #[tokio::test]
    async fn every_moderator_cell_is_published_and_counted_apart() {
        let obs = CollaborationObservable::new();
        let cell = |metrics: &[RawMetric], outcome: &str| {
            metrics
                .iter()
                .find(|m| {
                    m.name == "pge_moderator_consulted_total"
                        && m.labels.get(crate::LABEL_OUTCOME).map(String::as_str) == Some(outcome)
                })
                .map(|m| m.value)
                .unwrap_or_else(|| {
                    panic!("pge_moderator_consulted_total{{outcome=\"{outcome}\"}} must be published, at 0 when nothing was recorded")
                })
        };

        let metrics = obs.collect_metrics("D8").await.unwrap();
        for outcome in MODERATOR_OUTCOMES {
            assert_eq!(
                cell(&metrics, outcome),
                0.0,
                "{outcome} must be published even with nothing recorded into it"
            );
        }

        obs.record_moderator_consulted(MODERATOR_CONTINUE);
        obs.record_moderator_consulted(MODERATOR_CONTINUE);
        obs.record_moderator_consulted(MODERATOR_ACCEPT_PARTIAL);

        let metrics = obs.collect_metrics("D8").await.unwrap();
        assert_eq!(cell(&metrics, MODERATOR_CONTINUE), 2.0);
        assert_eq!(cell(&metrics, MODERATOR_ACCEPT_PARTIAL), 1.0);
        assert_eq!(
            cell(&metrics, MODERATOR_NOT_ASKED_DISABLED),
            0.0,
            "a round that was moderated must not be counted as one that had no moderator"
        );
        assert_eq!(cell(&metrics, MODERATOR_CHANGE_STRATEGY), 0.0);
        assert_eq!(cell(&metrics, MODERATOR_ESCALATE), 0.0);
    }

    /// Every cell of the consensus floor is published, and the three that are
    /// not "met" stay apart: a floor that refuses a low score, a floor that had
    /// no score to read, and a round that never reached a judgement are three
    /// different facts about the debate, and folding them into one cell would
    /// let a broken threshold look like a debate that ended early.
    #[tokio::test]
    async fn every_consensus_floor_cell_is_published_and_counted_apart() {
        let obs = CollaborationObservable::new();
        let cell = |metrics: &[RawMetric], outcome: &str| {
            metrics
                .iter()
                .find(|m| {
                    m.name == "pge_consensus_floor_total"
                        && m.labels.get(crate::LABEL_OUTCOME).map(String::as_str) == Some(outcome)
                })
                .map(|m| m.value)
                .unwrap_or_else(|| {
                    panic!("pge_consensus_floor_total{{outcome=\"{outcome}\"}} must be published, at 0 when nothing was recorded")
                })
        };

        let metrics = obs.collect_metrics("D8").await.unwrap();
        for outcome in CONSENSUS_FLOOR_OUTCOMES {
            assert_eq!(
                cell(&metrics, outcome),
                0.0,
                "{outcome} must be published even with nothing recorded into it"
            );
        }

        obs.record_consensus_floor(CONSENSUS_FLOOR_MET);
        obs.record_consensus_floor(CONSENSUS_FLOOR_MET);
        obs.record_consensus_floor(CONSENSUS_FLOOR_SCORE_ABSENT);

        let metrics = obs.collect_metrics("D8").await.unwrap();
        assert_eq!(cell(&metrics, CONSENSUS_FLOOR_MET), 2.0);
        assert_eq!(
            cell(&metrics, CONSENSUS_FLOOR_SCORE_ABSENT),
            1.0,
            "a Pass with no score is not a Pass below the floor"
        );
        assert_eq!(
            cell(&metrics, CONSENSUS_FLOOR_NOT_MET),
            0.0,
            "nothing was recorded below the floor, so that cell must stay flat"
        );
        assert_eq!(cell(&metrics, CONSENSUS_FLOOR_NOT_A_PASS), 0.0);
        assert_eq!(cell(&metrics, CONSENSUS_FLOOR_NOT_JUDGED), 0.0);
    }

    /// The extractor reads both spellings the chart uses, so a rule that moves
    /// from an equality to a regex does not silently stop being checked.
    #[test]
    fn tier_values_are_read_from_both_matcher_spellings() {
        let mut one = tier_label_values(r#"x{tier="unknown"}"#);
        one.sort();
        assert_eq!(one, vec!["unknown".to_string()]);
        let mut many = tier_label_values(r#"x{tier=~"shortcut|deep|none"} y{tier="unknown"}"#);
        many.sort();
        assert_eq!(
            many,
            vec![
                "deep".to_string(),
                "none".to_string(),
                "shortcut".to_string(),
                "unknown".to_string()
            ]
        );
    }

    /// Which end a round's diff came from leaves under the label a reader
    /// selects on, and it is one of the named ends rather than a string that
    /// happens to look like one.
    #[tokio::test]
    async fn a_change_diff_is_counted_by_the_end_it_came_from() {
        let backend = Arc::new(RecordingBackend::default());
        let obs = CollaborationObservable::new();
        obs.install_metrics_backend(backend.clone());
        obs.record_change_diff_source(CHANGE_DIFF_SOURCE_TREE).await;

        let written = backend.counters();
        assert_eq!(written.len(), 1);
        assert_eq!(written[0].0, CHANGE_DIFF_SOURCE_METRIC);
        assert_eq!(written[0].1, 1.0);
        assert_eq!(
            written[0].2.get(crate::LABEL_SOURCE).map(String::as_str),
            Some(CHANGE_DIFF_SOURCE_TREE)
        );
        assert!(CHANGE_DIFF_SOURCES.contains(&CHANGE_DIFF_SOURCE_TREE));
    }

    /// The two ends are one closed set with one definition: the writer names a
    /// constant, not a literal of its own, or a rename on one side counts a
    /// fact that happened under a cell no reader was told about.
    #[test]
    fn every_change_diff_end_is_named_once() {
        let mut seen = std::collections::BTreeSet::new();
        for source in CHANGE_DIFF_SOURCES {
            assert!(!source.is_empty());
            assert!(seen.insert(source), "two ends share the name {source}");
        }
    }
}
