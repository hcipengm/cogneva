//! GitHub discovery loop — the autonomous sensor loop from the design doc.
//!
//! Each round: scan issues → rebuild/refresh conversations → triage →
//! either submit a `platform_issue_fix` task to the orchestrator, post a
//! clarification question, escalate, or skip. Then poll tracked PRs and
//! record outcomes into the reflection engine.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::config::GitHubIntegrationConfig;
use cog_core::contract::work_item::PLATFORM_AGENT_TASK;
use cog_core::{
    ActionPlannerMeta, ActionPlannerSource, OrchestratorControl, SFError, Task, TaskStatus,
    TaskType,
};

use crate::conversation::{ConversationState, IssueConversation};
use crate::discovery::IssueDiscovery;
use crate::error::{CogGitHubError, Result};
use crate::outcome_recorder::OutcomeRecorder;
use crate::provider::{
    CiFailureEvent, CiRunSummary, CodePlatformProvider, PlatformComment, PlatformIssue,
};
use crate::triage::{IssueTriage, TriageDecision};

/// 发现循环在共用库上争的那行租约。按工作命名而不是按循环命名：两个平台轮询是同一
/// 段代码的两个实例，它们防的是同一件事——两个副本各自顺着同一批 issue 追问同一句话。
pub const DISCOVERY_ROLE: &str = "issue_discovery";

/// 发现循环这个机器员工的 agent_id：外部发现的到达与接手都记在它名下。
pub const DISCOVERY_AGENT: &str = "github-discovery";

/// What a single assess task declares it will take. Nothing ends the row at
/// this number; it must still exceed the wait budget below, so the poller's
/// "I stopped waiting" is the statement a round hears, not the row's.
// cap: fixed — 必须长于下面的等待预算，这样轮询放弃先于任何对行的看法
// keep: 删掉后轮询放弃晚于对行的看法，一行被判超时时任务还在等；由「必须长于等待预算」兜住
const ASSESS_TASK_DECLARED_SECS: u64 = 120;
/// How long the discovery loop blocks waiting for an assess verdict before it
/// gives up and falls back to the local heuristic this round.
// cap: fixed — 等这么久拿不到判词就落回本地启发式，这一轮不再等下去
// keep: 删掉后拿不到判词就一直等，这一轮不落回本地启发式；由「拿不到就落回本地启发式」兜住
// wall: 等=一次评估给出判词 / 等不到=这一轮落回本地启发式，不再等下去；判词没来不等于判词是「否」 / 续跑=能，下一轮重新等
const ASSESS_WAIT_TIMEOUT_SECS: u64 = 100;
/// Poll interval while waiting for the assess task to complete.
// cap: fixed — 等待期间多久问一次
// keep: 删掉后等待期间问得太密或太疏，判词到达与发现之间没有格；由「等待期间多久问一次」兜住
const ASSESS_POLL_INTERVAL_MS: u64 = 500;
/// Judgement-logic epoch mixed into the assess task id hash. Bump it when the
/// judge prompt/logic changes, or after a bulk queue reset, to force one
/// fresh judgement round; identical content under the same epoch reuses the
/// existing task (and its verdict) instead of paying for a duplicate.
const ASSESS_JUDGE_EPOCH: &str = "v4";

/// 可执行性判据的稳定半段：角色、四条判定的定义、答案的形状。
///
/// 它随工作件走，不留在接活的一侧：一件活由交活的人说清「拿什么材料、怎么
/// 做、做完算什么」，接活的人只提供循环与工具。它经
/// `cog_core::contract::prompt::PROMPT_CONTRACT_KEY` 渲染在请求最前面，所以
/// 每条意图的请求共享同一段前缀，而不是各自重买一遍。
const INTENT_ASSESS_CONTRACT: &str = "\
Decide carefully whether this intent is actionable for an autonomous \
software-engineering agent. Output exactly one JSON verdict and nothing else.\n\
\n\
The document carries the intent under \"task\": its kind, number, title, body, \
labels, author and the follow-up comment thread. Attached media \
(screenshots/recordings) arrive as separate content blocks; inspect them — a \
screenshot may contain the exact error and reproduction steps.\n\
\n\
Decide actionability from the WHOLE content of the intent:\n\
- fix: the intent is clear enough to act on now (a reproducible bug, or a concrete \
request the agent can realize). Code-level security vulnerabilities belong HERE: the \
fix pipeline runs in a sandbox and its output passes self-review and CI gates before \
merge, so a security defect in the code is exactly what the agent can and should fix. \
Do NOT ask again once enough information is present.\n\
- clarify: essential information is still missing (expected vs actual behavior, \
reproduction steps, or version). Put the single most useful question in `question`.\n\
- skip: not worth acting on (out of scope, not a bug, a duplicate, etc.).\n\
- escalate: ONLY when writing code cannot resolve it — it needs human credentials or \
identity, legal/compliance judgment, physical or billing actions, or the request \
itself is malicious (adding backdoors, exfiltrating secrets). Never escalate merely \
because a defect is sensitive or security-related.\n\
\n\
Reply with ONE JSON object only, no prose, no code fence:\n\
{\"decision\": \"fix|clarify|skip|escalate\", \"question\": \"\", \"priority\": 1-5, \"reason\": \"\"}\n\
priority is 1 (highest) to 5 (lowest). When decision is not `clarify`, leave question empty. \
Write the question in the same language the reporter used.";
/// Maximum cross-validation tasks running concurrently for this instance.
// cap: fixed — 这个实例同时能跑几条交叉验证
// keep: 删掉后这个实例同时跑任意多条交叉验证，把上游与内存一起压住；由「这个实例同时能跑几条」兜住
const MAX_CROSS_VALIDATION_INFLIGHT: usize = 3;
/// What one cross-validation task declares it will take (apply + workspace
/// tests + optional eval A/B in the sandbox).
// cap: fixed — 一条交叉验证要应用补丁、跑工作区测试、可选在沙箱里做 A/B 评测，所以声明按小时计
// keep: 删掉后回到「一条交叉验证要应用补丁、跑工作区测试、可选在沙箱里做 A/B 评测，所以声明按小时计」所描述的情形；由这条约定兜住
const CROSS_VALIDATE_TASK_DECLARED_SECS: u64 = 3600;
/// Upper bound of the per-intent exponential backoff after terminal
/// (deterministic) upstream failures. Quota/billing windows reset on a
/// day scale; probing more often than this cap only adds failed attempts
/// without speeding recovery. Six hours bounds the post-reset recovery
/// lag while keeping probe cost at one failed call per intent per window.
// cap: fixed — 六小时界住重置之后的恢复滞后，同时让探测成本停在「每个意图每窗一次失败的调用」
// keep: 删掉后重置之后的恢复滞后无界，探测成本不再停在每窗一次调用；由「六小时界住恢复滞后」兜住
const TERMINAL_BACKOFF_CAP_SECS: u64 = 6 * 60 * 60;
/// How long a finished attempt keeps its intent answered, counted from the
/// round that saw it finish rather than from the row that carried it.
///
/// A completed attempt is a verdict about the intent ("this was fixed"), and
/// a verdict whose lifetime is whatever the terminal-row retention happens to
/// be is not a verdict anyone owns: a 1-hour retention re-ran the same intent
/// three times in seventeen hours, and the fix for that is not "make the
/// retention longer" but "let the verdict say how long it lasts". The whole
/// point of keeping the fact here is that the retention can then be set for
/// its own reason — how long a terminal row stays readable — without moving
/// this one by accident.
///
/// Two days because the platform, not this timer, is what actually ends an
/// answered intent: a fix that landed closes the issue and the intent stops
/// being discovered at all. This window only covers the case where we believed
/// we fixed something and the issue is still open — long enough that a still-
/// broken issue is re-examined at most once per working day or so, and long
/// enough to sit out a quota window that kept the attempt from being a real
/// test of the fix.
// cap: fixed — 要长过一个曾让那次尝试不构成真正验证的配额窗
// keep: 删掉后那次尝试在让它不构成真正验证的配额窗内就被读成已答；由「要长过那个配额窗」兜住
const ANSWERED_GRACE_SECS: u64 = 48 * 60 * 60;

/// Whether a failed processing attempt is deterministic: retrying the same
/// intent next tick cannot succeed until an external window resets
/// (quota/billing) or credentials change (auth/protocol).
///
/// The type decides first, because the type is what the transport observed
/// (an HTTP status) and it does not change with wording. Text is consulted for
/// exactly one thing: our own in-band wire marker, which a producer upstream
/// of us wrote to declare the run an environment/protocol failure. The
/// upstream's own prose is never matched — the same condition is spelled
/// differently per provider and per locale, so prose matching both records one
/// cause under several names and goes blind the day an upstream rewords.
///
/// The marker answers the environment question, not the terminal one, so the
/// text is handed to the repository's single terminal verdict instead of being
/// matched here: a marker that carries its own typed refusal — an upstream
/// answer of `server_error`, `rate_limited` or `transport` — is a refusal that
/// is worth another attempt, and reading the bare prefix would block the
/// intake on exactly the runs the retry layer is willing to refill. Only a
/// marker with no retryable type behind it is deterministic.
///
/// Rate limits are excluded by construction:
/// [`cog_core::SFError::is_terminal_upstream_failure`] only credits quota and
/// credentials, and per-minute signals must keep the normal next-tick retry.
fn is_terminal_failure(err: &CogGitHubError) -> bool {
    if err.is_terminal_upstream_failure() {
        return true;
    }
    cog_core::contract::outcome::is_deterministic_failure(&err.to_string())
}

/// What a submission for an intent should do about the task that already
/// carries its id.
///
/// The intent's task id is stable, so the row it names is the entire attempt
/// history of that intent. Submitting again is not a way to run it a second
/// time: the batch insert is idempotent and drops an id the graph already
/// holds, so a re-submission of a finished attempt queues nothing while the
/// caller reads its own ids back and logs success. Deciding from the row
/// instead is what keeps "already submitted" from meaning "abandoned".
#[derive(Debug, PartialEq, Eq)]
enum IntentTaskAction {
    /// No row carries the id; a submission is the only way to start.
    Submit,
    /// A previous attempt ended without a declared deterministic cause. It
    /// spent its budget on an environment that is not necessarily the one
    /// running now, so the attempt is worth refilling.
    Redrive,
    /// A previous attempt ended on a cause that declares itself deterministic.
    /// Re-running reproduces it — the same rule the retry loop applies inside
    /// the pipeline, applied one level up so the intake cannot re-buy what the
    /// retry layer refuses to.
    Blocked(String),
    /// The attempt is live: pending, scheduled or running.
    InHand,
    /// The row could not be read. Not "no row carries the id": filing again
    /// under the same id would buy a second attempt for an intent that may
    /// already be running, and the idempotent insert cannot tell the two apart
    /// from the intake side. The intent is left for the next round, when the
    /// graph may answer again.
    Unreadable,
    /// The attempt finished successfully. The intent is answered.
    ///
    /// The row is what says so while it exists, but the answer outlives it:
    /// [`ANSWERED_GRACE_SECS`] is counted from the round that observed the
    /// completion, so the retention that eventually drops the row cannot also
    /// be what expires the verdict.
    Done,
}

fn intent_task_action(existing: Option<&Task>) -> IntentTaskAction {
    let Some(task) = existing else {
        return IntentTaskAction::Submit;
    };
    match task.status {
        TaskStatus::Failed => {
            let reason = task.error.as_deref().unwrap_or("");
            if cog_core::contract::outcome::is_deterministic_failure(reason) {
                IntentTaskAction::Blocked(reason.to_string())
            } else {
                IntentTaskAction::Redrive
            }
        }
        TaskStatus::Completed => IntentTaskAction::Done,
        _ => IntentTaskAction::InHand,
    }
}

/// The reason recorded on a `talk` triage fact for a non-fix decision.
fn decision_reason(decision: &TriageDecision) -> String {
    match decision {
        TriageDecision::Fix { rationale, .. } => {
            format!("actionability judge chose fix: {rationale}")
        }
        TriageDecision::AskForClarification { question } => {
            format!("actionability judge needs clarification: {question}")
        }
        TriageDecision::EscalateHuman { reason } => {
            format!("actionability judge escalated to a human: {reason}")
        }
        TriageDecision::Skip { reason } => {
            format!("actionability judge skipped: {reason}")
        }
    }
}

/// Exponential backoff for consecutive terminal failures: first failure
/// backs off one poll interval, then doubles, capped at
/// [`TERMINAL_BACKOFF_CAP_SECS`]. Self-adjusting — the schedule derives from
/// the configured poll interval and the observed failure streak, not from a
/// flat per-intent quota.
fn terminal_backoff_delay(consecutive: u32, base_secs: u64) -> std::time::Duration {
    // `base_secs` 就是部署声明的轮询周期，原样用：从前这里把它抬到至少 30 秒，
    // 于是声明 5 秒的部署拿到的是另一条节拍，而这条函数自己的说明还写着
    // 「由配置的轮询周期导出」。
    let base = base_secs;
    let exp = consecutive.saturating_sub(1).min(20);
    let secs = base
        .saturating_mul(1u64 << exp)
        .min(TERMINAL_BACKOFF_CAP_SECS);
    std::time::Duration::from_secs(secs)
}

/// Per-intent backoff state after terminal upstream failures. The window
/// itself is in-memory; the streak and the moment it ends are written to the
/// guard file, because this process restarts on every rollout and the cost of
/// forgetting is a fresh probe per intent per restart — a rate that follows
/// the deployment cadence rather than anything about the intents.
#[derive(Debug)]
struct TerminalBackoff {
    consecutive: u32,
    skip_until: std::time::Instant,
    /// When the window was opened (the failure that armed it), unix seconds.
    /// Absolute, not a remaining count: the release rule compares it against
    /// the pool's evidence epoch, which is an instant from another process's
    /// clock and cannot be compared against a distance.
    opened_unix: u64,
}

/// A window in the form a file can hold. `Instant` only means something inside
/// one boot, so what is written down is the absolute moment the window ends;
/// the window is rebuilt from the distance to it, which is what actually
/// mattered.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct PersistedBackoff {
    consecutive: u32,
    #[serde(default)]
    skip_until_unix: u64,
    /// 开窗时刻。与 `skip_until_unix` 一样是一条关于过去的**事实**，所以也写成
    /// 绝对时刻：它要被拿去跟另一个进程的读数（池的实证纪元）比大小，只剩"还有
    /// 多久"是比不了的。旧文件没有这一段，读出来是 0，回退到按窗长倒推。
    #[serde(default)]
    opened_unix: u64,
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl TerminalBackoff {
    fn persisted(&self) -> PersistedBackoff {
        PersistedBackoff {
            consecutive: self.consecutive,
            skip_until_unix: now_unix()
                + self
                    .skip_until
                    .saturating_duration_since(std::time::Instant::now())
                    .as_secs(),
            opened_unix: self.opened_unix,
        }
    }

    /// Rebuild a window written by a previous boot. A window that ended while
    /// this process was not running is not resurrected (it restores to zero
    /// remaining), and the remaining distance is capped like any other window:
    /// a clock that jumped, or a file someone edited, must not park an intent
    /// for longer than the backoff itself is allowed to run.
    fn restored(p: &PersistedBackoff, base_secs: u64) -> Self {
        let remaining = p
            .skip_until_unix
            .saturating_sub(now_unix())
            .min(TERMINAL_BACKOFF_CAP_SECS);
        // 开窗时刻：文件里记着就用它。没有（旧版本写的文件）才按「结束时刻 -
        // 这个连败数对应的窗长」倒推——窗长由排程函数唯一决定，只是节拍取自
        // 当刻配置，配置改过就会偏；所以它是回退，不是首选。
        let opened_unix = if p.opened_unix > 0 {
            p.opened_unix
        } else {
            p.skip_until_unix
                .saturating_sub(terminal_backoff_delay(p.consecutive, base_secs).as_secs())
        };
        TerminalBackoff {
            consecutive: p.consecutive,
            skip_until: std::time::Instant::now() + std::time::Duration::from_secs(remaining),
            opened_unix,
        }
    }
}

/// The autonomous GitHub sensor loop.
pub struct GitHubDiscoveryLoop {
    provider: Arc<dyn CodePlatformProvider>,
    triage: IssueTriage,
    config: GitHubIntegrationConfig,
    orchestrator: Option<Arc<dyn OrchestratorControl>>,
    reflection: Option<Arc<dyn cog_core::ReflectionEngine>>,
    /// 事件写口：每一次外部发现先落一条到达事实，派活后落一条接手事实。
    events: Option<Arc<dyn cog_core::EventStore>>,
    discovery: IssueDiscovery,
    /// Conversation state keyed by `"<kind>:<number>"` (e.g. `"issue:7"`,
    /// `"pr:12"`). The kind prefix keeps issue and PR number spaces apart
    /// (on Gitee they are independent sequences).
    conversations: HashMap<String, IssueConversation>,
    recorder: OutcomeRecorder,
    /// Intent guard keys (`"<kind>:<number>"`) that already produced a task
    /// this process lifetime — covers both issues and PRs.
    submitted: std::collections::HashSet<String>,
    /// Intent guard keys whose first discovery already wrote an arrival and a
    /// `talk` triage fact (skip / clarify / escalate / forbidden label).
    talked: std::collections::HashSet<String>,
    /// External comment identities whose arrival fact was already recorded, so
    /// repeated polls do not write the same comment twice.
    seen_comments: std::collections::HashSet<String>,
    /// Intent guard keys with a bot clarification question already posted and
    /// no substantive user reply seen yet. In-memory guard so concurrent
    /// triggers (webhook + polling, or the bot's own comment event arriving
    /// before the just-posted comment is re-read) cannot post a second
    /// question.
    awaiting_clarification: std::collections::HashSet<String>,
    /// CI run ids that already produced a fix task this process lifetime.
    ci_submitted: std::collections::HashSet<u64>,
    /// CI run ids seen by the polling fallback. `None` until the first poll,
    /// which adopts all currently failed runs without submitting (so a pod
    /// restart does not resubmit old failures).
    ci_seen: Option<std::collections::HashSet<u64>>,
    /// Cross-validation state (validated PR heads), lazily loaded from the
    /// state file on first poll.
    cv_state: Option<crate::cross_validation::CrossValidationState>,
    /// PR number → in-flight cross-validation task (submitted, not yet
    /// reaped). Keyed by PR number; at most one validation per PR at a time.
    cv_inflight: HashMap<u64, crate::cross_validation::CvInflight>,
    /// Whether the persisted intent guards were already merged into the
    /// in-memory sets (first round only).
    guards_loaded: bool,
    /// Restart-proof assess verdicts; see [`AssessVerdicts`]. Mutex because
    /// the judge path runs under `&self`.
    verdicts: tokio::sync::Mutex<AssessVerdicts>,
    /// Per-intent exponential backoff after terminal (deterministic)
    /// upstream failures — quota exhaustion, auth rejection, broken
    /// protocol. These cannot succeed by retrying next tick, so the intent
    /// sleeps for `poll_interval * 2^n` (capped) instead of paying a doomed
    /// LLM attempt chain every round. Keyed by `"<kind>:<number>"`, the same
    /// convention as [`Self::conversations`].
    terminal_backoff: HashMap<String, TerminalBackoff>,
    /// Intents already reported as blocked by a declared deterministic cause.
    /// Blocked intents stay outside [`Self::submitted`] — they are not in hand
    /// — so every round re-reads their row; this keeps the warning to the
    /// transition into blocked instead of repeating it once per poll.
    blocked_reported: HashMap<String, String>,
    /// How long to leave a re-driven intent alone before refilling it again.
    /// A task that keeps failing without ever declaring a cause has no
    /// self-limiting shape — nothing in it says "this cannot work" — so
    /// without this ledger the intake would refill it once per poll forever.
    /// Same self-adjusting schedule as [`Self::terminal_backoff`], kept in a
    /// separate ledger because that one is cleared by any successful round.
    redrive_backoff: HashMap<String, TerminalBackoff>,
    /// Intents whose attempt was seen to finish, and when. Without this the
    /// "answered" verdict is carried by the task row alone, so it expires when
    /// the row is archived — a retention that exists to bound how long a
    /// terminal row stays readable, and that would otherwise be read as "how
    /// long a fixed issue stays fixed". Keyed like the other guard ledgers.
    answered: HashMap<String, u64>,
    /// Optional scheduler gate. When the LLM upstream pool is down the
    /// supervisor pauses the [`TaskClass::LlmDependent`] class; every round
    /// that would call an LLM (triage assessment, fix submission) is skipped
    /// until it resumes. Mechanical rounds keep the existing behaviour.
    gate: Option<Arc<dyn cog_core::SchedulerGate>>,
    /// Cross-process pool snapshot, the same source the scheduler gate reads.
    /// Used for one purpose: to find out whether an upstream has answered
    /// since a terminal-failure window was opened, which is what decides
    /// whether that window still rests on anything. See
    /// [`Self::refresh_pool_success_epoch`].
    pool: Option<Arc<dyn cog_core::LlmPoolStatusSource>>,
    /// The pool's evidence epoch, read once per round: unix seconds of the most
    /// recent upstream success the *current* gateway process has seen, or `0`
    /// when it has seen none. Zero is the safe reading — "no evidence yet" is
    /// not "evidence that the premise is gone", and a fresh gateway reports
    /// zero while an empty verdict table looks perfectly healthy.
    pool_success_epoch: u64,
    /// Whether every row this loop files already states what done means. The
    /// back-fill runs until it reaches all of them and then stops for the life
    /// of the process: every row filed from here on carries one by
    /// construction, so re-reading the whole graph every round would buy
    /// nothing.
    criteria_settled: bool,
}

/// Persisted intent guards (`$COGNEVA_DATA_DIR/discovery-guards.json`):
/// which intents already produced a task or a clarification question and
/// which CI runs already produced a fix task. Without persistence a pod
/// restart resubmits every open intent and reposts questions.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct DiscoveryGuardState {
    #[serde(default)]
    submitted: std::collections::HashSet<String>,
    #[serde(default)]
    talked: std::collections::HashSet<String>,
    #[serde(default)]
    seen_comments: std::collections::HashSet<String>,
    #[serde(default)]
    awaiting_clarification: std::collections::HashSet<String>,
    #[serde(default)]
    ci_submitted: std::collections::HashSet<u64>,
    /// Backoff windows in force when the file was written. Carried across
    /// restarts for the same reason the verdicts are: the process that
    /// restarted is not a different system, and a window that was open is
    /// still open.
    #[serde(default)]
    terminal_backoff: HashMap<String, PersistedBackoff>,
    #[serde(default)]
    redrive_backoff: HashMap<String, PersistedBackoff>,
    /// Intent guard key → unix seconds when its completion was observed. An
    /// absolute moment rather than a remaining window: it is a fact about the
    /// past, so a restart can only read it, never move it.
    #[serde(default)]
    answered: HashMap<String, u64>,
}

fn discovery_guard_state_path() -> std::path::PathBuf {
    let dir = std::env::var(cog_core::paths::DATA_DIR_ENV)
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| default_state_dir());
    dir.join("discovery-guards.json")
}

#[cfg(not(test))]
fn default_state_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(cog_core::paths::data_dir())
}

// Test builds must never touch the production state dir: run_once loads and
// persists the intent guards on every round, so a shared path lets deterministic
// fixture keys (e.g. issue:7, ci run 5002) leak across tests and across runs on
// a dev machine — a stale `awaiting_clarification`/`ci_submitted` then short-
// circuits the behaviour under test. Mirror the per-process temp isolation the
// assess-verdicts store already uses.
#[cfg(test)]
fn default_state_dir() -> std::path::PathBuf {
    static DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let temp = std::env::temp_dir();
        clear_stale_state_dirs(&temp);
        let d = temp.join(format!("cogneva-test-state-{}", std::process::id()));
        // A reused pid inherits the previous run's state and fixtures with it.
        cog_core::ignore_lost!(std::fs::remove_dir_all(&d));
        cog_core::ignore_lost!(std::fs::create_dir_all(&d));
        d
    })
    .clone()
}

/// Remove the per-process state directories of runs that are over.
///
/// Nothing removes one of these when a test process ends, so a host that runs
/// the suite all day collects one per run. A directory untouched for a day
/// cannot belong to a live test, so clearing those bounds the set at a day's
/// runs without giving the tests a shared owner.
#[cfg(test)]
fn clear_stale_state_dirs(temp: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(temp) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry
            .file_name()
            .to_string_lossy()
            .starts_with("cogneva-test-state-")
        {
            continue;
        }
        let stale = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|written| written.elapsed().ok())
            .map(|age| age.as_secs() > 86_400)
            .unwrap_or(false);
        if stale {
            cog_core::ignore_lost!(std::fs::remove_dir_all(entry.path()));
        }
    }
}

/// Persisted assess verdicts (`$COGNEVA_DATA_DIR/assess-verdicts.json`):
/// deterministic assess task id → verdict + judgement time. The
/// orchestrator's idempotent skip dedupes only while the task row lives in
/// the DAG; this file keeps the "already judged" fact across pod restarts
/// and DAG pruning so unchanged intents never re-pay an LLM judgement.
/// Polling, webhook, and restart paths all share this one store.
#[derive(Debug)]
struct AssessVerdicts {
    loaded: bool,
    map: HashMap<String, StoredVerdict>,
    path: std::path::PathBuf,
}

impl Default for AssessVerdicts {
    fn default() -> Self {
        Self {
            loaded: false,
            map: HashMap::new(),
            path: default_verdicts_path(),
        }
    }
}

/// Production resolves the shared store from the data dir; unit tests get a
/// unique temp file per loop instance instead — deterministic assess ids make
/// a shared path leak verdicts across tests and across runs on this machine.
#[cfg(not(test))]
fn default_verdicts_path() -> std::path::PathBuf {
    assess_verdicts_path()
}

#[cfg(test)]
// cap: fixed — 测试用：每次起一个唯一的临时文件（计数器 +1），不是界
// keep: 删掉这个界：测试用：每次起一个唯一的临时文件（计数器 +1），不是界
fn default_verdicts_path() -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "assess-verdicts-test-{}-{}.json",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredVerdict {
    decision: TriageDecision,
    judged_at: chrono::DateTime<chrono::Utc>,
}

#[cfg_attr(test, allow(dead_code))] // test builds resolve per-instance temp paths instead
fn assess_verdicts_path() -> std::path::PathBuf {
    let dir = cog_core::paths::data_dir();
    std::path::PathBuf::from(dir).join("assess-verdicts.json")
}

/// Identity prefix of an assess verdict key: `intent-assess-{platform}-
/// {kind}-{number}-`, i.e. the key without its trailing 16-hex content hash.
/// Keys outside this shape return None and are left untouched by both
/// supersede eviction and closed-intent reaping.
fn intent_verdict_prefix(task_id: &str) -> Option<String> {
    let (head, hash) = task_id.rsplit_once('-')?;
    if head.starts_with("intent-assess-")
        && hash.len() == 16
        && hash.chars().all(|c| c.is_ascii_hexdigit())
    {
        Some(format!("{head}-"))
    } else {
        None
    }
}

/// Page size a single-page provider requests when listing open intents. A
/// listing that returns exactly this many entries may be truncated, so
/// reaping requires a count below the cap on both surfaces to treat the open
/// set as provably complete.
// cap: fixed — 只读一页的 provider 两个面都要数到低于这个界，才能把开放集当作可证完整
// keep: 删掉后只读一页的 provider 数不到低于界，开放集不能当作可证完整；由「两个面都要数到低于这个界」兜住
const PROVIDER_LIST_PAGE_SIZE: usize = 100;

fn listings_complete(issue_count: usize, pr_count: usize) -> bool {
    issue_count < PROVIDER_LIST_PAGE_SIZE && pr_count < PROVIDER_LIST_PAGE_SIZE
}

/// 这两份列取能不能当「全部还开着的」用。
///
/// 翻页翻到不满一页的 provider 自己保证完整（[`lists_every_page`]）；只读一页
/// 的实现只能按条数猜：撞上页长上限的名单可能是截断的，拿它去 reap 会删掉还
/// 开着的意图的判词，而账看上去更干净了——干净是假的。
///
/// [`lists_every_page`]: crate::provider::CodePlatformProvider::lists_every_page
fn listing_is_complete(
    provider: &dyn crate::provider::CodePlatformProvider,
    issue_count: usize,
    pr_count: usize,
) -> bool {
    provider.lists_every_page() || listings_complete(issue_count, pr_count)
}

impl AssessVerdicts {
    async fn ensure_loaded(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        let Ok(text) = tokio::fs::read_to_string(&self.path).await else {
            return; // first boot — no verdicts yet
        };
        match serde_json::from_str::<HashMap<String, StoredVerdict>>(&text) {
            Ok(map) => self.map = map,
            Err(e) => tracing::warn!(error = %e, "assess verdicts file corrupt; starting fresh"),
        }
    }

    async fn persist(&self) {
        if let Some(parent) = self.path.parent() {
            cog_core::ignore_lost!(tokio::fs::create_dir_all(parent).await);
        }
        if let Ok(text) = serde_json::to_string(&self.map) {
            cog_core::ignore_lost!(tokio::fs::write(&self.path, text).await);
        }
    }

    /// Insert a verdict, superseding older verdicts of the same intent (same
    /// identity prefix, different content hash) — only the latest content
    /// state of an intent matters, so each intent holds at most one entry.
    fn upsert(&mut self, task_id: String, decision: TriageDecision) {
        if let Some(prefix) = intent_verdict_prefix(&task_id) {
            self.map
                .retain(|k, _| k == &task_id || !k.starts_with(&prefix));
        }
        self.map.insert(
            task_id,
            StoredVerdict {
                decision,
                judged_at: chrono::Utc::now(),
            },
        );
    }

    /// Drop verdicts whose intent identity prefix is not in `open`. Keys
    /// outside the assess id shape are not ours to reap. Returns how many
    /// entries were dropped.
    fn reap_closed(&mut self, open: &std::collections::HashSet<String>) -> usize {
        let before = self.map.len();
        self.map.retain(|k, _| match intent_verdict_prefix(k) {
            Some(prefix) => open.contains(&prefix),
            None => true,
        });
        before - self.map.len()
    }
}

/// Which external-intent surface a conversation belongs to. Issues and PRs
/// are equal intent entry points and share the same actionability logic; the
/// kind only selects the comment endpoints and the fix-task flavor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IntentKind {
    Issue,
    Pr,
}

impl IntentKind {
    fn as_str(self) -> &'static str {
        match self {
            IntentKind::Issue => "issue",
            IntentKind::Pr => "pr",
        }
    }

    /// Guard-map key, namespaced so issue and PR number spaces never collide.
    fn key(self, number: u64) -> String {
        format!("{}:{number}", self.as_str())
    }
}

/// Borrowed identifying + descriptive fields of one external intent (issue or
/// PR) that needs an actionability verdict. Bundled so the judge/assess path
/// takes a single argument instead of a long parameter list.
struct IntentContext<'a> {
    kind: IntentKind,
    number: u64,
    title: &'a str,
    body: &'a str,
    labels: &'a [String],
    author: &'a str,
}

impl IntentContext<'_> {
    /// Materialize the cross-crate issue view the local rules/heuristic read.
    /// PRs are judged as issues with a `[PR]` title prefix, so the local path
    /// reuses the same shape.
    fn to_platform_issue(&self) -> PlatformIssue {
        PlatformIssue {
            number: self.number,
            title: self.title.to_string(),
            body: self.body.to_string(),
            state: "open".to_string(),
            labels: self.labels.to_vec(),
            author: self.author.to_string(),
            url: String::new(),
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        }
    }
}

impl GitHubDiscoveryLoop {
    /// Create a loop. `orchestrator` / `reflection` are optional: without
    /// them the loop still scans and clarifies but cannot submit tasks or
    /// record outcomes.
    pub fn new(
        provider: Arc<dyn CodePlatformProvider>,
        triage: IssueTriage,
        config: GitHubIntegrationConfig,
        orchestrator: Option<Arc<dyn OrchestratorControl>>,
        reflection: Option<Arc<dyn cog_core::ReflectionEngine>>,
    ) -> Self {
        Self {
            provider,
            triage,
            config,
            orchestrator,
            reflection,
            events: None,
            discovery: IssueDiscovery::new(),
            conversations: HashMap::new(),
            recorder: OutcomeRecorder::new(),
            submitted: std::collections::HashSet::new(),
            talked: std::collections::HashSet::new(),
            seen_comments: std::collections::HashSet::new(),
            ci_submitted: std::collections::HashSet::new(),
            awaiting_clarification: std::collections::HashSet::new(),
            ci_seen: None,
            cv_state: None,
            cv_inflight: HashMap::new(),
            guards_loaded: false,
            verdicts: tokio::sync::Mutex::new(AssessVerdicts::default()),
            terminal_backoff: HashMap::new(),
            blocked_reported: HashMap::new(),
            redrive_backoff: HashMap::new(),
            answered: HashMap::new(),
            gate: None,
            pool: None,
            pool_success_epoch: 0,
            criteria_settled: false,
        }
    }

    /// 接上事件写口：外部发现的到达与接手都记在流上。
    pub fn with_events(mut self, events: Arc<dyn cog_core::EventStore>) -> Self {
        self.events = Some(events);
        self
    }

    /// 一次外部发现的到达：先落事实，再派活。写不进去返回 `None`，派活照常。
    ///
    /// 同一个外部身份（平台 + issue/PR 号或一次发现的 key）只会写一条到达：
    /// 重启或重投后先读身份槽，拿到已经落下的那条事件 id，而不是再写一行。
    async fn record_arrival(&self, text: &str, idempotency_key: &str) -> Option<String> {
        let events = self.events.as_ref()?;
        if let Ok(Some(existing)) = events.event_id_for_idempotency(idempotency_key).await {
            return Some(existing);
        }
        let event_id = events.next_event_id();
        // Source is the provider's platform kind: GitHub and Gitee are equal
        // external-repository entries, and arrivals must name which one they
        // came from.
        let mut row = cog_core::IntentRow::new(
            self.provider.platform_kind(),
            DISCOVERY_AGENT,
            "",
            text,
            None,
        );
        row.idempotency_key = Some(idempotency_key.to_string());
        match events
            .append(cog_core::intent_received_event(&row, &event_id))
            .await
        {
            Ok(()) => Some(event_id),
            Err(error) => {
                tracing::warn!(
                    error = %error,
                    "the discovery arrived but its arrival fact did not land"
                );
                None
            }
        }
    }

    /// 这个平台上的一个外部身份。GitHub 与 Gitee 各自命名自己的身份，同号
    /// 不会在两个平台上撞成同一条到达。
    fn arrival_identity(&self, identity: &str) -> String {
        format!("{}:{identity}", self.provider.platform_kind())
    }

    /// Record the first discovery of an external intent that triage judged as
    /// talk (skip / clarify / escalate / forbidden label): the arrival is
    /// recorded once, then the talk decision whose causation points back to it.
    async fn record_talk_once(
        &mut self,
        kind: IntentKind,
        number: u64,
        text: &str,
        reason: String,
    ) {
        self.record_talk_by_key(kind.key(number), text, reason)
            .await;
    }

    /// Record one `talk` arrival under an explicit guard key.
    async fn record_talk_by_key(&mut self, key: String, text: &str, reason: String) {
        if self.talked.contains(&key) {
            return;
        }
        let arrival_key = self.arrival_identity(&format!("{key}:talk"));
        let Some(event_id) = self.record_arrival(text, &arrival_key).await else {
            return;
        };
        let Some(events) = self.events.as_ref() else {
            return;
        };
        for event in cog_core::intent_triaged_events(
            std::slice::from_ref(&event_id),
            "talk",
            &reason,
            "",
            DISCOVERY_AGENT,
            chrono::Utc::now(),
        ) {
            if let Err(error) = events.append(event).await {
                tracing::warn!(%key, %error, "external talk triage fact did not land");
                return;
            }
        }
        self.talked.insert(key);
    }

    /// Whether a platform comment was written by this platform's own bot.
    fn comment_is_bot(&self, comment: &PlatformComment) -> bool {
        let bot_logins = self.config.bot_identity.own_logins();
        if bot_logins.contains(&comment.author) {
            return true;
        }
        let sig = self.config.conversation.bot_signature.trim();
        !sig.is_empty() && comment.body.trim_end().ends_with(sig)
    }

    /// The idempotency identity of one external comment.
    fn comment_identity(&self, kind: IntentKind, number: u64, comment: &PlatformComment) -> String {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(comment.author.as_bytes());
        hasher.update([0]);
        hasher.update(comment.created_at.to_rfc3339().as_bytes());
        hasher.update([0]);
        hasher.update(comment.body.as_bytes());
        let digest: String = hasher
            .finalize()
            .iter()
            .take(16)
            .map(|b| format!("{b:02x}"))
            .collect();
        format!(
            "{}:{}:{}:comment:{}",
            self.provider.platform_kind(),
            kind.as_str(),
            number,
            digest
        )
    }

    /// Record one arrival per newly discovered human comment. Comments are
    /// external intent entries of their own: a first discovery writes the
    /// arrival here and its triage decision once the round decides talk/task.
    async fn record_new_comment_arrivals(
        &mut self,
        kind: IntentKind,
        number: u64,
        comments: &[PlatformComment],
    ) -> Vec<String> {
        let mut arrivals = Vec::new();
        for comment in comments {
            if self.comment_is_bot(comment) || comment.body.trim().is_empty() {
                continue;
            }
            let key = self.comment_identity(kind, number, comment);
            if self.seen_comments.contains(&key) {
                continue;
            }
            let Some(events) = self.events.as_ref() else {
                continue;
            };
            if events
                .event_id_for_idempotency(&key)
                .await
                .ok()
                .flatten()
                .is_some()
            {
                self.seen_comments.insert(key);
                continue;
            }
            let event_id = events.next_event_id();
            let mut row = cog_core::IntentRow::new(
                self.provider.platform_kind(),
                comment.author.clone(),
                "",
                comment.body.clone(),
                None,
            );
            row.idempotency_key = Some(key.clone());
            if let Err(error) = events
                .append(cog_core::intent_received_event(&row, &event_id))
                .await
            {
                tracing::warn!(%key, %error, "external comment arrival did not land");
                continue;
            }
            self.seen_comments.insert(key);
            arrivals.push(event_id);
        }
        arrivals
    }

    /// Write the triage decision for newly discovered comment arrivals.
    async fn record_comment_triages(
        &self,
        arrivals: &[String],
        decision: &str,
        reason: &str,
        task_id: &str,
    ) {
        let Some(events) = self.events.as_ref() else {
            return;
        };
        for arrival in arrivals {
            for event in cog_core::intent_triaged_events_with_delivers(
                std::slice::from_ref(arrival),
                decision,
                reason,
                task_id,
                if decision == "task" {
                    cog_core::Deliverable::Change.as_str()
                } else {
                    ""
                },
                DISCOVERY_AGENT,
                chrono::Utc::now(),
            ) {
                if let Err(error) = events.append(event).await {
                    tracing::warn!(%arrival, %error, "external comment triage fact did not land");
                    break;
                }
            }
        }
    }

    /// 派活之后写接手：到达→任务的边只在这里记一次。
    #[cfg(test)]
    async fn record_triage(&self, arrival: Option<String>, task_id: &str) {
        let (Some(events), Some(arrival)) = (self.events.as_ref(), arrival) else {
            return;
        };
        for event in cog_core::intent_triaged_events(
            std::slice::from_ref(&arrival),
            "task",
            "外部发现把它派成了活",
            task_id,
            DISCOVERY_AGENT,
            chrono::Utc::now(),
        ) {
            if let Err(error) = events.append(event).await {
                tracing::warn!(
                    error = %error,
                    "the discovery was filed but its triage fact did not land"
                );
                break;
            }
        }
    }

    /// Attach the scheduler gate so the loop can skip rounds while the LLM
    /// upstream pool is down. Without a gate the loop runs unconditionally.
    pub fn with_gate(mut self, gate: Arc<dyn cog_core::SchedulerGate>) -> Self {
        self.gate = Some(gate);
        self
    }

    /// Attach the pool status source so a backoff window whose premise the pool
    /// has since contradicted can be released early. Without it the loop keeps
    /// the historical behaviour: every window runs to its own expiry.
    pub fn with_pool_status_source(mut self, pool: Arc<dyn cog_core::LlmPoolStatusSource>) -> Self {
        self.pool = Some(pool);
        self
    }

    /// Whether LLM-dependent work is currently paused by the pool guard.
    fn llm_paused(&self) -> bool {
        self.gate
            .as_ref()
            .is_some_and(|g| g.is_paused_kind(cog_core::TaskClass::LlmDependent))
    }

    /// Restart-proof verdict lookup: identical intent content (same
    /// deterministic assess task id) reuses the stored judgement with zero
    /// LLM spend, even after a pod restart or DAG pruning evicted the
    /// original assess task.
    async fn verdict_lookup(&self, task_id: &str) -> Option<TriageDecision> {
        let mut verdicts = self.verdicts.lock().await;
        verdicts.ensure_loaded().await;
        let hit = verdicts.map.get(task_id).map(|v| v.decision.clone());
        if hit.is_some() {
            tracing::debug!(%task_id, "assess verdict reused from persistent store");
        }
        hit
    }

    /// Persist a fresh verdict. Best-effort: a write failure only means the
    /// next restart may re-judge unchanged content once.
    ///
    /// No flat size cap: the store self-regulates. [`AssessVerdicts::upsert`]
    /// bounds each intent to one entry, and [`Self::verdicts_reap_closed`]
    /// drops verdicts of closed intents each poll round, so the store size
    /// tracks the number of open intents.
    async fn verdict_store(&self, task_id: String, decision: TriageDecision) {
        let mut verdicts = self.verdicts.lock().await;
        verdicts.ensure_loaded().await;
        verdicts.upsert(task_id, decision);
        verdicts.persist().await;
    }

    /// Drop verdicts whose intent is no longer open on the platform. Callers
    /// must pass identity prefixes from a complete listing of both surfaces —
    /// a partial view would drop verdicts of live intents.
    async fn verdicts_reap_closed(&self, open_prefixes: &std::collections::HashSet<String>) {
        let mut verdicts = self.verdicts.lock().await;
        verdicts.ensure_loaded().await;
        let dropped = verdicts.reap_closed(open_prefixes);
        if dropped > 0 {
            tracing::info!(
                dropped,
                remaining = verdicts.map.len(),
                "reaped assess verdicts of closed intents"
            );
            verdicts.persist().await;
        }
    }

    /// Merge persisted intent guards into the live sets (first round only).
    async fn load_guards_once(&mut self) {
        if self.guards_loaded {
            return;
        }
        self.guards_loaded = true;
        let Ok(text) = tokio::fs::read_to_string(discovery_guard_state_path()).await else {
            return; // first boot — no state file yet
        };
        match serde_json::from_str::<DiscoveryGuardState>(&text) {
            Ok(state) => {
                self.submitted.extend(state.submitted);
                self.talked.extend(state.talked);
                self.seen_comments.extend(state.seen_comments);
                self.awaiting_clarification
                    .extend(state.awaiting_clarification);
                self.ci_submitted.extend(state.ci_submitted);
                // A window already open in this process wins: this load runs
                // once, before any round, so an entry here can only be one
                // this process set — and re-restoring it from the file would
                // move its end backwards.
                let base_secs = self.config.poll_interval_secs;
                for (key, b) in state.terminal_backoff {
                    self.terminal_backoff
                        .entry(key)
                        .or_insert_with(|| TerminalBackoff::restored(&b, base_secs));
                }
                for (key, b) in state.redrive_backoff {
                    self.redrive_backoff
                        .entry(key)
                        .or_insert_with(|| TerminalBackoff::restored(&b, base_secs));
                }
                // The later observation wins where both exist: this load runs
                // once, before any round, so a live entry can only be one this
                // process wrote after the file was last written — and that one
                // is younger, which is the direction a grace period must not
                // be shortened in.
                for (key, at) in state.answered {
                    self.answered
                        .entry(key)
                        .and_modify(|live| *live = (*live).max(at))
                        .or_insert(at);
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, "discovery guard state corrupt; starting fresh")
            }
        }
    }

    /// Best-effort persist of the intent guards and the open backoff windows.
    /// A write failure only means the next restart may re-see handled intents
    /// and re-probe the ones it was backing off; the platform-side comment scan
    /// remains the backstop against double-posting.
    async fn persist_guards(&self) {
        let state = DiscoveryGuardState {
            submitted: self.submitted.clone(),
            talked: self.talked.clone(),
            seen_comments: self.seen_comments.clone(),
            awaiting_clarification: self.awaiting_clarification.clone(),
            ci_submitted: self.ci_submitted.clone(),
            terminal_backoff: self
                .terminal_backoff
                .iter()
                .map(|(k, v)| (k.clone(), v.persisted()))
                .collect(),
            redrive_backoff: self
                .redrive_backoff
                .iter()
                .map(|(k, v)| (k.clone(), v.persisted()))
                .collect(),
            answered: self.answered.clone(),
        };
        let Ok(json) = serde_json::to_string_pretty(&state) else {
            return;
        };
        let path = discovery_guard_state_path();
        let Some(parent) = path.parent() else {
            return;
        };
        if tokio::fs::create_dir_all(parent).await.is_ok() {
            if let Err(e) = tokio::fs::write(&path, json).await {
                tracing::warn!(
                    path = %path.display(),
                    error = %e,
                    "discovery guard state not writable; guards reset on restart"
                );
            }
        }
    }

    /// Register a PR created for a change so its outcome is recorded.
    pub fn track_pr(&mut self, pr_number: u64, change_id: impl Into<String>) {
        self.recorder.track(pr_number, change_id);
    }

    /// The task id an intent's submission uses. One function so the id the
    /// submission writes and the id the decision reads back cannot drift: a
    /// lookup under a spelling that never existed would read as "no attempt
    /// yet" and queue a second task for the same intent.
    fn intent_task_id(&self, kind: IntentKind, number: u64) -> String {
        format!(
            "{}-{}-{}",
            self.provider.platform_kind(),
            kind.as_str(),
            number
        )
    }

    /// Decide what to do about an intent from the row its stable id names.
    async fn intent_decision(&self, kind: IntentKind, number: u64) -> IntentTaskAction {
        let Some(ref orchestrator) = self.orchestrator else {
            return IntentTaskAction::Submit;
        };
        let task_id = self.intent_task_id(kind, number);
        match orchestrator.get_task_checked(&task_id).await {
            Ok(existing) => intent_task_action(existing.as_ref()),
            Err(e) => {
                // 读不到不是「没有这一行」：那一行可能在跑，也可能已经答完了。
                // 照「没有」处理就是同一个 id 再交一次，而那条路分不出重交。
                tracing::warn!(
                    task_id = %task_id,
                    error = %e,
                    "intent attempt could not be read; leaving the intent for the next round \
                     rather than filing it again"
                );
                IntentTaskAction::Unreadable
            }
        }
    }

    /// Report an intent whose attempt cannot clear by re-running, once per
    /// process. Repeated per-poll warnings for a condition that is by
    /// definition unchanged would bury the first one.
    fn note_blocked(&mut self, key: &str, label: &str, number: u64, reason: &str) {
        if self.blocked_reported.get(key).map(String::as_str) == Some(reason) {
            return;
        }
        self.blocked_reported
            .insert(key.to_string(), reason.to_string());
        tracing::warn!(
            label,
            number,
            reason = %reason,
            "intent blocked: its previous attempt declared a deterministic cause, so re-running it reproduces the failure; not re-driving"
        );
    }

    /// Record that a re-drive was issued for this intent and open its backoff
    /// window. Consecutive re-drives of the same intent lengthen the window,
    /// so an intent that can never succeed is retried on a doubling schedule
    /// instead of once per poll.
    ///
    /// 这个账本不参与"池已应答就提前放行"：它的由头是"这次尝试失败却没申报
    /// 确定性原因"，是一个关于**这条意图**的判断，池随后能不能服务并不反驳它。
    /// 会提前放行的只有 `terminal_backoff`——那一册记的是上游自述的确定性失败，
    /// 池的实证正是冲它来的。
    fn note_redrive(&mut self, key: &str) {
        let consecutive = self
            .redrive_backoff
            .get(key)
            .map(|b| b.consecutive + 1)
            .unwrap_or(1);
        let delay = terminal_backoff_delay(consecutive, self.config.poll_interval_secs);
        self.redrive_backoff.insert(
            key.to_string(),
            TerminalBackoff {
                consecutive,
                skip_until: std::time::Instant::now() + delay,
                opened_unix: now_unix(),
            },
        );
        tracing::info!(
            intent = %key,
            consecutive,
            "re-driving a failed intent whose attempt declared no deterministic cause"
        );
    }

    /// Whether this intent is still inside its re-drive backoff window.
    fn in_redrive_backoff(&self, key: &str) -> bool {
        self.redrive_backoff
            .get(key)
            .is_some_and(|b| std::time::Instant::now() < b.skip_until)
    }

    /// Decide what this round should do about a fix intent and act on the
    /// decision. Returns `true` when the caller should submit a fresh task;
    /// `false` when the attempt is already in hand, was refilled in place, is
    /// blocked, or was answered recently enough that the answer still stands.
    /// Every `false` return leaves the caller's submitted-guard untouched, so
    /// the intent is re-examined next round rather than being recorded as
    /// answered.
    ///
    /// A re-drive re-runs the stored attempt, so its payload is the one the
    /// intent had when it was first submitted; a reply that arrives while the
    /// attempt is failing is seen by the judgement, not by the refilled task.
    /// Refreshing the payload means replacing the row, which the idempotent
    /// insert cannot do — the attempt is recycled instead of silently dropped.
    ///
    /// The verdict this returns is read off the row, but only while the row
    /// exists. A finished attempt is remembered in [`Self::answered`] for
    /// [`ANSWERED_GRACE_SECS`], so the archive pass dropping the row cannot
    /// turn an answered intent back into an unattempted one.
    async fn apply_fix_decision(&mut self, key: &str, kind: IntentKind, number: u64) -> bool {
        match self.intent_decision(kind, number).await {
            IntentTaskAction::Submit => {
                // No row carries the id. That is an unattempted intent only if
                // this loop never watched the attempt finish; an answer it did
                // watch outlives the row it was read from, by a span declared
                // for the answer rather than for the row.
                let still_answered = match self.answered.get(key) {
                    Some(&at) => now_unix().saturating_sub(at) < ANSWERED_GRACE_SECS,
                    None => false,
                };
                if still_answered {
                    false
                } else {
                    self.answered.remove(key);
                    true
                }
            }
            IntentTaskAction::Done => {
                // Answered: the streak is about an unresolved intent, so it
                // ends with the intent. Keeping it would make a later, genuine
                // failure of this intent wait out the old window.
                self.redrive_backoff.remove(key);
                // Keep the moment, not the row: the row is the archive pass's
                // to drop whenever the retention says so.
                self.answered.insert(key.to_string(), now_unix());
                false
            }
            IntentTaskAction::InHand => false,
            // 问不上来的那一行既不是空的也不是在手的：这一轮不提交、不记答完，
            // 下一轮再问。`intent_decision` 已经把原因写进日志了。
            IntentTaskAction::Unreadable => false,
            IntentTaskAction::Redrive => {
                if self.in_redrive_backoff(key) {
                    return false;
                }
                let Some(ref orchestrator) = self.orchestrator else {
                    return false;
                };
                let task_id = self.intent_task_id(kind, number);
                match orchestrator.retry_task(&task_id).await {
                    Ok(()) => {
                        self.note_redrive(key);
                        // The refill is the submission: the id is already in
                        // the graph, so queueing it again would be dropped by
                        // the idempotent insert and logged as a drop.
                        false
                    }
                    Err(err) => {
                        tracing::warn!(
                            task_id = %task_id,
                            error = %err,
                            "re-drive of a failed intent did not take; leaving it for the next round"
                        );
                        false
                    }
                }
            }
            IntentTaskAction::Blocked(reason) => {
                self.note_blocked(key, kind.as_str(), number, &reason);
                false
            }
        }
    }

    /// Whether this intent is still inside its terminal-failure backoff
    /// window and must be skipped this round. Skips log at debug — the WARN
    /// was already emitted once when the window was set, so a quota outage
    /// produces one WARN per intent per window instead of one per tick.
    fn in_terminal_backoff(&self, key: &str) -> bool {
        match self.terminal_backoff.get(key) {
            Some(b) if self.released_by_pool(b) => {
                tracing::info!(
                    %key,
                    pool_success_unix = self.pool_success_epoch,
                    window_opened_unix = b.opened_unix,
                    "pool has served a request since this backoff was opened; releasing the intent now"
                );
                false
            }
            Some(b) if std::time::Instant::now() < b.skip_until => {
                tracing::debug!(
                    %key,
                    remaining_secs = (b.skip_until - std::time::Instant::now()).as_secs(),
                    "intent in terminal-failure backoff; skipping this round"
                );
                true
            }
            _ => false,
        }
    }

    /// 这条窗的前提还在不在。
    ///
    /// 窗的由头是"上游给了一次确定性失败（配额/凭证/协议），再试一次会原样复现"，
    /// 那是一个关于**上游当下状态**的判断，不是关于这条意图的判断。池里随后有人
    /// 真的应答成功，就是那个状态已经变了的证据：窗该让路，此刻重试一次比等到窗
    /// 口自然到期更值——后者不知道上游好没好，只是把等待当成恢复。
    ///
    /// 比较用**池自己报的实证时刻**，不用它的判定："池可用"在刚起的进程上与"什么
    /// 都没见过"同形，拿它放行等于每次滚动都把全部窗冲掉、把注定失败的尝试重买
    /// 一遍。窗口不删：连败计数留给下一次失败，它会以更长的窗重新武装。
    fn released_by_pool(&self, b: &TerminalBackoff) -> bool {
        self.pool_success_epoch > b.opened_unix
    }

    /// 每轮读一次池的实证纪元（一次 Redis GET，当轮缓存）。读不到就记 0：
    /// "读不到"不是"有证据"，与"缺席不是判词"是同一条规矩——它的后果只是这一轮
    /// 不提前放行，下一轮照常再读。
    async fn refresh_pool_success_epoch(&mut self) {
        let Some(source) = self.pool.clone() else {
            return;
        };
        self.pool_success_epoch = source
            .status()
            .await
            .map(|s| s.last_success_unix.max(0) as u64)
            .unwrap_or(0);
    }

    /// Record a failed processing attempt. Terminal (deterministic) failures
    /// grow the per-intent exponential backoff window; anything else keeps
    /// the historical per-round WARN and next-tick retry.
    fn note_processing_failure(
        &mut self,
        key: &str,
        label: &str,
        number: u64,
        err: &CogGitHubError,
    ) {
        let text = err.to_string();
        if !is_terminal_failure(err) {
            tracing::warn!(
                label,
                number,
                error = %text,
                "Failed to process discovered item"
            );
            return;
        }
        let entry = self
            .terminal_backoff
            .entry(key.to_string())
            .or_insert_with(|| TerminalBackoff {
                consecutive: 0,
                skip_until: std::time::Instant::now(),
                opened_unix: now_unix(),
            });
        entry.consecutive += 1;
        let delay = terminal_backoff_delay(entry.consecutive, self.config.poll_interval_secs);
        entry.skip_until = std::time::Instant::now() + delay;
        // 重新武装即重新开窗：这条窗的前提从**这一次**失败起算，之前那次成功
        // 不能再给它让路。
        entry.opened_unix = now_unix();
        tracing::warn!(
            label,
            number,
            consecutive_failures = entry.consecutive,
            backoff_secs = delay.as_secs(),
            error = %text,
            "terminal upstream failure (quota/auth/protocol); backing off this intent instead of retrying every round"
        );
    }

    /// Run one discovery round. Returns the number of issues scanned.
    pub async fn run_once(&mut self) -> Result<usize> {
        // 结掉前提已经消失的 CI 修复单。放在池暂停的早退之前，是因为它读的是
        // 平台上的 CI 结论、不是生成——而池停住的那一刻，正是队列只进不出、
        // 这种单开始堆积的时候。
        if let Some(orch) = self.orchestrator.clone() {
            let settled = self.settle_superseded_ci_fixes(&orch).await;
            if settled.closed > 0 || settled.failed > 0 {
                tracing::info!(
                    closed = settled.closed,
                    failed = settled.failed,
                    remaining = settled.remaining,
                    "closed CI fixes whose failure is already gone"
                );
            }
        }
        // Pool down: every interesting path below is LLM-dependent (triage
        // assessment, cross-validation, fix submission). Skip the round
        // instead of paying a doomed attempt chain; the guard clears itself
        // when the gateway probes an upstream back to health.
        if self.llm_paused() {
            tracing::info!(
                platform = %self.provider.platform_kind(),
                "LLM upstream pool unavailable; skipping discovery round"
            );
            return Ok(0);
        }
        self.load_guards_once().await;
        // Rows filed before their kind wrote a criterion are settled once per
        // process, not once per round: everything filed from here on carries
        // one by construction, and the pass stops asking when `remaining` hits
        // zero. Placed before the round's own work so a row it is about to
        // re-drive is already closable when it starts.
        if !self.criteria_settled {
            if let Some(orch) = self.orchestrator.clone() {
                let settled = self.settle_filed_criteria(&orch).await;
                if settled.filled > 0 || settled.failed > 0 {
                    tracing::info!(
                        filled = settled.filled,
                        failed = settled.failed,
                        remaining = settled.remaining,
                        "settled the criteria on rows filed before their kind wrote one"
                    );
                }
                self.criteria_settled = criteria_backfill_is_done(&settled);
            }
        }
        // 先取这一轮的池实证纪元，再判任何退避窗：它决定的是"窗的前提还在不在"，
        // 而窗在下面几处都要判。一轮一次，不按意图各问一遍 Redis。
        self.refresh_pool_success_epoch().await;
        // The answered ledger is a window with no natural reaper: an intent
        // whose issue the platform closed stops being discovered, so it never
        // comes back to be re-decided and its entry would sit there forever.
        // Drop the expired ones here, where the round already owns the state.
        self.answered
            .retain(|_, at| now_unix().saturating_sub(*at) < ANSWERED_GRACE_SECS);
        let (mut issues, observed_skips) = self
            .discovery
            .scan_observing(self.provider.as_ref(), &self.config)
            .await?;
        let scanned = issues.len();
        for (issue, why) in observed_skips {
            if why == "forbidden_label" {
                if let Err(e) = self.process_issue(&issue).await {
                    self.note_processing_failure(
                        &format!("issue:{}", issue.number),
                        "issue",
                        issue.number,
                        &e,
                    );
                }
            } else {
                let text = format!(
                    "{} issue #{}: {}\n\n{}",
                    self.provider.platform_kind(),
                    issue.number,
                    issue.title,
                    issue.body
                );
                self.record_talk_once(
                    IntentKind::Issue,
                    issue.number,
                    &text,
                    format!(
                        "issue state is not in allowed_issue_states: {}",
                        issue.state
                    ),
                )
                .await;
            }
        }

        // The scan watermark advances past every issue it has seen, so an
        // intent whose terminal-failure backoff window expires later would
        // never resurface through scan — silently turning "back off and
        // retry" into "give up forever". Fetch the due ones explicitly.
        // PRs need no such path: they are listed in full every round.
        let scanned_numbers: std::collections::HashSet<u64> =
            issues.iter().map(|i| i.number).collect();
        let now = std::time::Instant::now();
        // 两条"提前重试"的理由并列：窗口自己到期，或池已经实证有上游应答过。
        // 后者要走上同一条补取路径——扫描水位已经越过这条 issue，光靠扫描它不会
        // 再回来。第二个布尔量只用来把日志写成真话：读日志的人要知道这次提前重试
        // 是等到的还是池自己说好的。
        let due: Vec<(u64, bool)> = self
            .terminal_backoff
            .iter()
            .filter(|(key, _)| key.starts_with("issue:"))
            .filter_map(|(key, b)| {
                let number = key["issue:".len()..].parse::<u64>().ok()?;
                let expired = now >= b.skip_until;
                let released = self.released_by_pool(b);
                if (!expired && !released) || scanned_numbers.contains(&number) {
                    return None;
                }
                Some((number, released))
            })
            .collect();
        for (number, pool_released) in due {
            match self.provider.get_issue(number).await {
                Ok(issue)
                    if self
                        .config
                        .allowed_issue_states
                        .iter()
                        .any(|s| s.eq_ignore_ascii_case(&issue.state)) =>
                {
                    if pool_released {
                        tracing::info!(
                            number,
                            pool_success_unix = self.pool_success_epoch,
                            "pool has served since this backoff was opened; retrying issue now"
                        );
                    } else {
                        tracing::info!(number, "terminal-backoff window expired; retrying issue");
                    }
                    issues.push(issue);
                }
                Ok(_) => {
                    // Closed since the failure — nothing to retry; drop the
                    // entry so it stops being re-fetched every round.
                    self.terminal_backoff.remove(&format!("issue:{number}"));
                }
                Err(e) => {
                    tracing::warn!(number, error = %e, "Failed to fetch backoff-due issue for retry");
                }
            }
        }

        for issue in issues {
            let key = format!("issue:{}", issue.number);
            if self.in_terminal_backoff(&key) {
                continue;
            }
            match self.process_issue(&issue).await {
                Ok(()) => {
                    self.terminal_backoff.remove(&key);
                }
                Err(e) => self.note_processing_failure(&key, "issue", issue.number, &e),
            }
        }

        // PR 与 issue 同为外部意图入口：PR 未必带解法，可能只是需求描述。
        match self.provider.list_open_pull_requests().await {
            Ok(prs) => {
                for pr in prs {
                    let key = format!("pr:{}", pr.number);
                    if self.in_terminal_backoff(&key) {
                        continue;
                    }
                    match self.process_pr(&pr).await {
                        Ok(()) => {
                            self.terminal_backoff.remove(&key);
                        }
                        Err(e) => self.note_processing_failure(&key, "pull request", pr.number, &e),
                    }
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, "Failed to list open pull requests");
            }
        }

        // Reap verdicts of intents that have closed since their judgement, so
        // the store size tracks live intents. The discovery scan above is
        // watermark-filtered and cannot serve as the open set; reaping runs
        // only when both listings are present AND provably complete — a
        // partial view would drop verdicts of live intents.
        match (
            self.provider.list_open_issues().await,
            self.provider.list_open_pull_requests().await,
        ) {
            (Ok(open_issues), Ok(open_prs))
                if listing_is_complete(
                    self.provider.as_ref(),
                    open_issues.len(),
                    open_prs.len(),
                ) =>
            {
                let platform = self.provider.platform_kind();
                let open: std::collections::HashSet<String> = open_issues
                    .iter()
                    .map(|i| format!("intent-assess-{platform}-issue-{}-", i.number))
                    .chain(
                        open_prs
                            .iter()
                            .map(|p| format!("intent-assess-{platform}-pr-{}-", p.number)),
                    )
                    .collect();
                self.verdicts_reap_closed(&open).await;
            }
            (open_issues, open_prs) => {
                // 这一支原先是一句 `debug!("skipping verdict reap: incomplete
                // open-intent listing")`。两个问题，都不是措辞问题：
                //
                // 1. 三种原因并成一句，而三者的处置不同——两次列取各自失败（哪一面、
                //    什么错，都要留住），与「两次都成了但撞上分页上限」（那不是故障，
                //    是今天开着的意图超过一页）。并成一句之后，reap 不跑这件事只剩
                //    一个读法：「账只增不减」，而读者要的是「为什么」。所以逐面点名，
                //    每面一行只说自己的那一样。
                // 2. `debug!` 在这个平台的采集面里不存在（实测七天零行，同一窗口
                //    info 几千行）⇒ 连「reap 没在跑」都读不到。级别跟着同族的跳过走：
                //    列取失败是 `warn!`（同一个 provider 在上一处同样的失败也是 warn），
                //    「可能被截断」是 `info!`（同 crate 的池闸跳过、以及本文件
                //    `intent in terminal-failure backoff` 那种自带解除条件的跳过）。
                if let Err(e) = &open_issues {
                    tracing::warn!(
                        error = %e,
                        surface = "issues",
                        "verdict reap skipped: cannot list open issues"
                    );
                }
                if let Err(e) = &open_prs {
                    tracing::warn!(
                        error = %e,
                        surface = "pull requests",
                        "verdict reap skipped: cannot list open pull requests"
                    );
                }
                if let (Ok(issues), Ok(prs)) = (&open_issues, &open_prs) {
                    tracing::info!(
                        open_issues = issues.len(),
                        open_pull_requests = prs.len(),
                        page_cap = PROVIDER_LIST_PAGE_SIZE,
                        "verdict reap skipped: open-intent listing may be truncated"
                    );
                }
            }
        }

        // A2A 交叉验证：把公版上他人 bot PR 拉进本实例沙盒验证并回评。
        self.poll_cross_validation().await;

        if let Some(ref reflection) = self.reflection {
            if let Err(e) = self
                .recorder
                .poll_once(self.provider.as_ref(), reflection.as_ref())
                .await
            {
                tracing::warn!(error = %e, "Outcome polling failed");
            }
        }

        self.poll_ci_failures().await;

        self.persist_guards().await;

        Ok(scanned)
    }

    /// Polling fallback for CI failure detection when the webhook endpoint is
    /// not publicly reachable.
    async fn poll_ci_failures(&mut self) {
        // 读失败不是「今天没有 CI 红」。并成一张空表之后，一个坏掉的读取路径与
        // 一条安静的流水线在读数上完全一样：都是零张修复单——而前者恰好是这套
        // 自愈唯一的入口。原因写进日志，行为保持为空，下一轮重试。
        let events = match self.provider.list_recent_ci_failures(20).await {
            Ok(events) => events,
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    "could not list CI failures; this round has no CI signal"
                );
                return;
            }
        };

        // 「开机时已经存在的那些不修」是上一版的口径，它把「这个进程没见过」
        // 当成了「已经处理过」。可这台部署器按自己的节奏滚动，进程一小时左右
        // 就换一代：一段红只要整段落在两次启动之间，开机时它就在清单里被记成
        // 见过，之后又没有新的 run 让它变新鲜——于是修与不修的分界成了进程的
        // 年龄，而不是这棵树此刻红不红。
        //
        // 判据交回给 `process_ci_failure`：它问的是同一条工作流最近一次跑完的
        // 结局（绿了就跳过，红着才开单），并且同一分支同一工作流一次只留一张
        // 单，所以开机那一批最多换回一张修复单，不会把二十条历史失败变成二十张。
        let first_poll = self.ci_seen.is_none();
        let seen = self
            .ci_seen
            .get_or_insert_with(std::collections::HashSet::new);
        let mut fresh: Vec<_> = events
            .into_iter()
            .filter(|e| seen.insert(e.run_id))
            .collect();

        // 同一分支同一条工作流只留最新那条：要修的是那棵树，旧记录点名的失败
        // 已经被后来的运行取代，逐条去问只是把同一个答案取二十遍。先按 run id
        // 从新到旧排，留下来的就是最新的一条，且次序与清单顺序无关。
        fresh.sort_by_key(|a| std::cmp::Reverse(a.run_id));
        let mut claimed: std::collections::HashSet<(String, String)> =
            std::collections::HashSet::new();
        let fresh: Vec<_> = fresh
            .into_iter()
            .filter(|e| claimed.insert((e.head_branch.clone(), e.workflow_name.clone())))
            .collect();

        if first_poll {
            tracing::info!(
                asked = fresh.len(),
                "CI polling on the first round after boot: asking about every failure that is still open"
            );
        }
        for event in fresh {
            if let Err(e) = self.process_ci_failure(event).await {
                tracing::warn!(error = %e, "CI failure processing failed");
            }
        }
    }

    /// Run forever with the configured poll interval.
    pub async fn run(&mut self, mut shutdown: tokio::sync::watch::Receiver<bool>) {
        let interval = std::time::Duration::from_secs(self.config.poll_interval_secs);
        loop {
            tokio::select! {
                _ = shutdown.changed() => {
                    tracing::info!("GitHub discovery loop shutting down");
                    return;
                }
                // select-sleep: pace — 一拍一次：那一支取消的是等待本身（读或 tick，重来即可），不是一段做了一半的活
                _ = tokio::time::sleep(interval) => {}
            }
            if let Err(e) = self.run_once().await {
                tracing::warn!(error = %e, "GitHub discovery round failed");
            }
        }
    }

    /// 处理单个 issue 事件（webhook 驱动）：拉取 issue 并走完整处理管线。
    /// 返回是否实际处理了该 issue（找不到时返回 false）。
    pub async fn process_issue_event(&mut self, issue_number: u64) -> Result<bool> {
        match self.provider.get_issue(issue_number).await {
            Ok(issue) => {
                self.process_issue(&issue).await?;
                Ok(true)
            }
            Err(e) => {
                tracing::warn!(issue = issue_number, error = %e, "Webhook event: issue not fetchable");
                Ok(false)
            }
        }
    }

    /// 处理单个 PR 事件（webhook 驱动）：刷新 PR 并走与轮询相同的入口判定。
    pub async fn process_pull_request_event(&mut self, pr_number: u64) -> Result<bool> {
        let prs = match self.provider.list_open_pull_requests().await {
            Ok(prs) => prs,
            Err(e) => {
                tracing::warn!(pr = pr_number, error = %e, "Webhook event: pull requests not fetchable");
                return Ok(false);
            }
        };
        let Some(pr) = prs.into_iter().find(|pr| pr.number == pr_number) else {
            return Ok(false);
        };
        self.process_pr(&pr).await?;
        Ok(true)
    }

    /// Whether a webhook event is the bot's OWN comment on an issue. Such
    /// events must not retrigger issue processing — the bot answering itself
    /// is what caused duplicate clarification in production.
    pub fn is_self_comment_event(
        &self,
        is_gitee: bool,
        event: &str,
        action: &str,
        payload: &serde_json::Value,
    ) -> bool {
        let (body, author) = if is_gitee {
            // Gitee Note Hook on an issue: payload.note.body / .user.login.
            let ev = event.trim_end_matches(" Hook").to_ascii_lowercase();
            let is_note = ev == "note"
                && matches!(
                    payload["noteable_type"].as_str(),
                    Some("Issue") | Some("PullRequest")
                );
            if !is_note {
                return false;
            }
            let note = payload
                .get("note")
                .cloned()
                .unwrap_or(serde_json::Value::Null);
            (
                note["body"].as_str().unwrap_or_default().to_string(),
                note["user"]["login"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            )
        } else {
            if !(event == "issue_comment" && action == "created") {
                return false;
            }
            (
                payload["comment"]["body"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                payload["comment"]["user"]["login"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            )
        };

        if body.is_empty() && author.is_empty() {
            return false;
        }
        // 机器人自己发的评论：要么正文带机器人签名（token 属于人类账号时
        // 作者是人类用户名），要么作者就是配置的行动账号。
        let sig = &self.config.conversation.bot_signature;
        let signed = !sig.is_empty() && body.trim_end().ends_with(sig.as_str());
        let actor = self.config.primary_account().ok().map(|a| a.username());
        let self_actor = actor.is_some_and(|u| !u.is_empty() && u == author)
            || self.config.bot_identity.is_own_login(&author);
        signed || self_actor
    }

    /// 处理 CI 失败事件（webhook 驱动）：拉取失败 job 日志尾部并提交
    /// `platform_ci_fix` 修复任务。重复 run 或无法提交时返回 false。
    pub async fn process_ci_failure(&mut self, event: CiFailureEvent) -> Result<bool> {
        let ci_text = format!(
            "{} CI run {} failed in workflow \"{}\" on branch {} (commit {})",
            self.provider.platform_kind(),
            event.run_id,
            event.workflow_name,
            event.head_branch,
            event.head_sha
        );
        if self.ci_submitted.contains(&event.run_id) {
            tracing::debug!(
                run_id = event.run_id,
                "CI failure already submitted; skipping"
            );
            return Ok(false);
        }

        let Some(ref orchestrator) = self.orchestrator else {
            tracing::warn!(
                run_id = event.run_id,
                "Orchestrator not available; cannot submit platform_ci_fix task"
            );
            self.record_talk_by_key(
                format!("ci:{}", event.run_id),
                &ci_text,
                "CI failure observed without an orchestrator in this process".to_string(),
            )
            .await;
            return Ok(false);
        };

        // 新鲜度问的是结局，不是时钟：这条失败现在还在不在。
        //
        // 原先问的是「分支上最新一次运行的 sha 还是不是事件里这一次」。在一个
        // 每几分钟落一版的仓库上，这个答案几乎总是「不是」——于是每一条 CI 红
        // 都在拿到修复单之前就被跳掉，红的账留在主干上没有任何入口去认领。它拿
        // 的还是任意工作流的最新运行：`pages build and deployment` 跟着每次推送
        // 跑，一条文档构建就能替一个编译失败作答。
        //
        // 现在问同一个工作流最近一次跑完的结局。绿了，这条失败已经被后来的提交
        // 答掉；还红着，主干此刻就是红的，修的是那一次——哪怕它的 sha 比事件里
        // 那一版新，因为要修的是这棵树，不是那条旧记录。
        let (fix_run, fix_sha) = match self
            .provider
            .latest_workflow_ci_run(&event.head_branch, &event.workflow_name)
            .await
        {
            Ok(Some(latest)) if latest.conclusion == "success" => {
                tracing::info!(
                    run_id = event.run_id,
                    branch = %event.head_branch,
                    workflow = %event.workflow_name,
                    latest_run = latest.run_id,
                    "Skipping CI self-heal: a later run of the same workflow is green"
                );
                self.record_talk_by_key(
                    format!("ci:{}", event.run_id),
                    &ci_text,
                    format!(
                        "a later run ({}) of the same workflow on this branch is green",
                        latest.run_id
                    ),
                )
                .await;
                self.ci_submitted.insert(event.run_id);
                return Ok(false);
            }
            Ok(Some(latest)) if latest.run_id != event.run_id => {
                tracing::info!(
                    run_id = event.run_id,
                    branch = %event.head_branch,
                    still_red_run = latest.run_id,
                    still_red_sha = %latest.head_sha,
                    "the branch is still red on a later run; filing the fix for that one"
                );
                if self.ci_submitted.contains(&latest.run_id) {
                    self.record_talk_by_key(
                        format!("ci:{}", event.run_id),
                        &ci_text,
                        format!("failing run {} is already being handled", latest.run_id),
                    )
                    .await;
                    self.ci_submitted.insert(event.run_id);
                    return Ok(false);
                }
                (latest.run_id, latest.head_sha)
            }
            Ok(_) => (event.run_id, event.head_sha.clone()),
            Err(e) => {
                tracing::warn!(
                    run_id = event.run_id,
                    error = %e,
                    "CI freshness check failed; skipping this failure event"
                );
                return Ok(false);
            }
        };

        // 一次只修一条：这个分支的这条工作流上已经有一张修复单在做时，再开一张
        // 只是把同一份日志交给第二个执行者，两张单还要互相踩同一批文件。
        //
        // 读不出来时不开新单：折叠的那条读答「图是空的」，于是同一份日志会被
        // 交给第二个执行者。这一条是「不知道」而不是「没有」，事件不记入
        // `ci_submitted`，下一次驱动还能再问一次。
        let rows = match orchestrator.get_all_tasks_checked().await {
            Ok(rows) => rows,
            Err(e) => {
                tracing::warn!(
                    run_id = event.run_id,
                    error = %e,
                    "cannot read the task graph to tell whether a repair is in flight; \
                     skipping this failure event"
                );
                return Ok(false);
            }
        };
        let repairs_in_flight = rows.into_iter().any(|row| {
            matches!(
                row.status,
                TaskStatus::Pending | TaskStatus::Scheduled | TaskStatus::Running
            ) && row.task_type == TaskType::Custom(CI_FIX_TASK_TYPE.into())
                && row.input.get("workflow_name").and_then(|v| v.as_str())
                    == Some(event.workflow_name.as_str())
                && row.input.get("head_branch").and_then(|v| v.as_str())
                    == Some(event.head_branch.as_str())
        });
        if repairs_in_flight {
            tracing::info!(
                run_id = event.run_id,
                workflow = %event.workflow_name,
                branch = %event.head_branch,
                "Skipping CI self-heal: a repair for this workflow is still in flight"
            );
            self.record_talk_by_key(
                format!("ci:{}", event.run_id),
                &ci_text,
                "a repair for this workflow and branch is still in flight".to_string(),
            )
            .await;
            self.ci_submitted.insert(event.run_id);
            return Ok(false);
        }

        // 同一条工作流的运行地址只差末尾的 id；改到要修的那一次，读的人点开的
        // 才是那张单必须判绿的运行。
        let fix_url = if fix_run == event.run_id {
            event.html_url.clone()
        } else {
            match event.html_url.rsplit_once("/runs/") {
                Some((base, _)) => format!("{base}/runs/{fix_run}"),
                None => String::new(),
            }
        };

        let logs = self
            .provider
            .fetch_ci_failure_logs(fix_run)
            .await
            .unwrap_or_default();

        let log_section = logs
            .iter()
            .map(|l| {
                format!(
                    "### Job: {} (id {})\n```\n{}\n```",
                    l.job_name, l.job_id, l.log_tail
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        let log_section = if log_section.is_empty() {
            "(logs unavailable)".to_string()
        } else {
            log_section
        };

        let goal = format!(
            "Fix CI failure in workflow \"{}\" run {} (branch {}, commit {})\n\nFailed job logs:\n{}",
            event.workflow_name, fix_run, event.head_branch, fix_sha, log_section
        );

        let mut task = Task::new(
            format!("{}-ci-run-{fix_run}", self.provider.platform_kind()),
            TaskType::Custom(CI_FIX_TASK_TYPE.into()),
            serde_json::json!({
                "goal": goal,
                "run_id": fix_run,
                "workflow_name": event.workflow_name,
                "head_sha": fix_sha,
                "head_branch": event.head_branch,
                "run_url": fix_url,
                "failed_jobs": logs
                    .iter()
                    .map(|l| serde_json::json!({
                        "job_id": l.job_id,
                        "job_name": l.job_name,
                        "log_tail": l.log_tail,
                    }))
                    .collect::<Vec<_>>(),
                (cog_core::INPUT_EVOLUTION_MODE): cog_core::EVOLUTION_MODE_GENERATE_CHANGE,
            }),
        );
        task.add_how_it_ends(ci_fix_acceptance(
            &event.workflow_name,
            &event.head_branch,
            fix_run,
            &fix_url,
        ));

        let arrival_key = self.arrival_identity(&format!("ci:{}:fix", event.run_id));
        let arrival = self.record_arrival(&goal, &arrival_key).await;
        let task_ids = cog_core::submit_triaged_task(
            self.events.as_ref(),
            orchestrator.as_ref(),
            arrival.as_deref(),
            &goal,
            task,
            DISCOVERY_AGENT,
            "external CI failure triaged as a fix task",
        )
        .await?;
        tracing::info!(
            run_id = fix_run,
            event_run = event.run_id,
            workflow = %event.workflow_name,
            tasks = ?task_ids,
            "Submitted platform_ci_fix task to orchestrator"
        );
        self.ci_submitted.insert(event.run_id);
        self.ci_submitted.insert(fix_run);
        Ok(true)
    }

    async fn process_issue(&mut self, issue: &PlatformIssue) -> Result<()> {
        let kind = IntentKind::Issue;
        let key = kind.key(issue.number);
        let arrival_text = format!(
            "{} issue #{}: {}\n\n{}",
            self.provider.platform_kind(),
            issue.number,
            issue.title,
            issue.body
        );

        // Rebuild conversation state from platform comments and run the shared
        // state-machine guards (stale / awaiting / already submitted). `None`
        // means this round needs no action.
        let Some((mut conversation, comment_arrivals)) =
            self.prepare_conversation(kind, issue.number).await?
        else {
            self.record_talk_once(
                kind,
                issue.number,
                &arrival_text,
                "first discovery of this issue needs no working task".to_string(),
            )
            .await;
            return Ok(());
        };

        // Judge actionability semantically from the whole thread plus any
        // attached screenshots/recordings (fed as real media blocks via the
        // multimodal assess task; falls back to the local rules heuristic when
        // no orchestrator/LLM is available).
        let intent = IntentContext {
            kind,
            number: issue.number,
            title: &issue.title,
            body: &issue.body,
            labels: &issue.labels,
            author: &issue.author,
        };
        let decision = self.judge_intent(&intent, &conversation).await?;
        let talk_reason = decision_reason(&decision);

        let is_fix = self
            .act_on_decision(kind, issue.number, &key, decision, &mut conversation)
            .await?;
        let mut submitted_task_id = None;
        if is_fix && self.config.auto_submit_fixes {
            // Read what the intent's row already holds before submitting. A
            // stable id means a submission for an intent the graph already
            // carries is dropped by the idempotent insert, so submitting
            // blindly reports success for an intent that was abandoned.
            if self.apply_fix_decision(&key, kind, issue.number).await {
                self.submit_fix_task(issue, &conversation).await?;
                self.submitted.insert(key.clone());
                submitted_task_id = Some(self.intent_task_id(kind, issue.number));
            }
        } else {
            let reason = if is_fix {
                "auto_submit_fixes is disabled".to_string()
            } else {
                talk_reason.clone()
            };
            self.record_talk_once(kind, issue.number, &arrival_text, reason.clone())
                .await;
            self.record_comment_triages(&comment_arrivals, "talk", &reason, "")
                .await;
        }
        if let Some(task_id) = submitted_task_id {
            self.record_comment_triages(&comment_arrivals, "task", &talk_reason, &task_id)
                .await;
        } else if is_fix && self.config.auto_submit_fixes {
            self.record_comment_triages(
                &comment_arrivals,
                "talk",
                "fix decision could not be filed this round",
                "",
            )
            .await;
        }

        self.conversations.insert(key, conversation);
        Ok(())
    }

    /// Pull the comment thread for the intent and run the shared conversation
    /// state-machine guards. Returns the live conversation when actionability
    /// should be judged this round, or `None` when the intent is stale, already
    /// awaiting a reply, or already acted on (in which cases state is persisted
    /// and no further work is needed).
    async fn prepare_conversation(
        &mut self,
        kind: IntentKind,
        number: u64,
    ) -> Result<Option<(IssueConversation, Vec<String>)>> {
        let comments = match kind {
            IntentKind::Issue => self.provider.list_issue_comments(number).await,
            IntentKind::Pr => self.provider.list_pull_comments(number).await,
        }
        .unwrap_or_default();
        let key = kind.key(number);
        let comment_arrivals = self
            .record_new_comment_arrivals(kind, number, &comments)
            .await;
        let bot_logins = self.config.bot_identity.own_logins();
        let conversation = IssueConversation::from_comments(
            number,
            &comments,
            &bot_logins,
            &self.config.conversation,
        );

        match conversation.state {
            ConversationState::Stale => {
                tracing::info!(%key, "Conversation stale; skipping");
                self.record_comment_triages(
                    &comment_arrivals,
                    "talk",
                    "comment arrived on a stale conversation",
                    "",
                )
                .await;
                self.conversations.insert(key, conversation);
                return Ok(None);
            }
            ConversationState::AwaitingClarification => {
                // Still waiting for a substantive reply; arm the in-memory guard
                // so a concurrent trigger (webhook + polling, or the bot's own
                // comment event arriving before the just-posted comment is
                // re-read) cannot post a second question.
                self.awaiting_clarification.insert(key.clone());
                self.record_comment_triages(
                    &comment_arrivals,
                    "talk",
                    "comment arrived while the conversation awaits clarification",
                    "",
                )
                .await;
                self.conversations.insert(key, conversation);
                return Ok(None);
            }
            ConversationState::UserReplied => {
                // The reporter sent a new turn (text, screenshot, or link).
                // Release the guard so the judge can re-decide actionability
                // from the full thread; a further question (if still unclear)
                // is allowed subject to the round budget.
                self.awaiting_clarification.remove(&key);
            }
            _ => {}
        }

        // Already acted on this intent and the reporter only replied afterwards:
        // don't re-submit. The guard records that the intent produced a task,
        // not that the task is still alive — so it yields to an attempt that
        // ended without declaring a deterministic cause. That round then
        // refills the existing attempt through the decision below instead of
        // queueing a duplicate under the same id.
        if conversation.state == ConversationState::UserReplied
            && self.submitted.contains(&key)
            && !matches!(
                self.intent_decision(kind, number).await,
                IntentTaskAction::Redrive
            )
        {
            self.record_comment_triages(
                &comment_arrivals,
                "talk",
                "comment replied to an intent that already has a task",
                "",
            )
            .await;
            self.conversations.insert(key, conversation);
            return Ok(None);
        }

        Ok(Some((conversation, comment_arrivals)))
    }

    /// Decide actionability for one external intent. With an orchestrator wired,
    /// a lightweight multimodal work item (`platform_agent_task`) reads the body,
    /// the whole comment thread, and any fetched media blocks and returns a
    /// semantic verdict (fix / clarify / skip / escalate). Without an
    /// orchestrator, or after a transient assess failure, this degrades to the
    /// local model-free rules heuristic so the loop stays autonomous.
    ///
    /// A **terminal** assess failure (quota, credentials, protocol) is not a
    /// transient one and must not degrade: the keyword heuristic cannot read a
    /// screenshot or the thread, so its "needs clarification" becomes a real
    /// comment posted on the issue and its "worth fixing" becomes a real change
    /// submitted for review. Taking an irreversible outward action on a guessed
    /// verdict is worse than taking none. It is returned as an error so the
    /// caller arms the per-intent terminal backoff with it — the intent is
    /// re-judged once the window expires, when the upstream is back.
    async fn judge_intent(
        &self,
        intent: &IntentContext<'_>,
        conversation: &IssueConversation,
    ) -> Result<TriageDecision> {
        let key = intent.kind.key(intent.number);
        let issue = intent.to_platform_issue();

        // Deterministic label rules short-circuit before any model call: a
        // forbidden/human-required label is certain, must not spend an assess
        // round-trip, and must not depend on the model honoring it.
        if let Some(decision) = IssueTriage::rules_decision(&issue, &self.config) {
            return Ok(decision);
        }

        let reply_thread = conversation.triage_context();
        let media = self.fetch_media_blocks(conversation).await;

        if let Some(orchestrator) = &self.orchestrator {
            match self
                .run_assess_task(orchestrator, intent, &reply_thread, &media)
                .await
            {
                Ok(decision) => {
                    tracing::debug!(%key, "actionability verdict from multimodal assess task");
                    return Ok(decision);
                }
                Err(e) if is_terminal_failure(&e) => {
                    // 与退避的是同一个判据：这里分出来的"终止性"必须和
                    // note_processing_failure 认的终止性是同一个判据，否则会出现
                    // "判定说不终止、退避说终止"两套结论。
                    tracing::warn!(
                        %key,
                        cause = ?e.upstream_failure(),
                        error = %e,
                        "assess task failed terminally; deferring this intent rather than \
                         judging it with the local rules heuristic"
                    );
                    return Err(e);
                }
                Err(e) => {
                    // 非终止性（抖动、限流）：退化成本地规则，循环保持自治，
                    // 下一轮照常重判。
                    tracing::warn!(
                        %key,
                        cause = ?e.upstream_failure(),
                        error = %e,
                        "assess task failed; falling back to local rules heuristic"
                    );
                }
            }
        } else {
            tracing::info!(%key, "no orchestrator; judging actionability with local rules heuristic");
        }

        // No-LLM fallback: rules plus a readable-text heuristic. The label
        // rules already short-circuited above, so re-running them here only
        // repeats a cheap, side-effect-free check. Media cannot be read on this
        // path, so a screenshot-only thread still asks the reporter for text.
        Ok(self
            .triage
            .evaluate(&issue, &self.config, &reply_thread)
            .await)
    }

    /// Download the intent's media attachments through the zero-credential
    /// gateway proxy and encode them as base64 content blocks for the assessor.
    /// Failures are logged and skipped — a missing attachment never blocks the
    /// text-only judgement.
    async fn fetch_media_blocks(&self, conversation: &IssueConversation) -> Vec<serde_json::Value> {
        use base64::Engine as _;
        let mut blocks = Vec::new();
        for url in conversation.media_urls() {
            match self.provider.fetch_attachment(&url).await {
                Ok(att) => {
                    let data_base64 = base64::engine::general_purpose::STANDARD.encode(&att.bytes);
                    blocks.push(serde_json::json!({
                        "data_base64": data_base64,
                        "mime_type": att.mime_type,
                        "url": url,
                    }));
                }
                Err(e) => {
                    tracing::warn!(
                        url = %url,
                        error = %e,
                        "Failed to fetch attachment; judging text-only"
                    );
                }
            }
        }
        blocks
    }

    /// Submit the multimodal assess work item and block (poll the DAG) until its
    /// JSON verdict rides back on `task.result`, then map it to a
    /// [`TriageDecision`]. The task is injected `verified` so it bypasses
    /// ActionPlanner decomposition and goes straight to a standing employee.
    async fn run_assess_task(
        &self,
        orchestrator: &Arc<dyn OrchestratorControl>,
        intent: &IntentContext<'_>,
        reply_thread: &str,
        media: &[serde_json::Value],
    ) -> Result<TriageDecision> {
        let kind = intent.kind;
        let number = intent.number;
        // Deterministic id: platform + kind + number + content hash. Identical
        // intent content maps to the same task id, so the orchestrator's
        // idempotent insert dedupes repeat judgements and the poll below reads
        // the existing verdict — no duplicate LLM spend. Content changes (new
        // body/comment) produce a new hash and a fresh judgement. Issue/PR
        // numbers collide across platforms, so the platform kind is part of
        // the key.
        use sha2::Digest;
        let mut hasher = sha2::Sha256::new();
        hasher.update(ASSESS_JUDGE_EPOCH.as_bytes());
        hasher.update(self.provider.platform_kind().as_bytes());
        hasher.update(kind.as_str().as_bytes());
        hasher.update(number.to_string().as_bytes());
        hasher.update(intent.title.as_bytes());
        hasher.update(intent.body.as_bytes());
        hasher.update(reply_thread.as_bytes());
        hasher.update(media.len().to_string().as_bytes());
        let digest = hex::encode(hasher.finalize());
        let task_id = format!(
            "intent-assess-{}-{}-{}-{}",
            self.provider.platform_kind(),
            kind.as_str(),
            number,
            &digest[..16]
        );
        // Restart-proof reuse: identical content was already judged, the
        // verdict survived in the persistent store — zero LLM spend.
        if let Some(decision) = self.verdict_lookup(&task_id).await {
            return Ok(decision);
        }
        let goal = format!(
            "Assess actionability of {} #{}: {}",
            kind.as_str(),
            number,
            intent.title
        );
        let input = serde_json::json!({
            "contract": INTENT_ASSESS_CONTRACT,
            "task": {
                "kind": kind.as_str(),
                "number": number,
                "title": intent.title,
                "body": intent.body,
                "labels": intent.labels,
                "author": intent.author,
                "reply_thread": reply_thread,
            },
            "media": media,
        });
        let mut task = Task::new(
            task_id.clone(),
            TaskType::Custom(PLATFORM_AGENT_TASK.into()),
            input,
        );
        task.action_planner_meta = Some(ActionPlannerMeta {
            verified: true,
            version: Some("1.0.0".into()),
            note: Some("Multimodal actionability verdict; route to a standing employee".into()),
            source: Some(ActionPlannerSource::UserProvided),
            confidence: None,
            timestamp: Some(chrono::Utc::now()),
        });
        task.declared_duration_seconds = ASSESS_TASK_DECLARED_SECS;
        task.venue = Some("github".into());
        task.add_how_it_ends(assess_acceptance(&task_id));

        let arrival_key = self.arrival_identity(&format!("assess:{task_id}"));
        let arrival = self.record_arrival(&goal, &arrival_key).await;
        let ids = cog_core::submit_triaged_task(
            self.events.as_ref(),
            orchestrator.as_ref(),
            arrival.as_deref(),
            &goal,
            task,
            DISCOVERY_AGENT,
            "external intent actionability assess triaged as a task",
        )
        .await?;
        let id = ids.into_iter().next().unwrap_or(task_id);

        let deadline = Instant::now() + Duration::from_secs(ASSESS_WAIT_TIMEOUT_SECS);
        loop {
            // A failed read is not "the row is not there yet": waiting it out
            // ends as a timeout, and a timeout says the judgement never came
            // back -- when the truth is that nobody could read whether it had.
            // Answering now keeps the reason; the caller treats it as the
            // transient failure it is and re-judges next round.
            let polled = match orchestrator.get_task_checked(&id).await {
                Ok(task) => task,
                Err(e) => {
                    return Err(crate::error::CogGitHubError::Provider(format!(
                        "assess task {id} could not be read: {e}"
                    )));
                }
            };
            if let Some(t) = polled {
                match t.status {
                    TaskStatus::Completed => {
                        let verdict = t.result.unwrap_or_default();
                        let decision = Self::verdict_to_decision(&verdict);
                        self.verdict_store(id.clone(), decision.clone()).await;
                        return Ok(decision);
                    }
                    TaskStatus::Failed => {
                        let reason = t.error.unwrap_or_default();
                        // 失败带类型时把类型原样带出来，别压成 Provider 的散文：
                        // 上层只允许按类型判"这次失败重发是否可能成功"，读文本等于
                        // 把判定权交给上游当天的措辞。没有类型可依才退回文本。
                        return Err(match t.error_cause {
                            Some(cause) => {
                                CogGitHubError::Upstream(SFError::upstream_refused(cause, reason))
                            }
                            None => CogGitHubError::Provider(format!(
                                "assess task {id} failed: {reason}"
                            )),
                        });
                    }
                    TaskStatus::Cancelled => {
                        // Cancellation is a veto: with deterministic ids the
                        // same content would otherwise hit the cancelled task
                        // forever and fall back to the heuristic every round.
                        // Skip until the intent content changes (new hash).
                        // Persisted like any verdict so the veto survives
                        // restarts.
                        tracing::info!(
                            %id,
                            "assess task was cancelled; treating as skip until content changes"
                        );
                        let decision = TriageDecision::Skip {
                            reason: "assess task cancelled".into(),
                        };
                        self.verdict_store(id.clone(), decision.clone()).await;
                        return Ok(decision);
                    }
                    _ => {}
                }
            }
            if Instant::now() >= deadline {
                return Err(crate::error::CogGitHubError::Provider(format!(
                    "assess task {id} timed out after {ASSESS_WAIT_TIMEOUT_SECS}s"
                )));
            }
            tokio::time::sleep(Duration::from_millis(ASSESS_POLL_INTERVAL_MS)).await;
        }
    }

    /// Map the assessor's JSON verdict (`{decision, question, priority, reason}`)
    /// onto the internal triage decision. Unknown/absent decisions degrade to
    /// Skip so a malformed verdict never forces an unwanted fix.
    fn verdict_to_decision(v: &serde_json::Value) -> TriageDecision {
        let unwrapped = Self::verdict_body(v);
        let v = unwrapped.as_ref();
        let reason = v
            .get("reason")
            .and_then(|r| r.as_str())
            .unwrap_or("")
            .to_string();
        let question = v
            .get("question")
            .and_then(|q| q.as_str())
            .unwrap_or("")
            .to_string();
        let priority = v.get("priority").and_then(|p| p.as_u64()).unwrap_or(3) as u8;
        match v
            .get("decision")
            .and_then(|d| d.as_str())
            .map(|d| d.trim().to_ascii_lowercase())
            .as_deref()
            .unwrap_or("")
        {
            "fix" => TriageDecision::Fix {
                priority,
                rationale: reason,
            },
            "clarify" => TriageDecision::AskForClarification {
                question: if question.trim().is_empty() {
                    "Could you share the expected vs actual behavior and the steps to reproduce?"
                        .into()
                } else {
                    question
                },
            },
            "escalate" => TriageDecision::EscalateHuman { reason },
            other => TriageDecision::Skip {
                reason: if reason.trim().is_empty() {
                    format!("assessor decision: {other:?}")
                } else {
                    reason
                },
            },
        }
    }

    /// The verdict object inside a work item's answer.
    ///
    /// The employee's run hands back the JSON object when the model wrote one
    /// and wraps the reply as `{"result": "…"}` when it did not — the answer is
    /// the reply either way. Reading it out here keeps the two shapes from
    /// reaching every reader of a verdict: a wrapped answer would otherwise
    /// fall through to "skip", and a skipped intent is a real decision to do
    /// nothing rather than a failure anyone notices.
    fn verdict_body(v: &serde_json::Value) -> std::borrow::Cow<'_, serde_json::Value> {
        use std::borrow::Cow;
        if v.get("decision").is_some() {
            return Cow::Borrowed(v);
        }
        let Some(text) = v.get("result").and_then(|r| r.as_str()) else {
            return Cow::Borrowed(v);
        };
        let trimmed = text.trim();
        let (Some(start), Some(end)) = (trimmed.find('{'), trimmed.rfind('}')) else {
            return Cow::Borrowed(v);
        };
        match serde_json::from_str(&trimmed[start..=end]) {
            Ok(parsed) => Cow::Owned(parsed),
            Err(_) => Cow::Borrowed(v),
        }
    }

    /// Apply the side effects of a triage decision: post exactly one
    /// clarification (guarded against duplicates and bounded by the round
    /// budget), log skip/escalate, and clear the awaiting guard on a fix.
    /// Returns `true` when the caller should submit the fix/intent task; the
    /// caller sets the `submitted` guard only after the submit succeeds.
    async fn act_on_decision(
        &mut self,
        kind: IntentKind,
        number: u64,
        key: &str,
        decision: TriageDecision,
        conversation: &mut IssueConversation,
    ) -> Result<bool> {
        match decision {
            TriageDecision::Fix {
                priority,
                rationale,
            } => {
                tracing::info!(
                    %key,
                    priority,
                    rationale = %rationale,
                    "Actionability judge: act now"
                );
                self.awaiting_clarification.remove(key);
                Ok(true)
            }
            TriageDecision::AskForClarification { question } => {
                // Hard in-memory guard: a question is already outstanding and no
                // new user turn has arrived — never post a duplicate, even if
                // the comment re-read raced or a webhook+poll fired together.
                // A further question after a real reply is bounded by
                // max_clarification_rounds (conversation.ask).
                if self.awaiting_clarification.contains(key) {
                    tracing::info!(%key, "Clarification already outstanding; not re-asking");
                    return Ok(false);
                }
                if let Some(body) = conversation.ask(&question, &self.config.conversation) {
                    let posted = self.post_clarification(kind, number, &body).await?;
                    if posted {
                        self.awaiting_clarification.insert(key.to_string());
                    }
                    tracing::info!(%key, posted, "Posted clarification question");
                }
                Ok(false)
            }
            TriageDecision::EscalateHuman { reason } => {
                tracing::warn!(%key, reason = %reason, "Escalated to human");
                Ok(false)
            }
            TriageDecision::Skip { reason } => {
                tracing::debug!(%key, reason = %reason, "Skipped");
                Ok(false)
            }
        }
    }

    /// Post a clarification comment to the right surface: issues use the issue
    /// endpoint, PRs use the pull-request endpoint (Gitee serves these on
    /// different paths; GitHub treats a PR as an issue).
    async fn post_clarification(&self, kind: IntentKind, number: u64, body: &str) -> Result<bool> {
        if !self.config.conversation.auto_reply {
            tracing::info!(
                kind = kind.as_str(),
                number,
                "auto_reply disabled; clarification question not posted"
            );
            return Ok(false);
        }
        match kind {
            IntentKind::Issue => {
                self.provider
                    .comment_on_issue(number, body.to_string())
                    .await?
            }
            IntentKind::Pr => {
                self.provider
                    .comment_on_pull(number, body.to_string())
                    .await?
            }
        }
        Ok(true)
    }

    async fn submit_fix_task(
        &self,
        issue: &PlatformIssue,
        conversation: &IssueConversation,
    ) -> Result<()> {
        let Some(ref orchestrator) = self.orchestrator else {
            tracing::warn!(
                issue = issue.number,
                "Orchestrator not available; cannot submit platform_issue_fix task"
            );
            return Ok(());
        };

        let history: Vec<serde_json::Value> = conversation
            .turns
            .iter()
            .map(|t| {
                serde_json::json!({
                    "role": match t.role {
                        crate::conversation::ConversationRole::User => "user",
                        crate::conversation::ConversationRole::Bot => "bot",
                    },
                    "body": t.body,
                    "created_at": t.created_at,
                })
            })
            .collect();

        let goal = format!(
            "Fix {} issue #{}: {}\n\n{}",
            self.provider.platform_kind(),
            issue.number,
            issue.title,
            issue.body
        );

        let mut task = Task::new(
            self.intent_task_id(IntentKind::Issue, issue.number),
            TaskType::Custom("platform_issue_fix".into()),
            serde_json::json!({
                "goal": goal,
                "issue_number": issue.number,
                "issue_title": issue.title,
                "issue_body": issue.body,
                "issue_labels": issue.labels,
                "issue_url": issue.url,
                "conversation": history,
                (cog_core::INPUT_EVOLUTION_MODE): cog_core::EVOLUTION_MODE_GENERATE_CHANGE,
            }),
        );
        task.add_how_it_ends(issue_fix_acceptance(
            self.provider.platform_kind(),
            issue.number,
        ));

        let arrival_key =
            self.arrival_identity(&format!("{}:fix", IntentKind::Issue.key(issue.number)));
        let arrival = self.record_arrival(&goal, &arrival_key).await;
        let task_ids = cog_core::submit_triaged_task(
            self.events.as_ref(),
            orchestrator.as_ref(),
            arrival.as_deref(),
            &goal,
            task,
            DISCOVERY_AGENT,
            "external issue triaged as a fix task",
        )
        .await?;
        tracing::info!(
            issue = issue.number,
            tasks = ?task_ids,
            "Submitted platform_issue_fix task to orchestrator"
        );
        Ok(())
    }

    /// PR 意图处理：与 issue 同走 triage → orchestrator 主流程，但先做
    /// 自循环防护——自家进化流水线产的 PR（`cogneva/` 分支前缀或机器人
    /// 署名）绝不能回流成新意图，否则无限自我增殖。
    async fn process_pr(&mut self, pr: &crate::provider::PlatformPullRequest) -> Result<()> {
        if pr.head_branch.starts_with("cogneva/")
            || self.config.bot_identity.is_own_login(&pr.author)
        {
            tracing::debug!(pr = pr.number, "Skipping self-produced PR");
            return Ok(());
        }
        let kind = IntentKind::Pr;
        let key = kind.key(pr.number);
        if self.submitted.contains(&key) {
            return Ok(());
        }
        let arrival_text = format!(
            "{} pull request #{}: {}\n\n{}",
            self.provider.platform_kind(),
            pr.number,
            pr.title,
            pr.body
        );
        if pr
            .labels
            .iter()
            .any(|l| self.config.forbidden_labels.contains(l))
        {
            tracing::info!(pr = pr.number, "PR carries forbidden label; skipping");
            self.submitted.insert(key.clone());
            self.record_talk_once(
                kind,
                pr.number,
                &arrival_text,
                "pull request carries a forbidden label".to_string(),
            )
            .await;
            return Ok(());
        }

        // PRs and issues are equal external-intent entry points: same comment
        // thread rebuild, same state-machine guards, same semantic actionability
        // judge (multimodal assess task with local heuristic fallback). PRs can
        // also receive a clarification question when the intent is unclear.
        let Some((mut conversation, comment_arrivals)) =
            self.prepare_conversation(kind, pr.number).await?
        else {
            self.record_talk_once(
                kind,
                pr.number,
                &arrival_text,
                "first discovery of this pull request needs no working task".to_string(),
            )
            .await;
            return Ok(());
        };

        let title = format!("[PR] {}", pr.title);
        let intent = IntentContext {
            kind,
            number: pr.number,
            title: &title,
            body: &pr.body,
            labels: &pr.labels,
            author: &pr.author,
        };
        let decision = self.judge_intent(&intent, &conversation).await?;
        let talk_reason = decision_reason(&decision);

        let is_fix = self
            .act_on_decision(kind, pr.number, &key, decision, &mut conversation)
            .await?;
        let mut submitted_task_id = None;
        if is_fix && self.config.auto_submit_fixes {
            // Same stable id as issues: read the row before submitting, or a
            // re-submission for an abandoned attempt reads back as success.
            if self.apply_fix_decision(&key, kind, pr.number).await {
                self.submit_pr_intent_task(pr).await?;
                self.submitted.insert(key.clone());
                submitted_task_id = Some(self.intent_task_id(kind, pr.number));
            }
        } else {
            let reason = if is_fix {
                "auto_submit_fixes is disabled".to_string()
            } else {
                talk_reason.clone()
            };
            self.record_talk_once(kind, pr.number, &arrival_text, reason.clone())
                .await;
            self.record_comment_triages(&comment_arrivals, "talk", &reason, "")
                .await;
        }
        if let Some(task_id) = submitted_task_id {
            self.record_comment_triages(&comment_arrivals, "task", &talk_reason, &task_id)
                .await;
        } else if is_fix && self.config.auto_submit_fixes {
            self.record_comment_triages(
                &comment_arrivals,
                "talk",
                "fix decision could not be filed this round",
                "",
            )
            .await;
        }

        self.conversations.insert(key, conversation);
        Ok(())
    }

    async fn submit_pr_intent_task(&self, pr: &crate::provider::PlatformPullRequest) -> Result<()> {
        let Some(ref orchestrator) = self.orchestrator else {
            tracing::warn!(
                pr = pr.number,
                "Orchestrator not available; cannot submit platform_pr_intent task"
            );
            return Ok(());
        };

        let goal = format!(
            "Evaluate and realize the intent of pull request #{}: {}\n\n{}\n\n\
             The PR may or may not contain a solution. Assess the intent, \
             decide the right end state, and implement it.",
            pr.number, pr.title, pr.body
        );

        let task = Task::new(
            self.intent_task_id(IntentKind::Pr, pr.number),
            TaskType::Custom("platform_pr_intent".into()),
            serde_json::json!({
                "goal": goal,
                "pr_number": pr.number,
                "pr_title": pr.title,
                "pr_body": pr.body,
                "pr_labels": pr.labels,
                "pr_url": pr.url,
                (cog_core::INPUT_EVOLUTION_MODE): cog_core::EVOLUTION_MODE_GENERATE_CHANGE,
            }),
        );

        let arrival_key = self.arrival_identity(&format!("{}:fix", IntentKind::Pr.key(pr.number)));
        let arrival = self.record_arrival(&goal, &arrival_key).await;
        let task_ids = cog_core::submit_triaged_task(
            self.events.as_ref(),
            orchestrator.as_ref(),
            arrival.as_deref(),
            &goal,
            task,
            DISCOVERY_AGENT,
            "external pull request intent triaged as a task",
        )
        .await?;
        tracing::info!(
            pr = pr.number,
            tasks = ?task_ids,
            "Submitted platform_pr_intent task to orchestrator"
        );
        Ok(())
    }

    /// This instance's attribution handle for cross-validation comments:
    /// the instance persona handle when an identity exists, else the static
    /// git author name.
    fn cv_handle(&self) -> String {
        self.config
            .bot_identity
            .instance()
            .map(|i| i.handle)
            .unwrap_or_else(|| self.config.bot_identity.git_author_name())
    }

    /// One cross-validation round: reap finished validation tasks (posting
    /// the verdict comment back onto the PR), then submit at most one new
    /// validation task for a `cogneva-bot`-labelled PR this instance has not
    /// validated at its current head. Pure outbound polling; without an
    /// orchestrator the feature stays dormant.
    async fn poll_cross_validation(&mut self) {
        let Some(orchestrator) = self.orchestrator.clone() else {
            return;
        };
        if self.cv_state.is_none() {
            self.cv_state = Some(crate::cross_validation::CrossValidationState::load().await);
        }
        let handle = self.cv_handle();

        // 1. Reap in-flight tasks.
        let inflight: Vec<(u64, String, String)> = self
            .cv_inflight
            .iter()
            .map(|(pr, v)| (*pr, v.task_id.clone(), v.head_sha.clone()))
            .collect();
        for (pr, task_id, head_sha) in inflight {
            // 读不到不是「这一行不在了」：留在在途表里、下一轮再收，别让一次
            // 读失败静默地把这张 PR 的判词吞掉。
            let task = match orchestrator.get_task_checked(&task_id).await {
                Ok(Some(task)) => task,
                Ok(None) => continue,
                Err(e) => {
                    tracing::warn!(
                        pr,
                        task = %task_id,
                        error = %e,
                        "cross-validation task could not be read; leaving it in flight for the next round"
                    );
                    continue;
                }
            };
            match task.status {
                TaskStatus::Completed => {
                    self.cv_inflight.remove(&pr);
                    let (verdict, commented) = match crate::cross_validation::extract_verdict(
                        &task.result.unwrap_or_default(),
                    ) {
                        Some(v) => {
                            // Scan the comment thread first: a verdict for
                            // this instance+head may already exist (posted
                            // before a state loss).
                            let already = self
                                .provider
                                .list_pull_comments(pr)
                                .await
                                .map(|comments| {
                                    crate::cross_validation::comment_already_posted(
                                        &comments, pr, &head_sha, &handle,
                                    )
                                })
                                .unwrap_or(false);
                            let posted = if already {
                                true
                            } else {
                                let body = crate::cross_validation::render_verdict_comment(
                                    &v, pr, &head_sha, &handle,
                                );
                                match self.provider.comment_on_pull(pr, body).await {
                                    Ok(()) => true,
                                    Err(e) => {
                                        tracing::warn!(
                                            pr,
                                            error = %e,
                                            "cross-validation verdict comment failed"
                                        );
                                        false
                                    }
                                }
                            };
                            (v.verdict, posted)
                        }
                        // Completed without a parseable verdict: record as
                        // infra error so the round does not resubmit forever.
                        None => ("error".to_string(), false),
                    };
                    if let Some(state) = self.cv_state.as_mut() {
                        state.record(pr, head_sha, verdict, commented);
                        state.save().await;
                    }
                }
                TaskStatus::Failed | TaskStatus::Cancelled => {
                    self.cv_inflight.remove(&pr);
                    tracing::warn!(pr, task = %task_id, "cross-validation task ended unsuccessfully");
                    if let Some(state) = self.cv_state.as_mut() {
                        state.record(pr, head_sha, "error".into(), false);
                        state.save().await;
                    }
                }
                _ => {}
            }
        }

        // 2. Discover one new candidate per round (bounds load; in-flight cap
        //    limits concurrent sandbox validation).
        if self.cv_inflight.len() >= MAX_CROSS_VALIDATION_INFLIGHT {
            return;
        }
        let prs = match self.provider.list_open_pull_requests().await {
            Ok(prs) => prs,
            Err(e) => {
                tracing::warn!(error = %e, "cross-validation: list PRs failed");
                return;
            }
        };
        for pr in prs {
            if self.cv_inflight.contains_key(&pr.number) {
                continue;
            }
            if !pr
                .labels
                .iter()
                .any(|l| l == crate::cross_validation::CROSS_VALIDATION_LABEL)
            {
                continue;
            }
            let own_logins = self.config.bot_identity.own_logins();
            if crate::cross_validation::is_self_pr(&pr, Some(&handle), &own_logins) {
                continue;
            }
            let detail = match self.provider.get_pull_request(pr.number).await {
                Ok(d) => d,
                Err(e) => {
                    tracing::warn!(pr = pr.number, error = %e, "cross-validation: PR detail fetch failed");
                    continue;
                }
            };
            if let Some(state) = self.cv_state.as_ref() {
                if state.is_validated(pr.number, &detail.head_sha) {
                    continue;
                }
            }
            let diff = match crate::cross_validation::fetch_pr_diff(
                &self.config.git_workdir_path(),
                &pr.base_branch,
                &pr.head_branch,
            )
            .await
            {
                Ok(diff) => diff,
                Err(e) => {
                    tracing::warn!(pr = pr.number, error = %e, "cross-validation: diff fetch failed");
                    continue;
                }
            };

            let sha8: String = detail.head_sha.chars().take(8).collect();
            let task_id = format!("pr-cross-validate-{}-{}", pr.number, sha8);
            let goal = format!(
                "Cross-validate pull request #{}: {} ({})\n\n\
                 Another Cogneva instance opened this PR against the public repo. Decide whether \
                 the change works in THIS private instance's repository worktree:\n\
                 1. Apply the unified diff in this task's `diff` field onto the current worktree \
                 with `git apply` (it is against base branch `{}`; your worktree being this \
                 instance's own branch is intentional — that is the environment being validated).\n\
                 2. Run `cargo test --workspace` and capture the result.\n\
                 3. If the change touches eval-covered behavior, run the relevant eval A/B \
                 (before/after) with the eval harness and report the comparison as the \
                 structured `eval` object below: run the same eval task set on the unmodified \
                 worktree (before) and on the diff-applied worktree (after), record success \
                 counts and sample sizes for both, and compute the two-proportion z-test \
                 (significant means |z| > 1.96). If no eval covers this change, return \
                 {{\"applicable\": false}}.\n\
                 4. Revert the worktree afterwards (`git apply -R` or `git checkout -- .`). Do \
                 NOT commit, push, or open any pull request.\n\n\
                 Your final result must be ONE JSON object, no prose:\n\
                 {{\"verdict\": \"pass|fail|inconclusive\", \"tests\": \"cargo test summary\", \
                 \"eval\": {{\"applicable\": true, \"rate_before\": 0.0, \"rate_after\": 0.0, \
                 \"n_before\": 0, \"n_after\": 0, \"z\": 0.0, \"significant\": false, \
                 \"latency_before_ms\": 0, \"latency_after_ms\": 0}}, \"summary\": \"one \
                 paragraph with any failure details\"}}\n\
                 Rates are success fractions (0.0-1.0) over n_before/n_after eval runs; \
                 latency fields are optional mean task latency in milliseconds and may be \
                 omitted; set eval to {{\"applicable\": false}} when no eval applies. These \
                 metrics feed the cross-instance consensus ranking, so report measured numbers \
                 only — never guess or copy them.\n\
                 verdict=pass only when the diff applies cleanly and the full workspace test run \
                 passes (with no eval regression where eval applies).",
                pr.number, pr.title, pr.url, pr.base_branch
            );
            let mut task = Task::new(
                task_id.clone(),
                TaskType::Custom(crate::cross_validation::CROSS_VALIDATE_TASK_KIND.into()),
                serde_json::json!({
                    "goal": goal,
                    "pr_number": pr.number,
                    "pr_title": pr.title,
                    "pr_url": pr.url,
                    "head_branch": pr.head_branch,
                    "head_sha": detail.head_sha,
                    "base_branch": pr.base_branch,
                    "instance_handle": handle,
                    "diff": diff,
                }),
            );
            task.action_planner_meta = Some(ActionPlannerMeta {
                verified: true,
                version: Some("1.0.0".into()),
                note: Some(
                    "Cross-validation of an external bot PR: apply the diff in this instance's \
                     worktree, run cargo test and the applicable eval A/B, return a verdict JSON \
                     with structured eval metrics (rates, sample sizes, z-test). Do not commit, \
                     push, or open PRs."
                        .into(),
                ),
                source: Some(ActionPlannerSource::UserProvided),
                confidence: None,
                timestamp: Some(chrono::Utc::now()),
            });
            task.declared_duration_seconds = CROSS_VALIDATE_TASK_DECLARED_SECS;

            let arrival_key = self.arrival_identity(&format!(
                "pr-cross-validate:{}:{}:{}",
                pr.number, handle, detail.head_sha
            ));
            let arrival = self.record_arrival(&goal, &arrival_key).await;
            match cog_core::submit_triaged_task(
                self.events.as_ref(),
                orchestrator.as_ref(),
                arrival.as_deref(),
                &goal,
                task,
                DISCOVERY_AGENT,
                "external pull request cross-validation triaged as a task",
            )
            .await
            {
                Ok(ids) => {
                    let id = ids.into_iter().next().unwrap_or(task_id);
                    tracing::info!(pr = pr.number, head = %sha8, task = %id,
                        "Submitted pr_cross_validate task");
                    self.cv_inflight.insert(
                        pr.number,
                        crate::cross_validation::CvInflight::new(id, detail.head_sha),
                    );
                    break;
                }
                Err(e) => {
                    tracing::warn!(pr = pr.number, error = %e, "cross-validation task submit failed");
                }
            }
        }
    }
}

/// What closes one CI-fix row.
///
/// The run it was raised for is the one the next fixer reads, so the criterion
/// is a reading of the platform and not of the task: a fix can end cleanly
/// having produced a change that never ran, and only the branch's next run says
/// which of the two happened.
pub(crate) fn ci_fix_acceptance(workflow: &str, branch: &str, run_id: u64, url: &str) -> String {
    format!(
        "workflow「{workflow}」在 {branch} 上的下一次运行判绿：失败 job 集合为空；按 run \
         {run_id} 的 {url} 读，而不是按这次修复任务自己的状态"
    )
}

/// What closes one issue-fix row.
///
/// The requirement is the reporter's, not the task's: it is met when the issue
/// is closed and no one has come back to say the behaviour is still there. Both
/// halves are read from the platform, which is where the person who raised it
/// will look.
pub(crate) fn issue_fix_acceptance(platform: &str, number: u64) -> String {
    format!(
        "{platform} issue #{number} 落到 closed 且关闭前没有新的复述：平台读这一条的 state，\
         而不是修复任务自己报完成"
    )
}

/// What closes one assessment row.
///
/// An assessment asks one thing and is done when the answer is on the record: a
/// decision this process can read back by id on the next round. Left implicit,
/// an assessor that returns nothing reads the same as one that judged the intent
/// and found it not worth acting on.
pub(crate) fn assess_acceptance(task_id: &str) -> String {
    format!(
        "这次意图在判定存储里有一条按 {task_id} 可取的判决（fix / clarify / escalate / skip \
         之一）：重启后同一内容仍读得到它，而不是缺行"
    )
}

/// How many rows one back-fill pass writes before reporting what is left.
///
/// The first pass after this ships has a few dozen rows to reach and runs on a
/// round that is also polling two platforms; a batch bounds the burst, not the
/// work.
// cap: fixed — 这一轮同时在轮询两个平台；一批界的是突发不是工作量
// keep: 删掉后这一轮吞下整场突发，同时轮询两个平台的拍被撑破；由「一批界的是突发不是工作量」兜住
const CRITERIA_SETTLE_BATCH: usize = 400;

/// What one back-fill pass did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SettledCriteria {
    pub(crate) filled: usize,
    pub(crate) failed: usize,
    /// Rows still without a criterion after this pass.
    ///
    /// Only meaningful when the graph was read: an unreadable graph answers
    /// zero here, and `remaining == 0` would otherwise read as "nothing left
    /// to back-fill" and stop the pass for the life of the process.
    pub(crate) remaining: usize,
    /// The graph could not be read, so no count in this pass is an answer.
    pub(crate) unread: bool,
}

/// One pass of closing CI fixes whose failure the branch has left behind.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SettledCiFixes {
    pub(crate) closed: usize,
    pub(crate) failed: usize,
    /// CI repair rows still open after this pass.
    pub(crate) remaining: usize,
    /// The graph could not be read; no row was examined.
    pub(crate) unread: bool,
}

/// Whether the criteria back-fill has nothing left to do.
///
/// An unreadable graph answers `remaining == 0` without having read a row, so
/// the count alone would retire the pass for the life of the process; the pass
/// has to run again once the graph can be read.
fn criteria_backfill_is_done(settled: &SettledCriteria) -> bool {
    !settled.unread && settled.remaining == 0
}

/// How many rows one pass may close. A backlog of dead rows costs one GitHub
/// read per branch and workflow, so the bound is on the burst, not on the work:
/// the next round picks up where this one stopped.
// cap: fixed — this bounds one round's burst of upstream reads (one read per
// keep: 删掉后一轮的上游读突发无界；由「一轮的突发有界」兜住
// branch and workflow), not the number of dead rows waiting; no reading moves it
const CI_SETTLE_BATCH: usize = 40;

/// The task type a CI repair is filed under.
///
/// 一条字符串要在两处对得上：提交时写进去的类型，与结算时按它取行的那个比较。
/// 写死两遍时，改一处就是两张互不相认的名册——提交出去的修复单在结算眼里不存在，
/// 于是没有入口关它。
const CI_FIX_TASK_TYPE: &str = "platform_ci_fix";

/// Is the run this row was filed for already behind a green one?
///
/// Both halves are load-bearing. A green run older than the failure says
/// nothing — the branch was green, then broke. And a run of another workflow
/// says nothing either; that is why the caller asks per workflow rather than
/// for the branch's newest run.
fn ci_fix_is_superseded(failed_run_id: u64, newest: &CiRunSummary) -> bool {
    newest.conclusion == "success" && newest.run_id > failed_run_id
}

/// The criterion a row filed by this loop would carry today, rebuilt from the
/// payload it kept.
///
/// `None` means the row kept nothing to rebuild it from. Guessing there would
/// write a criterion about a question the row was not filed for, and a row that
/// closes on the wrong question is worse than one that reads as open.
pub(crate) fn criterion_for_row(platform: &str, row: &Task) -> Option<String> {
    let kind = row.task_type.kind_key();
    match kind.as_str() {
        CI_FIX_TASK_TYPE => {
            if let Some(run_id) = row.input.get("run_id").and_then(|id| id.as_u64()) {
                return Some(ci_fix_acceptance(
                    row.input
                        .get("workflow_name")
                        .and_then(|name| name.as_str())
                        .unwrap_or(""),
                    row.input
                        .get("head_branch")
                        .and_then(|branch| branch.as_str())
                        .unwrap_or(""),
                    run_id,
                    row.input
                        .get("run_url")
                        .and_then(|url| url.as_str())
                        .unwrap_or(""),
                ));
            }
            // The other filing under this kind is the re-drive of a change
            // whose landing broke CI: same kind, different requirement, so a
            // different sentence.
            let change_id = row.input.get("change_id").and_then(|id| id.as_str())?;
            Some(crate::landing::redrive_acceptance(
                change_id,
                row.input
                    .get("reverted_rev")
                    .and_then(|rev| rev.as_str())
                    .unwrap_or(""),
                row.input
                    .get("base_branch")
                    .and_then(|base| base.as_str())
                    .unwrap_or(""),
            ))
        }
        "platform_issue_fix" => row
            .input
            .get("issue_number")
            .and_then(|number| number.as_u64())
            .map(|number| issue_fix_acceptance(platform, number)),
        // 旧行仍按旧种类名回填：新交的判定行自带判据，这一臂只服务改名前
        // 那些 id 已经落在图里的行。
        "platform_intent_assess" => Some(assess_acceptance(&row.id)),
        _ => None,
    }
}

impl GitHubDiscoveryLoop {
    /// Give the rows filed before their kind wrote a criterion the one they
    /// would be filed with today.
    ///
    /// The filing only fixes the row it submits, and an intent already in hand
    /// is never filed again — an assessment id is keyed by content, a fix id by
    /// the issue, so a row written before this stayed empty for the life of the
    /// graph and read as a work package nobody could close.
    pub(crate) async fn settle_filed_criteria(
        &self,
        orch: &Arc<dyn OrchestratorControl>,
    ) -> SettledCriteria {
        let mut settled = SettledCriteria::default();
        let platform = self.provider.platform_kind();
        let rows = match orch.get_all_tasks_checked().await {
            Ok(rows) => rows,
            Err(e) => {
                settled.unread = true;
                tracing::warn!(
                    error = %e,
                    "cannot read the task graph; the criteria back-fill stays pending"
                );
                return settled;
            }
        };
        let candidates: Vec<Task> = rows
            .into_iter()
            .filter(|row| !row.states_how_it_ends())
            .filter(|row| criterion_for_row(platform, row).is_some())
            .collect();
        settled.remaining = candidates.len().saturating_sub(CRITERIA_SETTLE_BATCH);
        for row in candidates.into_iter().take(CRITERIA_SETTLE_BATCH) {
            // Read again before writing: the graph was read once above and a
            // worker can move a row in between. `replace_task` writes the whole
            // row, so writing the snapshot back would undo a status the
            // executor had just set.
            // 读不到那一行不是「它不在了」：它仍然是一条要补的行，这一趟补不上，
            // 但 `remaining` 要照实加一——不然这一趟会以「补完了」退场，而库里
            // 那条空着判据的行谁也没问过。
            let mut filled = match orch.get_task_checked(&row.id).await {
                Ok(Some(filled)) => filled,
                Ok(None) => continue,
                Err(e) => {
                    settled.remaining += 1;
                    tracing::warn!(
                        task = %row.id,
                        error = %e,
                        "a platform row could not be read; the criteria back-fill keeps it asking"
                    );
                    continue;
                }
            };
            if filled.states_how_it_ends() {
                continue;
            }
            if filled.status == TaskStatus::Running {
                settled.remaining += 1;
                continue;
            }
            let Some(criterion) = criterion_for_row(platform, &filled) else {
                continue;
            };
            filled.add_how_it_ends(criterion);
            match orch.replace_task(filled).await {
                Ok(()) => settled.filled += 1,
                Err(e) => {
                    settled.failed += 1;
                    settled.remaining += 1;
                    tracing::warn!(
                        task = %row.id,
                        error = %e,
                        "a platform row could not be given its criterion, so it stays a work \
                         package nobody can close"
                    );
                }
            }
        }
        settled
    }

    /// 结掉那些失败已经被别人修掉的 CI 修复单。
    ///
    /// 一张修复单点名的是一条 run。提交时的新鲜度门只挡住「为一个已经过去的分支
    /// 再开一张」，对已经开出去的单什么也没说，而修好它的往往不是这张单的执行者：
    /// 分支后来一次跑绿了，却没有谁会去认领一件已经做完的事。实测 2026-11-04
    /// 队列里躺着十张 `platform_ci_fix`，run 从九月到前一天，点名的每一个 rev
    /// 都已经是绿色 main 的祖先。
    ///
    /// 判据只能向前看：失败那条 rev 自己的 check 永远是红的，所以问的不是它，
    /// 而是「同一个 workflow 在这条分支上最新一次跑，绿没绿、是不是在这次失败
    /// 之后」。按 workflow 问而不按分支上最新的一次 run 问，是因为别的 workflow
    /// 跑绿不能替这条背书——那样一次文档构建成功就会结掉一次真的编译失败。
    ///
    /// 有归属的行不结：那是某个 unit 手上的活，该由它自己关。这里收的是既没人
    /// 认领、前提又已经不在的那些。
    pub(crate) async fn settle_superseded_ci_fixes(
        &self,
        orch: &Arc<dyn OrchestratorControl>,
    ) -> SettledCiFixes {
        let mut settled = SettledCiFixes::default();
        let rows = match orch.get_all_tasks_checked().await {
            Ok(rows) => rows,
            Err(e) => {
                settled.unread = true;
                tracing::warn!(
                    error = %e,
                    "cannot read the task graph; the CI fixes that may be superseded stay open"
                );
                return settled;
            }
        };
        let candidates: Vec<Task> = rows
            .into_iter()
            .filter(
                |row| matches!(&row.task_type, TaskType::Custom(kind) if kind == CI_FIX_TASK_TYPE),
            )
            .filter(|row| matches!(row.status, TaskStatus::Pending | TaskStatus::Scheduled))
            .filter(|row| row.owner_unit.is_none())
            .collect();
        if candidates.is_empty() {
            return settled;
        }
        // 一问一分支一流水线：同一批死单几乎都压在 main 的同一个 workflow 上，
        // 逐张去问就是自己把自己问进限流。
        let mut asked: HashMap<(String, String), Option<CiRunSummary>> = HashMap::new();
        for row in candidates.iter().take(CI_SETTLE_BATCH) {
            let (Some(branch), Some(workflow), Some(run_id)) = (
                row.input.get("head_branch").and_then(|v| v.as_str()),
                row.input.get("workflow_name").and_then(|v| v.as_str()),
                row.input.get("run_id").and_then(|v| v.as_u64()),
            ) else {
                // 改道单（落地被回滚后开的那张）按变更点名、不点名 run，
                // 没有可以比对的绿跑，留给它自己的判据去关。
                continue;
            };
            let key = (branch.to_string(), workflow.to_string());
            if !asked.contains_key(&key) {
                let answer = match self.provider.latest_workflow_ci_run(&key.0, &key.1).await {
                    Ok(answer) => answer,
                    Err(e) => {
                        tracing::warn!(
                            branch = %key.0,
                            workflow = %key.1,
                            error = %e,
                            "cannot read the workflow's newest finished run; the CI fix rows on it stay open"
                        );
                        None
                    }
                };
                asked.insert(key.clone(), answer);
            }
            let Some(newest) = asked.get(&key).and_then(|answer| answer.as_ref()) else {
                continue;
            };
            if !ci_fix_is_superseded(run_id, newest) {
                continue;
            }
            let reason = format!(
                "分支 {branch} 上流水线「{workflow}」最新一次已结束的运行 run {}（rev {}）\
                 判绿，晚于这张单点名的 run {run_id}：它要修的那次失败已经不在了，判据由\
                 别人的那次修复满足",
                newest.run_id,
                newest.head_sha.chars().take(8).collect::<String>(),
            );
            match orch.cancel_task_with_reason(&row.id, reason.clone()).await {
                Ok(_) => {
                    settled.closed += 1;
                    tracing::info!(
                        task = %row.id,
                        green_run = newest.run_id,
                        "settled a CI fix whose failure is already gone"
                    );
                }
                Err(e) => {
                    settled.failed += 1;
                    tracing::warn!(
                        task = %row.id,
                        error = %e,
                        "a superseded CI fix could not be closed and stays in the queue"
                    );
                }
            }
        }
        settled.remaining = candidates.len().saturating_sub(settled.closed);
        settled
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::provider::{
        CiJobLog, CreatePullRequest, PlatformComment, PlatformPullRequest, PullRequestDetail,
    };
    use chrono::Utc;
    use cog_core::contract::outcome::TERMINAL_ENV_FAILURE_PREFIX;
    use cog_core::{SFError, UpstreamFailure};
    use std::sync::Mutex;

    /// The verdict contract is the instruction the judge model receives, so a
    /// role assignment in it is a standing instruction the deployment never
    /// wrote: it asks the model to be a careful judge instead of asking it to
    /// decide the question in front of it. The rule is stated rather than the
    /// old sentence merely being absent, because the next edit should be able
    /// to change the wording without the gate going blind.
    #[test]
    fn the_verdict_contract_states_the_question_not_a_role() {
        for sentence in INTENT_ASSESS_CONTRACT.split_inclusive(['.', '!', '?', '\n']) {
            let lowered = sentence.trim_start().to_lowercase();
            assert!(
                !lowered.starts_with("you are "),
                "the verdict contract assigns the model a role: {sentence:?}"
            );
        }
        assert!(
            INTENT_ASSESS_CONTRACT.contains("Decide carefully whether this intent is actionable"),
            "the contract no longer opens with the question the verdict answers"
        );
    }

    /// The state directory is per process and nothing removes it, so the next
    /// run has to. It may only remove what is certainly not in use: a directory
    /// from a run that ended yesterday, and never a name belonging to another
    /// store in the same temp directory.
    #[test]
    fn only_a_day_old_state_dir_is_cleared() {
        let base = tempfile::tempdir().unwrap();
        let old = base.path().join("cogneva-test-state-100");
        let live = base.path().join("cogneva-test-state-200");
        let other = base.path().join("assess-verdicts-test-100-0.json");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&live).unwrap();
        std::fs::write(&other, b"{}").unwrap();
        let yesterday = std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 86_400);
        std::fs::File::open(&old)
            .unwrap()
            .set_modified(yesterday)
            .unwrap();

        clear_stale_state_dirs(base.path());

        assert!(!old.exists(), "a day-old state dir has to go");
        assert!(live.exists(), "this run's own state dir has to stay");
        assert!(
            other.exists(),
            "another store's files are not ours to clear"
        );
    }

    /// The decision reads the cause the transport observed, not how the
    /// provider spelled it. A quota refusal is terminal because of its 402,
    /// whatever the body says; the same words on an untyped error conclude
    /// nothing.
    #[test]
    fn terminal_follows_the_type_not_the_provider_wording() {
        let refused = |cause| {
            CogGitHubError::Upstream(SFError::upstream_refused(cause, "prose the provider chose"))
        };

        assert!(refused(UpstreamFailure::QuotaExhausted).is_terminal_upstream_failure());
        assert!(refused(UpstreamFailure::Auth).is_terminal_upstream_failure());

        // Rate limits and server/transport faults are transient signals: they
        // must keep the normal next-tick retry.
        assert!(!refused(UpstreamFailure::RateLimited).is_terminal_upstream_failure());
        assert!(!refused(UpstreamFailure::ServerError).is_terminal_upstream_failure());
        assert!(!refused(UpstreamFailure::Transport).is_terminal_upstream_failure());
        assert!(!refused(UpstreamFailure::BadRequest).is_terminal_upstream_failure());

        // No status was observed, so nothing about determinism is known —
        // even when the body says "quota".
        assert!(
            !CogGitHubError::Upstream(SFError::LLM("weekly usage limit reached".into()))
                .is_terminal_upstream_failure()
        );
    }

    fn intent_task(status: TaskStatus, error: Option<&str>) -> Task {
        let mut task = Task::new(
            String::from("github-issue-7"),
            TaskType::Custom("platform_issue_fix".into()),
            serde_json::json!({}),
        );
        task.status = status;
        task.error = error.map(str::to_string);
        task
    }

    /// A submission is only correct when no row carries the id. Everything
    /// else has to be read off the row, because the idempotent insert drops a
    /// held id and reports the caller's own input back as success.
    #[test]
    fn intent_action_reads_the_row_the_stable_id_names() {
        assert_eq!(intent_task_action(None), IntentTaskAction::Submit);

        for status in [
            TaskStatus::Pending,
            TaskStatus::Scheduled,
            TaskStatus::Running,
        ] {
            assert_eq!(
                intent_task_action(Some(&intent_task(status, None))),
                IntentTaskAction::InHand,
                "{status:?} is a live attempt"
            );
        }
        assert_eq!(
            intent_task_action(Some(&intent_task(TaskStatus::Completed, None))),
            IntentTaskAction::Done
        );
        assert_eq!(
            intent_task_action(Some(&intent_task(TaskStatus::Cancelled, None))),
            IntentTaskAction::InHand,
            "a cancelled attempt is not a verdict on the intent"
        );
    }

    /// The split inside `Failed` is the whole point: an attempt that declared
    /// a deterministic cause reproduces it, an attempt that did not is worth
    /// one more run in whatever environment is current.
    #[test]
    fn failed_attempts_are_split_by_whether_they_declared_a_cause() {
        let declared = intent_task(
            TaskStatus::Failed,
            Some(&format!(
                "Agent execution error: {TERMINAL_ENV_FAILURE_PREFIX}: cargo not on PATH"
            )),
        );
        assert!(matches!(
            intent_task_action(Some(&declared)),
            IntentTaskAction::Blocked(_)
        ));

        let transient = intent_task(
            TaskStatus::Failed,
            Some("Agent execution error: LLM stream error: connection reset"),
        );
        assert_eq!(
            intent_task_action(Some(&transient)),
            IntentTaskAction::Redrive
        );

        // A row that records no reason at all tells us nothing deterministic,
        // so the attempt gets refilled rather than written off.
        assert_eq!(
            intent_task_action(Some(&intent_task(TaskStatus::Failed, None))),
            IntentTaskAction::Redrive
        );
    }

    /// The one text the decision may read is our own in-band wire marker: a
    /// producer upstream of us declared the run a deterministic
    /// environment/protocol failure. The upstream's prose is never read.
    #[test]
    fn only_our_own_wire_marker_is_read_from_text() {
        let wired = CogGitHubError::Provider(format!(
            "provider error: Decomposition failed: \
             {TERMINAL_ENV_FAILURE_PREFIX}: generator produced no artifacts"
        ));
        assert!(is_terminal_failure(&wired));

        // Real provider quota payload observed in production: alarming prose,
        // but no type and no marker of ours, so no backoff window is opened
        // from it.
        let prose = CogGitHubError::Provider(
            r#"Agent execution error: LLM stream error: API error: {"error":{"message":"You've reached your weekly (7-day) usage limit.","type":"access_terminated_error"}}"#
                .into(),
        );
        assert!(!is_terminal_failure(&prose));

        assert!(!is_terminal_failure(&CogGitHubError::Provider(
            "rate_limit_exceeded: retry later".into()
        )));
        assert!(!is_terminal_failure(&CogGitHubError::Provider(
            "connection reset by peer".into()
        )));
        assert!(!is_terminal_failure(&CogGitHubError::Provider(
            "task timed out after 120s".into()
        )));
        assert!(!is_terminal_failure(&CogGitHubError::Provider(
            String::new()
        )));
    }

    /// The wire marker says the environment refused us; it does not say the
    /// refusal will still hold next tick. Only the type behind the marker
    /// decides that, so a marker wrapping a retryable refusal must come back
    /// refillable — the intake would otherwise refuse to re-buy exactly the
    /// runs the retry loop inside the pipeline is willing to re-buy.
    #[test]
    fn a_wire_marker_carrying_a_retryable_refusal_is_not_terminal() {
        let marker = |cause| {
            CogGitHubError::Provider(format!(
                "Agent execution error: {TERMINAL_ENV_FAILURE_PREFIX}: \
                 environment_error: LLM upstream refused ({cause}): HTTP status"
            ))
        };

        // The pool latches: every upstream is refused for now, and the window
        // resets on its own. Next tick is a different environment.
        for cause in ["server_error", "rate_limited", "transport"] {
            assert!(
                !is_terminal_failure(&marker(cause)),
                "{cause} is retryable and must stay refillable"
            );
        }

        // Refusals the transport typed as terminal keep the backoff: a bad key
        // and an exhausted window do not heal on their own.
        for cause in ["auth_rejected", "quota_exhausted", "bad_request"] {
            assert!(
                is_terminal_failure(&marker(cause)),
                "{cause} declares itself deterministic"
            );
        }
    }

    /// A backoff window is a fact about the intent, not about this process, so
    /// it has to outlive the process. This one restarts on every rollout, and
    /// a window that forgets means every intent that was backing off is probed
    /// again immediately — a rate set by the deployment cadence rather than by
    /// anything the intents did.
    #[tokio::test]
    async fn open_backoff_windows_survive_a_restart() {
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("COGNEVA_DATA_DIR", data_dir.path());

        let quota = CogGitHubError::Upstream(SFError::upstream_refused(
            UpstreamFailure::QuotaExhausted,
            "weekly limit",
        ));
        let build = || {
            GitHubDiscoveryLoop::new(
                Arc::new(MockProvider {
                    issues: vec![],
                    comments: Mutex::new(vec![]),
                    ci_logs: vec![],
                    ci_runs: Mutex::new(vec![]),
                    ci_green_runs: Mutex::new(Vec::new()),
                    prs: vec![],
                    pr_details: HashMap::new(),
                }),
                IssueTriage::rules_only(),
                config(),
                Some(Arc::new(MockOrchestrator::new())),
                None,
            )
        };

        let mut first = build();
        first.note_processing_failure("issue:7", "issue", 7, &quota);
        first.note_redrive("issue:7");
        assert!(first.in_terminal_backoff("issue:7"));
        assert!(first.in_redrive_backoff("issue:7"));
        first.persist_guards().await;

        let mut second = build();
        second.load_guards_once().await;
        assert!(
            second.in_terminal_backoff("issue:7"),
            "an open terminal window must still be open after a restart"
        );
        assert!(
            second.in_redrive_backoff("issue:7"),
            "an open re-drive window must still be open after a restart"
        );
        // The streak is what makes the next window longer; losing it would
        // restart the schedule at the base delay on every rollout.
        assert_eq!(second.terminal_backoff["issue:7"].consecutive, 1);

        std::env::remove_var("COGNEVA_DATA_DIR");
    }

    /// The other direction, so the first test cannot pass by restoring every
    /// entry it is handed: a window whose end has passed is not resurrected by
    /// loading it. Without this, a stale file would park an intent that the
    /// backoff itself had already released.
    #[tokio::test]
    async fn an_expired_backoff_window_is_not_resurrected() {
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("COGNEVA_DATA_DIR", data_dir.path());
        let stale = serde_json::json!({
            "terminal_backoff": {"issue:9": {"consecutive": 4, "skip_until_unix": 1}},
            "redrive_backoff": {"issue:9": {"consecutive": 4, "skip_until_unix": 1}},
        });
        tokio::fs::write(discovery_guard_state_path(), stale.to_string())
            .await
            .unwrap();

        let mut loop_ = GitHubDiscoveryLoop::new(
            Arc::new(MockProvider {
                issues: vec![],
                comments: Mutex::new(vec![]),
                ci_logs: vec![],
                ci_runs: Mutex::new(vec![]),
                ci_green_runs: Mutex::new(Vec::new()),
                prs: vec![],
                pr_details: HashMap::new(),
            }),
            IssueTriage::rules_only(),
            config(),
            Some(Arc::new(MockOrchestrator::new())),
            None,
        );
        loop_.load_guards_once().await;
        assert!(!loop_.in_terminal_backoff("issue:9"));
        assert!(!loop_.in_redrive_backoff("issue:9"));

        std::env::remove_var("COGNEVA_DATA_DIR");
    }

    /// 读不到那一行时不再交一次：同一个 id 的重交在编排器那一侧分不出「同一条
    /// 意图再跑一次」与「一条已经在跑的意图被再交一次」，而这一问正是分辨它的地方。
    #[tokio::test]
    async fn an_attempt_that_cannot_be_read_is_not_filed_again_under_the_same_id() {
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("COGNEVA_DATA_DIR", data_dir.path());
        let orchestrator = Arc::new(MockOrchestrator::new());
        let mut loop_ = GitHubDiscoveryLoop::new(
            Arc::new(MockProvider {
                issues: vec![],
                comments: Mutex::new(vec![]),
                ci_logs: vec![],
                ci_runs: Mutex::new(vec![]),
                ci_green_runs: Mutex::new(Vec::new()),
                prs: vec![],
                pr_details: HashMap::new(),
            }),
            IssueTriage::rules_only(),
            config(),
            Some(orchestrator.clone()),
            None,
        );
        let id = loop_.intent_task_id(IntentKind::Issue, 77);
        orchestrator.with_unreadable_id(&id);

        assert_eq!(
            loop_.intent_decision(IntentKind::Issue, 77).await,
            IntentTaskAction::Unreadable,
            "那一问答不上来，不能答成「没有这一行」"
        );
        assert!(
            !loop_
                .apply_fix_decision("issue:77", IntentKind::Issue, 77)
                .await,
            "读不到不是没交过：这一轮不交、也不记成答完了"
        );
        assert!(
            orchestrator.goals.lock().unwrap().is_empty(),
            "同一个 id 不能照着「没有」再交一次"
        );
        std::env::remove_var("COGNEVA_DATA_DIR");
    }

    /// A finished attempt is a verdict about the intent, and the verdict has
    /// to outlive the row it was read from: the archive pass drops terminal
    /// rows on a retention that exists to bound how long a row stays readable,
    /// and reusing it as the lifetime of "this issue is fixed" turns an
    /// answered intent back into an unattempted one the moment the row goes.
    #[tokio::test]
    async fn an_answered_intent_outlives_the_row_that_carried_it() {
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("COGNEVA_DATA_DIR", data_dir.path());
        let orchestrator = Arc::new(MockOrchestrator::new());
        let build = || {
            GitHubDiscoveryLoop::new(
                Arc::new(MockProvider {
                    issues: vec![],
                    comments: Mutex::new(vec![]),
                    ci_logs: vec![],
                    ci_runs: Mutex::new(vec![]),
                    ci_green_runs: Mutex::new(Vec::new()),
                    prs: vec![],
                    pr_details: HashMap::new(),
                }),
                IssueTriage::rules_only(),
                config(),
                Some(orchestrator.clone()),
                None,
            )
        };
        let mut loop_ = build();

        // No row carries the id: nothing has been attempted, so submitting is
        // the only way to start.
        assert!(
            loop_
                .apply_fix_decision("issue:7", IntentKind::Issue, 7)
                .await
        );

        // The attempt finishes, and a round reads that off the row.
        // The id is the one the loop derives: `<platform_kind>-<kind>-<number>`,
        // and the mock provider keeps the trait's default platform kind.
        orchestrator
            .intent_rows
            .lock()
            .unwrap()
            .insert("platform-issue-7".into(), TaskStatus::Completed);
        assert!(
            !loop_
                .apply_fix_decision("issue:7", IntentKind::Issue, 7)
                .await,
            "a completed attempt answers the intent"
        );

        // The archive pass drops the row. The answer was not the row's to hold.
        orchestrator.without_intent_row("platform-issue-7");
        assert!(
            !loop_
                .apply_fix_decision("issue:7", IntentKind::Issue, 7)
                .await,
            "the answer must survive the row's retention elapsing"
        );

        // A restart is not a different system: the grace is carried in the
        // guard file, like the backoff windows it sits beside.
        loop_.persist_guards().await;
        let mut restarted = build();
        restarted.load_guards_once().await;
        assert!(
            !restarted
                .apply_fix_decision("issue:7", IntentKind::Issue, 7)
                .await,
            "an answered intent is still answered after a rollout"
        );

        // Once the declared span is up, the intent is open again — and the
        // entry is dropped rather than kept forever.
        loop_
            .answered
            .insert("issue:7".into(), now_unix() - ANSWERED_GRACE_SECS - 1);
        assert!(
            loop_
                .apply_fix_decision("issue:7", IntentKind::Issue, 7)
                .await
        );
        assert!(
            !loop_.answered.contains_key("issue:7"),
            "an expired answer is discarded, so the ledger cannot grow forever"
        );

        std::env::remove_var("COGNEVA_DATA_DIR");
    }

    /// Both directions of the load, on one file: an answer still inside its
    /// span survives the restart that reads it, and one whose span has passed
    /// is not resurrected. A stale file must not keep an intent closed that
    /// its own span had already released.
    #[tokio::test]
    async fn an_expired_answer_is_not_resurrected() {
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("COGNEVA_DATA_DIR", data_dir.path());
        // One entry inside its span and one past it: the load has to keep the
        // first and drop the second, so a reader cannot pass this by treating
        // every loaded answer the same way.
        let on_disk = serde_json::json!({
            "answered": {
                "issue:7": (now_unix() - ANSWERED_GRACE_SECS - 1),
                "issue:8": (now_unix() - 60),
            },
        });
        tokio::fs::write(discovery_guard_state_path(), on_disk.to_string())
            .await
            .unwrap();

        let mut loop_ = GitHubDiscoveryLoop::new(
            Arc::new(MockProvider {
                issues: vec![],
                comments: Mutex::new(vec![]),
                ci_logs: vec![],
                ci_runs: Mutex::new(vec![]),
                ci_green_runs: Mutex::new(Vec::new()),
                prs: vec![],
                pr_details: HashMap::new(),
            }),
            IssueTriage::rules_only(),
            config(),
            Some(Arc::new(MockOrchestrator::new())),
            None,
        );
        loop_.load_guards_once().await;
        assert!(
            loop_
                .apply_fix_decision("issue:7", IntentKind::Issue, 7)
                .await,
            "an answer whose span has passed does not hold the intent closed"
        );
        assert!(
            !loop_
                .apply_fix_decision("issue:8", IntentKind::Issue, 8)
                .await,
            "an answer still inside its span survives the restart that loaded it"
        );

        std::env::remove_var("COGNEVA_DATA_DIR");
    }

    /// 任务失败的类型从记录原样回到错误对象上，判定因此按类型走。没有类型的
    /// 失败仍然是散文，不允许被读成终止性。
    #[tokio::test]
    async fn assess_failure_keeps_the_type_it_was_recorded_with() {
        let provider: Arc<dyn CodePlatformProvider> = Arc::new(MockProvider {
            issues: vec![],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(Vec::new()),
            prs: vec![],
            pr_details: HashMap::new(),
        });
        let typed = Arc::new(
            MockOrchestrator::new().with_failed_assess_cause(UpstreamFailure::QuotaExhausted),
        );
        let loop_ = GitHubDiscoveryLoop::new(
            provider.clone(),
            IssueTriage::rules_only(),
            config(),
            Some(typed.clone()),
            None,
        );
        let title = "the issue list is slow".to_string();
        let body = "curl /health takes 500ms".to_string();
        let labels: Vec<String> = vec![];
        let intent = IntentContext {
            kind: IntentKind::Issue,
            number: 42,
            title: &title,
            body: &body,
            labels: &labels,
            author: "alice",
        };
        let control: Arc<dyn OrchestratorControl> = typed;
        let err = loop_
            .run_assess_task(&control, &intent, "thread", &[])
            .await
            .expect_err("a failed assess task yields no verdict");
        assert!(is_terminal_failure(&err), "{err}");
        match err {
            CogGitHubError::Upstream(SFError::Upstream { cause, reason, .. }) => {
                assert_eq!(cause, UpstreamFailure::QuotaExhausted);
                assert_eq!(reason, "mock assess failure");
            }
            other => panic!("failure lost its type on the way to the decision: {other}"),
        }

        // 同一路径上没有类型的失败：散文照旧，不参与终止性判定。
        let prose = Arc::new(MockOrchestrator::new().with_failed_assess());
        let loop_ = GitHubDiscoveryLoop::new(
            provider,
            IssueTriage::rules_only(),
            config(),
            Some(prose.clone()),
            None,
        );
        let control: Arc<dyn OrchestratorControl> = prose;
        let err = loop_
            .run_assess_task(&control, &intent, "thread", &[])
            .await
            .expect_err("a failed assess task yields no verdict");
        assert!(!is_terminal_failure(&err), "{err}");
        assert!(matches!(err, CogGitHubError::Provider(_)), "{err}");
    }

    /// 那一行读不到时当场作答，不等到超时：等下去最后的判词是「判定没回来」，
    /// 而真相是没人读得到它回来没有——两句话的错处不同，查到的东西也不同。
    #[tokio::test]
    async fn an_assess_task_that_cannot_be_read_answers_now_instead_of_timing_out() {
        let provider: Arc<dyn CodePlatformProvider> = Arc::new(MockProvider {
            issues: vec![],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(Vec::new()),
            prs: vec![],
            pr_details: HashMap::new(),
        });
        let orchestrator = Arc::new(MockOrchestrator::new().with_unreadable_graph());
        let loop_ = GitHubDiscoveryLoop::new(
            provider,
            IssueTriage::rules_only(),
            config(),
            Some(orchestrator.clone()),
            None,
        );
        let title = "the issue list is slow".to_string();
        let body = "curl /health takes 500ms".to_string();
        let labels: Vec<String> = vec![];
        let intent = IntentContext {
            kind: IntentKind::Issue,
            number: 43,
            title: &title,
            body: &body,
            labels: &labels,
            author: "alice",
        };
        let control: Arc<dyn OrchestratorControl> = orchestrator;
        let started = Instant::now();
        let err = loop_
            .run_assess_task(&control, &intent, "thread", &[])
            .await
            .expect_err("读不到那一行时没有判词");
        assert!(
            started.elapsed() < Duration::from_secs(ASSESS_WAIT_TIMEOUT_SECS),
            "这一问读不到就该当场退，别把一整个等待窗口睡完"
        );
        let text = err.to_string();
        assert!(
            text.contains("could not be read"),
            "判词要说的是「读不到」，不是「超时」：{text}"
        );
    }

    #[test]
    fn terminal_backoff_grows_exponentially_and_caps() {
        let d = |n: u32| terminal_backoff_delay(n, 300).as_secs();
        assert_eq!(d(1), 300);
        assert_eq!(d(2), 600);
        assert_eq!(d(3), 1200);
        assert_eq!(d(10), TERMINAL_BACKOFF_CAP_SECS);
        assert_eq!(d(u32::MAX), TERMINAL_BACKOFF_CAP_SECS);
        // 声明多短的周期，退避就从多短起步：节拍由部署声明，不由这里另立一个数。
        assert_eq!(terminal_backoff_delay(1, 5).as_secs(), 5);
        assert_eq!(terminal_backoff_delay(2, 5).as_secs(), 10);
    }

    #[test]
    fn terminal_failure_opens_window_transient_does_not() {
        let provider: Arc<dyn CodePlatformProvider> = Arc::new(MockProvider {
            issues: vec![],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(Vec::new()),
            prs: vec![],
            pr_details: HashMap::new(),
        });
        let mut loop_ =
            GitHubDiscoveryLoop::new(provider, IssueTriage::rules_only(), config(), None, None);

        // Terminal failure opens the backoff window for that intent only.
        loop_.note_processing_failure(
            "pr:54",
            "pull request",
            54,
            &CogGitHubError::Upstream(SFError::upstream_refused(
                UpstreamFailure::QuotaExhausted,
                "weekly usage limit reached",
            )),
        );
        assert!(loop_.in_terminal_backoff("pr:54"));
        assert!(!loop_.in_terminal_backoff("pr:55"));
        assert_eq!(loop_.terminal_backoff["pr:54"].consecutive, 1);

        // A second terminal failure grows the streak (window doubled).
        loop_.note_processing_failure(
            "pr:54",
            "pull request",
            54,
            &CogGitHubError::Upstream(SFError::upstream_refused(
                UpstreamFailure::Auth,
                "invalid api key",
            )),
        );
        assert_eq!(loop_.terminal_backoff["pr:54"].consecutive, 2);

        // Success clears the window — recovery needs no manual reset.
        loop_.terminal_backoff.remove("pr:54");
        assert!(!loop_.in_terminal_backoff("pr:54"));

        // Transient failures keep the historical retry-every-round behavior.
        loop_.note_processing_failure(
            "issue:7",
            "issue",
            7,
            &CogGitHubError::Provider("connection reset by peer".into()),
        );
        assert!(!loop_.in_terminal_backoff("issue:7"));
    }

    struct MockProvider {
        issues: Vec<PlatformIssue>,
        comments: Mutex<Vec<(u64, String)>>,
        ci_logs: Vec<CiJobLog>,
        ci_runs: Mutex<Vec<CiFailureEvent>>,
        /// (branch, workflow) → that workflow's newest run, as the settlement
        /// pass reads it. Successes never appear in `ci_runs`, which only
        /// carries failures, so they need their own cell.
        ci_green_runs: Mutex<Vec<(String, String, CiRunSummary)>>,
        prs: Vec<PlatformPullRequest>,
        pr_details: HashMap<u64, PullRequestDetail>,
    }

    #[async_trait::async_trait]
    impl CodePlatformProvider for MockProvider {
        async fn list_open_issues(&self) -> Result<Vec<PlatformIssue>> {
            Ok(self.issues.clone())
        }
        async fn list_open_pull_requests(&self) -> Result<Vec<PlatformPullRequest>> {
            Ok(self.prs.clone())
        }
        async fn create_pull_request(
            &self,
            _req: CreatePullRequest,
        ) -> Result<PlatformPullRequest> {
            unimplemented!()
        }
        async fn comment_on_issue(&self, issue_number: u64, body: String) -> Result<()> {
            self.comments.lock().unwrap().push((issue_number, body));
            Ok(())
        }
        async fn list_issue_comments(&self, issue_number: u64) -> Result<Vec<PlatformComment>> {
            Ok(self
                .comments
                .lock()
                .unwrap()
                .iter()
                .filter(|(n, _)| *n == issue_number)
                .map(|(_, body)| PlatformComment {
                    author: "cogneva-bot".into(),
                    body: body.clone(),
                    created_at: Utc::now(),
                })
                .collect())
        }
        async fn merge_pull_request(&self, _pr: u64, _sha: String) -> Result<()> {
            unimplemented!()
        }
        async fn get_pull_request(&self, pr: u64) -> Result<PullRequestDetail> {
            self.pr_details
                .get(&pr)
                .cloned()
                .ok_or_else(|| crate::error::CogGitHubError::Provider(format!("pr {pr} not found")))
        }
        async fn fetch_ci_failure_logs(&self, _run_id: u64) -> Result<Vec<CiJobLog>> {
            Ok(self.ci_logs.clone())
        }
        async fn list_recent_ci_failures(&self, _max: usize) -> Result<Vec<CiFailureEvent>> {
            Ok(self.ci_runs.lock().unwrap().clone())
        }
        async fn latest_workflow_ci_run(
            &self,
            branch: &str,
            workflow: &str,
        ) -> Result<Option<CiRunSummary>> {
            Ok(self
                .ci_green_runs
                .lock()
                .unwrap()
                .iter()
                .rev()
                .find(|(b, w, _)| b == branch && w == workflow)
                .map(|(_, _, run)| run.clone()))
        }
        /// 分支上最新的一次运行，不分工作流——正是「分支动过了没有」那个
        /// 问题读的那一格。按最后压进去的那条算最新。
        async fn latest_branch_ci_run(&self, branch: &str) -> Result<Option<CiRunSummary>> {
            Ok(self
                .ci_green_runs
                .lock()
                .unwrap()
                .iter()
                .rev()
                .find(|(b, _, _)| b == branch)
                .map(|(_, _, run)| run.clone()))
        }
    }

    pub(crate) struct MockOrchestrator {
        goals: Mutex<Vec<String>>,
        task_types: Mutex<Vec<String>>,
        /// 每条提交过的行的类型与它自带的判据，按提交顺序。
        criteria: Mutex<Vec<(String, Vec<String>)>>,
        /// 图里已有的行，供回填那趟读与改。
        rows: Mutex<Vec<Task>>,
        /// 按原因结掉的行，连同那句话——结案的理由只有行上有。
        cancelled: Mutex<Vec<(String, String)>>,
        /// Verdict returned for one assess work item. `None` reports
        /// the task as Failed so the fallback path can be exercised without
        /// waiting out the real poll timeout.
        assess_verdict: Mutex<Option<serde_json::Value>>,
        /// 失败的任务记录上带的类型，模拟执行器把 `SFError` 的类型随记录落库。
        assess_failure_cause: Mutex<Option<UpstreamFailure>>,
        /// Result returned for a `pr_cross_validate` task. `None` reports the
        /// task as Failed; the default is a passing verdict JSON.
        cv_verdict: Mutex<Option<serde_json::Value>>,
        /// Rows the mock graph carries by id, so a test can put an intent's
        /// attempt into a terminal state and then take it away again — what
        /// the archive pass does between two rounds.
        intent_rows: Mutex<HashMap<String, TaskStatus>>,
        /// 提交一律失败，模拟编排器这一侧根本不收——上游全 503 那天就是这样，
        /// 每个派发点在日志里各写一行、读数面上什么也看不见。
        refuse_submissions: std::sync::atomic::AtomicBool,
        /// 带报错的那条读一律失败，模拟一个读不动任务图的编排器：折叠的那条
        /// 这时答「图是空的」，而真相是没人读到过它。
        unreadable_graph: std::sync::atomic::AtomicBool,
        /// 整份行表照常读得出，只有这些 id 的那一问答不上来。
        unreadable_ids: Mutex<std::collections::HashSet<String>>,
    }

    impl MockOrchestrator {
        pub(crate) fn new() -> Self {
            Self {
                goals: Mutex::new(vec![]),
                task_types: Mutex::new(vec![]),
                criteria: Mutex::new(vec![]),
                rows: Mutex::new(vec![]),
                cancelled: Mutex::new(vec![]),
                assess_verdict: Mutex::new(Some(serde_json::json!({
                    "decision": "fix",
                    "question": "",
                    "priority": 2,
                    "reason": "mock assessor: actionable",
                }))),
                cv_verdict: Mutex::new(Some(serde_json::json!({
                    "verdict": "pass",
                    "summary": "mock sandbox: diff applies, workspace tests pass",
                    "tests": "cargo test: 512 passed",
                    "eval": "not applicable",
                }))),
                assess_failure_cause: Mutex::new(None),
                intent_rows: Mutex::new(HashMap::new()),
                refuse_submissions: std::sync::atomic::AtomicBool::new(false),
                unreadable_graph: std::sync::atomic::AtomicBool::new(false),
                unreadable_ids: Mutex::new(std::collections::HashSet::new()),
            }
        }

        /// 让这个假的编排器像不通事的编排器那样拒收每一次提交。
        pub(crate) fn refusing_submissions(self) -> Self {
            self.refuse_submissions
                .store(true, std::sync::atomic::Ordering::Relaxed);
            self
        }

        /// 让带报错的那条读失败：任务图此刻读不动。
        pub(crate) fn with_unreadable_graph(self) -> Self {
            self.unreadable_graph
                .store(true, std::sync::atomic::Ordering::Relaxed);
            self
        }

        /// 让这一个 id 的那一问答不上来，其余行照常读得出。
        pub(crate) fn with_unreadable_id(&self, id: &str) {
            self.unreadable_ids.lock().unwrap().insert(id.to_string());
        }

        /// What the archive pass does to a terminal row once its retention
        /// elapses — the row stops answering for the intent.
        fn without_intent_row(&self, id: &str) {
            self.intent_rows.lock().unwrap().remove(id);
        }

        fn with_verdict(self, verdict: serde_json::Value) -> Self {
            *self.assess_verdict.lock().unwrap() = Some(verdict);
            self
        }

        fn with_failed_assess(self) -> Self {
            *self.assess_verdict.lock().unwrap() = None;
            self
        }

        fn with_failed_assess_cause(self, cause: UpstreamFailure) -> Self {
            *self.assess_verdict.lock().unwrap() = None;
            *self.assess_failure_cause.lock().unwrap() = Some(cause);
            self
        }

        /// 图里先摆好这些行，模拟这次改动之前就已经交出去的那些。
        pub(crate) fn holding(rows: Vec<Task>) -> Self {
            let mock = Self::new();
            *mock.rows.lock().unwrap() = rows;
            mock
        }

        /// 提交过的每一行，连同它自带的判据——另一条提交路径要问的是同一个
        /// 问题：这一行交出去时有没有说清怎样算做完。
        pub(crate) fn filed_criteria(&self) -> Vec<(String, Vec<String>)> {
            self.criteria.lock().unwrap().clone()
        }

        /// 按原因结掉的行，按结案顺序。
        pub(crate) fn cancelled(&self) -> Vec<(String, String)> {
            self.cancelled.lock().unwrap().clone()
        }

        fn with_cv_verdict(self, verdict: serde_json::Value) -> Self {
            *self.cv_verdict.lock().unwrap() = Some(verdict);
            self
        }
    }

    #[async_trait::async_trait]
    impl OrchestratorControl for MockOrchestrator {
        async fn submit_goal(&self, _goal: &str, _tasks: Vec<Task>) -> cog_core::SFResult<()> {
            Ok(())
        }
        async fn submit_goal_auto(
            &self,
            goal: &str,
            tasks: Vec<Task>,
        ) -> cog_core::SFResult<Vec<String>> {
            if self
                .refuse_submissions
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                return Err(cog_core::SFError::LLM(
                    cog_core::contract::llm::FACE_WITHOUT_A_MEMBER.to_string(),
                ));
            }
            self.goals.lock().unwrap().push(goal.to_string());
            let mut ids = Vec::with_capacity(tasks.len());
            for task in tasks {
                let type_name = match &task.task_type {
                    TaskType::Custom(name) => name.clone(),
                    other => format!("{other:?}"),
                };
                self.task_types.lock().unwrap().push(type_name.clone());
                self.criteria
                    .lock()
                    .unwrap()
                    .push((type_name, task.how_it_ends()));
                ids.push(task.id);
            }
            Ok(ids)
        }
        async fn assign_task(&self, _t: &str, _a: &str) -> cog_core::SFResult<()> {
            unimplemented!()
        }
        async fn add_task(&self, _t: Task) -> cog_core::SFResult<()> {
            unimplemented!()
        }
        async fn crew_can_retry(&self, _ids: &[String]) -> bool {
            false
        }
        async fn crew_retry_all(&self, _ids: &[String]) -> usize {
            0
        }
        async fn get_ready_tasks(&self) -> Vec<Task> {
            vec![]
        }
        async fn get_all_tasks(&self) -> Vec<Task> {
            self.rows.lock().unwrap().clone()
        }
        async fn get_task_checked(&self, id: &str) -> cog_core::SFResult<Option<Task>> {
            if self
                .unreadable_graph
                .load(std::sync::atomic::Ordering::Relaxed)
                || self.unreadable_ids.lock().unwrap().contains(id)
            {
                return Err(cog_core::SFError::Database(format!(
                    "mock graph cannot answer for {id}"
                )));
            }
            Ok(self.get_task(id).await)
        }
        async fn get_all_tasks_checked(&self) -> cog_core::SFResult<Vec<Task>> {
            if self
                .unreadable_graph
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                return Err(cog_core::SFError::Database(
                    "mock graph is unreadable".to_string(),
                ));
            }
            Ok(self.rows.lock().unwrap().clone())
        }
        async fn replace_task(&self, task: Task) -> cog_core::SFResult<()> {
            let mut rows = self.rows.lock().unwrap();
            match rows.iter_mut().find(|row| row.id == task.id) {
                Some(row) => {
                    *row = task;
                    Ok(())
                }
                None => Err(cog_core::SFError::DagExecutor(format!(
                    "no row {} to replace",
                    task.id
                ))),
            }
        }
        async fn push_to_dlq(&self, _t: &str, _e: String) -> cog_core::SFResult<bool> {
            unimplemented!()
        }
        async fn retry_task(&self, _t: &str) -> cog_core::SFResult<()> {
            unimplemented!()
        }
        async fn dlq_len(&self) -> cog_core::SFResult<usize> {
            unimplemented!()
        }
        async fn start_task(&self, _t: &str) -> cog_core::SFResult<()> {
            unimplemented!()
        }
        async fn complete_task(
            &self,
            _t: &str,
            _r: serde_json::Value,
        ) -> cog_core::SFResult<Vec<String>> {
            unimplemented!()
        }
        async fn fail_task(
            &self,
            _t: &str,
            _e: String,
            _c: Option<cog_core::UpstreamFailure>,
        ) -> cog_core::SFResult<(bool, Vec<String>, bool)> {
            unimplemented!()
        }
        async fn fail_task_after(
            &self,
            _t: &str,
            _e: String,
            _c: Option<cog_core::UpstreamFailure>,
            _w: Option<u64>,
        ) -> cog_core::SFResult<(bool, Vec<String>, bool)> {
            unimplemented!()
        }
        async fn cancel_task(&self, _t: &str) -> cog_core::SFResult<Vec<String>> {
            unimplemented!()
        }
        async fn cancel_task_with_reason(
            &self,
            task_id: &str,
            reason: String,
        ) -> cog_core::SFResult<Vec<String>> {
            self.cancelled
                .lock()
                .unwrap()
                .push((task_id.to_string(), reason));
            Ok(vec![])
        }
        async fn get_task(&self, id: &str) -> Option<Task> {
            // A row the test put in the graph is the row, before any of the
            // synthesized answers below: a back-fill that read a fixture back
            // as a fabricated row would be tested against the fixture's
            // absence rather than its content.
            if let Some(row) = self.rows.lock().unwrap().iter().find(|row| row.id == id) {
                return Some(row.clone());
            }
            // Polled tasks are reported finished immediately so tests never wait
            // out the real poll timeout.
            if id.contains("pr-cross-validate") {
                let verdict = self.cv_verdict.lock().unwrap().clone();
                let mut task = Task::new(
                    id,
                    TaskType::Custom(crate::cross_validation::CROSS_VALIDATE_TASK_KIND.into()),
                    serde_json::json!({}),
                );
                match verdict {
                    Some(result) => {
                        task.status = TaskStatus::Completed;
                        task.result = Some(result);
                    }
                    None => {
                        task.status = TaskStatus::Failed;
                        task.error = Some("mock cross-validation failure".into());
                    }
                }
                return Some(task);
            }
            if let Some(status) = self.intent_rows.lock().unwrap().get(id).copied() {
                let mut task = Task::new(
                    id,
                    TaskType::Custom("platform_issue_fix".into()),
                    serde_json::json!({}),
                );
                task.status = status;
                return Some(task);
            }
            if !id.contains("intent-assess") {
                return None;
            }
            let verdict = self.assess_verdict.lock().unwrap().clone();
            let mut task = Task::new(
                id,
                TaskType::Custom(PLATFORM_AGENT_TASK.into()),
                serde_json::json!({}),
            );
            match verdict {
                Some(result) => {
                    task.status = TaskStatus::Completed;
                    task.result = Some(result);
                }
                None => {
                    task.status = TaskStatus::Failed;
                    task.error = Some("mock assess failure".into());
                    task.error_cause = *self.assess_failure_cause.lock().unwrap();
                }
            }
            Some(task)
        }
        async fn schedule_task(&self, _t: &str) -> cog_core::SFResult<()> {
            unimplemented!()
        }
        async fn check_timeouts(&self) -> Vec<(String, bool, Vec<String>, bool)> {
            vec![]
        }
        async fn get_dependents(&self, _t: &str) -> Option<Vec<Task>> {
            None
        }
        async fn get_dependencies(&self, _t: &str) -> Option<Vec<Task>> {
            None
        }
        async fn get_graph(&self) -> (Vec<Task>, Vec<(String, String)>) {
            (vec![], vec![])
        }
        async fn delete_task(&self, _t: &str) -> cog_core::SFResult<()> {
            unimplemented!()
        }
        async fn all_completed(&self) -> bool {
            true
        }
        async fn replay_dlq(&self, _t: &str) -> cog_core::SFResult<bool> {
            unimplemented!()
        }
    }

    fn issue(number: u64, body: &str) -> PlatformIssue {
        PlatformIssue {
            number,
            title: format!("issue {}", number),
            body: body.into(),
            state: "open".into(),
            labels: vec![],
            author: "alice".into(),
            url: String::new(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    /// 外部发现的到达先落事实、派活后落接手；两条都记在发现循环这个员工名下。
    #[tokio::test]
    async fn a_discovery_is_an_arrival_before_it_is_a_task() {
        #[derive(Default)]
        struct RecordingEvents {
            rows: std::sync::Mutex<Vec<cog_core::FactEvent>>,
        }
        #[async_trait::async_trait]
        impl cog_core::EventStore for RecordingEvents {
            fn writer(&self) -> &str {
                "probe"
            }
            fn next_event_id(&self) -> String {
                format!("01DISC{}", self.rows.lock().unwrap().len())
            }
            async fn append(&self, event: cog_core::FactEvent) -> cog_core::SFResult<()> {
                self.rows.lock().unwrap().push(event);
                Ok(())
            }
        }
        let events = Arc::new(RecordingEvents::default());
        let sink: Arc<dyn cog_core::EventStore> = events.clone();
        let loop_ = GitHubDiscoveryLoop::new(
            Arc::new(MockProvider {
                issues: vec![],
                comments: Mutex::new(vec![]),
                ci_logs: vec![],
                ci_runs: Mutex::new(vec![]),
                ci_green_runs: Mutex::new(Vec::new()),
                prs: vec![],
                pr_details: HashMap::new(),
            }),
            IssueTriage::rules_only(),
            config(),
            None,
            None,
        )
        .with_events(sink);
        let arrival = loop_
            .record_arrival("CI run 7 failed on main", "github:ci:7:test")
            .await
            .expect("the arrival lands");
        loop_.record_triage(Some(arrival.clone()), "task-7").await;
        let rows = events.rows.lock().unwrap();
        assert_eq!(rows.len(), 2, "一条到达、一条接手");
        assert_eq!(rows[0].payload.kind(), "intent_received");
        match &rows[0].payload {
            cog_core::EventPayload::IntentRecorded(row) => {
                assert_eq!(row.source, loop_.provider.platform_kind());
            }
            other => panic!("{}", other.kind()),
        }
        match &rows[1].payload {
            cog_core::EventPayload::IntentTriaged(fact) => {
                assert_eq!(fact.decision, "task");
                assert_eq!(fact.task_id, "task-7");
                assert_eq!(fact.causation.as_deref(), Some(arrival.as_str()));
            }
            other => panic!("{}", other.kind()),
        }
    }

    /// The same external item (same platform identity) lands one arrival even
    /// after the process forgets its in-memory guards: the identity slot answers
    /// with the event id that already landed.
    #[tokio::test]
    async fn the_same_external_item_lands_one_arrival_across_restarts() {
        #[derive(Default)]
        struct KeyedEvents {
            rows: std::sync::Mutex<Vec<cog_core::FactEvent>>,
            keys: std::sync::Mutex<HashMap<String, String>>,
        }
        #[async_trait::async_trait]
        impl cog_core::EventStore for KeyedEvents {
            fn writer(&self) -> &str {
                "probe"
            }
            fn next_event_id(&self) -> String {
                format!("01KEYED{}", self.rows.lock().unwrap().len())
            }
            async fn append(&self, event: cog_core::FactEvent) -> cog_core::SFResult<()> {
                let id = event.event_id.clone().unwrap_or_default();
                let key = event.payload.idempotency_key();
                if !key.is_empty() {
                    self.keys.lock().unwrap().entry(key).or_insert(id);
                }
                self.rows.lock().unwrap().push(event);
                Ok(())
            }
            async fn event_id_for_idempotency(
                &self,
                key: &str,
            ) -> cog_core::SFResult<Option<String>> {
                Ok(self.keys.lock().unwrap().get(key).cloned())
            }
        }
        let events = Arc::new(KeyedEvents::default());
        let sink: Arc<dyn cog_core::EventStore> = events.clone();
        let loop_ = GitHubDiscoveryLoop::new(
            Arc::new(MockProvider {
                issues: vec![],
                comments: Mutex::new(vec![]),
                ci_logs: vec![],
                ci_runs: Mutex::new(vec![]),
                ci_green_runs: Mutex::new(Vec::new()),
                prs: vec![],
                pr_details: HashMap::new(),
            }),
            IssueTriage::rules_only(),
            config(),
            None,
            None,
        )
        .with_events(sink);
        let key = loop_.arrival_identity("issue:7:fix");
        let first = loop_
            .record_arrival("Fix github issue #7", &key)
            .await
            .expect("first discovery lands");
        let again = loop_
            .record_arrival("Fix github issue #7", &key)
            .await
            .expect("same identity finds the arrival");
        assert_eq!(first, again);
        assert_eq!(events.rows.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn first_discovery_of_a_comment_writes_its_own_arrival_and_triage() {
        #[derive(Default)]
        struct RecordingEvents {
            rows: std::sync::Mutex<Vec<cog_core::FactEvent>>,
        }
        #[async_trait::async_trait]
        impl cog_core::EventStore for RecordingEvents {
            fn writer(&self) -> &str {
                "probe"
            }
            fn next_event_id(&self) -> String {
                format!("01COMMENT{:019}", self.rows.lock().unwrap().len())
            }
            async fn append(&self, event: cog_core::FactEvent) -> cog_core::SFResult<()> {
                self.rows.lock().unwrap().push(event);
                Ok(())
            }
        }
        let events = Arc::new(RecordingEvents::default());
        let sink: Arc<dyn cog_core::EventStore> = events.clone();
        let mut loop_ = GitHubDiscoveryLoop::new(
            Arc::new(MockProvider {
                issues: vec![],
                comments: Mutex::new(vec![]),
                ci_logs: vec![],
                ci_runs: Mutex::new(vec![]),
                ci_green_runs: Mutex::new(Vec::new()),
                prs: vec![],
                pr_details: HashMap::new(),
            }),
            IssueTriage::rules_only(),
            config(),
            None,
            None,
        )
        .with_events(sink);
        let comment = PlatformComment {
            author: "alice".into(),
            body: "expected under 50ms, actual 500ms; repro attached".into(),
            created_at: chrono::Utc::now(),
        };
        let arrivals = loop_
            .record_new_comment_arrivals(IntentKind::Issue, 11, std::slice::from_ref(&comment))
            .await;
        assert_eq!(
            arrivals.len(),
            1,
            "one arrival for the newly discovered comment"
        );
        let again = loop_
            .record_new_comment_arrivals(IntentKind::Issue, 11, std::slice::from_ref(&comment))
            .await;
        assert!(again.is_empty(), "the same comment is not recorded twice");
        loop_
            .record_comment_triages(&arrivals, "talk", "comment needs no task", "")
            .await;
        let rows = events.rows.lock().unwrap();
        assert_eq!(rows.len(), 2, "arrival and triage for the comment");
        match &rows[0].payload {
            cog_core::EventPayload::IntentRecorded(row) => {
                assert_eq!(row.said_by, "alice");
                assert_eq!(row.text, comment.body);
                assert_eq!(row.source, loop_.provider.platform_kind());
            }
            other => panic!("{}", other.kind()),
        }
        match &rows[1].payload {
            cog_core::EventPayload::IntentTriaged(fact) => {
                assert_eq!(fact.decision, "talk");
                assert_eq!(fact.causation.as_deref(), Some(arrivals[0].as_str()));
            }
            other => panic!("{}", other.kind()),
        }
    }

    fn config() -> GitHubIntegrationConfig {
        GitHubIntegrationConfig {
            repo: "owner/repo".into(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn clear_issue_submits_task() {
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("COGNEVA_DATA_DIR", data_dir.path());
        let provider = Arc::new(MockProvider {
            issues: vec![issue(
                1,
                "The /health endpoint is slow. Expected under 50ms, actual 500ms. Reproduce: curl it.",
            )],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(Vec::new()),
            prs: vec![],
            pr_details: HashMap::new(),
        });
        let orchestrator = Arc::new(MockOrchestrator::new());

        let mut loop_ = GitHubDiscoveryLoop::new(
            provider,
            IssueTriage::rules_only(),
            config(),
            Some(orchestrator.clone()),
            None,
        );
        let scanned = loop_.run_once().await.unwrap();
        assert_eq!(scanned, 1);
        // With an orchestrator the loop first submits the multimodal assess
        // task; a `fix` verdict then submits the real platform_issue_fix task.
        let types = orchestrator.task_types.lock().unwrap();
        assert!(
            types.iter().any(|t| t == PLATFORM_AGENT_TASK),
            "assess task should be submitted before acting; got {types:?}"
        );
        assert!(
            types.iter().any(|t| t == "platform_issue_fix"),
            "a fix verdict should submit the platform_issue_fix task; got {types:?}"
        );

        std::env::remove_var("COGNEVA_DATA_DIR");
    }

    #[tokio::test]
    async fn assess_clarify_verdict_posts_question_and_no_fix() {
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("COGNEVA_DATA_DIR", data_dir.path());
        // The semantic assessor (mocked) judges a terse issue as still unclear:
        // the loop posts the assessor's question once and must not submit a fix.
        let provider = Arc::new(MockProvider {
            issues: vec![issue(7, "it breaks")],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(Vec::new()),
            prs: vec![],
            pr_details: HashMap::new(),
        });
        let orchestrator = Arc::new(MockOrchestrator::new().with_verdict(serde_json::json!({
            "decision": "clarify",
            "question": "Which release are you running, and what is the exact error?",
            "priority": 3,
            "reason": "no reproduction detail",
        })));

        let mut loop_ = GitHubDiscoveryLoop::new(
            provider.clone(),
            IssueTriage::rules_only(),
            config(),
            Some(orchestrator.clone()),
            None,
        );
        loop_.run_once().await.unwrap();

        let comments = provider.comments.lock().unwrap();
        assert_eq!(comments.len(), 1, "exactly one clarification comment");
        assert_eq!(comments[0].0, 7);
        assert!(
            comments[0].1.contains("Which release are you running"),
            "comment should carry the assessor's question; got: {}",
            comments[0].1
        );
        drop(comments);

        let types = orchestrator.task_types.lock().unwrap();
        assert!(types.iter().any(|t| t == PLATFORM_AGENT_TASK));
        assert!(
            !types.iter().any(|t| t == "platform_issue_fix"),
            "a clarify verdict must not submit a fix task; got {types:?}"
        );

        std::env::remove_var("COGNEVA_DATA_DIR");
    }

    #[tokio::test]
    async fn backoff_due_issue_is_refetched_past_watermark() {
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("COGNEVA_DATA_DIR", data_dir.path());
        // Terminal backoff promises a retry once its window expires, but the
        // scan watermark has already advanced past the issue's updated_at, so
        // a plain scan round can never surface it again. The loop must fetch
        // due intents explicitly, otherwise a backoff silently degrades into
        // a permanent give-up (observed in production: a generator timeout
        // parked a security fix forever).
        let provider = Arc::new(MockProvider {
            issues: vec![issue(
                77,
                "WebSocket chat bypasses the permission check; repro: open ws without a token and send a task",
            )],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(Vec::new()),
            prs: vec![],
            pr_details: HashMap::new(),
        });
        let orchestrator = Arc::new(MockOrchestrator::new());

        let mut loop_ = GitHubDiscoveryLoop::new(
            provider,
            IssueTriage::rules_only(),
            config(),
            Some(orchestrator.clone()),
            None,
        );
        // Watermark set ahead of the issue's updated_at: scan cannot see #77.
        loop_.discovery = IssueDiscovery::with_watermark(Utc::now() + chrono::Duration::seconds(1));
        // Expired terminal-failure backoff entry left by an earlier failed round.
        loop_.terminal_backoff.insert(
            "issue:77".into(),
            TerminalBackoff {
                consecutive: 1,
                skip_until: std::time::Instant::now() - std::time::Duration::from_secs(1),
                opened_unix: now_unix().saturating_sub(3_600),
            },
        );

        let scanned = loop_.run_once().await.unwrap();
        assert_eq!(scanned, 0, "watermark-filtered scan sees nothing");

        let types = orchestrator.task_types.lock().unwrap();
        assert!(
            types.iter().any(|t| t == PLATFORM_AGENT_TASK),
            "due backoff issue should be re-fetched and judged again; got {types:?}"
        );
        drop(types);
        assert!(
            !loop_.terminal_backoff.contains_key("issue:77"),
            "successful retry should clear the backoff entry"
        );

        std::env::remove_var("COGNEVA_DATA_DIR");
    }

    /// 池的实证纪元比窗口的开窗时刻新 ⇒ 窗的前提已被推翻，这一轮就该重试，
    /// 不必等窗口自然到期。窗口本身留着：连败计数是下一次失败要用的东西。
    ///
    /// 反过来（纪元比开窗时刻旧，或根本没有纪元）窗照旧压着——这正是"两把钟"
    /// 那类错误的防线：池"可用"在刚起的进程上与"什么都没见过"同形，拿它放行
    /// 等于每次滚动都把全部窗冲一遍。
    #[tokio::test]
    async fn a_pool_success_since_the_window_opened_releases_the_intent_early() {
        struct FixedPool(Option<cog_core::LlmPoolStatus>);
        #[async_trait::async_trait]
        impl cog_core::LlmPoolStatusSource for FixedPool {
            async fn status(&self) -> Option<cog_core::LlmPoolStatus> {
                self.0.clone()
            }
        }

        let _guard = crate::identity::ENV_LOCK.lock().await;
        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("COGNEVA_DATA_DIR", data_dir.path());
        let opened = now_unix().saturating_sub(600);
        let mk = |epoch: i64| async move {
            let provider = Arc::new(MockProvider {
                issues: vec![issue(
                    77,
                    "WebSocket chat bypasses the permission check; repro: open ws without a token and send a task",
                )],
                comments: Mutex::new(vec![]),
                ci_logs: vec![],
                ci_runs: Mutex::new(vec![]),
                ci_green_runs: Mutex::new(Vec::new()),
                prs: vec![],
                pr_details: HashMap::new(),
            });
            let orchestrator = Arc::new(MockOrchestrator::new());
            let mut loop_ = GitHubDiscoveryLoop::new(
                provider,
                IssueTriage::rules_only(),
                config(),
                Some(orchestrator.clone()),
                None,
            )
            .with_pool_status_source(Arc::new(FixedPool(Some(
                cog_core::LlmPoolStatus {
                    unavailable: true,
                    last_success_unix: epoch,
                    ..Default::default()
                },
            ))));
            // 扫描水位已越过这条 issue：只有"提前重试"那条补取路径能把它捞回来。
            loop_.discovery =
                IssueDiscovery::with_watermark(Utc::now() + chrono::Duration::seconds(1));
            // 窗口远未到期——提前放行不可能是"等到的"。
            loop_.terminal_backoff.insert(
                "issue:77".into(),
                TerminalBackoff {
                    consecutive: 7,
                    skip_until: std::time::Instant::now() + std::time::Duration::from_secs(3_600),
                    opened_unix: opened,
                },
            );
            loop_.run_once().await.unwrap();
            let submitted = orchestrator.task_types.lock().unwrap().clone();
            let still_held = loop_.terminal_backoff.contains_key("issue:77");
            (submitted, still_held)
        };

        // 纪元比开窗时刻旧：没有新证据，窗照压。
        let (submitted, held) = mk(opened as i64 - 60).await;
        assert!(
            !submitted.iter().any(|t| t == PLATFORM_AGENT_TASK),
            "没有更晚的成功实证时不该提前重试；got {submitted:?}"
        );
        assert!(held, "窗未到期又没有被推翻，条目该留着");

        // 纪元比开窗时刻新：上游在窗开之后真的应答过，现在重试。
        let (submitted, held) = mk(opened as i64 + 60).await;
        assert!(
            submitted.iter().any(|t| t == PLATFORM_AGENT_TASK),
            "池已实证应答就该立刻重判；got {submitted:?}"
        );
        assert!(!held, "重试成功后该清掉条目");

        std::env::remove_var("COGNEVA_DATA_DIR");
    }

    #[tokio::test]
    async fn assess_failure_falls_back_to_heuristic_fix() {
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("COGNEVA_DATA_DIR", data_dir.path());
        // When the assess task fails, the loop degrades to the local text
        // heuristic: a clear, reproducible body is still fixed autonomously.
        let provider = Arc::new(MockProvider {
            issues: vec![issue(
                8,
                "The /health endpoint is slow. Expected under 50ms, actual 500ms. Reproduce: curl it.",
            )],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(Vec::new()),
            prs: vec![],
            pr_details: HashMap::new(),
        });
        let orchestrator = Arc::new(MockOrchestrator::new().with_failed_assess());

        let mut loop_ = GitHubDiscoveryLoop::new(
            provider,
            IssueTriage::rules_only(),
            config(),
            Some(orchestrator.clone()),
            None,
        );
        loop_.run_once().await.unwrap();

        let types = orchestrator.task_types.lock().unwrap();
        assert!(types.iter().any(|t| t == PLATFORM_AGENT_TASK));
        assert!(
            types.iter().any(|t| t == "platform_issue_fix"),
            "heuristic fallback should still submit a fix for a clear issue; got {types:?}"
        );

        std::env::remove_var("COGNEVA_DATA_DIR");
    }

    /// A terminal assess failure must not be answered with the keyword
    /// heuristic. The heuristic cannot read the screenshot or the thread, so
    /// acting on its verdict posts a real comment or submits a real change on a
    /// guess — an irreversible outward action taken during an outage that will
    /// pass. The intent is deferred instead, through the same per-intent
    /// terminal backoff any other terminal processing failure arms, and is
    /// re-judged once the window expires.
    #[tokio::test]
    async fn a_terminal_assess_failure_defers_the_intent_instead_of_guessing() {
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("COGNEVA_DATA_DIR", data_dir.path());
        // Deliberately the same clear, reproducible body as the heuristic
        // fallback case below: the heuristic would confidently submit a fix for
        // it, which is exactly the guess that must not be acted on.
        let provider = Arc::new(MockProvider {
            issues: vec![issue(
                9,
                "The /health endpoint is slow. Expected under 50ms, actual 500ms. Reproduce: curl it.",
            )],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(Vec::new()),
            prs: vec![],
            pr_details: HashMap::new(),
        });
        let orchestrator = Arc::new(
            MockOrchestrator::new().with_failed_assess_cause(UpstreamFailure::QuotaExhausted),
        );

        let mut loop_ = GitHubDiscoveryLoop::new(
            provider.clone(),
            IssueTriage::rules_only(),
            config(),
            Some(orchestrator.clone()),
            None,
        );
        loop_.run_once().await.unwrap();

        let types = orchestrator.task_types.lock().unwrap();
        assert!(
            types.iter().any(|t| t == PLATFORM_AGENT_TASK),
            "the assess task must have been attempted: {types:?}"
        );
        assert!(
            !types.iter().any(|t| t == "platform_issue_fix"),
            "a terminal failure must not be answered with a heuristic fix: {types:?}"
        );
        drop(types);
        assert!(
            provider.comments.lock().unwrap().is_empty(),
            "a terminal failure must not post a question either"
        );
        assert!(
            loop_.terminal_backoff.contains_key("issue:9"),
            "the intent must be armed for a retry once the upstream is back"
        );

        std::env::remove_var("COGNEVA_DATA_DIR");
    }

    #[tokio::test]
    async fn unclear_issue_posts_clarification() {
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("COGNEVA_DATA_DIR", data_dir.path());
        let provider = Arc::new(MockProvider {
            issues: vec![issue(2, "too short")],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(Vec::new()),
            prs: vec![],
            pr_details: HashMap::new(),
        });

        let mut loop_ = GitHubDiscoveryLoop::new(
            provider.clone(),
            IssueTriage::rules_only(),
            config(),
            None,
            None,
        );
        loop_.run_once().await.unwrap();
        let comments = provider.comments.lock().unwrap();
        assert_eq!(comments.len(), 1);
        assert_eq!(comments[0].0, 2);
        assert!(comments[0].1.contains("— Cogneva Bot"));

        std::env::remove_var("COGNEVA_DATA_DIR");
    }

    #[tokio::test]
    async fn unclear_issue_asks_only_once_across_repeated_triggers() {
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("COGNEVA_DATA_DIR", data_dir.path());
        // 同一 issue 被重复触发（webhook + 轮询，或自己发的评论事件在读到
        // 之前就到达——mock 默认不回传已发评论）时，只能问一次。
        let provider = Arc::new(MockProvider {
            issues: vec![issue(20, "too short")],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(Vec::new()),
            prs: vec![],
            pr_details: HashMap::new(),
        });
        let mut loop_ = GitHubDiscoveryLoop::new(
            provider.clone(),
            IssueTriage::rules_only(),
            config(),
            None,
            None,
        );
        loop_.run_once().await.unwrap();
        // 第二次触发：没有任何新的实质性用户回复。
        loop_.run_once().await.unwrap();
        let comments = provider.comments.lock().unwrap();
        assert_eq!(
            comments.len(),
            1,
            "bot must ask only once, posted {comments:?}"
        );
        assert_eq!(comments[0].0, 20);

        std::env::remove_var("COGNEVA_DATA_DIR");
    }

    #[test]
    fn self_comment_webhook_event_is_ignored() {
        // 机器人用人类账号 token 发评论：作者是人类用户名，但正文带签名。
        let mut cfg = config();
        cfg.bot_identity.username = "cogneva-bot".into();
        cfg.accounts = vec![crate::config::GitHubAccount::Human(
            crate::config::HumanAccount {
                username: "hcipengm".into(),
                ..Default::default()
            },
        )];
        let provider = Arc::new(MockProvider {
            issues: vec![],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(Vec::new()),
            prs: vec![],
            pr_details: HashMap::new(),
        });
        let loop_ = GitHubDiscoveryLoop::new(provider, IssueTriage::rules_only(), cfg, None, None);

        let payload = serde_json::json!({
            "action": "created",
            "comment": {
                "body": "Could you describe the problem?\n\n— Cogneva Bot",
                "user": { "login": "hcipengm" }
            },
            "issue": { "number": 5 }
        });
        assert!(loop_.is_self_comment_event(false, "issue_comment", "created", &payload));

        // 别人的真实回复：不应被当成自发事件。
        let human = serde_json::json!({
            "action": "created",
            "comment": {
                "body": "it crashes on startup, here are the steps",
                "user": { "login": "alice" }
            },
            "issue": { "number": 5 }
        });
        assert!(!loop_.is_self_comment_event(false, "issue_comment", "created", &human));

        // issue 本身的 opened 事件不是评论事件，不该判自发。
        let opened = serde_json::json!({
            "action": "opened",
            "issue": { "number": 5, "body": "hi" }
        });
        assert!(!loop_.is_self_comment_event(false, "issues", "opened", &opened));
    }

    #[tokio::test]
    async fn forbidden_label_is_skipped() {
        // A round writes the guard file, and the path it writes to is read
        // from the environment — so this has to serialise with the tests that
        // set it, or it lands in whatever directory those are using.
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let mut forbidden = issue(3, "x".repeat(100).as_str());
        forbidden.labels = vec!["wontfix".into()];
        let provider = Arc::new(MockProvider {
            issues: vec![forbidden],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(Vec::new()),
            prs: vec![],
            pr_details: HashMap::new(),
        });
        let orchestrator = Arc::new(MockOrchestrator::new());
        #[derive(Default)]
        struct Rec(std::sync::Mutex<Vec<cog_core::FactEvent>>);
        #[async_trait::async_trait]
        impl cog_core::EventStore for Rec {
            fn writer(&self) -> &str {
                "probe"
            }
            fn next_event_id(&self) -> String {
                format!("01FORBID{}", self.0.lock().unwrap().len())
            }
            async fn append(&self, event: cog_core::FactEvent) -> cog_core::SFResult<()> {
                self.0.lock().unwrap().push(event);
                Ok(())
            }
        }
        let events = Arc::new(Rec::default());
        let sink: Arc<dyn cog_core::EventStore> = events.clone();

        let mut loop_ = GitHubDiscoveryLoop::new(
            provider.clone(),
            IssueTriage::rules_only(),
            config(),
            Some(orchestrator.clone()),
            None,
        )
        .with_events(sink);
        loop_.run_once().await.unwrap();
        assert!(orchestrator.goals.lock().unwrap().is_empty());
        assert!(provider.comments.lock().unwrap().is_empty());
        let rows = events.0.lock().unwrap();
        assert_eq!(
            rows.len(),
            2,
            "first discovery of a forbidden-label issue still writes arrival and talk triage"
        );
        assert_eq!(rows[0].payload.kind(), "intent_received");
        match &rows[1].payload {
            cog_core::EventPayload::IntentTriaged(fact) => {
                assert_eq!(fact.decision, "talk");
                assert!(fact.reason.contains("forbidden"));
                assert_eq!(rows[0].event_id.as_deref(), fact.causation.as_deref());
            }
            other => panic!("{}", other.kind()),
        }
    }

    fn ci_event(run_id: u64) -> CiFailureEvent {
        CiFailureEvent {
            run_id,
            workflow_name: "CI".into(),
            head_sha: "abc123".into(),
            head_branch: "main".into(),
            html_url: format!("https://github.com/owner/repo/actions/runs/{run_id}"),
        }
    }

    #[tokio::test]
    async fn ci_failure_submits_fix_task_with_logs() {
        let provider = Arc::new(MockProvider {
            issues: vec![],
            comments: Mutex::new(vec![]),
            ci_logs: vec![CiJobLog {
                job_id: 42,
                job_name: "Clippy".into(),
                log_tail: "error: clippy::question_mark".into(),
            }],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(Vec::new()),
            prs: vec![],
            pr_details: HashMap::new(),
        });
        let orchestrator = Arc::new(MockOrchestrator::new());

        let mut loop_ = GitHubDiscoveryLoop::new(
            provider,
            IssueTriage::rules_only(),
            config(),
            Some(orchestrator.clone()),
            None,
        );

        assert!(loop_.process_ci_failure(ci_event(1001)).await.unwrap());
        let goals = orchestrator.goals.lock().unwrap();
        assert_eq!(goals.len(), 1);
        assert!(goals[0].contains("run 1001"));
        assert!(goals[0].contains("Clippy"));
        assert!(goals[0].contains("clippy::question_mark"));
    }

    /// 图读不动的时候，不再开一张修复单——折叠的那条读答「图是空的」，于是
    /// 同一份日志会被交给第二个执行者，两张单还要互相踩同一批文件。
    #[tokio::test]
    async fn a_graph_that_cannot_be_read_files_no_repair_it_cannot_rule_out() {
        let provider = Arc::new(MockProvider {
            issues: vec![],
            comments: Mutex::new(vec![]),
            ci_logs: vec![CiJobLog {
                job_id: 42,
                job_name: "Clippy".into(),
                log_tail: "error: clippy::question_mark".into(),
            }],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(Vec::new()),
            prs: vec![],
            pr_details: HashMap::new(),
        });
        let orchestrator = Arc::new(MockOrchestrator::new().with_unreadable_graph());

        let mut loop_ = GitHubDiscoveryLoop::new(
            provider,
            IssueTriage::rules_only(),
            config(),
            Some(orchestrator.clone()),
            None,
        );

        assert!(!loop_.process_ci_failure(ci_event(1002)).await.unwrap());
        assert!(
            orchestrator.goals.lock().unwrap().is_empty(),
            "读不出在途的那张单，不等于没有在途的单：这里不该再开一张"
        );
        assert!(
            !loop_.ci_submitted.contains(&1002),
            "这一条没被读成「没有在途的单」，它只是没问出来：图能读之后还要能再问一次"
        );
    }

    /// 一个能用来读「分支上还有什么在跑」的 provider：CI 那份还是红的，只是
    /// 提交的时间比事件里那一版新。
    fn moving_branch_provider(finished: Vec<(&str, CiRunSummary)>) -> Arc<MockProvider> {
        Arc::new(MockProvider {
            issues: vec![],
            comments: Mutex::new(vec![]),
            ci_logs: vec![CiJobLog {
                job_id: 42,
                job_name: "Clippy".into(),
                log_tail: "error: unused import".into(),
            }],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(
                finished
                    .into_iter()
                    .map(|(workflow, run)| ("main".to_string(), workflow.to_string(), run))
                    .collect(),
            ),
            prs: vec![],
            pr_details: HashMap::new(),
        })
    }

    /// 主干每几分钟落一版时，红的那一版在轮询读到它之前就被后来的提交顶掉了。
    ///
    /// 老判据问的是「分支上最新一次运行还是不是这一次」，答「不是」就跳过——在
    /// 这个仓库上那个答案永远是否，于是每一条 CI 红都拿不到修复单，红的账留在
    /// 主干上没有人认领。要问的是同一个工作流最近一次跑完的结局：它还红着，修的
    /// 就是那一次，哪怕它的 sha 比事件里那一版新。
    #[tokio::test]
    async fn a_failure_is_repaired_even_though_the_branch_kept_moving() {
        let provider = moving_branch_provider(vec![
            (
                "CI",
                CiRunSummary {
                    run_id: 2001,
                    head_sha: "newer-sha".into(),
                    conclusion: "failure".into(),
                },
            ),
            (
                "pages build and deployment",
                CiRunSummary {
                    run_id: 2002,
                    head_sha: "newest-sha".into(),
                    conclusion: String::new(),
                },
            ),
        ]);
        let orchestrator = Arc::new(MockOrchestrator::new());
        let mut loop_ = GitHubDiscoveryLoop::new(
            provider,
            IssueTriage::rules_only(),
            config(),
            Some(orchestrator.clone()),
            None,
        );

        assert!(loop_.process_ci_failure(ci_event(1001)).await.unwrap());
        let goals = orchestrator.goals.lock().unwrap();
        assert_eq!(goals.len(), 1);
        assert!(
            goals[0].contains("run 2001"),
            "修的是主干上此刻还红着的那一次：{}",
            goals[0]
        );
        assert!(goals[0].contains("newer-sha"), "{}", goals[0]);
    }

    /// 别的工作流跑绿了，不算这条失败被答掉。
    ///
    /// 老判据拿任意工作流的最新运行来比，一条文档构建（`pages build and
    /// deployment` 跟着每次推送跑）就能替一个编译失败作答，把修复单永远压住。
    #[tokio::test]
    async fn a_green_run_of_another_workflow_does_not_answer_a_failure() {
        let provider = moving_branch_provider(vec![(
            "pages build and deployment",
            CiRunSummary {
                run_id: 2005,
                head_sha: "abc123".into(),
                conclusion: "success".into(),
            },
        )]);
        let orchestrator = Arc::new(MockOrchestrator::new());
        let mut loop_ = GitHubDiscoveryLoop::new(
            provider,
            IssueTriage::rules_only(),
            config(),
            Some(orchestrator.clone()),
            None,
        );

        assert!(loop_.process_ci_failure(ci_event(1001)).await.unwrap());
        let goals = orchestrator.goals.lock().unwrap();
        assert_eq!(goals.len(), 1);
        assert!(goals[0].contains("run 1001"), "{}", goals[0]);
    }

    /// 同一个工作流后来跑绿了，这条失败确实被答掉了：不修。
    #[tokio::test]
    async fn a_later_green_run_of_the_same_workflow_closes_the_failure() {
        let provider = moving_branch_provider(vec![(
            "CI",
            CiRunSummary {
                run_id: 2003,
                head_sha: "green-sha".into(),
                conclusion: "success".into(),
            },
        )]);
        let orchestrator = Arc::new(MockOrchestrator::new());
        let mut loop_ = GitHubDiscoveryLoop::new(
            provider,
            IssueTriage::rules_only(),
            config(),
            Some(orchestrator.clone()),
            None,
        );

        assert!(!loop_.process_ci_failure(ci_event(1001)).await.unwrap());
        assert!(orchestrator.goals.lock().unwrap().is_empty());
    }

    /// 同一分支同一工作流上已经有一张修复单在做时，不再开第二张。
    ///
    /// 主干红着的时候每一轮轮询都会看见一条红：不设这道界，一次红能开出十几张
    /// 单，它们读同一份日志、改同一批文件，互相把对方的验证撞红。
    #[tokio::test]
    async fn a_second_repair_is_not_filed_while_one_is_in_flight() {
        let provider = moving_branch_provider(vec![]);
        let orchestrator = Arc::new(MockOrchestrator::holding(vec![ci_fix_row(
            "github-ci-run-900",
            "main",
            "CI",
            900,
            None,
        )]));
        let mut loop_ = GitHubDiscoveryLoop::new(
            provider,
            IssueTriage::rules_only(),
            config(),
            Some(orchestrator.clone()),
            None,
        );

        assert!(!loop_.process_ci_failure(ci_event(1001)).await.unwrap());
        assert!(orchestrator.goals.lock().unwrap().is_empty());
    }

    /// 一条修复单点名的失败已经被别人修掉时，这张单要被结掉。
    ///
    /// 修好它的从来不是这张单的执行者：分支后来自己跑绿了，而队列里那张单
    /// 没有任何入口可以关——不结，它就永远 pending，读作「还有一件没修完的
    /// CI 失败」，而那件失败早就不在了。
    #[tokio::test]
    async fn a_ci_fix_is_closed_when_its_workflow_later_ran_green() {
        // 这一轮会读写状态文件，而状态目录是进程级的 `COGNEVA_DATA_DIR`：
        // 不占这把锁、不给自己一份临时目录，就会把并发跑的另一个测试的
        // `discovery-guards.json` 覆盖掉（吞掉它刚写的答案，或把它的守卫带进来）。
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("COGNEVA_DATA_DIR", data_dir.path());

        let provider = Arc::new(MockProvider {
            issues: vec![],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(vec![(
                "main".into(),
                "CI".into(),
                CiRunSummary {
                    run_id: 2002,
                    head_sha: "def5678".into(),
                    conclusion: "success".into(),
                },
            )]),
            prs: vec![],
            pr_details: HashMap::new(),
        });
        let orchestrator = Arc::new(MockOrchestrator::holding(vec![ci_fix_row(
            "gh-ci-run-1001",
            "main",
            "CI",
            1001,
            None,
        )]));
        let mut loop_ = GitHubDiscoveryLoop::new(
            provider,
            IssueTriage::rules_only(),
            config(),
            Some(orchestrator.clone()),
            None,
        );

        // 走整轮而不是直接调那趟：只测那趟的话，把调用点摘掉测试照样绿——
        // 而这件事的全部意义在于它每轮都发生。
        loop_.run_once().await.unwrap();

        let cancelled = orchestrator.cancelled();
        assert_eq!(
            cancelled.len(),
            1,
            "绿跑之后的修复单没有结掉：{cancelled:?}"
        );
        assert_eq!(cancelled[0].0, "gh-ci-run-1001");
        assert!(
            cancelled[0].1.contains("2002") && cancelled[0].1.contains("1001"),
            "结案的理由要说清是哪一次绿跑替掉了它：{}",
            cancelled[0].1
        );
        std::env::remove_var("COGNEVA_DATA_DIR");
    }

    /// 绿的是别的流水线，不算数。
    ///
    /// 分支上最新的一次 run 可能是文档构建，它跑绿对一次编译失败一个字也没说。
    /// 按分支问而不按 workflow 问，就会拿一次文档构建去结掉一次真的编译失败。
    #[tokio::test]
    async fn a_green_run_of_another_workflow_does_not_close_it() {
        // 这一轮会读写状态文件，而状态目录是进程级的 `COGNEVA_DATA_DIR`：
        // 不占这把锁、不给自己一份临时目录，就会把并发跑的另一个测试的
        // `discovery-guards.json` 覆盖掉（吞掉它刚写的答案，或把它的守卫带进来）。
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("COGNEVA_DATA_DIR", data_dir.path());

        let provider = Arc::new(MockProvider {
            issues: vec![],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(vec![(
                "main".into(),
                "Docs".into(),
                CiRunSummary {
                    run_id: 3003,
                    head_sha: "def5678".into(),
                    conclusion: "success".into(),
                },
            )]),
            prs: vec![],
            pr_details: HashMap::new(),
        });
        let orchestrator = Arc::new(MockOrchestrator::holding(vec![ci_fix_row(
            "gh-ci-run-1001",
            "main",
            "CI",
            1001,
            None,
        )]));
        let mut loop_ = GitHubDiscoveryLoop::new(
            provider,
            IssueTriage::rules_only(),
            config(),
            Some(orchestrator.clone()),
            None,
        );

        loop_.run_once().await.unwrap();

        assert!(
            orchestrator.cancelled().is_empty(),
            "别的流水线跑绿被当成了这条的修复：{:?}",
            orchestrator.cancelled()
        );
        std::env::remove_var("COGNEVA_DATA_DIR");
    }

    /// 绿的那次如果在那次失败之前，什么也证明不了：分支先绿、后坏。
    #[tokio::test]
    async fn a_green_run_older_than_the_failure_does_not_close_it() {
        // 这一轮会读写状态文件，而状态目录是进程级的 `COGNEVA_DATA_DIR`：
        // 不占这把锁、不给自己一份临时目录，就会把并发跑的另一个测试的
        // `discovery-guards.json` 覆盖掉（吞掉它刚写的答案，或把它的守卫带进来）。
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("COGNEVA_DATA_DIR", data_dir.path());

        let provider = Arc::new(MockProvider {
            issues: vec![],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(vec![(
                "main".into(),
                "CI".into(),
                CiRunSummary {
                    run_id: 900,
                    head_sha: "0001112".into(),
                    conclusion: "success".into(),
                },
            )]),
            prs: vec![],
            pr_details: HashMap::new(),
        });
        let orchestrator = Arc::new(MockOrchestrator::holding(vec![ci_fix_row(
            "gh-ci-run-1001",
            "main",
            "CI",
            1001,
            None,
        )]));
        let mut loop_ = GitHubDiscoveryLoop::new(
            provider,
            IssueTriage::rules_only(),
            config(),
            Some(orchestrator.clone()),
            None,
        );

        loop_.run_once().await.unwrap();

        assert!(
            orchestrator.cancelled().is_empty(),
            "失败之前那次绿被当成了修复：{:?}",
            orchestrator.cancelled()
        );
        std::env::remove_var("COGNEVA_DATA_DIR");
    }

    /// 比这张单新的那次运行**还没结束**，不是结论：它跑完可能红。
    ///
    /// 每次推送都会把流水线重新起一次，所以最新那条常常就是在跑的那条——
    /// 拿它结单，等于用「还没判」当成「判绿了」。线上第一版就是这么栽的：
    /// 十张单纹丝不动，而几条街外那次已结束的运行早就绿了。
    #[tokio::test]
    async fn a_run_still_going_does_not_close_it() {
        // 这一轮会读写状态文件，而状态目录是进程级的 `COGNEVA_DATA_DIR`：
        // 不占这把锁、不给自己一份临时目录，就会把并发跑的另一个测试的
        // `discovery-guards.json` 覆盖掉（吞掉它刚写的答案，或把它的守卫带进来）。
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("COGNEVA_DATA_DIR", data_dir.path());

        let provider = Arc::new(MockProvider {
            issues: vec![],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(vec![(
                "main".into(),
                "CI".into(),
                CiRunSummary {
                    run_id: 2002,
                    head_sha: "def5678".into(),
                    conclusion: String::new(),
                },
            )]),
            prs: vec![],
            pr_details: HashMap::new(),
        });
        let orchestrator = Arc::new(MockOrchestrator::holding(vec![ci_fix_row(
            "gh-ci-run-1001",
            "main",
            "CI",
            1001,
            None,
        )]));
        let mut loop_ = GitHubDiscoveryLoop::new(
            provider,
            IssueTriage::rules_only(),
            config(),
            Some(orchestrator.clone()),
            None,
        );

        loop_.run_once().await.unwrap();

        assert!(
            orchestrator.cancelled().is_empty(),
            "还在跑的那次被当成了判绿：{:?}",
            orchestrator.cancelled()
        );
        std::env::remove_var("COGNEVA_DATA_DIR");
    }

    /// 已经归属到某个 unit 的单不结：那是它手上的活，收尾该由它自己写下。
    #[tokio::test]
    async fn a_ci_fix_claimed_by_a_unit_is_left_to_that_unit() {
        // 这一轮会读写状态文件，而状态目录是进程级的 `COGNEVA_DATA_DIR`：
        // 不占这把锁、不给自己一份临时目录，就会把并发跑的另一个测试的
        // `discovery-guards.json` 覆盖掉（吞掉它刚写的答案，或把它的守卫带进来）。
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("COGNEVA_DATA_DIR", data_dir.path());

        let provider = Arc::new(MockProvider {
            issues: vec![],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(vec![(
                "main".into(),
                "CI".into(),
                CiRunSummary {
                    run_id: 2002,
                    head_sha: "def5678".into(),
                    conclusion: "success".into(),
                },
            )]),
            prs: vec![],
            pr_details: HashMap::new(),
        });
        let orchestrator = Arc::new(MockOrchestrator::holding(vec![ci_fix_row(
            "gh-ci-run-1001",
            "main",
            "CI",
            1001,
            Some("f5".into()),
        )]));
        let mut loop_ = GitHubDiscoveryLoop::new(
            provider,
            IssueTriage::rules_only(),
            config(),
            Some(orchestrator.clone()),
            None,
        );

        loop_.run_once().await.unwrap();

        assert!(
            orchestrator.cancelled().is_empty(),
            "有归属的行被平台自己结掉了：{:?}",
            orchestrator.cancelled()
        );
        std::env::remove_var("COGNEVA_DATA_DIR");
    }

    fn ci_fix_row(
        id: &str,
        branch: &str,
        workflow: &str,
        run_id: u64,
        owner_unit: Option<String>,
    ) -> Task {
        let mut row = Task::new(
            id,
            TaskType::Custom("platform_ci_fix".into()),
            serde_json::json!({
                "goal": format!("Fix CI failure in workflow {workflow} run {run_id}"),
                "run_id": run_id,
                "workflow_name": workflow,
                "head_sha": "abc123",
                "head_branch": branch,
            }),
        );
        row.owner_unit = owner_unit;
        row
    }

    /// 交出去的 CI 修复行要自带「怎样算修好」，且那句话得读平台。
    ///
    /// 修复任务自己结束于完成，只说明它产出了一段变更；失败的那个 run 会不会
    /// 变绿，要等分支上的下一次运行。判据缺了，一行修好的与一行什么也没修的
    /// 在按状态取行的视图里长得一样。
    #[tokio::test]
    async fn a_ci_fix_says_which_run_has_to_go_green() {
        let provider = Arc::new(MockProvider {
            issues: vec![],
            comments: Mutex::new(vec![]),
            ci_logs: vec![CiJobLog {
                job_id: 42,
                job_name: "Clippy".into(),
                log_tail: "error: clippy::question_mark".into(),
            }],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(Vec::new()),
            prs: vec![],
            pr_details: HashMap::new(),
        });
        let orchestrator = Arc::new(MockOrchestrator::new());
        let mut loop_ = GitHubDiscoveryLoop::new(
            provider,
            IssueTriage::rules_only(),
            config(),
            Some(orchestrator.clone()),
            None,
        );

        assert!(loop_.process_ci_failure(ci_event(1001)).await.unwrap());

        let filed = orchestrator.criteria.lock().unwrap();
        assert_eq!(filed.len(), 1, "一次失败提交一行");
        let (kind, criteria) = &filed[0];
        assert_eq!(kind, "platform_ci_fix");
        assert_eq!(
            criteria.len(),
            1,
            "没有判据的行没有人能关；读出来的是 {criteria:?}"
        );
        assert!(
            criteria[0].contains("1001"),
            "判据要点名这个 run，否则下一个人不知道去看哪一次运行：{}",
            criteria[0]
        );
        assert!(
            criteria[0].contains("失败 job 集合为空"),
            "判据要写成一次可从平台读出的观测，而不是「修好了」：{}",
            criteria[0]
        );
    }

    /// 早于判据写下的平台行，要按它们自己留下的现场补上同一句话。
    ///
    /// 这条路的行不会被再交一次：判定的 id 按内容定、修复的 id 按 issue 定，
    /// 已经在手的意图不会再走提交。所以只改生产者等于让存量永远空着——那些行
    /// 在项目视图里是关不掉的活，而它们恰恰是最旧的那批。
    #[tokio::test]
    async fn a_platform_row_written_before_its_criterion_is_given_the_same_one() {
        let row = |id: &str, kind: &str, payload: serde_json::Value| {
            Task::new(id.to_string(), TaskType::Custom(kind.into()), payload)
        };
        let mut running = row(
            "github-issue-9",
            "platform_issue_fix",
            serde_json::json!({"issue_number": 9}),
        );
        running.status = TaskStatus::Running;
        let orch = Arc::new(MockOrchestrator::holding(vec![
            row(
                "github-ci-run-1001",
                "platform_ci_fix",
                serde_json::json!({
                    "run_id": 1001,
                    "workflow_name": "CI",
                    "head_branch": "main",
                    "run_url": "https://example.invalid/runs/1001",
                }),
            ),
            row(
                "github-issue-7",
                "platform_issue_fix",
                serde_json::json!({"issue_number": 7}),
            ),
            row(
                "intent-assess-github-issue-7-deadbeef",
                "platform_intent_assess",
                serde_json::json!({"kind": "issue", "number": 7}),
            ),
            row(
                "redrive-chg-1",
                "platform_ci_fix",
                serde_json::json!({
                    "change_id": "chg-1",
                    "reverted_rev": "abc1234",
                    "base_branch": "main",
                }),
            ),
            // 没有留下任何可重算的现场：不猜。
            row(
                "github-ci-run-1002",
                "platform_ci_fix",
                serde_json::json!({}),
            ),
            // 正在跑的这一行下一轮再说。
            running,
        ]));
        let loop_ = GitHubDiscoveryLoop::new(
            Arc::new(MockProvider {
                issues: vec![],
                comments: Mutex::new(vec![]),
                ci_logs: vec![],
                ci_runs: Mutex::new(vec![]),
                ci_green_runs: Mutex::new(Vec::new()),
                prs: vec![],
                pr_details: HashMap::new(),
            }),
            IssueTriage::rules_only(),
            config(),
            Some(orch.clone()),
            None,
        );

        let as_control: Arc<dyn OrchestratorControl> = orch.clone();
        let settled = loop_.settle_filed_criteria(&as_control).await;
        assert_eq!(settled.filled, 4, "{settled:?}");
        assert_eq!(settled.failed, 0, "{settled:?}");
        assert_eq!(
            settled.remaining, 1,
            "正在跑的那一行要留到下一轮：{settled:?}"
        );

        let after = orch.get_all_tasks().await;
        let criterion = |id: &str| after.iter().find(|row| row.id == id).unwrap().how_it_ends();
        assert_eq!(
            criterion("github-ci-run-1001"),
            vec![ci_fix_acceptance(
                "CI",
                "main",
                1001,
                "https://example.invalid/runs/1001"
            )],
            "补上的判据要与今天提交时写的那一句完全相同"
        );
        assert_eq!(
            criterion("github-issue-7"),
            vec![issue_fix_acceptance("platform", 7)]
        );
        assert_eq!(
            criterion("intent-assess-github-issue-7-deadbeef"),
            vec![assess_acceptance("intent-assess-github-issue-7-deadbeef")]
        );
        assert_eq!(
            criterion("redrive-chg-1"),
            vec![crate::landing::redrive_acceptance(
                "chg-1", "abc1234", "main"
            )]
        );
        for untouched in ["github-ci-run-1002", "github-issue-9"] {
            assert!(
                criterion(untouched).is_empty(),
                "{untouched} 不该被补：它没有可用的现场，或者正在跑"
            );
        }

        // 第二趟不再重复写：判据是幂等的，读数也是。只剩那条在跑的行，所以
        // remaining 还报 1——它要等到那一行跑完才补得上，这正是下一轮接着问。
        let again = loop_.settle_filed_criteria(&as_control).await;
        assert_eq!(again.filled, 0, "{again:?}");
        assert_eq!(again.remaining, 1, "{again:?}");
    }

    /// 一行问不上来时，这一趟不把它当作补完：`remaining` 照实加一，
    /// 否则这一趟会以「补完了」退场，而库里那条空着判据的行谁也没问过。
    #[tokio::test]
    async fn a_row_that_cannot_be_read_keeps_the_criteria_backfill_asking() {
        let orch = Arc::new(MockOrchestrator::holding(vec![Task::new(
            "github-issue-7".to_string(),
            TaskType::Custom("platform_issue_fix".into()),
            serde_json::json!({"issue_number": 7}),
        )]));
        let loop_ = GitHubDiscoveryLoop::new(
            Arc::new(MockProvider {
                issues: vec![],
                comments: Mutex::new(vec![]),
                ci_logs: vec![],
                ci_runs: Mutex::new(vec![]),
                ci_green_runs: Mutex::new(Vec::new()),
                prs: vec![],
                pr_details: HashMap::new(),
            }),
            IssueTriage::rules_only(),
            config(),
            Some(orch.clone()),
            None,
        );
        let as_control: Arc<dyn OrchestratorControl> = orch.clone();
        // 整份行表读得出（那条候选还在名单里），只有逐行那一问答不上来。
        orch.with_unreadable_id("github-issue-7");

        let settled = loop_.settle_filed_criteria(&as_control).await;
        assert!(!settled.unread, "整份名单是读到了的：{settled:?}");
        assert_eq!(settled.filled, 0, "{settled:?}");
        assert_eq!(
            settled.remaining, 1,
            "这一条还欠着：这一趟没补上不能读成补完了：{settled:?}"
        );
        assert!(
            !criteria_backfill_is_done(&settled),
            "还有一条问不上来，回填不能退场"
        );
        let after = orch.get_all_tasks().await;
        assert!(
            after
                .iter()
                .find(|r| r.id == "github-issue-7")
                .unwrap()
                .how_it_ends()
                .is_empty(),
            "读不到就没写：判据还是空的"
        );
    }

    /// 读不动任务图的那一趟，不能把自己读成「没有要补的行」。
    ///
    /// 折叠的那条读答一份空名单，`remaining == 0`，于是这趟回填以「做完了」
    /// 退场——进程活多久就退多久，而库里那些空着判据的行一条也没被问过。
    #[tokio::test]
    async fn a_criteria_backfill_that_cannot_read_the_graph_does_not_retire_itself() {
        let orch = Arc::new(MockOrchestrator::new().with_unreadable_graph());
        let loop_ = GitHubDiscoveryLoop::new(
            Arc::new(MockProvider {
                issues: vec![],
                comments: Mutex::new(vec![]),
                ci_logs: vec![],
                ci_runs: Mutex::new(vec![]),
                ci_green_runs: Mutex::new(Vec::new()),
                prs: vec![],
                pr_details: HashMap::new(),
            }),
            IssueTriage::rules_only(),
            config(),
            Some(orch.clone()),
            None,
        );
        let as_control: Arc<dyn OrchestratorControl> = orch.clone();

        let settled = loop_.settle_filed_criteria(&as_control).await;
        assert!(settled.unread, "{settled:?}");
        assert_eq!(settled.filled, 0, "{settled:?}");
        assert!(
            !criteria_backfill_is_done(&settled),
            "图没读到不等于没有要补的行：这一趟要留到下一轮再问"
        );

        // 另一个方向也钉住：真的读完了才退场，账面上还有行就还接着问。
        assert!(criteria_backfill_is_done(&SettledCriteria {
            unread: false,
            remaining: 0,
            ..Default::default()
        }));
        assert!(!criteria_backfill_is_done(&SettledCriteria {
            unread: false,
            remaining: 1,
            ..Default::default()
        }));
    }

    /// 读不动任务图的那一趟结案，也要说出来：它一张单都没看过，不能读成
    /// 「没有前提已经消失的修复单」。
    #[tokio::test]
    async fn a_ci_settle_pass_that_cannot_read_the_graph_says_so() {
        let orch = Arc::new(
            MockOrchestrator::holding(vec![ci_fix_row(
                "github-ci-run-1001",
                "main",
                "CI",
                1001,
                None,
            )])
            .with_unreadable_graph(),
        );
        let loop_ = GitHubDiscoveryLoop::new(
            Arc::new(MockProvider {
                issues: vec![],
                comments: Mutex::new(vec![]),
                ci_logs: vec![],
                ci_runs: Mutex::new(vec![]),
                ci_green_runs: Mutex::new(Vec::new()),
                prs: vec![],
                pr_details: HashMap::new(),
            }),
            IssueTriage::rules_only(),
            config(),
            Some(orch.clone()),
            None,
        );
        let as_control: Arc<dyn OrchestratorControl> = orch.clone();

        let settled = loop_.settle_superseded_ci_fixes(&as_control).await;
        assert!(settled.unread, "{settled:?}");
        assert_eq!(settled.closed, 0, "{settled:?}");
    }

    /// 一条 issue 在路上会交两行：先判定、再修复。两行各自都要说清怎样算做完，
    /// 因为它们是两种不同的完成——一个是判决落库，一个是 issue 关掉。
    #[tokio::test]
    async fn both_rows_filed_for_one_issue_carry_their_own_criterion() {
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("COGNEVA_DATA_DIR", data_dir.path());
        let provider = Arc::new(MockProvider {
            issues: vec![issue(
                11,
                "The /health endpoint is slow. Expected under 50ms, actual 500ms. Reproduce: curl it.",
            )],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(Vec::new()),
            prs: vec![],
            pr_details: HashMap::new(),
        });
        let orchestrator = Arc::new(MockOrchestrator::new());
        let mut loop_ = GitHubDiscoveryLoop::new(
            provider,
            IssueTriage::rules_only(),
            config(),
            Some(orchestrator.clone()),
            None,
        );
        loop_.run_once().await.unwrap();
        std::env::remove_var("COGNEVA_DATA_DIR");

        let filed = orchestrator.criteria.lock().unwrap();
        for (kind, criteria) in filed.iter() {
            assert!(
                !criteria.is_empty(),
                "{kind} 交出去时没有判据，这一行永远关不掉"
            );
        }
        let assess = filed
            .iter()
            .find(|(kind, _)| kind == PLATFORM_AGENT_TASK)
            .expect("判定行要先交");
        assert!(
            assess.1[0].contains("判决"),
            "判定行的完成是判决落库，不是判定任务自己跑完：{}",
            assess.1[0]
        );
        let fix = filed
            .iter()
            .find(|(kind, _)| kind == "platform_issue_fix")
            .expect("fix 判决之后要交修复行");
        assert!(
            fix.1[0].contains("#11"),
            "修复行的判据要指向它要关的那条 issue：{}",
            fix.1[0]
        );
    }

    #[tokio::test]
    async fn ci_failure_dedupes_repeat_events() {
        let provider = Arc::new(MockProvider {
            issues: vec![],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(Vec::new()),
            prs: vec![],
            pr_details: HashMap::new(),
        });
        let orchestrator = Arc::new(MockOrchestrator::new());

        let mut loop_ = GitHubDiscoveryLoop::new(
            provider,
            IssueTriage::rules_only(),
            config(),
            Some(orchestrator.clone()),
            None,
        );

        assert!(loop_.process_ci_failure(ci_event(2002)).await.unwrap());
        assert!(!loop_.process_ci_failure(ci_event(2002)).await.unwrap());
        assert_eq!(orchestrator.goals.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn ci_failure_without_orchestrator_is_unsubmittable() {
        let provider = Arc::new(MockProvider {
            issues: vec![],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(Vec::new()),
            prs: vec![],
            pr_details: HashMap::new(),
        });

        let mut loop_ =
            GitHubDiscoveryLoop::new(provider, IssueTriage::rules_only(), config(), None, None);

        assert!(!loop_.process_ci_failure(ci_event(3003)).await.unwrap());
    }

    /// 一段红整段落在两次部署之间时，开机这一拍就是它唯一的入口。
    ///
    /// 上一版在这里把它们记成「已见」就再也不提：进程一小时换一代，红得比这
    /// 更密，于是这段失败永远等不到第二拍。现在开机那一批照样进
    /// `process_ci_failure`，由它问「这棵树现在红不红」——绿了自己跳过。
    #[tokio::test]
    async fn ci_polling_asks_about_a_failure_it_inherited_at_start() {
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("COGNEVA_DATA_DIR", data_dir.path());
        let provider = Arc::new(MockProvider {
            issues: vec![],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![ci_event(4001)]),
            ci_green_runs: Mutex::new(Vec::new()),
            prs: vec![],
            pr_details: HashMap::new(),
        });
        let orchestrator = Arc::new(MockOrchestrator::new());

        let mut loop_ = GitHubDiscoveryLoop::new(
            provider,
            IssueTriage::rules_only(),
            config(),
            Some(orchestrator.clone()),
            None,
        );

        loop_.run_once().await.unwrap();
        let goals = orchestrator.goals.lock().unwrap().clone();
        assert_eq!(goals.len(), 1, "开机那批失败要有人认领：{goals:?}");
        assert!(goals[0].contains("run 4001"), "{}", goals[0]);

        std::env::remove_var("COGNEVA_DATA_DIR");
    }

    /// 开机时清单里压着十几条同一个 workflow 的历史失败，要修的是同一棵树：
    /// 留最新那条，问一次，也只开一张单。
    #[tokio::test]
    async fn ci_polling_asks_once_per_workflow_for_a_backlog() {
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("COGNEVA_DATA_DIR", data_dir.path());
        let provider = Arc::new(MockProvider {
            issues: vec![],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![ci_event(4101), ci_event(4103), ci_event(4102)]),
            ci_green_runs: Mutex::new(Vec::new()),
            prs: vec![],
            pr_details: HashMap::new(),
        });
        let orchestrator = Arc::new(MockOrchestrator::new());

        let mut loop_ = GitHubDiscoveryLoop::new(
            provider,
            IssueTriage::rules_only(),
            config(),
            Some(orchestrator.clone()),
            None,
        );

        loop_.run_once().await.unwrap();
        let goals = orchestrator.goals.lock().unwrap().clone();
        assert_eq!(goals.len(), 1, "一份积压只该换回一张修复单：{goals:?}");
        assert!(
            goals[0].contains("run 4103"),
            "留下来的要是最新的那一次：{}",
            goals[0]
        );

        std::env::remove_var("COGNEVA_DATA_DIR");
    }

    #[tokio::test]
    async fn ci_polling_submits_only_new_failures() {
        // Same reason as `forbidden_label_is_skipped`: a round writes the
        // guard file at the environment's path, so it must not run while
        // another test has that path pointed at its own directory.
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let provider = Arc::new(MockProvider {
            issues: vec![],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![ci_event(5001)]),
            ci_green_runs: Mutex::new(Vec::new()),
            prs: vec![],
            pr_details: HashMap::new(),
        });
        let orchestrator = Arc::new(MockOrchestrator::new());

        let mut loop_ = GitHubDiscoveryLoop::new(
            provider.clone(),
            IssueTriage::rules_only(),
            config(),
            Some(orchestrator.clone()),
            None,
        );

        // First round files for run 5001, the only failure there is.
        loop_.run_once().await.unwrap();
        assert_eq!(orchestrator.goals.lock().unwrap().len(), 1);
        assert!(orchestrator.goals.lock().unwrap()[0].contains("run 5001"));

        // A new failure appears; the next round submits exactly one more.
        provider.ci_runs.lock().unwrap().push(ci_event(5002));
        loop_.run_once().await.unwrap();
        assert_eq!(orchestrator.goals.lock().unwrap().len(), 2);
        assert!(orchestrator.goals.lock().unwrap()[1].contains("run 5002"));

        // Polling again with the same set submits nothing.
        loop_.run_once().await.unwrap();
        assert_eq!(orchestrator.goals.lock().unwrap().len(), 2);
    }

    // --- Cross-validation (A2A) -------------------------------------------

    /// Build a temp git repo that serves as its own `origin` (bare clone),
    /// with a `cogneva/auto-bob` PR branch pushed on top of `main` — the
    /// three-dot diff `fetch_pr_diff` expects. The repo is nested under the
    /// tempdir so `../origin.git` resolves inside this test's unique dir
    /// (parallel tests must not share `/tmp`). Returns the tempdir (kept alive
    /// for the test) and the repo path to use as `git_workdir`.
    fn git_workdir_with_pr_branch() -> (tempfile::TempDir, std::path::PathBuf) {
        let workdir = tempfile::tempdir().unwrap();
        let root = workdir.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        let sh = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(&root)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {:?}: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        sh(&["init", "-q", "-b", "main", "."]);
        sh(&["config", "user.email", "t@t"]);
        sh(&["config", "user.name", "t"]);
        std::fs::write(root.join("lib.txt"), "base\n").unwrap();
        sh(&["add", "."]);
        sh(&["commit", "-q", "-m", "base"]);
        sh(&["clone", "-q", "--bare", ".", "../origin.git"]);
        sh(&["remote", "add", "origin", "../origin.git"]);
        sh(&["checkout", "-q", "-b", "cogneva/auto-bob"]);
        std::fs::write(root.join("lib.txt"), "base\nchange\n").unwrap();
        sh(&["commit", "-aq", "-m", "change"]);
        sh(&["push", "-q", "origin", "cogneva/auto-bob"]);
        sh(&["checkout", "-q", "main"]);
        let repo_path = root.clone();
        (workdir, repo_path)
    }

    fn cv_pr(number: u64, author: &str, bot_handle: &str) -> PlatformPullRequest {
        PlatformPullRequest {
            number,
            title: format!("bot change {number}"),
            url: format!("https://example.com/pr/{number}"),
            state: "open".into(),
            head_branch: "cogneva/auto-bob".into(),
            base_branch: "main".into(),
            body: format!("<!-- cogneva-bot-meta -->\nbot: {bot_handle}\nenv: prod\n"),
            author: author.into(),
            labels: vec![crate::cross_validation::CROSS_VALIDATION_LABEL.into()],
        }
    }

    fn cv_detail(number: u64, head_sha: &str) -> PullRequestDetail {
        PullRequestDetail {
            number,
            title: format!("bot change {number}"),
            url: format!("https://example.com/pr/{number}"),
            state: "open".into(),
            labels: vec![crate::cross_validation::CROSS_VALIDATION_LABEL.into()],
            changed_lines: 2,
            affected_files: vec!["crates/x/src/lib.rs".into()],
            ci_passed: None,
            review_requested: false,
            head_sha: head_sha.into(),
            created_at: Utc::now(),
        }
    }

    /// Config with a PR workdir and a stable instance identity (handle derived
    /// from the fingerprint, never hard-coded).
    fn cv_config(workdir: &std::path::Path) -> GitHubIntegrationConfig {
        let mut cfg = config();
        cfg.git_workdir = workdir.display().to_string();
        cfg.bot_identity.fingerprint =
            Some("a3f9d2c1a3f9d2c1a3f9d2c1a3f9d2c1a3f9d2c1a3f9d2c1a3f9d2c1a3f9d2c1".into());
        cfg
    }

    #[tokio::test]
    async fn cross_validation_posts_verdict_for_external_pr() {
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("COGNEVA_DATA_DIR", data_dir.path());
        let (_workdir_tmp, workdir) = git_workdir_with_pr_branch();
        let cfg = cv_config(&workdir);
        let own_handle = cfg.bot_identity.instance().unwrap().handle;

        let head_sha = "deadbeefcafebabe000000000000000000000031";
        let provider = Arc::new(MockProvider {
            issues: vec![],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(Vec::new()),
            prs: vec![cv_pr(31, "cogneva-bot", "Bob#b81c0e9f")],
            pr_details: HashMap::from([(31u64, cv_detail(31, head_sha))]),
        });
        let orchestrator = Arc::new(MockOrchestrator::new());
        let mut loop_ = GitHubDiscoveryLoop::new(
            provider.clone(),
            IssueTriage::rules_only(),
            cfg,
            Some(orchestrator.clone()),
            None,
        );

        // Round 1: the external bot PR is submitted for validation; no comment
        // until the sandbox task finishes. Clone under the lock so no guard is
        // held across the next await (std Mutex is not async-aware).
        loop_.run_once().await.unwrap();
        let types = orchestrator.task_types.lock().unwrap().clone();
        assert!(
            types
                .iter()
                .any(|t| t == crate::cross_validation::CROSS_VALIDATE_TASK_KIND),
            "cross-validation task should be submitted; got {types:?}"
        );
        assert!(provider.comments.lock().unwrap().is_empty());

        // Round 2: the task reports a pass verdict → one verdict comment.
        loop_.run_once().await.unwrap();
        let comments = provider.comments.lock().unwrap().clone();
        let cv: Vec<&(u64, String)> = comments.iter().filter(|(n, _)| *n == 31).collect();
        assert_eq!(
            cv.len(),
            1,
            "one verdict comment on PR 31; got {comments:?}"
        );
        assert!(
            cv[0].1.contains("cogneva-cv"),
            "comment carries the dedup marker"
        );
        assert!(cv[0].1.contains("Verdict: PASS"));
        assert!(cv[0].1.contains(&own_handle));

        // Round 3: the validated head is skipped and the comment not duplicated.
        loop_.run_once().await.unwrap();
        assert_eq!(
            provider
                .comments
                .lock()
                .unwrap()
                .iter()
                .filter(|(n, _)| *n == 31)
                .count(),
            1
        );

        std::env::remove_var("COGNEVA_DATA_DIR");
    }

    /// 收在途任务的那一读问不上来时，这张 PR 留在在途表里：`continue` 是同一个
    /// 动作，但判词不一样——不读的话，一次读失败与「这一行不在了」在日志里同形，
    /// 而后者会让这张 PR 永远没人再收。
    #[tokio::test]
    async fn a_cross_validation_task_that_cannot_be_read_stays_in_flight() {
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("COGNEVA_DATA_DIR", data_dir.path());
        let (_workdir_tmp, workdir) = git_workdir_with_pr_branch();
        let cfg = cv_config(&workdir);
        let head_sha = "deadbeefcafebabe000000000000000000000032";
        let provider = Arc::new(MockProvider {
            issues: vec![],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(Vec::new()),
            prs: vec![cv_pr(32, "cogneva-bot", "Bob#b81c0e9f")],
            pr_details: HashMap::from([(32u64, cv_detail(32, head_sha))]),
        });
        let orchestrator = Arc::new(MockOrchestrator::new());
        let mut loop_ = GitHubDiscoveryLoop::new(
            provider.clone(),
            IssueTriage::rules_only(),
            cfg,
            Some(orchestrator.clone()),
            None,
        );

        // 第一轮把它交出去，在途表里有它了。
        loop_.run_once().await.unwrap();
        let task_id = loop_
            .cv_inflight
            .get(&32)
            .expect("第一轮该把它交出去")
            .task_id
            .clone();

        // 第二轮收不回来：那一行读不到。
        orchestrator.with_unreadable_id(&task_id);
        loop_.run_once().await.unwrap();
        assert!(
            loop_.cv_inflight.contains_key(&32),
            "读不到不是「不在了」：它还得留在在途表里，等下一轮再收"
        );
        assert!(
            !provider
                .comments
                .lock()
                .unwrap()
                .iter()
                .any(|(n, _)| *n == 32),
            "没读到判词就不该有判词评论"
        );
        std::env::remove_var("COGNEVA_DATA_DIR");
    }

    #[tokio::test]
    async fn cross_validation_skips_self_pr_and_unlabeled_pr() {
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("COGNEVA_DATA_DIR", data_dir.path());
        let (_workdir_tmp, workdir) = git_workdir_with_pr_branch();
        let cfg = cv_config(&workdir);
        let own_handle = cfg.bot_identity.instance().unwrap().handle;

        // PR 32 carries this instance's own meta handle; PR 33 is a bot PR
        // without the cross-validation label.
        let mut self_pr = cv_pr(32, "cogneva-bot", &own_handle);
        self_pr.head_branch = "cogneva/auto-self".into();
        let mut unlabeled = cv_pr(33, "cogneva-bot", "Bob#b81c0e9f");
        unlabeled.labels = vec![];
        let provider = Arc::new(MockProvider {
            issues: vec![],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(Vec::new()),
            prs: vec![self_pr, unlabeled],
            pr_details: HashMap::from([
                (
                    32u64,
                    cv_detail(32, "aaaa000000000000000000000000000000000032"),
                ),
                (
                    33u64,
                    cv_detail(33, "bbbb000000000000000000000000000000000033"),
                ),
            ]),
        });
        let orchestrator = Arc::new(MockOrchestrator::new());
        let mut loop_ = GitHubDiscoveryLoop::new(
            provider,
            IssueTriage::rules_only(),
            cfg,
            Some(orchestrator.clone()),
            None,
        );
        loop_.run_once().await.unwrap();
        let types = orchestrator.task_types.lock().unwrap();
        assert!(
            !types
                .iter()
                .any(|t| t == crate::cross_validation::CROSS_VALIDATE_TASK_KIND),
            "own-instance and unlabeled PRs must not be validated; got {types:?}"
        );

        std::env::remove_var("COGNEVA_DATA_DIR");
    }

    #[tokio::test]
    async fn cross_validation_dormant_without_orchestrator_or_workdir() {
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("COGNEVA_DATA_DIR", data_dir.path());
        let (_workdir_tmp, workdir) = git_workdir_with_pr_branch();

        // No orchestrator: the loop must stay quiet and not panic.
        let provider = Arc::new(MockProvider {
            issues: vec![],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(Vec::new()),
            prs: vec![cv_pr(41, "cogneva-bot", "Bob#b81c0e9f")],
            pr_details: HashMap::from([(
                41u64,
                cv_detail(41, "cccc000000000000000000000000000000000041"),
            )]),
        });
        let mut dormant = GitHubDiscoveryLoop::new(
            provider.clone(),
            IssueTriage::rules_only(),
            cv_config(&workdir),
            None,
            None,
        );
        dormant.run_once().await.unwrap();

        // Orchestrator present but no PR workdir configured: still dormant.
        let orchestrator = Arc::new(MockOrchestrator::new());
        let mut no_workdir = GitHubDiscoveryLoop::new(
            provider,
            IssueTriage::rules_only(),
            config(),
            Some(orchestrator.clone()),
            None,
        );
        no_workdir.run_once().await.unwrap();
        assert!(
            !orchestrator
                .task_types
                .lock()
                .unwrap()
                .iter()
                .any(|t| t == crate::cross_validation::CROSS_VALIDATE_TASK_KIND),
            "cross-validation must stay dormant without a configured workdir"
        );

        std::env::remove_var("COGNEVA_DATA_DIR");
    }

    #[tokio::test]
    async fn cross_validation_fail_verdict_comments_fail() {
        let _guard = crate::identity::ENV_LOCK.lock().await;
        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("COGNEVA_DATA_DIR", data_dir.path());
        let (_workdir_tmp, workdir) = git_workdir_with_pr_branch();

        let head_sha = "eedbeefcafebabe00000000000000000000000051";
        let provider = Arc::new(MockProvider {
            issues: vec![],
            comments: Mutex::new(vec![]),
            ci_logs: vec![],
            ci_runs: Mutex::new(vec![]),
            ci_green_runs: Mutex::new(Vec::new()),
            prs: vec![cv_pr(51, "cogneva-bot", "Bob#b81c0e9f")],
            pr_details: HashMap::from([(51u64, cv_detail(51, head_sha))]),
        });
        let orchestrator = Arc::new(MockOrchestrator::new().with_cv_verdict(serde_json::json!({
            "verdict": "fail",
            "summary": "cargo test: 2 failures in cog-core",
            "tests": "cargo test: 510 passed, 2 failed",
            "eval": "not applicable",
        })));
        let mut loop_ = GitHubDiscoveryLoop::new(
            provider.clone(),
            IssueTriage::rules_only(),
            cv_config(&workdir),
            Some(orchestrator),
            None,
        );
        loop_.run_once().await.unwrap();
        loop_.run_once().await.unwrap();

        let comments = provider.comments.lock().unwrap();
        let cv: Vec<&(u64, String)> = comments.iter().filter(|(n, _)| *n == 51).collect();
        assert_eq!(cv.len(), 1);
        assert!(cv[0].1.contains("Verdict: FAIL"));
        assert!(cv[0].1.contains("2 failures"));

        std::env::remove_var("COGNEVA_DATA_DIR");
    }

    #[tokio::test]
    async fn assess_verdicts_roundtrip_through_restart() {
        let dir = std::env::temp_dir().join(format!(
            "verdicts-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("assess-verdicts.json");
        let decision = TriageDecision::Fix {
            priority: 2,
            rationale: "clear bug report".into(),
        };
        {
            let mut store = AssessVerdicts {
                loaded: false,
                map: HashMap::new(),
                path: path.clone(),
            };
            store.ensure_loaded().await;
            store.map.insert(
                "intent-assess-github-issue-7-abc".to_string(),
                StoredVerdict {
                    decision: decision.clone(),
                    judged_at: Utc::now(),
                },
            );
            store.persist().await;
        }
        // "Restart": a fresh store over the same file must serve the verdict.
        let mut reopened = AssessVerdicts {
            loaded: false,
            map: HashMap::new(),
            path: path.clone(),
        };
        reopened.ensure_loaded().await;
        assert_eq!(
            reopened
                .map
                .get("intent-assess-github-issue-7-abc")
                .map(|v| &v.decision),
            Some(&decision)
        );
        cog_core::ignore_lost!(tokio::fs::remove_dir_all(&dir).await);
    }

    #[tokio::test]
    async fn assess_verdicts_corrupt_file_starts_fresh() {
        let dir = std::env::temp_dir().join(format!(
            "verdicts-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        tokio::fs::create_dir_all(&dir).await.unwrap();
        let path = dir.join("assess-verdicts.json");
        tokio::fs::write(&path, "{not json").await.unwrap();
        let mut store = AssessVerdicts {
            loaded: false,
            map: HashMap::new(),
            path: path.clone(),
        };
        store.ensure_loaded().await;
        assert!(store.map.is_empty());
        cog_core::ignore_lost!(tokio::fs::remove_dir_all(&dir).await);
    }

    #[test]
    fn verdict_prefix_parses_assess_id_shape() {
        assert_eq!(
            intent_verdict_prefix("intent-assess-github-issue-7-0123456789abcdef"),
            Some("intent-assess-github-issue-7-".to_string())
        );
        assert_eq!(
            intent_verdict_prefix("intent-assess-gitee-pr-42-deadbeefcafe1234"),
            Some("intent-assess-gitee-pr-42-".to_string())
        );
        // Outside the assess id shape: untouched by supersede and reaping.
        assert_eq!(intent_verdict_prefix("some-other-task-7"), None);
        assert_eq!(
            intent_verdict_prefix("intent-assess-github-issue-7-short"),
            None
        );
        assert_eq!(intent_verdict_prefix("no-dash"), None);
    }

    #[test]
    fn listings_at_page_cap_are_not_provably_complete() {
        // A listing that filled the provider page may be truncated; the open
        // set cannot be trusted, so reaping must be skipped this round.
        assert!(!listings_complete(PROVIDER_LIST_PAGE_SIZE, 0));
        assert!(!listings_complete(0, PROVIDER_LIST_PAGE_SIZE));
        assert!(!listings_complete(
            PROVIDER_LIST_PAGE_SIZE,
            PROVIDER_LIST_PAGE_SIZE
        ));
        assert!(listings_complete(PROVIDER_LIST_PAGE_SIZE - 1, 3));
        assert!(listings_complete(0, 0));
    }

    /// 一份自报「翻完了每一页」与一份只读一页的 provider：前者几百条意图也是
    /// 完整名单，后者撞上单页上限就只能按截断算。这个区分是 reap 闸的全部意义
    /// 所在——翻页之后还按条数猜，仓库一过 100 个开放意图就永远 reap 不了。
    struct ListingScope {
        every_page: bool,
    }

    #[async_trait::async_trait]
    impl CodePlatformProvider for ListingScope {
        fn lists_every_page(&self) -> bool {
            self.every_page
        }
        async fn list_open_issues(&self) -> Result<Vec<PlatformIssue>> {
            Ok(Vec::new())
        }
        async fn create_pull_request(
            &self,
            _req: CreatePullRequest,
        ) -> Result<PlatformPullRequest> {
            unimplemented!()
        }
        async fn comment_on_issue(&self, _issue_number: u64, _body: String) -> Result<()> {
            unimplemented!()
        }
        async fn merge_pull_request(&self, _pr_number: u64, _sha: String) -> Result<()> {
            unimplemented!()
        }
        async fn get_pull_request(&self, _pr_number: u64) -> Result<PullRequestDetail> {
            unimplemented!()
        }
    }

    #[test]
    fn a_provider_that_reads_every_page_is_complete_at_any_count() {
        let paged = ListingScope { every_page: true };
        assert!(listing_is_complete(&paged, 500, 300));
        assert!(listing_is_complete(&paged, PROVIDER_LIST_PAGE_SIZE, 0));

        let one_page = ListingScope { every_page: false };
        assert!(listing_is_complete(&one_page, 3, 0));
        assert!(!listing_is_complete(&one_page, PROVIDER_LIST_PAGE_SIZE, 0));
    }

    #[test]
    fn supersede_eviction_keeps_latest_content_state_per_intent() {
        let mut store = AssessVerdicts::default();
        let fix = || TriageDecision::Fix {
            priority: 1,
            rationale: "r".into(),
        };
        store.upsert(
            "intent-assess-github-issue-7-aaaaaaaaaaaaaaaa".into(),
            fix(),
        );
        store.upsert(
            "intent-assess-github-issue-8-bbbbbbbbbbbbbbbb".into(),
            fix(),
        );
        // Issue 7 content changed: the new hash supersedes the old entry.
        store.upsert(
            "intent-assess-github-issue-7-cccccccccccccccc".into(),
            fix(),
        );
        assert_eq!(store.map.len(), 2);
        assert!(!store
            .map
            .contains_key("intent-assess-github-issue-7-aaaaaaaaaaaaaaaa"));
        assert!(store
            .map
            .contains_key("intent-assess-github-issue-7-cccccccccccccccc"));
        assert!(store
            .map
            .contains_key("intent-assess-github-issue-8-bbbbbbbbbbbbbbbb"));
    }

    #[test]
    fn reap_closed_drops_verdicts_of_closed_intents() {
        let mut store = AssessVerdicts::default();
        let skip = || TriageDecision::Skip { reason: "r".into() };
        store.upsert(
            "intent-assess-github-issue-7-aaaaaaaaaaaaaaaa".into(),
            skip(),
        );
        store.upsert(
            "intent-assess-github-issue-8-bbbbbbbbbbbbbbbb".into(),
            skip(),
        );
        store.upsert("intent-assess-github-pr-3-cccccccccccccccc".into(), skip());
        store.map.insert(
            "unrelated-key".to_string(),
            StoredVerdict {
                decision: skip(),
                judged_at: Utc::now(),
            },
        );
        // Only issue 7 is still open.
        let open: std::collections::HashSet<String> = ["intent-assess-github-issue-7-".to_string()]
            .into_iter()
            .collect();
        assert_eq!(store.reap_closed(&open), 2);
        assert_eq!(store.map.len(), 2);
        assert!(store
            .map
            .contains_key("intent-assess-github-issue-7-aaaaaaaaaaaaaaaa"));
        assert!(store.map.contains_key("unrelated-key"));
    }

    /// The name of every test that runs a round without taking the process-wide
    /// state directory for itself.
    ///
    /// A round both reads and writes `discovery-guards.json` under the state
    /// directory, and that directory comes from a process-wide environment
    /// variable. Two tests running at once therefore write the same file: one
    /// of them loses the answers it just recorded, or inherits the other's
    /// guards. The symptom is a test that is green on its own and red under
    /// `cargo test` -- the worst kind, because the next person reads it as
    /// flakiness and reruns it.
    fn tests_running_a_round_without_the_lock(source: &str) -> Vec<String> {
        let Some(tests_module) = source.find("pub(crate) mod tests {") else {
            return Vec::new();
        };
        let mut offenders = Vec::new();
        for chunk in source[tests_module..].split("#[tokio::test]").skip(1) {
            if !chunk.contains(".run_once(") || chunk.contains("ENV_LOCK") {
                continue;
            }
            let name: String = chunk
                .find("async fn ")
                .map(|at| &chunk[at + "async fn ".len()..])
                .unwrap_or("")
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            offenders.push(name);
        }
        offenders
    }

    /// Reads this file's own source rather than running the rounds: a run that
    /// loses its file another way still has to be red, and the check has to be
    /// red *before* the flake is observed, on the commit that introduces it.
    #[test]
    fn a_test_that_runs_a_round_holds_the_state_directory() {
        let offenders = tests_running_a_round_without_the_lock(include_str!("discovery_loop.rs"));
        assert!(
            offenders.is_empty(),
            "these tests run a round without ENV_LOCK and a tempdir, so they will \
             overwrite another test's discovery-guards.json: {offenders:?}"
        );
    }

    /// The gate above is only worth its line if it can go red.
    ///
    /// The attribute is assembled from two pieces so this fixture does not
    /// itself look like a test to the scanner, which reads raw text.
    #[test]
    fn the_state_directory_gate_names_a_test_that_forgets_it() {
        let attr = concat!("#[tokio::", "test]");
        let source = format!(
            "pub(crate) mod tests {{\n\
             {attr}\n\
             async fn forgets() {{\n    \
             loop_.run_once().await;\n}}\n\
             {attr}\n\
             async fn remembers() {{\n    \
             let _g = ENV_LOCK.lock();\n    \
             loop_.run_once().await;\n}}\n"
        );
        assert_eq!(
            tests_running_a_round_without_the_lock(&source),
            vec!["forgets".to_string()]
        );
    }
}
