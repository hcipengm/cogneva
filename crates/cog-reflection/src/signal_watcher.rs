//! Self-discovery signal watcher — the producer side of system self-discovery.
//!
//! Evolution inputs are not only external intents (issues/PRs); the system
//! must also discover its own problems. This watcher polls orchestrator task
//! state and the durable submission store, and turns five classes of signals
//! into internal evolution intents submitted through the main flow
//! (`evolution_mode=generate_change`):
//!
//! 1. **Failure recurrence**: self-evolution tasks failing with the same
//!    error signature over and over mean a systematic defect, not bad luck.
//! 2. **Queue backlog**: pending/scheduled piling up means the pipeline is
//!    stalled somewhere — itself a defect worth an intent.
//! 3. **Periodic self-audit**: a cadence-gated intent asking a squad to audit
//!    the own repository (hardcoded secrets, weak defaults, injection
//!    surface) — runtime reflection cannot see static code properties.
//! 4. **Persisted alerts**: firing rows in the alert state machine (infra
//!    watcher, supervisor bridge) are faults something already judged
//!    alert-worthy. The complete firing set becomes one fixed batch keyed by its
//!    dedup keys, so a flood of alert rows is repaired together rather than one
//!    task at a time.
//! 5. **Taste intents**: judgements submitted from outside the pipeline
//!    (whether a claimed result holds up, which direction is worth more, what
//!    the standard of good should be). This is the one channel here whose
//!    input does not come from the system's own state, and it is the reason
//!    the other four cannot stand in for it: they all say where it hurts, and
//!    none of them says where to go. Its input is also the one that can be
//!    absent for a reason no reading here can see — nobody submitted anything
//!    — so a quiet channel means nobody spoke, not that nothing is valuable.
//!
//! Every intent carries a deterministic id, which lets the watcher ask the
//! task store whether the signal is already in hand before submitting: the
//! orchestrator raises on a duplicate id rather than skipping it, so the
//! idempotence has to live here. A task still running is left alone (and
//! spends no cooldown, so a later failure is noticed on the next tick, not a
//! whole cooldown later); a task that failed while its signal persists is
//! re-driven; a task that finished while its signal persists holds the id for
//! work that is over, so the row is cleared and the signal filed again — the
//! store keeps finished rows for two cooldowns, and without this the signal
//! would wait out that whole retention before anything looked at it again; a
//! task that never reached the orchestrator spends no cooldown either, so the
//! next tick retries instead of the signal going quiet.
//!
//! Only the process that owns the change-execution role runs this loop. The
//! plugin table is loaded whole by every deployment, and producing intents is
//! an outward side effect: a control plane doing it too submits every signal
//! twice, and the loser only learns of it as a duplicate-task error.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tracing::{debug, info, warn};

use cog_core::{
    OrchestratorControl, Task, TaskStatus, TaskType, EVOLUTION_MODE_GENERATE_CHANGE,
    INPUT_EVOLUTION_MODE,
};

use crate::signal_readings::{SignalOutcome, SignalWatcherReadings};

/// Watcher configuration, loaded from `self_evolution.signal_watcher` in
/// cogneva.json with env overrides; missing section falls back to defaults.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SignalWatcherConfig {
    /// Master switch.
    pub enabled: bool,
    /// Poll interval (seconds). 声明的值原样生效；0 秒在加载时点名拒绝
    /// （那是忙等，不是一个节拍）。
    pub poll_interval_secs: u64,
    /// Same-signature failures within the window that trigger an intent.
    pub failure_recurrence_threshold: usize,
    /// Window (seconds) for counting recurring failures.
    pub failure_window_secs: i64,
    /// Pending+Scheduled count that counts as a backlog anomaly.
    pub backlog_threshold: usize,
    /// Minimum seconds before the same signal is re-reported.
    pub report_cooldown_secs: i64,
    /// Self-audit cadence (seconds); 0 disables the audit channel.
    pub self_audit_interval_secs: i64,
    /// Channel 4: turn persisted firing alerts into intents. Persisted
    /// alerts are how infrastructure and gateway faults surface to
    /// self-discovery — without this channel they page nobody.
    pub alert_channel_enabled: bool,
    /// Channel 5: turn taste intents submitted from outside the pipeline into
    /// intents. This is the only channel here that carries a judgement of
    /// value rather than a defect.
    ///
    /// It carries only what someone stated, so a deployment where nobody
    /// submits has no signal on it — and nothing on this channel can tell that
    /// from having nothing to say. It therefore cannot be a system's only
    /// taste source: the judgements it cannot reach are the ones nobody has
    /// put into words yet, which are exactly the ones worth finding.
    pub taste_channel_enabled: bool,
    /// Max taste submissions acted on per tick (flood guard).
    pub taste_channel_max_per_tick: usize,
    /// Channel 6: 属主在对话里说的话。它是这条流水线上唯一一种「有人指名要什么」
    /// 的输入：别的通道都只能在系统自己身上发现哪里疼，只有这一条带来了外面的人
    /// 想要的东西。
    ///
    /// 它按批接手而不是按句：一段对话里大多数句子是回答或追问，不是活；把每一句
    /// 都派成一条待办，等于让使用者每说一句就花掉一个 squad。判「哪几句是活」的
    /// 那一次判断由接手的那条待办的 planner 一起做——它本来就要读这段原文。
    pub intent_channel_enabled: bool,
    /// Max chat intents quoted into one triage task per tick (flood guard).
    pub intent_channel_max_per_tick: usize,
}

/// 一拍最多处理几条信号：告警通道与口味通道问的是同一件事（一拍的处理时长要
/// 短于下一拍到点），所以两处读同一个数——各写一个 5，改一处另一处不懂。
// cap: fixed — 由一拍的处理时长定：处理完这一批要早于下一拍到点
// keep: 删掉后一拍要处理的信号无界，处理不完就拖到下一拍之后；由「处理完这一批要早于下一拍到点」兜住
// not-a-bound: 单位换算（定义性常量：改它只改单位，不改任何阈值行为）
const MAX_SIGNALS_PER_TICK: usize = 5;

/// 同一类失败连着出现几次才算「重现」：一次是抖动，连着几次才是判据。
// cap: fixed — 由同类失败的到达率定：抖动会自己消失，真问题会连着来
// keep: 删掉后一次抖动就被读成真问题，告警被常态噪声占满；由「抖动会自己消失、真问题连着来」兜住
const FAILURE_RECURRENCE_THRESHOLD: usize = 3;

/// 积压深到什么程度才值得报：它问的是「几拍排得完」，所以随一拍的吞吐走。
// cap: fixed — 由一拍排得动的条数定：积压超过几拍的量才报
// keep: 删掉后几拍的积压就报，告警被正常的排队占满；由「积压超过几拍的量才报」兜住
const BACKLOG_THRESHOLD: usize = 100;

impl Default for SignalWatcherConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            poll_interval_secs: (5 * cog_core::day::SECONDS_PER_MINUTE) as u64,
            failure_recurrence_threshold: FAILURE_RECURRENCE_THRESHOLD,
            failure_window_secs: cog_core::day::SECONDS_PER_HOUR,
            backlog_threshold: BACKLOG_THRESHOLD,
            report_cooldown_secs: cog_core::day::SECONDS_PER_DAY,
            self_audit_interval_secs: cog_core::day::SECONDS_PER_WEEK,
            alert_channel_enabled: true,
            taste_channel_enabled: true,
            taste_channel_max_per_tick: MAX_SIGNALS_PER_TICK,
            intent_channel_enabled: true,
            intent_channel_max_per_tick: MAX_SIGNALS_PER_TICK,
        }
    }
}

impl SignalWatcherConfig {
    /// 从 cogneva.json 的 `self_evolution.signal_watcher` 段加载，再叠加
    /// env 覆盖。文件或段缺失时返回 Default；段存在但解析失败、或 env
    /// 值非法时返回 Err——配置写错必须响亮失败。
    pub fn load() -> cog_core::SFResult<Self> {
        let path = cog_core::paths::config_file();
        let mut cfg = match std::fs::read_to_string(&path) {
            Ok(text) => {
                let root: serde_json::Value = serde_json::from_str(&text)
                    .map_err(|e| cog_core::SFError::Config(format!("{path}: {e}")))?;
                match root.pointer("/self_evolution/signal_watcher") {
                    Some(section) => serde_json::from_value(section.clone()).map_err(|e| {
                        cog_core::SFError::Config(format!(
                            "{path} self_evolution.signal_watcher: {e}"
                        ))
                    })?,
                    None => Self::default(),
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => return Err(cog_core::SFError::Config(format!("{path}: {e}"))),
        };
        if let Ok(v) = std::env::var("COGNEVA_SIGNAL_WATCHER_ENABLED") {
            cfg.enabled = matches!(v.as_str(), "1" | "true" | "yes" | "on");
        }
        if let Ok(v) = std::env::var("COGNEVA_SIGNAL_WATCHER_POLL_SECS") {
            cfg.poll_interval_secs = v.parse().map_err(|_| {
                cog_core::SFError::Config(format!("COGNEVA_SIGNAL_WATCHER_POLL_SECS: {v}"))
            })?;
        }
        if let Ok(v) = std::env::var("COGNEVA_SELF_AUDIT_INTERVAL_SECS") {
            cfg.self_audit_interval_secs = v.parse().map_err(|_| {
                cog_core::SFError::Config(format!("COGNEVA_SELF_AUDIT_INTERVAL_SECS: {v}"))
            })?;
        }
        crate::config::declared_cadence(
            "self_evolution.signal_watcher.poll_interval_secs",
            cfg.poll_interval_secs,
        )?;
        Ok(cfg)
    }
}

/// Persisted watcher guards (`$COGNEVA_DATA_DIR/self-signal-guards.json`):
/// when each signal key was last reported, and the last self-audit time.
/// Without persistence a pod restart would re-report every active signal.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct SignalGuardState {
    /// signal key → last report time.
    #[serde(default)]
    reported: HashMap<String, DateTime<Utc>>,
    /// Last self-audit submission time.
    #[serde(default)]
    last_audit: Option<DateTime<Utc>>,
}

fn state_path() -> PathBuf {
    let dir = cog_core::paths::data_dir();
    PathBuf::from(dir).join("self-signal-guards.json")
}

async fn load_state() -> SignalGuardState {
    match tokio::fs::read_to_string(state_path()).await {
        Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
        Err(_) => SignalGuardState::default(),
    }
}

async fn save_state(state: &SignalGuardState) {
    let path = state_path();
    if let Some(parent) = path.parent() {
        cog_core::ignore_lost!(tokio::fs::create_dir_all(parent).await);
    }
    if let Ok(text) = serde_json::to_string_pretty(state) {
        cog_core::ignore_lost!(tokio::fs::write(&path, text).await);
    }
}

/// Drop the guard entries whose cooldown has already elapsed, and say how many
/// went.
///
/// An entry means one thing only: this key may not be reported again before
/// `last + cooldown`. A key that is absent and a key whose cooldown has elapsed
/// are answered identically by [`cooldown_elapsed`], so reclaiming them changes
/// no decision this store takes -- which is what makes it safe to do without
/// touching the check.
///
/// What it changes is the store's size, and that is the reason it exists. An
/// alert key carries the labels that identify its instance, and for most rules
/// those include the pod it was observed on. A rollout therefore leaves behind
/// entries naming a pod that will never be seen again, and this store had no
/// reclaimer: it only ever grew, so its size said nothing about how much was
/// actually being suppressed, and a key that can no longer match was
/// indistinguishable from one still holding a signal back.
fn prune_elapsed(state: &mut SignalGuardState, cooldown_secs: i64, now: DateTime<Utc>) -> usize {
    let before = state.reported.len();
    state
        .reported
        .retain(|_, last| (now - *last).num_seconds() < cooldown_secs);
    before - state.reported.len()
}

/// True when `key` was never reported or its cooldown elapsed. Pure check: the
/// report is recorded by [`report_outcome`] only once an intent actually
/// landed, so a submission that never reached the orchestrator is retried on
/// the next tick instead of being silenced for a whole cooldown.
fn cooldown_elapsed(
    state: &SignalGuardState,
    key: &str,
    cooldown_secs: i64,
    now: DateTime<Utc>,
) -> bool {
    match state.reported.get(key) {
        Some(last) => (now - *last).num_seconds() >= cooldown_secs,
        None => true,
    }
}

/// Why a row the sweep retires is retired.
///
/// The cancelled row keeps no other trace -- it never ran, so there is no
/// result and no failure -- and this text is what a reader of the graph is
/// left with when asking why work disappeared.
const CLEARED_ALERT_REASON: &str =
    "the alert this row was filed for is no longer firing and the row \
     never started: the condition it was filed for is gone, so it is retired rather than run";

/// Why a legacy one-alert row is retired once the fixed batch owns the channel.
const SUPERSEDED_ALERT_REASON: &str =
    "fixed firing-alert batch replaced this one-alert row; the batch carries the complete lossless snapshot";

/// The face the alert behind this signal declared, if it declared one.
///
/// An alert row says which face moves when it fires — that is the cell the
/// ownership reading answers "who is this for" from. The work filed here is the
/// fix for that alert, so it belongs to the same face; dropping the cell at this
/// hop makes everything downstream faceless. Measured on 2026-11-03: the two
/// firing `decomposition_wbs` rows came off `signal:persisted_alert/...` goals
/// that had been filed without one, so the ownership reading could only say
/// `no_face` about work whose alert had named its face all along.
///
/// Empty is not a face name: it would read as a face called "", which the roster
/// has no row for. Absent and blank both mean "this signal declared no face".
fn alert_face(detail: &serde_json::Value) -> Option<String> {
    detail
        .get("labels")?
        .get(cog_core::ALERT_FACE_LABEL)?
        .as_str()
        .map(str::trim)
        .filter(|face| !face.is_empty())
        .map(str::to_string)
}

/// Normalize a task error into a recurrence signature: same root cause must
/// map to the same signature regardless of run ids, numbers, timestamps.
fn error_signature(error: &str) -> String {
    let first_line = error.lines().next().unwrap_or("").trim();
    let mut sig = String::with_capacity(first_line.len());
    let mut last_space = true;
    for ch in first_line.chars() {
        if ch.is_ascii_digit() {
            if !last_space {
                sig.push(' ');
                last_space = true;
            }
            continue;
        }
        if ch.is_whitespace() {
            if !last_space {
                sig.push(' ');
            }
            last_space = true;
            continue;
        }
        sig.push(ch.to_ascii_lowercase());
        last_space = false;
    }
    let sig = sig.trim().to_string();
    let sig = if sig.is_empty() { "unknown" } else { &sig };
    sig.chars().take(80).collect()
}

fn short_hash(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest[..8].iter().map(|b| format!("{b:02x}")).collect()
}

/// Where the retired one-alert work ids start, so the sweep that retires
/// legacy rows still recognises them after the fixed batch owns the channel.
const ALERT_TASK_PREFIX: &str = "self-signal-alert-";

/// Whether `task_id` is a retired one-alert row.
///
/// The prefix alone is not enough. Other channels that raise alerts file
/// under names of their own that share it (`self-signal-alert-pool-<round>`),
/// and those are keyed on something the firing list does not name, so a sweep
/// matching the prefix would read every one of them as work whose alert had
/// cleared. The sixteen hex digits after the prefix are the shape, and they
/// are the hash of the dedup key the firing list does name.
fn is_alert_work(task_id: &str) -> bool {
    task_id
        .strip_prefix(ALERT_TASK_PREFIX)
        .is_some_and(|tail| tail.len() == 16 && tail.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// 一批 firing 告警共用的固定任务。批由完整 firing 集合的 dedup_key 集合决定；
/// 同一集合永远落到同一个任务 id，不再按时间或轮次生成新 id。
const ALERT_BATCH_TASK_PREFIX: &str = "self-signal-alert-batch-";

fn alert_batch_keys(alerts: &[cog_core::PersistedAlert]) -> Vec<String> {
    let mut keys: Vec<String> = alerts
        .iter()
        .map(|alert| alert.dedup_key.trim().to_string())
        .filter(|key| !key.is_empty())
        .collect();
    keys.sort();
    keys.dedup();
    keys
}

fn alert_batch_task_id(keys: &[String]) -> String {
    let mut canonical = keys.to_vec();
    canonical.sort();
    canonical.dedup();
    format!(
        "{ALERT_BATCH_TASK_PREFIX}{}",
        short_hash(&canonical.join("\n"))
    )
}

fn alert_batch_signal_key(task_id: &str) -> String {
    format!("alert-batch:{task_id}")
}

fn is_alert_batch_work(task_id: &str) -> bool {
    task_id
        .strip_prefix(ALERT_BATCH_TASK_PREFIX)
        .is_some_and(|tail| tail.len() == 16 && tail.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// 任务固定下来的 dedup_key 集合。新批次只读 `alert_dedup_keys`；旧的一告警
/// 一任务行仍可从 `input.signal.dedup_key` 读出最后一个键，用于清空后的退休，
/// 不再用它创建新任务。
pub(crate) fn alert_task_keys(task: &Task) -> Vec<String> {
    if let Some(items) = task
        .input
        .get("alert_dedup_keys")
        .and_then(|value| value.as_array())
    {
        let mut keys: Vec<String> = items
            .iter()
            .filter_map(|value| value.as_str())
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .map(str::to_string)
            .collect();
        keys.sort();
        keys.dedup();
        return keys;
    }
    task.input
        .get(cog_core::INPUT_SIGNAL)
        .and_then(|signal| signal.get("dedup_key"))
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(|key| vec![key.to_string()])
        .unwrap_or_default()
}

fn cleared_alert_work_batches<'a>(
    tasks: &'a [Task],
    firing_keys: &HashSet<String>,
) -> Vec<&'a Task> {
    tasks
        .iter()
        .filter(|task| matches!(task.status, TaskStatus::Pending | TaskStatus::Scheduled))
        .filter(|task| is_alert_batch_work(&task.id) || is_alert_work(&task.id))
        // A submitted change or a waiting verification already owns durable
        // work. The batch clearing must not erase the evidence of that work;
        // the verifier closes it against the current firing set.
        .filter(|task| !alert_task_produced_change(task) && task.completion_review().is_none())
        .filter(|task| {
            let keys = alert_task_keys(task);
            !keys.is_empty() && keys.iter().all(|key| !firing_keys.contains(key))
        })
        .collect()
}

fn alert_task_produced_change(task: &Task) -> bool {
    !task.change_ids().is_empty()
}

/// Why a waiting fixed alert batch needs a new verification pass, if it does.
///
/// The wait fact lives in the event-stream completion review; the source fact
/// is the current firing set. No clock decides this: the batch wakes only when
/// the intersection of its fixed keys with the firing set differs from the one
/// recorded by the last verification. A missing snapshot is not a source
/// change, so an unavailable verifier cannot spin the dispatcher.
fn alert_wait_source_changed(task: &Task, firing_keys: &HashSet<String>) -> Option<String> {
    if task.status != TaskStatus::Running || !task.awaits_external_fact() {
        return None;
    }
    let source = task
        .input
        .get(cog_core::INPUT_VERIFICATION)
        .and_then(|verification| verification.get("source"))
        .and_then(|source| source.as_str())?;
    if source != "alerts:firing" {
        return None;
    }
    let required = alert_task_keys(task);
    if required.is_empty() {
        return None;
    }
    let mut current: Vec<String> = required
        .iter()
        .filter(|key| firing_keys.contains(*key))
        .cloned()
        .collect();
    current.sort();
    current.dedup();
    let mut recorded = task
        .completion_review()?
        .get("facts")?
        .get("still_firing")?
        .as_array()?
        .iter()
        .filter_map(|value| value.as_str())
        .map(str::to_string)
        .collect::<Vec<_>>();
    recorded.sort();
    recorded.dedup();
    (current != recorded).then(|| {
        format!(
            "the firing state of this fixed alert batch changed: still firing {:?} -> {:?}",
            recorded, current
        )
    })
}

async fn wake_alert_batches_whose_source_changed(
    orch: &Arc<dyn OrchestratorControl>,
    tasks: &[Task],
    firing_keys: &HashSet<String>,
) {
    for task in tasks {
        let Some(reason) = alert_wait_source_changed(task, firing_keys) else {
            continue;
        };
        match orch.requeue_task(&task.id, &reason).await {
            Ok(()) => info!(
                task_id = %task.id,
                "alert batch source fact changed; the direct employee will re-verify its fixed keys"
            ),
            Err(error) => warn!(
                task_id = %task.id,
                error = %error,
                "a waiting alert batch could not be woken after its source fact changed"
            ),
        }
    }
}

fn alert_batch_face(alerts: &[cog_core::PersistedAlert]) -> Option<String> {
    let faces: HashSet<&str> = alerts
        .iter()
        .filter_map(|alert| {
            alert
                .labels
                .get(cog_core::ALERT_FACE_LABEL)
                .and_then(|value| value.as_str())
        })
        .map(str::trim)
        .filter(|face| !face.is_empty())
        .collect();
    if faces.len() == 1 {
        faces.into_iter().next().map(str::to_string)
    } else {
        None
    }
}

fn alert_batch_intent(
    alerts: &[cog_core::PersistedAlert],
    firing_count: usize,
) -> (String, serde_json::Value) {
    let mut keys = alert_batch_keys(alerts);
    keys.sort();
    let mut rules: Vec<String> = alerts.iter().map(|alert| alert.rule.clone()).collect();
    rules.sort();
    rules.dedup();
    let goal = format!(
        "Fix {} firing system alert(s) as one batch\n\nRead the complete lossless firing snapshot \
         from the attached evidence, identify the root causes, implement every required fix in \
         your checkout, and verify that every alert in this fixed batch leaves the firing set. \
         Do not fix only the first alert.",
        alerts.len()
    );
    let detail = serde_json::json!({
        "kind": "persisted_alert_batch",
        "count": alerts.len(),
        "firing_count": firing_count,
        "rules": rules,
        "dedup_keys": keys,
    });
    (goal, detail)
}

async fn build_alert_batch_task(
    task_id: String,
    alerts: &[cog_core::PersistedAlert],
    firing_count: usize,
    bodies: &Arc<dyn cog_core::BodyStore>,
) -> cog_core::SFResult<Task> {
    let raw = serde_json::to_vec(alerts).map_err(|error| {
        cog_core::SFError::Validation(format!(
            "the firing alert snapshot could not be serialized: {error}"
        ))
    })?;
    let body = cog_core::store_body(bodies.as_ref(), &raw).await?;
    let keys = alert_batch_keys(alerts);
    let (goal, detail) = alert_batch_intent(alerts, firing_count);
    let (terminal, now, gap) = (
        "本批所有告警都不再出现在 firing 集合中（逐条按固定的 dedup_key 判断）".to_string(),
        format!(
            "当前 firing 告警共 {firing_count} 条；本批固定包含 {} 条，完整原始快照已持久化为正文指针 {}",
            alerts.len(),
            body.oid
        ),
        "尚未完成根因修复；完成时本批每一条告警都必须离开 firing 集合".to_string(),
    );
    let input = serde_json::json!({
        "goal": goal,
        (cog_core::INPUT_TASK_KIND): SIGNAL_TASK_TYPE,
        (cog_core::INPUT_SIGNAL): detail,
        (cog_core::INPUT_EVIDENCE): [{
            "source": "alerts:firing",
            "body": body,
        }],
        (cog_core::INPUT_VERIFICATION): {
            "mode": "external",
            "source": "alerts:firing",
        },
        "alert_dedup_keys": keys,
    });
    let mut task = Task::new(task_id, TaskType::Custom(SIGNAL_TASK_TYPE.into()), input);
    task = task.with_cells(terminal, now, gap);
    task.event_id = signal_project_key(&detail);
    task.face_id = alert_batch_face(alerts);
    Ok(task)
}

/// The report-cooldown key a taste submission's signal is filed under.
///
/// The kind and the subject together, both taken from the submission: two
/// judgements of the same kind about the same subject are one signal, and a
/// judgement about a subject differs from a preference over it. The subject is
/// the submitter's own naming, so this suppresses repeats rather than guarding
/// against a submitter — one thing named two ways is two subjects.
fn taste_signal_key(intent: &cog_core::TasteIntent) -> String {
    format!("taste:{}:{}", intent.payload.kind(), intent.subject)
}

/// The task a submission's work is filed under.
///
/// Derived from the submission's own id, which is minted per submission, so
/// each submission owns exactly one task row for its whole life: the row can be
/// read back to ask whether the work is still running, and re-submitting the
/// same judgement after its cooldown produces a new submission with a new id
/// rather than a second filing under a name that already holds a finished
/// attempt's history.
fn taste_task_id(intent: &cog_core::TasteIntent) -> String {
    format!("self-signal-taste-{}", intent.id)
}

/// Turn one taste submission into the intent that will act on it.
///
/// The judgement is quoted rather than paraphrased: the submitter's reason is
/// the whole input, and a squad acting on a summary of it would be acting on
/// the summary. The goal says what kind of thing this is — a stated judgement,
/// not an instruction — because a channel that turned one person's preference
/// into an order would be a very different system from one that weighs it.
fn taste_intent(intent: &cog_core::TasteIntent) -> (String, serde_json::Value) {
    // The first line is the landing header. The subject is what tells one
    // submission from another, so it leads rather than following the sentence
    // that explains where the submission came from.
    let goal = format!(
        "Act on judgement \"{}\"\n\nAct on a judgement submitted from outside the pipeline \
         about \"{}\": {}. Submitted by {} at {}. Decide whether this judgement calls for a \
         change — to behaviour, to a decision, or to the criterion work is judged by — \
         and implement the change it calls for; if it calls for none, say why in \
         the change description. This is a stated judgement rather than an \
         instruction: what is being asked for is the reason behind it, and the \
         usual gates still decide whether the result is good.",
        intent.subject,
        intent.subject,
        intent.payload.summary(),
        intent.submitted_by,
        intent.submitted_at.to_rfc3339(),
    );
    // The kind word is a constant because the task reads it back: a copy spelled
    // by hand here would drift from the reader and the direction would silently
    // stop reaching the work it was stated about.
    let detail = serde_json::json!({
        "kind": cog_core::TASTE_SIGNAL_KIND,
        "taste_kind": intent.payload.kind(),
        "subject": intent.subject,
        "submitted_by": intent.submitted_by,
        "submitted_at": intent.submitted_at.to_rfc3339(),
        "intent_id": intent.id,
        "payload": intent.payload,
    });
    (goal, detail)
}

/// 有没有一批对话意图正被接手。
///
/// 有就不派下一批：接手是一个 squad 任务，属主在一段对话里连着说十句就派十个 squad
/// 是把「说一句话」的价钱绑到「跑一件活」上。正在办的那一批读的是快照——它读到的那几
/// 句都已被标成接手过——所以没读到的留在流上，等这一批办完再一起读。
fn chat_triage_in_hand(tasks: &[Task]) -> bool {
    tasks.iter().any(|task| {
        matches!(
            task.status,
            TaskStatus::Pending | TaskStatus::Scheduled | TaskStatus::Running
        ) && task
            .input
            .get(cog_core::INPUT_TASK_KIND)
            .and_then(|value| value.as_str())
            == Some(cog_core::CHAT_INTENT_TASK_KIND)
    })
}

/// The report key a batch of chat intents is filed under, for the counters.
fn intent_triage_key(batch: &[cog_core::IntentRow]) -> String {
    match batch.first() {
        Some(first) => format!("chat-intent:{}", first.event_id),
        None => "chat-intent:empty".to_string(),
    }
}

/// The task a batch of chat intents is triaged under.
///
/// Derived from the first intent in the batch rather than minted. Rows are read
/// by "not yet triaged", so a round that died between filing the task and
/// marking the rows reads the same rows again on the next tick; deriving the id
/// from them makes that retry land on the task already in hand instead of a
/// second one. Two live batches never share a first row: a batch can only be
/// read while its rows are unmarked.
fn intent_triage_task_id(batch: &[cog_core::IntentRow]) -> String {
    match batch.first() {
        Some(first) => format!("self-signal-chat-intent-{}", short_hash(&first.event_id)),
        None => "self-signal-chat-intent-empty".to_string(),
    }
}

/// Turn a batch of the owner's messages into the intent that will act on them.
///
/// Every message is quoted verbatim, with who said it and when. The work is
/// asked to decide per message whether it asks for work or is a remark — that
/// judgement is the whole point of routing chat through the task layer, because
/// the conversation that answers a question cannot also file the change it was
/// asked for. Rewriting the text would replace the requirement with our reading
/// of it, so the quoted block is the requirement.
fn intent_triage(batch: &[cog_core::IntentRow]) -> (String, serde_json::Value) {
    let mut quoted = String::new();
    for intent in batch {
        quoted.push_str(&format!(
            "\n- [{}] {} at {} said: {}",
            intent.source,
            intent.said_by,
            intent.at.to_rfc3339(),
            intent.text
        ));
    }
    let goal = format!(
        "Take up {} arrived message(s)\n\nThe messages quoted below arrived from \
         the sources named beside each one (for example a WebUI conversation or \
         an A2A peer). For each one, decide whether it asks for work — a change, \
         a fix, something to be made or checked — or is a question or remark: \
         file every message that asks for work as a task and leave that task's \
         execution to its own run: do not implement the work inside this triage \
         task. Say why each of the others asked for none. Do not drop a message \
         for being short, and do not restate one as a different task: the quoted \
         text is the requirement exactly as it was stated.{}",
        batch.len(),
        quoted
    );
    let detail = serde_json::json!({
        "kind": cog_core::CHAT_INTENT_TASK_KIND,
        "intent_id": batch.first().map(|first| first.event_id.clone()),
        "intents": batch
            .iter()
            .map(|intent| serde_json::json!({
                "event_id": intent.event_id,
                "source": intent.source,
                "said_by": intent.said_by,
                "addressed_to": intent.addressed_to,
                "text": intent.text,
                "at": intent.at.to_rfc3339(),
            }))
            .collect::<Vec<_>>(),
    });
    (goal, detail)
}

/// What one round does about the taste submissions it read.
///
/// Work and endings are returned together for the same reason the alert
/// channel returns them together: "held back as a repeat" and "driven this
/// round" are answers about the same rows, and recovering either one from a
/// second pass would be a second copy of the predicate.
struct SelectedTaste<'a> {
    /// Submissions to hand to the task layer this round, unfinished work first.
    selected: Vec<&'a cog_core::StoredTasteIntent>,
    /// Submissions to close as superseded: a judgement of the same kind about
    /// the same subject was reported so recently that this one is a repeat.
    superseded: Vec<&'a cog_core::StoredTasteIntent>,
}

/// Choose this round's taste work.
///
/// The two reads answer different questions and are chained rather than merged.
/// A submission nothing was filed for is a first announcement, and the clock
/// for it is what holds a repeat back. A submission whose work was filed and
/// failed is unfinished work, and unfinished work is not a repeat: it is driven
/// whatever the clock says, which is why it goes first, ahead of the cap.
///
/// A submission whose work is still running, or whose work ended and produced
/// its result, has nothing to do and is not counted as anything — the row is
/// history from the moment its work finished. Only the repeats are returned to
/// be closed, because closing them is what keeps them from being re-read as new
/// announcements every round once the clock runs out.
fn select_taste<'a>(
    pending: &'a [cog_core::StoredTasteIntent],
    filed: &'a [cog_core::StoredTasteIntent],
    tasks: &HashMap<&str, &Task>,
    state: &SignalGuardState,
    cooldown_secs: i64,
    max: usize,
    now: DateTime<Utc>,
) -> SelectedTaste<'a> {
    let unfinished: Vec<&cog_core::StoredTasteIntent> = filed
        .iter()
        .filter(|stored| {
            stored
                .task_id
                .as_deref()
                .and_then(|id| tasks.get(id))
                .is_some_and(|task| task.status == TaskStatus::Failed)
        })
        .collect();

    let mut announcements = Vec::new();
    let mut superseded = Vec::new();
    for stored in pending {
        if cooldown_elapsed(state, &taste_signal_key(&stored.intent), cooldown_secs, now) {
            announcements.push(stored);
        } else {
            superseded.push(stored);
        }
    }

    SelectedTaste {
        selected: unfinished
            .into_iter()
            .chain(announcements)
            .take(max)
            .collect(),
        superseded,
    }
}

/// What this tick should do about a signal, given whether a task for it is
/// already in the store.
#[derive(Debug, PartialEq, Eq)]
enum IntentAction {
    /// No task yet — submit one.
    Submit,
    /// A previous attempt ended while the signal is still present — the
    /// terminal row has to be cleared before fresh work can be filed.
    Resubmit,
    /// A task exists and has not finished — leave it alone.
    None,
}

/// A finished row and an in-flight row look the same to the orchestrator --
/// both hold the id, so submitting again is a duplicate -- but they mean
/// opposite things about the signal. In flight, the signal is being worked on
/// and nothing should be submitted. Finished, the attempt is over and the
/// signal is still firing, so the only thing standing between the signal and a
/// new attempt is the row itself. Failure is terminal, so a failed row is
/// cleared and re-filed exactly like any other terminal row.
///
/// `may_redrive` is false on a round the LLM pool gate holds off, and it turns
/// exactly the two driving answers into "leave the row alone". The distinction
/// it draws is between the two things a round can do with a signal: file it,
/// which spends no LLM call and is the only evidence that the signal was taken
/// up at all, and drive it again, which buys one refusing 503 per agent for
/// work the pool cannot run. A held-off round still does the first; it does not
/// do the second, and a row it leaves alone is picked up by the first round
/// after the pool is back rather than by every round in between.
fn intent_action(existing: Option<&Task>, may_redrive: bool) -> IntentAction {
    let Some(task) = existing else {
        return IntentAction::Submit;
    };
    if !may_redrive {
        return IntentAction::None;
    }
    match task.status {
        TaskStatus::Failed | TaskStatus::Completed | TaskStatus::Cancelled => {
            IntentAction::Resubmit
        }
        _ => IntentAction::None,
    }
}

/// The id a self-audit intent is filed under, stamped with the day it was due.
///
/// The stamp is what keeps the audit out of the re-drive premise the signal keys
/// live under: those re-drive a failed task on the next door, which is why the
/// store has to hold a failed row for at least one cooldown. An audit's own wait
/// is a week, and a stable id would put it behind a premise whose record dies
/// long before the next audit — so each audit is its own task, and an audit that
/// failed is scheduled again rather than re-driven.
fn self_audit_task_id(now: DateTime<Utc>) -> String {
    format!("self-audit-{}", now.format("%Y%m%d"))
}

/// What a signal-driven intent's project id starts with.
///
/// The project listing calls every non-empty id a goal, so this prefix is what
/// lets a reader tell a project the watcher opened from a goal somebody
/// submitted.
const SIGNAL_PROJECT_PREFIX: &str = "signal:";

/// The project a signal-driven intent belongs to: the condition that keeps
/// asking for it.
///
/// A project per task says nothing -- the board, the rollup and earned value all
/// read sums, and a sum over one row is that row. The signal's own vocabulary
/// already names what recurs: an alert is identified by its rule (the subject
/// varies, the rule is what fires again), a recurring failure by its signature,
/// and everything else by the kind of condition it is. Those are the three
/// groupings below, in the order the detail is read.
///
/// `None` when the detail names no kind at all, which leaves the task exactly as
/// it was submitted -- the one case where this file cannot say what the work is
/// about, and guessing would file it under a project nobody asked for.
fn signal_project_key(detail: &serde_json::Value) -> Option<String> {
    let kind = detail.get("kind")?.as_str()?.trim();
    if kind.is_empty() {
        return None;
    }
    let subject = ["rule", "signature"]
        .into_iter()
        .filter_map(|key| detail.get(key).and_then(|v| v.as_str()))
        .map(str::trim)
        .find(|v| !v.is_empty());
    Some(match subject {
        Some(subject) => format!("{SIGNAL_PROJECT_PREFIX}{kind}/{subject}"),
        None => format!("{SIGNAL_PROJECT_PREFIX}{kind}"),
    })
}

/// 一条信号行说的「做完」是什么意思，用这一侧自己读得到的量来写。
///
/// 没有验收标准的行是一个谁也关不掉的活：项目视图画得出它，但画不出「够了没有」，
/// 挣值那一格永远不合上。所以这一格不是给视图的装饰，它是这条活唯一的止损条件。
///
/// 判据一律取**造这条行的那次读数**：告警是这一条规则不再出现在 firing 集合里，
/// 复发失败是同一张窗里同一个签名不再出现，积压是同一个阈值读数降到线以下。
/// 这样清掉它的读者和造出它的读者是同一个，两边不可能各自漂。
///
/// 落不到具体种类时留下的那句「下一轮不再为它建行」不是循环论证：这一侧「没有新行」
/// 是「条件不再问」的定义，而这一侧还活着这件事由常驻循环自己的活性门看着，
/// 所以「观察器停了」不会被读成「条件结束了」。
fn signal_acceptance(detail: &serde_json::Value, project: Option<&str>) -> String {
    let kind = detail
        .get("kind")
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .trim();
    let text = |key: &str| {
        detail
            .get(key)
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let number = |key: &str| {
        detail
            .get(key)
            .and_then(|value| value.as_u64())
            .unwrap_or(0)
    };
    match kind {
        "persisted_alert_batch" => {
            "本批固定的 dedup_key 全部不再处于 firing：下一轮读取完整告警存储时，这一批没有任何一条还在 firing 集合里".to_string()
        }
        "persisted_alert" => format!(
            "告警「{}」不再处于 firing：下一轮读告警存储时它不在 firing 集合里",
            text("rule")
        ),
        "failure_recurrence" => format!(
            "签名「{}」在 {} 秒的失败窗里不再出现：同一张窗按签名分组，这一组为空",
            text("signature"),
            number("window_secs")
        ),
        "queue_backlog" => format!(
            "待办与在飞不再超过 {}：本文件每轮报的那个待办读数",
            number("threshold")
        ),
        // This one is not a condition that stops asking: the audit is filed
        // every period whether or not the last one found anything, so "it did
        // not ask again" can never be its completion. What closes it is the
        // change it was supposed to produce, read where changes land.
        SELF_AUDIT_SIGNAL_KIND => format!(
            "{} 这一期自审点名的缺陷在账上有一条落地的变更：账读得到这次自审的成果，\
             而不是任务跑完就算",
            text("period")
        ),
        // 「这一批都处理完了」不是它做完的意思：接手那一侧一批一批地读，下一批永远
        // 已在路上，按它判等于这条活第一次交卷就永远闭得上。做完是每一句都有去向。
        cog_core::CHAT_INTENT_TASK_KIND => format!(
            "这批 {} 句每一句都各有去向：要办的派成了待办，不办的写出了为什么——\
             不是这一批行被接手就算",
            detail
                .get("intents")
                .and_then(|value| value.as_array())
                .map_or(0, |rows| rows.len())
        ),
        _ => format!(
            "条件「{}」不再成立：下一轮不再为它建行",
            project.unwrap_or(kind)
        ),
    }
}

/// The task type every row this watcher files carries.
///
/// It is what the back-fill reads to decide a row is its own: the type survives
/// whatever id the filing was given, while the event id is exactly what the
/// oldest rows got wrong.
const SIGNAL_TASK_TYPE: &str = "self_signal";

/// The signal kind the periodic self-audit is filed under.
///
/// It shares the filing path with the alert and failure signals but names no
/// condition, so it has no project of its own -- the criterion back-fill finds
/// it by this kind rather than by a project prefix.
const SELF_AUDIT_SIGNAL_KIND: &str = "self_audit";

/// How many rows one settle is allowed to rewrite.
///
/// The first settle after a filing starts writing a criterion has a thousand
/// rows to reach, and this round also reads the whole graph every minute. A
/// batch bounds the burst, not the work: the round asks again on its next tick
/// until `remaining` is zero.
// cap: fixed — 界的是这一轮的突发量，不是工作量；下一拍会接着问直到 remaining 归零
// keep: 删掉后一拍吞下整场突发，这一轮的活没有上界；由「下一拍接着问直到 remaining 归零」兜住
const SIGNAL_SETTLE_BATCH: usize = 250;

/// What one settle of the signal projects did, cell by cell.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct SettledSignals {
    criteria: usize,
    failed: usize,
    /// Rows still out of shape after this settle. Zero means the next tick has
    /// nothing left to do and the round can stop asking.
    remaining: usize,
}

impl SettledSignals {
    fn moved_anything(&self) -> bool {
        self.criteria > 0 || self.failed > 0
    }

    fn line(&self) -> String {
        format!(
            "settled filings: criteria={} failed={} remaining={}",
            self.criteria, self.failed, self.remaining
        )
    }
}

/// Give every signal row written before the criterion existed the one it would
/// be filed with today, and leave the rest alone.
async fn settle_signal_parents(
    orch: &Arc<dyn OrchestratorControl>,
    tasks: &[Task],
) -> SettledSignals {
    let mut settled = SettledSignals::default();
    fill_signal_criteria(orch, tasks, &mut settled).await;
    settled
}

/// Give every signal row written before the criterion existed the one it would
/// be filed with today.
///
/// The filing only fixes the row it submits, and a condition that has stopped
/// asking is never filed again -- so the rows written before the criterion
/// existed would keep an empty one for the life of the graph. Measured on
/// 2026-10-30: 1194 signal rows, none of them carrying a criterion.
///
/// The criterion is re-derived from the detail the row kept in its own payload,
/// not from the round's live reading: a row filed by an alert says what closes
/// that alert, and re-deriving it from today's reading would write a criterion
/// about a condition the row was not filed for. Rows that kept no detail are
/// left alone -- there is nothing to say about them, and a guess would be a
/// criterion that admits no answer.
///
/// Which rows are ours is read from the type the filing writes, not from the
/// event id it was given. That id is the very thing that went wrong on the rows
/// this pass exists for: before the signal projects existed each filing minted
/// its own, so the oldest rows sit under a bare uuid. Scoping the repair by
/// `signal:` therefore selected everyone the defect had already skipped and
/// nobody it had hit -- measured on 2026-11-02, all 1066 rows still holding an
/// empty criterion had a uuid there, and the alert on that population had been
/// firing for two hours while this pass ran every five minutes and wrote
/// nothing. An identity that a defect can erase cannot decide who needs the
/// repair.
async fn fill_signal_criteria(
    orch: &Arc<dyn OrchestratorControl>,
    tasks: &[Task],
    settled: &mut SettledSignals,
) {
    let candidates: Vec<&Task> = tasks
        .iter()
        .filter(|task| !task.states_how_it_ends())
        .filter(
            |task| matches!(&task.task_type, TaskType::Custom(kind) if kind == SIGNAL_TASK_TYPE),
        )
        .filter(|task| task.input.get("signal").is_some())
        .collect();
    settled.remaining = candidates.len().saturating_sub(SIGNAL_SETTLE_BATCH);
    for row in candidates.into_iter().take(SIGNAL_SETTLE_BATCH) {
        // The graph was read once, before this loop, and a worker can move a
        // row between then and now. Written back from that snapshot the row
        // would lose the status it just reached -- and the parent the settle
        // above just gave it. So the row is read again here, and one that is
        // running this moment is left to the next tick rather than written over.
        // `replace_task` writes the whole row, so there is no narrower write to
        // fall back on.
        let mut filled = match orch.get_task_checked(&row.id).await {
            Ok(Some(filled)) => filled,
            // The row is gone: there is nothing left to fill.
            Ok(None) => continue,
            Err(e) => {
                // Not "gone": a read that failed cannot say that. The row stays
                // a candidate for the next tick, and `remaining` stays up so a
                // pass that could not read it does not claim it filled
                // everything.
                settled.remaining += 1;
                warn!(
                    task = %row.id,
                    error = %e,
                    "signal watcher: a signal row could not be read; it is left for the next tick"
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
        let detail = filled.input["signal"].clone();
        filled.add_how_it_ends(signal_acceptance(&detail, filled.event_id.as_deref()));
        match orch.replace_task(filled).await {
            Ok(()) => settled.criteria += 1,
            Err(e) => {
                settled.failed += 1;
                settled.remaining += 1;
                warn!(
                    task = %row.id,
                    error = %e,
                    "signal watcher: a signal row could not be given its criterion, so it stays \
                     a work package nobody can close"
                );
            }
        }
    }
}

/// Everything one round settles: the signal projects and the rows this
/// process files that were written before their criterion existed.
async fn settle_filings(orch: &Arc<dyn OrchestratorControl>, tasks: &[Task]) -> SettledSignals {
    settle_signal_parents(orch, tasks).await
}

/// Result of one submission attempt. "Nothing needed doing" and "the intent
/// never reached the orchestrator" must stay distinct: conflating them makes an
/// idempotent hit look like a broken channel, and a broken channel look like
/// work already in hand.
#[derive(Debug)]
enum IntentOutcome {
    /// A new task was created.
    Registered,
    /// A task for this signal is already in hand and has not failed; no action
    /// taken and no cooldown spent, so the next tick still notices if it fails.
    Tracked,
    /// The earlier attempt had already finished, so its row was cleared and the
    /// work was returned to pending on the same task id.
    Resubmitted,
    /// Nothing was registered (orchestrator unavailable); retry next tick.
    Failed(String),
}

/// Submit one internal evolution intent, or drive the existing one forward.
/// The id is deterministic, so reading the task store first is what makes
/// repeats across ticks and pod restarts idempotent — the orchestrator's
/// self-evolution routing raises on a duplicate id instead of skipping it.
/// 一条信号派活前先落到达事实。写不进去返回 `None`：那一行照常派，只是没有
/// 可追的到达——谱系普查会点名，而不是被猜一个上游。
async fn record_arrival(
    writer: Option<&Arc<dyn cog_core::EventStore>>,
    source: &str,
    text: &str,
) -> Option<String> {
    let writer = writer?;
    let event_id = writer.next_event_id();
    let row = cog_core::IntentRow::new(source, source, "", text, None);
    match writer
        .append(cog_core::intent_received_event(&row, &event_id))
        .await
    {
        Ok(()) => Some(event_id),
        Err(e) => {
            warn!(error = %e, "the signal arrived but its arrival fact did not land");
            None
        }
    }
}

/// Write the triage hand-off for an arrival whose task already exists in the
/// graph (tracked or re-driven): the arrival still gets its one `intent_triaged`
/// fact, pointing at the task that is handling it.
async fn triage_existing_intent(
    writer: Option<&Arc<dyn cog_core::EventStore>>,
    intent_id: Option<&str>,
    task_id: &str,
    reason: &str,
) {
    let (Some(events), Some(intent)) = (writer, intent_id.filter(|id| !id.trim().is_empty()))
    else {
        return;
    };
    for event in cog_core::intent_triaged_events(
        std::slice::from_ref(&intent.to_string()),
        "task",
        reason,
        task_id,
        "signal-watcher",
        chrono::Utc::now(),
    ) {
        if let Err(error) = events.append(event).await {
            tracing::warn!(
                intent,
                task_id,
                error = %error,
                "the signal's existing task could not be recorded as the arrival's triage"
            );
            break;
        }
    }
}

/// 提交一条信号派出的活，并把「它因哪一条到达而来」钉进任务输入。
///
/// `task_defined` 的因果由存储从 `input.intent_id` 取（见
/// `scripts/db-generation-lineage-census.py`）；`intent_id` 为 `None` 时不写，
/// 不编造上游。
#[allow(clippy::too_many_arguments)]
async fn submit_intent(
    orch: &Arc<dyn OrchestratorControl>,
    task_id: String,
    task_kind: &str,
    goal: String,
    detail: serde_json::Value,
    may_redrive: bool,
    intent_id: Option<&str>,
    writer: Option<&Arc<dyn cog_core::EventStore>>,
) -> IntentOutcome {
    let project = signal_project_key(&detail);
    let face = alert_face(&detail);
    let acceptance = signal_acceptance(&detail, project.as_deref());
    let input = serde_json::json!({
        "goal": goal,
        (cog_core::INPUT_TASK_KIND): task_kind,
        (cog_core::INPUT_SIGNAL): detail,
    });
    let mut task = Task::new(task_id, TaskType::Custom(task_kind.into()), input);
    if let Some(intent) = intent_id {
        task.input["intent_id"] = serde_json::json!(intent);
    }
    task.event_id = project;
    task.face_id = face;
    task.add_how_it_ends(acceptance);
    submit_task_attempt(orch, task, goal, may_redrive, intent_id, writer).await
}

/// 把一条已经构造好的任务推进任务图，保留既有的幂等与失败重驱语义。
///
/// 把 `submit_intent` 的构造部分与动作部分分开后，告警批次可以直接携带三格、
/// 证据指针与验收条件进入同一条提交路径，不必再复制一份读取、重驱和重提交逻辑。
async fn submit_task_attempt(
    orch: &Arc<dyn OrchestratorControl>,
    mut task: Task,
    goal: String,
    may_redrive: bool,
    intent_id: Option<&str>,
    writer: Option<&Arc<dyn cog_core::EventStore>>,
) -> IntentOutcome {
    if !task.is_chat_intent_batch() {
        task.input[INPUT_EVOLUTION_MODE] = serde_json::json!(EVOLUTION_MODE_GENERATE_CHANGE);
    }
    let task_id = task.id.clone();
    // Submitting without this read is what the idempotence exists to prevent:
    // if the store still holds the row, the submission raises on the duplicate
    // id every tick after this one. So a read that failed is reported as a
    // failed attempt, retried next tick -- never as "no row".
    let existing = match orch.get_task_checked(&task_id).await {
        Ok(existing) => existing,
        Err(e) => return IntentOutcome::Failed(format!("read {task_id}: {e}")),
    };
    let action = intent_action(existing.as_ref(), may_redrive);
    let resubmitting = action == IntentAction::Resubmit;
    match action {
        IntentAction::None => {
            triage_existing_intent(writer, intent_id, &task_id, "signal already in hand").await;
            IntentOutcome::Tracked
        }
        IntentAction::Submit | IntentAction::Resubmit => {
            if resubmitting {
                // The row being replaced is terminal, so the fresh attempt must
                // not carry its outcome forward: it is new work, not a replay
                // of the failed run's state.
                task.status = TaskStatus::Pending;
                task.result = None;
                task.error = None;
                task.error_cause = None;
                task.failure_payer = None;
                task.agent_id = None;
                task.started_at = None;
                task.updated_at = Utc::now();
                // The event ledger is append-only: deleting a row is a no-op
                // there, so a re-drive must move the existing row back to
                // pending instead of deleting and re-adding it.
                if let Err(e) = orch.replace_task(task).await {
                    return IntentOutcome::Failed(format!("replace {task_id}: {e}"));
                }
                triage_existing_intent(writer, intent_id, &task_id, "signal re-driven").await;
                info!(
                    task_id = %task_id,
                    "returned a finished or unrunnable task to pending for a signal that is still firing"
                );
                return IntentOutcome::Resubmitted;
            }
            let filing = vec![task];
            match cog_core::submit_triaged_tasks(
                writer,
                orch.as_ref(),
                intent_id,
                &goal,
                filing,
                &task_id,
                "signal-watcher",
                "signal watcher filed a task",
            )
            .await
            {
                Ok(_) if resubmitting => IntentOutcome::Resubmitted,
                Ok(_) => IntentOutcome::Registered,
                Err(e) => IntentOutcome::Failed(e.to_string()),
            }
        }
    }
}

/// Account one attempt against the signal's cooldown. Only attempts that
/// actually moved the signal forward spend the cooldown; a submission that
/// never landed leaves the key unrecorded so the next tick retries, and an
/// in-flight task stays unrecorded so a failure is noticed promptly rather
/// than after a full cooldown. A re-submission did move the signal forward --
/// a new attempt is running and the finished row is gone -- so it spends the
/// cooldown like any other submission. Returns true when the signal is in hand.
fn report_outcome(
    state: &mut SignalGuardState,
    key: &str,
    outcome: IntentOutcome,
    now: DateTime<Utc>,
    readings: &SignalWatcherReadings,
) -> bool {
    // Counted here rather than at the call sites: every path out of a
    // submission attempt comes through this function, so this is the one place
    // where an arm cannot be added without being counted.
    readings.record(match &outcome {
        IntentOutcome::Registered => SignalOutcome::Registered,
        IntentOutcome::Tracked => SignalOutcome::Tracked,
        IntentOutcome::Resubmitted => SignalOutcome::Resubmitted,
        IntentOutcome::Failed(_) => SignalOutcome::Failed,
    });
    match outcome {
        IntentOutcome::Registered => {
            state.reported.insert(key.to_string(), now);
            info!(signal = %key, "self-discovery intent submitted");
            true
        }
        IntentOutcome::Resubmitted => {
            state.reported.insert(key.to_string(), now);
            info!(signal = %key, "self-discovery intent re-submitted; the previous attempt had finished");
            true
        }
        IntentOutcome::Tracked => {
            debug!(signal = %key, "self-discovery intent already tracked; nothing to submit");
            true
        }
        IntentOutcome::Failed(e) => {
            warn!(signal = %key, error = %e, "self-discovery intent not registered; retrying next tick");
            false
        }
    }
}

/// One watcher tick: scan task state, emit intents for active signals.
// Each argument is an independent source the tick reads or a coordinate of the
// one round (which orchestrator, which config, which set of sources is wired,
// and the two pieces of state carried between rounds); bundling them into a
// carrier would move the same count behind a name.
#[allow(clippy::too_many_arguments)]
async fn tick(
    orch: &Arc<dyn OrchestratorControl>,
    config: &SignalWatcherConfig,
    alert_source: Option<&Arc<dyn cog_core::ActiveAlertSource>>,
    bodies: Option<&Arc<dyn cog_core::BodyStore>>,
    taste_source: Option<&Arc<dyn cog_core::TasteIntentSource>>,
    intent_reader: Option<&Arc<dyn cog_core::IntentReader>>,
    intent_writer: Option<&Arc<dyn cog_core::EventStore>>,
    readings: &SignalWatcherReadings,
    held: bool,
    parents_settled: &mut bool,
) {
    // Stamped before anything is read, so a round that fails or finds nothing
    // still counts as a round: the tick count is what the signal counts are
    // read against, and a denominator that only moves on busy rounds would make
    // a broken watcher look like a quiet system.
    readings.tick();
    let now = Utc::now();
    // The graph is read once and every signal below is derived from this one
    // read, so a read that failed would be judged as a graph with no failures,
    // no backlog and nothing to settle -- which is what a quiet system looks
    // like. The round has happened (the tick above is counted); it is counted
    // apart, and it judges nothing.
    let tasks = match orch.get_all_tasks_checked().await {
        Ok(tasks) => tasks,
        Err(e) => {
            readings.unread_round();
            warn!(
                error = %e,
                "signal watcher: the task graph could not be read; this round judges nothing"
            );
            return;
        }
    };
    // Until it stops finding anything to fill, on the graph this round already
    // read: see `settle_filings`. Before the held-round return, because shaping
    // the tree spends no LLM call and a pool outage is no reason to leave a
    // project replanning cannot hang work under.
    if !*parents_settled {
        let settled = settle_filings(orch, &tasks).await;
        if settled.moved_anything() {
            info!("signal watcher: {}", settled.line());
        }
        // A settle that left rows to fill asks again on the next tick; one that
        // reached everything is done for the life of the process.
        // not-a-bound: 判定式，不是时间界
        *parents_settled = settled.remaining == 0;
    }
    let mut state = load_state().await;
    let mut dirty = false;

    // Reclaimed before anything is read, so a key whose cooldown has run out is
    // gone from the round that would have been permitted to report it again --
    // the removal and the permission are the same event, and doing it later
    // would leave the store holding an entry whose only meaning had expired.
    let reclaimed = prune_elapsed(&mut state, config.report_cooldown_secs, now);
    if reclaimed > 0 {
        // Written even when the round found nothing, so the file shrinks as
        // entries expire instead of waiting for the next signal to be carried
        // along with it.
        dirty = true;
    }

    // A round the pool gate holds off is not an empty round: it takes the
    // firing alerts in and does nothing else.
    //
    // The intake is bookkeeping. It reads the alert store and writes one task
    // row per firing alert, and it spends no LLM call — the row is the only
    // thing that says an alert has been taken up, and the reader that asks
    // whether a firing alert is attended reads it. Standing the whole round
    // down is what left that reader with nothing to find for the whole of a
    // multi-day pool outage, measured on 2026-10-27: five rounds ran, five
    // stood down, every outcome counter read zero, and twenty rules were firing
    // with no row between them. The gate exists to stop buying refusing 503s,
    // and no 503 is bought by a row.
    //
    // Every other branch here asks for a fix, and a fix is exactly what the
    // pool cannot run: filed now, each one becomes a task that fails on the
    // same 503 the gate was added to stop, which is the pulse the gate came
    // from in the first place. So they wait for the pool rather than for the
    // clock, and `may_redrive` is false for the intake too — a row that already
    // failed stays failed until there is a pool to drive it again.
    if held {
        readings.held_round();
        if config.alert_channel_enabled {
            if let Some(source) = alert_source {
                take_alerts_in(
                    orch,
                    config,
                    source,
                    bodies,
                    intent_writer,
                    &tasks,
                    &mut state,
                    &mut dirty,
                    now,
                    readings,
                    false,
                )
                .await;
            }
        }
        publish_guard_store(&state, readings, reclaimed);
        if dirty {
            save_state(&state).await;
        }
        return;
    }

    // 1. Failure recurrence among self-evolution tasks.
    let window_start = now - chrono::Duration::seconds(config.failure_window_secs);
    let mut by_signature: HashMap<String, Vec<&Task>> = HashMap::new();
    for task in &tasks {
        if task.status != TaskStatus::Failed || task.updated_at < window_start {
            continue;
        }
        let is_evolution = task
            .input
            .get(cog_core::INPUT_EVOLUTION_MODE)
            .and_then(|v| v.as_str())
            == Some(cog_core::EVOLUTION_MODE_GENERATE_CHANGE);
        if !is_evolution {
            continue;
        }
        let sig = error_signature(task.error.as_deref().unwrap_or_default());
        by_signature.entry(sig).or_default().push(task);
    }
    for (sig, group) in &by_signature {
        if group.len() < config.failure_recurrence_threshold {
            continue;
        }
        let key = format!("failure:{sig}");
        if !cooldown_elapsed(&state, &key, config.report_cooldown_secs, now) {
            // A recurring failure that is being throttled is still a signal.
            // Leaving this uncounted would file it under "nothing was wrong",
            // which is the opposite of what the failure count says.
            readings.record(SignalOutcome::Cooldown);
            continue;
        }
        dirty = true;
        let hash = short_hash(&key);
        let sample_ids: Vec<&str> = group.iter().take(5).map(|t| t.id.as_str()).collect();
        // The signature leads: it is what tells one recurring failure from
        // another in a shortened header.
        let goal = format!(
            "Fix recurring failure \"{sig}\"\n\nInvestigate recurring self-evolution failure: \
             signature \"{sig}\" occurred {} times in the last {} seconds (sample tasks: {}). \
             Read the failed tasks' inputs and errors, find the shared root \
             cause, and implement a fix.",
            group.len(),
            config.failure_window_secs,
            sample_ids.join(", ")
        );
        let arrival = record_arrival(intent_writer, "self_signal", &goal).await;
        let outcome = submit_intent(
            orch,
            format!("self-signal-failure-{hash}"),
            SIGNAL_TASK_TYPE,
            goal,
            serde_json::json!({
                "kind": "failure_recurrence",
                "signature": sig,
                "occurrences": group.len(),
                "window_secs": config.failure_window_secs,
                "sample_task_ids": sample_ids,
            }),
            true,
            arrival.as_deref(),
            intent_writer,
        )
        .await;
        report_outcome(&mut state, &key, outcome, now, readings);
    }

    // 2. Queue backlog anomaly.
    let backlog = tasks
        .iter()
        .filter(|t| matches!(t.status, TaskStatus::Pending | TaskStatus::Scheduled))
        .count();
    if backlog >= config.backlog_threshold {
        let key = "backlog".to_string();
        if !cooldown_elapsed(&state, &key, config.report_cooldown_secs, now) {
            readings.record(SignalOutcome::Cooldown);
        } else {
            dirty = true;
            let goal = format!(
                "Drain the queue backlog\n\nInvestigate orchestrator queue backlog: {backlog} \
                 tasks pending/scheduled. Determine why tasks are not draining and fix the \
                 bottleneck."
            );
            let arrival = record_arrival(intent_writer, "self_signal", &goal).await;
            let outcome = submit_intent(
                orch,
                "self-signal-backlog".to_string(),
                SIGNAL_TASK_TYPE,
                goal,
                serde_json::json!({
                    "kind": "queue_backlog",
                    "backlog": backlog,
                    "threshold": config.backlog_threshold,
                }),
                true,
                arrival.as_deref(),
                intent_writer,
            )
            .await;
            report_outcome(&mut state, &key, outcome, now, readings);
        }
    }

    // 3. Periodic self-audit of the own repository.
    if config.self_audit_interval_secs > 0 {
        let due = match state.last_audit {
            Some(last) => (now - last).num_seconds() >= config.self_audit_interval_secs,
            None => true,
        };
        if due {
            dirty = true;
            let key = self_audit_task_id(now);
            let goal = "Audit the repository for security defects\n\nAudit this repository for \
                        security and reliability defects, going over: hardcoded secrets or weak \
                        default credentials, injection surfaces (command/SQL/XSS), unsafe \
                        dependency or configuration patterns, and error paths that silently \
                        swallow failures. Pick the single most critical confirmed finding and \
                        implement its fix; list the remaining findings in the change \
                        description."
                .to_string();
            let period = now.format("%Y%m%d").to_string();
            let arrival = record_arrival(intent_writer, "self_audit", &goal).await;
            let outcome = submit_intent(
                orch,
                key.clone(),
                SELF_AUDIT_SIGNAL_KIND,
                goal,
                serde_json::json!({
                    "kind": SELF_AUDIT_SIGNAL_KIND,
                    "period": period,
                }),
                true,
                arrival.as_deref(),
                intent_writer,
            )
            .await;
            // 节拍只在审计任务确实在手时才推进：提交没落地就撤销本轮，
            // 下一轮重试，否则一次编排器抖动会让审计整整晚一个周期。
            if report_outcome(&mut state, &key, outcome, now, readings) {
                state.last_audit = Some(now);
            }
        }
    }

    // 4. Persisted firing alerts → intents. Alerts are how faults below the
    // task layer (node disk pressure, crash loops, pool outages) surface;
    // each firing alert becomes an evolution intent keyed by its dedup key,
    // so the fix work is tracked and cooled down like any other signal.
    if config.alert_channel_enabled {
        if let Some(source) = alert_source {
            take_alerts_in(
                orch,
                config,
                source,
                bodies,
                intent_writer,
                &tasks,
                &mut state,
                &mut dirty,
                now,
                readings,
                true,
            )
            .await;
        }
    }

    // 5. Taste intents submitted from outside the pipeline. This is the one
    // channel whose input is not the system's own state: a judgement about
    // whether a result holds up, which direction is worth more, or what the
    // standard should be. Every other channel here can only report that
    // something hurts.
    if config.taste_channel_enabled {
        if let Some(source) = taste_source {
            // A failed read on either side leaves this round with no taste work
            // and touches no row: "the store did not answer" must not arrive as
            // "nothing was submitted", because the rows it could not read are
            // still there and the next round is the one that can act on them.
            let pending = source
                .pending_intents(config.taste_channel_max_per_tick as i64)
                .await;
            // The window is how far back unfinished taste work is looked for,
            // and it is measured from when the work was handed over: a
            // submission that sat unclaimed through an outage is filed late,
            // and its failure has to be findable on the rounds after that
            // filing rather than on the rounds after the submission.
            let filed = source
                .filed_intents(
                    now - chrono::Duration::seconds(config.report_cooldown_secs),
                    config.taste_channel_max_per_tick as i64,
                )
                .await;
            match (pending, filed) {
                (Some(pending), Some(filed)) => {
                    let by_id: HashMap<&str, &Task> =
                        tasks.iter().map(|t| (t.id.as_str(), t)).collect();
                    let SelectedTaste {
                        selected,
                        superseded,
                    } = select_taste(
                        &pending,
                        &filed,
                        &by_id,
                        &state,
                        config.report_cooldown_secs,
                        config.taste_channel_max_per_tick,
                        now,
                    );
                    // Repeats are closed, not postponed. A submission held back
                    // because a judgement of the same kind about the same
                    // subject is already in hand is evidence that someone
                    // agrees with work that is already filed — kept, and never
                    // a second task. Left pending, the same row would be read
                    // again once the cooldown ran out and would then file a
                    // duplicate of work that had already been done.
                    for stored in superseded {
                        readings.record(SignalOutcome::Cooldown);
                        if let Err(e) = source
                            .dispose(
                                stored.intent.id,
                                cog_core::TasteDisposition::Superseded,
                                None,
                            )
                            .await
                        {
                            warn!(
                                id = %stored.intent.id,
                                error = %e,
                                "superseded taste submission not closed; it will be read again next round"
                            );
                        }
                    }
                    for stored in selected {
                        dirty = true;
                        let intent = &stored.intent;
                        let key = taste_signal_key(intent);
                        let task_id = taste_task_id(intent);
                        // 这条提交的活已经跑完过一次，缺的只是它那一行的去向
                        // （进程死在提交与写去向之间）。交给 submit_intent 会走
                        // 「清掉终态行再提一个新的」那条路，同一份一次性判定就
                        // 会被做第二遍。
                        if by_id.get(task_id.as_str()).is_some_and(|t| {
                            matches!(t.status, TaskStatus::Completed | TaskStatus::Cancelled)
                        }) {
                            state.reported.insert(key, now);
                            if let Err(e) = source
                                .dispose(
                                    intent.id,
                                    cog_core::TasteDisposition::Filed,
                                    Some(&task_id),
                                )
                                .await
                            {
                                warn!(
                                    id = %intent.id,
                                    error = %e,
                                    "finished taste submission not closed; it will be read again next round"
                                );
                            }
                            continue;
                        }
                        let (goal, detail) = taste_intent(intent);
                        let arrival = record_arrival(intent_writer, "taste", &goal).await;
                        let outcome = submit_intent(
                            orch,
                            task_id.clone(),
                            SIGNAL_TASK_TYPE,
                            goal,
                            detail,
                            true,
                            arrival.as_deref(),
                            intent_writer,
                        )
                        .await;
                        // Only a submission that reached the task layer gets a
                        // fate written down: one that never got there stays
                        // pending and is retried, which is also what makes the
                        // retry idempotent — the second attempt reads the task
                        // store and finds the work already in hand.
                        if report_outcome(&mut state, &key, outcome, now, readings) {
                            if let Err(e) = source
                                .dispose(
                                    intent.id,
                                    cog_core::TasteDisposition::Filed,
                                    Some(&task_id),
                                )
                                .await
                            {
                                warn!(
                                    id = %intent.id,
                                    error = %e,
                                    "filed taste submission not marked; its task may be filed again"
                                );
                            }
                        }
                    }
                }
                _ => {
                    warn!("taste intent store unreadable; no taste work this round");
                }
            }
        }
    }

    // 6. Chat turns taken up for triage. Every turn the owner types in the WebUI
    // is already a row in the event stream (`intent_received`); what was
    // missing is the reader that turns a row into work. Rows are read by "not
    // yet triaged", so a marked batch is never read again, and a round that
    // died between filing and marking rereads the same rows and lands on the
    // same task id instead of filing twice (see `intent_triage_task_id`).
    //
    // One task per batch rather than one per sentence: any turn may be work,
    // and the call that tells which is the same call that then does the work.
    // The batch is capped like the other channels and quoted verbatim, because
    // a paraphrase of the owner's words is not the requirement. And no new
    // batch while one is being taken up (`chat_triage_in_hand`): a burst of
    // sentences is one conversation, not one squad run per sentence.
    if config.intent_channel_enabled && !chat_triage_in_hand(&tasks) {
        if let Some(reader) = intent_reader {
            // A read that failed says nothing about the rows ("nothing was
            // said" and "the store did not answer" are different facts, and
            // only the second one has rows waiting), so it marks nothing and
            // the next round is the one that acts on them.
            match reader
                .undispatched(config.intent_channel_max_per_tick as i64)
                .await
            {
                Ok(batch) if !batch.is_empty() => {
                    let key = intent_triage_key(&batch);
                    let task_id = intent_triage_task_id(&batch);
                    let (goal, detail) = intent_triage(&batch);
                    let first_arrival = batch.first().map(|first| first.event_id.clone());
                    let outcome = submit_intent(
                        orch,
                        task_id.clone(),
                        cog_core::CHAT_INTENT_TASK_KIND,
                        goal,
                        detail,
                        true,
                        first_arrival.as_deref(),
                        intent_writer,
                    )
                    .await;
                    // Marked on every outcome that reached the task layer,
                    // including "already in hand": those rows are being triaged
                    // by the task that is running, and rereading them would ask
                    // for a second task for the same work. Only a submission
                    // that never got there leaves the rows unmarked, so the
                    // retry is the next round's.
                    if report_outcome(&mut state, &key, outcome, now, readings) {
                        dirty = true;
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    warn!(
                        error = %e,
                        "chat intent store unreadable; no chat work this round"
                    );
                }
            }
        }
    }

    // Arrival backlog: arrivals with no triage/task fact, read independently of
    // whether this round took a batch. A failed read is withheld, not zero.
    if let Some(reader) = intent_reader {
        match reader.undispatched_count().await {
            Ok(count) => readings.intent_backlog(Some(count)),
            Err(e) => {
                readings.intent_backlog(None);
                warn!(error = %e, "intent backlog reading failed; this round publishes none");
            }
        }
    }

    // The store's own size is published every round, whatever this round did:
    // it is the only reading that says whether keys are accumulating, and a
    // store that only ever grows is how it went unnoticed for weeks. It is a
    // gauge of the live map rather than a count of insertions, so it comes back
    // down when the reclaimer runs.
    publish_guard_store(&state, readings, reclaimed);

    if dirty {
        save_state(&state).await;
    }
}

/// Take the firing alerts in as one fixed batch.
///
/// This is the half of a round that is bookkeeping, and it is a function of its
/// own because a round the pool gate holds off still runs it. `may_redrive` is
/// what it does with a batch whose row already failed: driven again on an open
/// pool, and left alone on a closed one. The complete firing snapshot is stored
/// losslessly in the body store; the task carries only the pointer, the fixed
/// dedup-key set and the three cells.
#[allow(clippy::too_many_arguments)]
async fn take_alerts_in(
    orch: &Arc<dyn OrchestratorControl>,
    config: &SignalWatcherConfig,
    source: &Arc<dyn cog_core::ActiveAlertSource>,
    bodies: Option<&Arc<dyn cog_core::BodyStore>>,
    intent_writer: Option<&Arc<dyn cog_core::EventStore>>,
    tasks: &[Task],
    state: &mut SignalGuardState,
    dirty: &mut bool,
    now: DateTime<Utc>,
    readings: &SignalWatcherReadings,
    may_redrive: bool,
) {
    // A failed read yields no intents for this tick, and the cooldown
    // bookkeeping is left untouched so the next tick retries with the
    // same slate. It also must not be read as "the alerts cleared":
    // nothing here concludes anything from absence.
    let Some(alerts) = source.list_active_alerts(i64::MAX).await else {
        return;
    };
    let keys = alert_batch_keys(&alerts);
    let firing_keys: HashSet<String> = keys.iter().cloned().collect();
    wake_alert_batches_whose_source_changed(orch, tasks, &firing_keys).await;
    // Clearing is bookkeeping about the queue already on disk: it must still
    // run when the BodyStore is absent or when nothing new can be filed.
    retire_cleared_alert_work(orch, tasks, &firing_keys).await;
    retire_superseded_single_alert_work(orch, tasks).await;
    if alerts.is_empty() {
        return;
    }
    let Some(bodies) = bodies else {
        warn!(
            "signal watcher: firing alerts were read but no BodyStore is published; \
             the lossless batch snapshot cannot be persisted, so no alert work was filed"
        );
        return;
    };

    // A batch that has not finished owns the channel. New alerts that arrive
    // while it is pending or running do not mutate it; they wait for the next
    // round after this batch reaches a terminal state.
    if tasks.iter().any(|task| {
        is_alert_batch_work(&task.id)
            && matches!(
                task.status,
                TaskStatus::Pending | TaskStatus::Scheduled | TaskStatus::Running
            )
    }) {
        readings.record(SignalOutcome::Tracked);
        return;
    }

    let task_id = alert_batch_task_id(&keys);
    let signal_key = alert_batch_signal_key(&task_id);

    if let Some(existing) = tasks.iter().find(|task| task.id == task_id) {
        match existing.status {
            TaskStatus::Failed => {
                let outcome = submit_task_attempt(
                    orch,
                    existing.clone(),
                    String::new(),
                    may_redrive,
                    None,
                    intent_writer,
                )
                .await;
                report_outcome(state, &signal_key, outcome, now, readings);
                return;
            }
            TaskStatus::Completed | TaskStatus::Cancelled => {
                let produced = alert_task_produced_change(existing);
                let cooled =
                    (now - existing.updated_at).num_seconds() >= config.report_cooldown_secs;
                if produced && !cooled {
                    readings.record(SignalOutcome::Cooldown);
                    return;
                }
                if !may_redrive {
                    readings.record(SignalOutcome::Tracked);
                    return;
                }
                *dirty = true;
                let fresh = match build_alert_batch_task(
                    task_id.clone(),
                    &alerts,
                    alerts.len(),
                    bodies,
                )
                .await
                {
                    Ok(task) => task,
                    Err(error) => {
                        warn!(error = %error, "signal watcher: could not persist the firing snapshot for a reopened alert batch");
                        readings.record(SignalOutcome::Failed);
                        return;
                    }
                };
                let goal = fresh
                    .input
                    .get("goal")
                    .and_then(|value| value.as_str())
                    .unwrap_or_default()
                    .to_string();
                let arrival = record_arrival(intent_writer, "self_signal", &goal).await;
                let outcome = submit_task_attempt(
                    orch,
                    fresh,
                    goal,
                    may_redrive,
                    arrival.as_deref(),
                    intent_writer,
                )
                .await;
                report_outcome(state, &signal_key, outcome, now, readings);
                return;
            }
            TaskStatus::Pending | TaskStatus::Scheduled | TaskStatus::Running => {
                readings.record(SignalOutcome::Tracked);
                return;
            }
        }
    }

    // A failed fixed batch whose every alert is still firing is retried on the
    // same task id; new alerts do not join it.
    if let Some(failed) = tasks.iter().find(|task| {
        is_alert_batch_work(&task.id) && task.status == TaskStatus::Failed && {
            let fixed = alert_task_keys(task);
            !fixed.is_empty() && fixed.iter().all(|key| firing_keys.contains(key))
        }
    }) {
        let key = alert_batch_signal_key(&failed.id);
        let outcome = submit_task_attempt(
            orch,
            failed.clone(),
            String::new(),
            may_redrive,
            None,
            intent_writer,
        )
        .await;
        report_outcome(state, &key, outcome, now, readings);
        return;
    }

    *dirty = true;
    let fresh = match build_alert_batch_task(task_id, &alerts, alerts.len(), bodies).await {
        Ok(task) => task,
        Err(error) => {
            warn!(error = %error, "signal watcher: could not persist the complete firing alert snapshot");
            readings.record(SignalOutcome::Failed);
            return;
        }
    };
    let goal = fresh
        .input
        .get("goal")
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_string();
    // 到达先落事实，再派活：这一批告警是这一行活的来处。
    let arrival = record_arrival(intent_writer, "self_signal", &goal).await;
    let outcome = submit_task_attempt(
        orch,
        fresh,
        goal,
        may_redrive,
        arrival.as_deref(),
        intent_writer,
    )
    .await;
    report_outcome(state, &signal_key, outcome, now, readings);
}

/// Retire pending alert work only when every alert fixed into that row has left
/// the firing set. No per-round cap: the list is the complete firing set, and a
/// row that is not cleared yet remains eligible for the next round.
async fn retire_cleared_alert_work(
    orch: &Arc<dyn OrchestratorControl>,
    tasks: &[Task],
    firing_keys: &HashSet<String>,
) {
    for task in cleared_alert_work_batches(tasks, firing_keys) {
        match orch
            .cancel_task(
                &task.id,
                cog_core::TaskCancellation::new(
                    "signal_watcher",
                    "signal_watcher.alert_batch",
                    CLEARED_ALERT_REASON,
                ),
            )
            .await
        {
            Ok(cancelled) => info!(
                task_id = %task.id,
                cascaded = cancelled.len(),
                "retired alert work whose fixed batch has stopped firing"
            ),
            Err(e) => warn!(
                task_id = %task.id,
                error = %e,
                "alert work whose batch cleared could not be retired; it keeps its place in the queue"
            ),
        }
    }
}

/// Retire pending one-alert rows now that one fixed batch owns the channel.
/// They keep their identity and state in the event stream; only the obsolete
/// per-alert queue entries are cancelled so the same alert cannot be paid for
/// twice.
async fn retire_superseded_single_alert_work(orch: &Arc<dyn OrchestratorControl>, tasks: &[Task]) {
    for task in tasks.iter().filter(|task| {
        task.status == TaskStatus::Pending
            && is_alert_work(&task.id)
            && !alert_task_produced_change(task)
            && task.completion_review().is_none()
    }) {
        match orch
            .cancel_task(
                &task.id,
                cog_core::TaskCancellation::new(
                    "signal_watcher",
                    "signal_watcher.alert_batch",
                    SUPERSEDED_ALERT_REASON,
                ),
            )
            .await
        {
            Ok(cancelled) => info!(
                task_id = %task.id,
                cascaded = cancelled.len(),
                "retired a legacy one-alert row in favor of the fixed batch"
            ),
            Err(error) => warn!(
                task_id = %task.id,
                %error,
                "legacy one-alert row could not be retired"
            ),
        }
    }
}

/// Publish what the guard store holds after this round, and how much this round
/// reclaimed.
///
/// The size is read off the map itself rather than kept as a counter beside it:
/// a counter of insertions can only grow, and a store whose size was reported
/// that way would have looked healthy for every week it was accumulating dead
/// keys. Reading the map is what lets the series come back down.
fn publish_guard_store(
    state: &SignalGuardState,
    readings: &SignalWatcherReadings,
    reclaimed: usize,
) {
    readings.guard_store(state.reported.len(), reclaimed);
}

/// This loop's name in the liveness census.
pub const SIGNAL_WATCHER_LOOP: &str = "signal_watcher";

/// Whether the upstream pool gate currently holds LLM-dependent work off.
///
/// Every intent this watcher submits ends in a squad of planner/generator/
/// evaluator agents, so a round run while the pool is down cannot produce
/// anything: it buys one refusing 503 per agent and files the run as a failure.
/// The gate is the same one the other LLM-dependent loops read; a deployment
/// with no supervisor publishes no gate, and then the watcher runs as before
/// rather than standing down for a pause nobody declared.
fn llm_held_off(gate: Option<&Arc<dyn cog_core::SchedulerGate>>) -> bool {
    gate.is_some_and(|g| g.is_paused_kind(cog_core::TaskClass::LlmDependent))
}

/// The ticker this loop runs its rounds on: the first round one period out, and
/// every round after it a period apart.
///
/// A fresh interval's first tick completes at once, which is what the other
/// loops here want. This one does not: at process start the pool guard has not
/// published a verdict yet -- its own read of the pool is still in flight -- so
/// the gate is open for want of an answer rather than because the pool is well.
/// A round run then redrives exactly the alerts the gate was added to hold, and
/// it did so on every restart. Waiting a period costs the first round a period
/// and leaves the rest of the schedule alone; the guard's first pass is far
/// shorter than that, so the round is decided by a verdict instead of by its
/// absence.
fn round_ticker(interval: Duration) -> tokio::time::Interval {
    tokio::time::interval_at(tokio::time::Instant::now() + interval, interval)
}

/// Background loop; follows the same shutdown pattern as the baseline port
/// trigger loop.
// Same shape as `tick`: the sources are wired independently and the caller is
// the composition root, so a carrier struct here would only rename the wiring.
#[allow(clippy::too_many_arguments)]
pub fn spawn_signal_watcher_loop(
    orchestrator: Arc<dyn OrchestratorControl>,
    config: SignalWatcherConfig,
    shutdown: cog_core::ShutdownSignal,
    alert_source: Option<Arc<dyn cog_core::ActiveAlertSource>>,
    bodies: Option<Arc<dyn cog_core::BodyStore>>,
    taste_source: Option<Arc<dyn cog_core::TasteIntentSource>>,
    intent_reader: Option<Arc<dyn cog_core::IntentReader>>,
    intent_writer: Option<Arc<dyn cog_core::EventStore>>,
    readings: Arc<SignalWatcherReadings>,
    llm_gate: Option<Arc<dyn cog_core::SchedulerGate>>,
) -> tokio::task::JoinHandle<()> {
    let interval = Duration::from_secs(config.poll_interval_secs);
    info!(
        interval_secs = interval.as_secs(),
        failure_recurrence_threshold = config.failure_recurrence_threshold,
        backlog_threshold = config.backlog_threshold,
        self_audit_interval_secs = config.self_audit_interval_secs,
        alert_channel = alert_source.is_some() && config.alert_channel_enabled,
        taste_channel = taste_source.is_some() && config.taste_channel_enabled,
        intent_channel =
            intent_reader.is_some() && intent_writer.is_some() && config.intent_channel_enabled,
        "self-discovery signal watcher started"
    );
    // Self-discovery: if this loop stops, the system stops noticing its own
    // failures, and the signals it derives simply stop appearing -- which reads
    // the same as a system with nothing wrong.
    cog_core::loop_health::spawn(
        SIGNAL_WATCHER_LOOP,
        cog_core::loop_health::Cadence::Periodic(interval),
        shutdown.clone(),
        // Rebuilt per attempt, so everything the body consumes is cloned here.
        move |beat| {
            let orchestrator = orchestrator.clone();
            let config = config.clone();
            let shutdown = shutdown.clone();
            let alert_source = alert_source.clone();
            let bodies = bodies.clone();
            let taste_source = taste_source.clone();
            let intent_reader = intent_reader.clone();
            let intent_writer = intent_writer.clone();
            let readings = readings.clone();
            let llm_gate = llm_gate.clone();
            async move {
                // Set by the loop that is about to run rather than by the
                // caller that asked for it: the flag names a watcher that is
                // running, and a caller cannot know that a spawn it requested
                // was the one that took.
                readings.mark_running();
                // One period before the first round: see `round_ticker`.
                let mut ticker = round_ticker(interval);
                // Reported on the edge, not once per round: the round runs at
                // least once a minute and a down pool lasts days.
                let mut held = false;
                // Whether this process has already put the signal projects
                // written before the anchor existed back into shape. Once, not
                // per round: see `settle_signal_parents`.
                let mut parents_settled = false;
                loop {
                    // Every cycle is stamped, including the many that find nothing to
                    // report: a quiet system is the ordinary case here.
                    beat.beat();
                    tokio::select! {
                        biased;
                        _ = shutdown.wait() => break,
                        // select-sleep: pace — 一拍一次：那一支取消的是等待本身（读或 tick，重来即可），不是一段做了一半的活
                        _ = ticker.tick() => {
                            let standing_down = llm_held_off(llm_gate.as_ref());
                            if standing_down != held {
                                held = standing_down;
                                if standing_down {
                                    info!(
                                        "LLM upstream pool unavailable; the round takes the alerts in and files no other work until it recovers"
                                    );
                                }
                            }
                            tick(
                                &orchestrator,
                                &config,
                                alert_source.as_ref(),
                                bodies.as_ref(),
                                taste_source.as_ref(),
                                intent_reader.as_ref(),
                                intent_writer.as_ref(),
                                &readings,
                                standing_down,
                                &mut parents_settled,
                            )
                            .await;
                        }
                    }
                }
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_signature_strips_digits_and_collapses_space() {
        let a = error_signature("CI run 34075549276 failed on job 12");
        let b = error_signature("CI run 999 failed on job 3");
        assert_eq!(a, b);
        assert_eq!(a, "ci run failed on job");
    }

    #[test]
    fn error_signature_handles_empty_and_truncates() {
        assert_eq!(error_signature(""), "unknown");
        let long = "x".repeat(200);
        assert_eq!(error_signature(&long).len(), 80);
    }

    #[test]
    fn cooldown_elapsed_only_after_the_window() {
        let mut state = SignalGuardState::default();
        let now = Utc::now();
        assert!(cooldown_elapsed(&state, "k", 3600, now));
        state.reported.insert("k".into(), now);
        assert!(!cooldown_elapsed(&state, "k", 3600, now));
        assert!(cooldown_elapsed(
            &state,
            "k",
            3600,
            now + chrono::Duration::seconds(3601)
        ));
    }

    /// The reclaimer drops the expired keys and keeps the live ones, so the
    /// store's size is the number of keys still holding something back.
    #[test]
    fn reclaiming_drops_only_the_entries_whose_cooldown_ran_out() {
        let now = Utc::now();
        let mut state = SignalGuardState::default();
        state
            .reported
            .insert("expired".into(), now - chrono::Duration::seconds(86_401));
        state
            .reported
            .insert("live".into(), now - chrono::Duration::seconds(86_399));

        assert_eq!(prune_elapsed(&mut state, 86_400, now), 1);
        assert_eq!(state.reported.len(), 1);
        assert!(state.reported.contains_key("live"));
    }

    /// Reclaiming is invisible to the decision the store is for. Every key
    /// answers `cooldown_elapsed` the same way before and after, including the
    /// keys that were dropped -- which is what makes it safe to do at all, and
    /// what a future change to either side has to keep true.
    #[test]
    fn reclaiming_changes_no_cooldown_verdict() {
        let now = Utc::now();
        let mut state = SignalGuardState::default();
        for (key, ago) in [
            ("long_expired", 200_000),
            ("just_expired", 86_400),
            ("live", 10),
            ("fresh", 0),
        ] {
            state
                .reported
                .insert(key.into(), now - chrono::Duration::seconds(ago));
        }
        // `absent` is the control: it was never in the store, and its verdict
        // has to match the one an expired key gets after reclaiming.
        let keys = ["long_expired", "just_expired", "live", "fresh", "absent"];
        let before: Vec<bool> = keys
            .iter()
            .map(|k| cooldown_elapsed(&state, k, 86_400, now))
            .collect();

        prune_elapsed(&mut state, 86_400, now);

        let after: Vec<bool> = keys
            .iter()
            .map(|k| cooldown_elapsed(&state, k, 86_400, now))
            .collect();
        assert_eq!(before, after, "reclaiming moved a cooldown verdict");
    }

    /// The reclaimer runs on the boundary the check uses: an entry exactly at
    /// its cooldown is permitted again and is reclaimed, not held for one more
    /// round. The two sides have to meet, or a store pruned on a stricter
    /// boundary would keep entries that can no longer act.
    #[test]
    fn the_reclaimer_and_the_check_agree_on_the_boundary() {
        let now = Utc::now();
        let mut state = SignalGuardState::default();
        state.reported.insert(
            "at_boundary".into(),
            now - chrono::Duration::seconds(86_400),
        );
        assert!(cooldown_elapsed(&state, "at_boundary", 86_400, now));
        assert_eq!(prune_elapsed(&mut state, 86_400, now), 1);
    }

    /// The published size is the map's own length, so a reclaimed key leaves
    /// the series as well as the file. A count kept beside the store could only
    /// rise, and the state it would have reported during the weeks this store
    /// was accumulating dead keys is indistinguishable from a healthy one.
    #[tokio::test]
    async fn the_published_size_is_the_store_it_was_read_from() {
        let now = Utc::now();
        let readings = SignalWatcherReadings::new();
        readings.mark_running();
        readings.tick();

        let mut state = SignalGuardState::default();
        for (key, ago) in [("live", 10), ("dead", 200_000)] {
            state
                .reported
                .insert(key.into(), now - chrono::Duration::seconds(ago));
        }
        let reclaimed = prune_elapsed(&mut state, 86_400, now);
        publish_guard_store(&state, &readings, reclaimed);

        use cog_core::Observable;
        let metrics = readings.collect_metrics("").await.unwrap();
        let value = |name: &str| {
            metrics
                .iter()
                .find(|m| m.name == name)
                .map(|m| m.value)
                .unwrap_or(-1.0)
        };
        assert_eq!(
            value(crate::signal_readings::SIGNAL_GUARD_ENTRIES_METRIC),
            1.0
        );
        assert_eq!(
            value(crate::signal_readings::SIGNAL_GUARD_RECLAIMED_METRIC),
            1.0
        );
    }

    #[test]
    fn a_submission_that_never_landed_does_not_spend_the_cooldown() {
        let mut state = SignalGuardState::default();
        let now = Utc::now();
        let readings = SignalWatcherReadings::new();
        assert!(!report_outcome(
            &mut state,
            "alert:x",
            IntentOutcome::Failed("orchestrator unreachable".into()),
            now,
            &readings
        ));
        assert!(
            cooldown_elapsed(&state, "alert:x", 86400, now),
            "提交没落地就不能计冷却，否则一次编排器抖动会让信号静默一整个周期"
        );
    }

    #[test]
    fn a_landed_submission_spends_the_cooldown() {
        let mut state = SignalGuardState::default();
        let now = Utc::now();
        let readings = SignalWatcherReadings::new();
        assert!(report_outcome(
            &mut state,
            "alert:x",
            IntentOutcome::Registered,
            now,
            &readings
        ));
        assert!(!cooldown_elapsed(&state, "alert:x", 86400, now));
        assert!(report_outcome(
            &mut state,
            "alert:z",
            IntentOutcome::Resubmitted,
            now,
            &readings
        ));
        assert!(
            !cooldown_elapsed(&state, "alert:z", 86400, now),
            "重新提交换掉的是一条已经结束的行，代价和一次新提交一样"
        );
    }

    #[test]
    fn a_tracked_signal_stays_unrecorded_so_a_later_failure_is_seen() {
        let mut state = SignalGuardState::default();
        let now = Utc::now();
        let readings = SignalWatcherReadings::new();
        assert!(report_outcome(
            &mut state,
            "alert:x",
            IntentOutcome::Tracked,
            now,
            &readings
        ));
        assert!(
            cooldown_elapsed(&state, "alert:x", 86400, now),
            "任务还在手上就不该记账：它一旦失败，下一轮要立刻能发现并重新驱动"
        );
    }

    /// Every way a submission can end is counted, under the name that says how
    /// it ended. An arm that returned without recording would put a whole class
    /// of round back into the one reading this family exists to break apart.
    #[tokio::test]
    async fn every_submission_outcome_is_counted_under_its_own_name() {
        use cog_core::contract::observability::Observable;

        for (outcome, expected) in [
            (
                IntentOutcome::Registered,
                SignalOutcome::Registered.as_str(),
            ),
            (IntentOutcome::Tracked, SignalOutcome::Tracked.as_str()),
            (
                IntentOutcome::Resubmitted,
                SignalOutcome::Resubmitted.as_str(),
            ),
            (
                IntentOutcome::Failed("orchestrator unreachable".into()),
                SignalOutcome::Failed.as_str(),
            ),
        ] {
            let readings = SignalWatcherReadings::new();
            readings.mark_running();
            let mut state = SignalGuardState::default();
            report_outcome(&mut state, "k", outcome, Utc::now(), &readings);

            let counted: Vec<(String, f64)> = readings
                .collect_metrics("")
                .await
                .unwrap()
                .into_iter()
                .filter(|m| m.name == crate::signal_readings::SIGNAL_OUTCOMES_METRIC)
                .map(|m| {
                    (
                        m.labels
                            .get(crate::signal_readings::OUTCOME_LABEL)
                            .cloned()
                            .unwrap_or_default(),
                        m.value,
                    )
                })
                .collect();
            assert_eq!(
                counted
                    .iter()
                    .find(|(label, _)| label == expected)
                    .map(|(_, value)| *value),
                Some(1.0),
                "{expected} was not counted"
            );
            assert_eq!(
                counted.iter().map(|(_, value)| *value).sum::<f64>(),
                1.0,
                "one submission has to record exactly one outcome"
            );
        }
    }

    /// A row in the state a caller asks for; these tests differ only in these
    /// two fields, and both are what the decision turns on.
    fn intent_row(status: TaskStatus) -> Task {
        let mut task = Task::new(
            "intent",
            TaskType::Custom("self_signal".into()),
            serde_json::json!({}),
        );
        task.status = status;
        task
    }

    #[test]
    fn intent_action_maps_task_state_to_the_right_move() {
        assert_eq!(intent_action(None, true), IntentAction::Submit);
        for terminal in [
            TaskStatus::Failed,
            TaskStatus::Completed,
            TaskStatus::Cancelled,
        ] {
            assert_eq!(
                intent_action(Some(&intent_row(terminal)), true),
                IntentAction::Resubmit
            );
        }
        for live in [
            TaskStatus::Pending,
            TaskStatus::Scheduled,
            TaskStatus::Running,
        ] {
            assert_eq!(
                intent_action(Some(&intent_row(live)), true),
                IntentAction::None,
                "{live:?} 不该再提交或重驱动"
            );
        }
    }

    /// A round the pool gate holds off files the signal and drives nothing, so
    /// the two answers that would spend the pool -- re-driving a failed row and
    /// resubmitting a finished one -- both come back as "leave it alone". The
    /// first filing still goes through: a signal with no row is a signal nothing
    /// knows about, and writing that row spends no LLM call.
    #[test]
    fn a_held_off_round_files_a_new_row_and_drives_no_old_one() {
        assert_eq!(intent_action(None, false), IntentAction::Submit);
        for existing in [
            TaskStatus::Failed,
            TaskStatus::Completed,
            TaskStatus::Cancelled,
            TaskStatus::Pending,
        ] {
            assert_eq!(
                intent_action(Some(&intent_row(existing)), false),
                IntentAction::None,
                "{existing:?} 在池关门时不该被驱动"
            );
        }
    }

    /// A row that has reached a terminal state holds the id but is not work in
    /// hand: the attempt is over and the signal is still firing, so it has to
    /// be cleared and refiled rather than left sitting there until the store
    /// ages it out.
    #[test]
    fn a_finished_task_is_resubmitted_rather_than_redriven() {
        assert_eq!(
            intent_action(Some(&intent_row(TaskStatus::Completed)), true),
            IntentAction::Resubmit
        );
        assert_eq!(
            intent_action(Some(&intent_row(TaskStatus::Cancelled)), true),
            IntentAction::Resubmit
        );
    }

    /// What a round files and what it leaves alone, read off the store it wrote
    /// to rather than off the return value of any one call.
    struct FilingOrchestrator {
        tasks: std::sync::Mutex<Vec<Task>>,
        requeued: std::sync::Mutex<Vec<(String, String)>>,
        /// 测试用：整份行表读不成（模拟一个读不出来的 store）。
        graph_unreadable: std::sync::atomic::AtomicBool,
        /// 测试用：读到这些 id 的那一问答不上来。
        unreadable: std::sync::Mutex<std::collections::HashSet<String>>,
    }

    impl FilingOrchestrator {
        fn holding(tasks: Vec<Task>) -> Self {
            Self {
                tasks: std::sync::Mutex::new(tasks),
                requeued: std::sync::Mutex::new(Vec::new()),
                graph_unreadable: std::sync::atomic::AtomicBool::new(false),
                unreadable: std::sync::Mutex::new(std::collections::HashSet::new()),
            }
        }

        /// 整份行表这一问问不上来。
        fn forget_the_graph(&self) {
            self.graph_unreadable
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }

        /// 读这一行的那一问答不上来。
        fn fail_read_of(&self, id: &str) {
            self.unreadable.lock().unwrap().insert(id.to_string());
        }

        fn filed(&self) -> Vec<Task> {
            self.tasks.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl OrchestratorControl for FilingOrchestrator {
        async fn submit_goal_auto(
            &self,
            _goal: &str,
            tasks: Vec<Task>,
        ) -> cog_core::SFResult<Vec<String>> {
            let mut held = self.tasks.lock().unwrap();
            let mut ids = Vec::new();
            for task in tasks {
                // An id the store already holds is the idempotent no-op the real
                // graph makes of it, so a test cannot mistake a duplicate for a
                // filing.
                if held.iter().any(|t| t.id == task.id) {
                    continue;
                }
                ids.push(task.id.clone());
                held.push(task);
            }
            Ok(ids)
        }

        async fn get_all_tasks(&self) -> Vec<Task> {
            self.filed()
        }

        /// 如实报错的那两条读：只有 store 读不出来时才走 `Err`，其余照内存答。
        async fn get_all_tasks_checked(&self) -> cog_core::SFResult<Vec<Task>> {
            if self
                .graph_unreadable
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                return Err(cog_core::SFError::Database(
                    "store unavailable: cannot read the task graph".into(),
                ));
            }
            Ok(self.filed())
        }

        async fn get_task_checked(&self, task_id: &str) -> cog_core::SFResult<Option<Task>> {
            if self.unreadable.lock().unwrap().contains(task_id) {
                return Err(cog_core::SFError::Database(format!(
                    "store unavailable: cannot read task {task_id}"
                )));
            }
            Ok(self.get_task(task_id).await)
        }

        async fn get_task(&self, task_id: &str) -> Option<Task> {
            self.filed().into_iter().find(|t| t.id == task_id)
        }

        async fn submit_goal(&self, _goal: &str, _tasks: Vec<Task>) -> cog_core::SFResult<()> {
            unimplemented!()
        }
        async fn add_task(&self, task: Task) -> cog_core::SFResult<()> {
            let mut held = self.tasks.lock().unwrap();
            if !held.iter().any(|t| t.id == task.id) {
                held.push(task);
            }
            Ok(())
        }
        async fn replace_task(&self, task: Task) -> cog_core::SFResult<()> {
            let mut held = self.tasks.lock().unwrap();
            let Some(slot) = held.iter_mut().find(|t| t.id == task.id) else {
                return Err(cog_core::SFError::Internal(format!(
                    "replace_task: no row {}",
                    task.id
                )));
            };
            *slot = task;
            Ok(())
        }
        async fn get_ready_tasks(&self) -> Vec<Task> {
            vec![]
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
            _p: Option<cog_core::contract::outcome::FailureCause>,
        ) -> cog_core::SFResult<Vec<String>> {
            unimplemented!()
        }
        async fn requeue_task(&self, task_id: &str, reason: &str) -> cog_core::SFResult<()> {
            self.requeued
                .lock()
                .unwrap()
                .push((task_id.to_string(), reason.to_string()));
            if let Some(slot) = self
                .tasks
                .lock()
                .unwrap()
                .iter_mut()
                .find(|task| task.id == task_id)
            {
                slot.status = TaskStatus::Pending;
                slot.error = Some(reason.to_string());
            }
            Ok(())
        }
        async fn cancel_task(
            &self,
            t: &str,
            cancellation: cog_core::TaskCancellation,
        ) -> cog_core::SFResult<Vec<String>> {
            let mut held = self.tasks.lock().unwrap();
            let Some(slot) = held.iter_mut().find(|x| x.id == t) else {
                return Err(cog_core::SFError::Internal(format!(
                    "cancel_task: no row {t}"
                )));
            };
            slot.status = TaskStatus::Cancelled;
            slot.error = Some(cancellation.reason);
            Ok(Vec::new())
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
        async fn delete_task(&self, t: &str) -> cog_core::SFResult<()> {
            self.tasks.lock().unwrap().retain(|row| row.id != t);
            Ok(())
        }
        async fn all_completed(&self) -> bool {
            false
        }
    }

    /// 同一个条件响两轮：两行都是真实任务，属于同一个项目，没有占位锚点。
    #[tokio::test]
    async fn two_filings_for_one_signal_are_two_real_tasks_in_one_project() {
        let orch: Arc<dyn OrchestratorControl> = Arc::new(FilingOrchestrator::holding(vec![]));
        let detail = serde_json::json!({"kind": "persisted_alert", "rule": "pool_down"});
        let project = signal_project_key(&detail).expect("这份 detail 指名了项目");
        for round in 0..2 {
            let outcome = submit_intent(
                &orch,
                format!("self-signal-alert-pool-{round}"),
                "self_signal",
                format!("修掉 pool_down，第 {round} 轮"),
                detail.clone(),
                true,
                None,
                None,
            )
            .await;
            assert!(
                matches!(outcome, IntentOutcome::Registered),
                "第 {round} 轮没登记上：{outcome:?}"
            );
        }

        let filed = orch.get_all_tasks().await;
        let in_project: Vec<&Task> = filed
            .iter()
            .filter(|t| t.event_id.as_deref() == Some(project.as_str()))
            .collect();
        assert_eq!(in_project.len(), 2, "两轮信号各是一条真实任务，没有锚点");
        assert!(in_project.iter().all(|t| t.parent_task_id.is_none()));
        assert!(in_project
            .iter()
            .all(|t| matches!(&t.task_type, TaskType::Custom(kind) if kind == SIGNAL_TASK_TYPE)));
    }

    /// 告警自己说了该谁动，它派生出来的活就得带着那句话。
    ///
    /// 归属读数按行问「这一行带没带面」：规则申报的面随 labels 抄进告警行，而由它
    /// 派生的修复目标如果在这一跳把面丢了，后面关于这份工作的每一条判退都只能读成
    /// `no_face`——面一直在源头写着，却在第一跳被丢掉。2026-11-03 实测：两条正 firing
    /// 的 `decomposition_wbs` 就是 `signal:persisted_alert/...` 目标派生的，面全空。
    ///
    /// 面必须同时落在**锚点**上：目标的身份行是锚点，分解器从那一行取面，再发给它拆
    /// 出来的每一片。
    #[tokio::test]
    async fn a_signal_filed_for_an_alert_carries_the_face_the_alert_declared() {
        let orch: Arc<dyn OrchestratorControl> = Arc::new(FilingOrchestrator::holding(vec![]));
        let detail = serde_json::json!({
            "kind": "persisted_alert",
            "rule": "llm_upstream_pool_down",
            "labels": { cog_core::ALERT_FACE_LABEL: "可观测与告警" },
        });
        let outcome = submit_intent(
            &orch,
            "self-signal-alert-face".to_string(),
            "self_signal",
            "修掉 pool_down".to_string(),
            detail.clone(),
            true,
            None,
            None,
        )
        .await;
        assert!(matches!(outcome, IntentOutcome::Registered), "{outcome:?}");

        let filed = orch.get_all_tasks().await;
        let row = filed
            .iter()
            .find(|t| t.id == "self-signal-alert-face")
            .expect("信号行必须写出来");
        assert_eq!(row.face_id.as_deref(), Some("可观测与告警"));
    }

    /// 告警没说面，就不要编一个：空字符串会被读成一个名叫「空」的面，比缺席更糟。
    #[tokio::test]
    async fn a_signal_whose_alert_names_no_face_stays_faceless() {
        let orch: Arc<dyn OrchestratorControl> = Arc::new(FilingOrchestrator::holding(vec![]));
        // 空白面先放进变量，不直接写进标签那一格：源码里「标签名后面紧跟一个字面量」
        // 的那一形是「写者给告警行挂的面」，会被载体对账逐条读成声明，而这一格要造的
        // 恰恰是一个不该被当成面的值。
        let blank = "   ";
        let detail = serde_json::json!({
            "kind": "persisted_alert",
            "rule": "pool_down",
            "labels": { cog_core::ALERT_FACE_LABEL: blank },
        });
        let outcome = submit_intent(
            &orch,
            "self-signal-alert-blank".to_string(),
            "self_signal",
            "修掉 pool_down".to_string(),
            detail.clone(),
            true,
            None,
            None,
        )
        .await;
        assert!(matches!(outcome, IntentOutcome::Registered), "{outcome:?}");

        let project = signal_project_key(&detail).expect("这份 detail 指名了项目");
        for row in orch
            .get_all_tasks()
            .await
            .iter()
            .filter(|t| t.event_id.as_deref() == Some(project.as_str()))
        {
            assert_eq!(row.face_id, None, "{} 不该凭空长出一个面", row.id);
        }
    }

    /// 早先写下的信号行没有验收标准：一次结算按它**自己存下的那次读数**补上。
    ///
    /// 这一格挡的是「改成提交时才写」留下的存量：提交只修它自己那一行，而一个已经
    /// 不再问的条件永远不会再被提交一次，所以那 1194 行会一直空着，项目视图里每一
    /// 行都是关不掉的活。
    ///
    /// 判据取自行自己的 payload 而不是结算那一轮的活读数：这一行是为哪条规则建的，
    /// 就该在哪条规则不响时合上；拿今天的读数去补，会让旧行写下一个它没被建来管的
    /// 条件。射程也钉住：别的项目、以及没有留下读数的行一行都不动。
    #[tokio::test]
    async fn a_signal_row_written_before_the_criterion_existed_is_given_one() {
        let project = "signal:persisted_alert/pool_down";
        let detail = serde_json::json!({"kind": "persisted_alert", "rule": "PoolDown"});
        let row = |id: &str, project: Option<&str>, payload: serde_json::Value| {
            let mut task = Task::new(
                id.to_string(),
                TaskType::Custom("self_signal".into()),
                payload,
            );
            task.event_id = project.map(str::to_string);
            task
        };
        let orch: Arc<dyn OrchestratorControl> = Arc::new(FilingOrchestrator::holding(vec![
            // 早先的信号行：一个项目一个根，形状已经对，缺的只是验收标准。
            row(
                "self-signal-old",
                Some(project),
                serde_json::json!({"goal": "g", "signal": detail}),
            ),
            // 没有留下读数的一行：没有东西可说，就不说。
            row(
                "self-signal-bare",
                Some(project),
                serde_json::json!({"goal": "g"}),
            ),
            // 别的生产者派的行：就算负载里也带一份 `signal`，也不是这一路派的，
            // 不在射程内。射程按派行的类型认——那是提交时写下的东西，不随 id 变。
            {
                let mut task = Task::new(
                    "change-ledger-x".to_string(),
                    TaskType::Custom("change_ledger".into()),
                    serde_json::json!({"goal": "g", "signal": detail}),
                );
                task.event_id = Some("3f0c1d2e-0000-4000-8000-000000000000".into());
                task
            },
        ]));

        let tasks = orch.get_all_tasks().await;
        let settled = settle_signal_parents(&orch, &tasks).await;
        assert_eq!(settled.criteria, 1, "{settled:?}");
        assert_eq!(settled.failed, 0, "{settled:?}");
        assert_eq!(settled.remaining, 0, "{settled:?}");

        let after = orch.get_all_tasks().await;
        let filled = after.iter().find(|t| t.id == "self-signal-old").unwrap();
        assert_eq!(
            filled.how_it_ends(),
            vec![signal_acceptance(&detail, Some(project))],
            "补上的判据必须是这一行自己那条规则，不是别的读数"
        );
        assert!(
            filled.how_it_ends()[0].contains("PoolDown"),
            "判据要点名这条行是为哪条规则建的：{:?}",
            filled.how_it_ends()
        );
        for untouched in ["self-signal-bare", "change-ledger-x"] {
            let task = after.iter().find(|t| t.id == untouched).unwrap();
            assert!(
                !task.states_how_it_ends(),
                "{} 不该被补：它没有留下读数，或者不是这一路派出的行",
                untouched
            );
        }
    }

    /// 早先那种「一次提交铸一个 uuid」的行，也在这趟回填的射程里。
    ///
    /// 这正是 2026-11-02 现网的形状：1066 条 `self_signal` 行里没有一条的
    /// `event_id` 以 `signal:` 开头——分组项目是后来才有的，之前每一次提交都自己
    /// 铸一个 uuid。按项目前缀圈定「哪些行是这一路的」，圈中的恰好是缺陷没碰到的
    /// 那些、漏掉它碰到的全部，于是回填每五分钟跑一趟、跑了一整天，那一千多行的
    /// 判据一栏一直是空的，警报读作「没人来」。射程按类型认，正是为此。
    #[tokio::test]
    async fn a_row_filed_under_a_uuid_goal_is_still_this_watchers_to_fill() {
        let detail = serde_json::json!({"kind": "persisted_alert", "rule": "PoolDown"});
        let legacy_goal = "60af7df5-3f9c-4aed-9e8f-0b0e8d6a6fb7";
        let mut legacy = Task::new(
            "self-signal-legacy".to_string(),
            TaskType::Custom(SIGNAL_TASK_TYPE.into()),
            serde_json::json!({"goal": "g", "signal": detail}),
        );
        legacy.event_id = Some(legacy_goal.to_string());
        let orch: Arc<dyn OrchestratorControl> =
            Arc::new(FilingOrchestrator::holding(vec![legacy]));

        let tasks = orch.get_all_tasks().await;
        let settled = settle_filings(&orch, &tasks).await;
        assert_eq!(
            settled.criteria, 1,
            "uuid 名下的一行也是这一路派的：{settled:?}"
        );

        let after = orch.get_all_tasks().await;
        let filled = after.iter().find(|t| t.id == "self-signal-legacy").unwrap();
        assert_eq!(
            filled.how_it_ends(),
            vec![signal_acceptance(&detail, Some(legacy_goal))]
        );
    }

    /// 一次结算只写一批，剩下的记在 `remaining` 上让下一轮接着写——存量有上千行，
    /// 一轮全写完会把这一侧的写压在别的 pass 上。
    #[tokio::test]
    async fn a_settle_writes_one_batch_and_says_how_much_is_left() {
        let total = SIGNAL_SETTLE_BATCH + 3;
        let tasks: Vec<Task> = (0..total)
            .map(|i| {
                let project = format!("signal:persisted_alert/rule-{i}");
                let detail =
                    serde_json::json!({"kind": "persisted_alert", "rule": format!("R{i}")});
                let mut task = Task::new(
                    format!("self-signal-{i}"),
                    TaskType::Custom("self_signal".into()),
                    serde_json::json!({"goal": "g", "signal": detail}),
                );
                task.event_id = Some(project);
                task
            })
            .collect();
        let orch: Arc<dyn OrchestratorControl> = Arc::new(FilingOrchestrator::holding(tasks));

        let first = orch.get_all_tasks().await;
        let settled = settle_signal_parents(&orch, &first).await;
        assert_eq!(settled.criteria, SIGNAL_SETTLE_BATCH, "{settled:?}");
        assert_eq!(settled.remaining, 3, "{settled:?}");

        let second = orch.get_all_tasks().await;
        let settled = settle_signal_parents(&orch, &second).await;
        assert_eq!(settled.criteria, 3, "{settled:?}");
        assert_eq!(settled.remaining, 0, "{settled:?}");
        assert!(
            orch.get_all_tasks()
                .await
                .iter()
                .all(|t| !!t.states_how_it_ends()),
            "第二轮之后还有行没补上"
        );
    }

    /// 一轮读不到整份行表，就不是「安静的一轮」。
    ///
    /// 这一轮里每一个信号都从这一次读里派生，读不到就等于图上一个失败、一段积压、
    /// 一条待补的行都没有——与一个真的没事的系统逐字同形。所以它不判任何信号，
    /// 并且要在读数面单独记一笔（`unread`）：`ticks` 照涨、信号照零的那种瘦身版
    /// 读数，正是这一族要拆掉的那一层。
    ///
    /// 断言落在读数上：审计与告警通道都关掉之后，这一轮本来什么也不会写，折叠读那
    /// 一版照常往下走、`unread` 停在 0，这条测试就红。
    #[tokio::test]
    async fn a_round_that_cannot_read_the_graph_judges_nothing_and_says_so() {
        let orch = Arc::new(FilingOrchestrator::holding(vec![intent_row(
            TaskStatus::Failed,
        )]));
        orch.forget_the_graph();
        let orch: Arc<dyn OrchestratorControl> = orch;
        let config = SignalWatcherConfig {
            self_audit_interval_secs: 0,
            alert_channel_enabled: false,
            ..Default::default()
        };
        let readings = SignalWatcherReadings::new();
        readings.mark_running();
        let mut parents_settled = false;

        tick(
            &orch,
            &config,
            None,
            None,
            None,
            None,
            None,
            &readings,
            false,
            &mut parents_settled,
        )
        .await;

        assert_eq!(
            orch.get_all_tasks().await.len(),
            1,
            "读不到图的一轮不该写出任何东西"
        );
        assert!(
            !parents_settled,
            "没读到图就没法说「这一趟已经补完」，下一拍要接着问"
        );

        use cog_core::Observable;
        let metrics = readings.collect_metrics("").await.unwrap();
        let value = |name: &str| {
            metrics
                .iter()
                .find(|m| m.name == name)
                .map(|m| m.value)
                .unwrap_or(-1.0)
        };
        assert_eq!(
            value(crate::signal_readings::SIGNAL_TICKS_METRIC),
            1.0,
            "这一轮发生过，节拍要数上"
        );
        assert_eq!(
            value(crate::signal_readings::SIGNAL_UNREAD_METRIC),
            1.0,
            "读不到图的那一轮要单独记一笔，否则它与安静的一轮读数一样"
        );
        for outcome in crate::signal_readings::SIGNAL_OUTCOMES {
            let counted = metrics
                .iter()
                .filter(|m| m.name == crate::signal_readings::SIGNAL_OUTCOMES_METRIC)
                .filter(|m| {
                    m.labels
                        .get(crate::signal_readings::OUTCOME_LABEL)
                        .map(String::as_str)
                        == Some(*outcome)
                })
                .map(|m| m.value)
                .next()
                .unwrap_or(-1.0);
            assert_eq!(counted, 0.0, "{outcome} 在没读到图的一轮里不该动");
        }
    }

    /// 补写判据的那一趟，行本身读不出来时不是「这行不在了」。
    ///
    /// 读不出来就把这一行留到下一拍，`remaining` 照实加一：一读失败就当作行没了，
    /// 等于让这一趟宣布自己已经补完，而下一拍也永远不会再来问它。
    #[tokio::test]
    async fn a_signal_row_whose_read_fails_is_left_for_the_next_tick() {
        let mut row = Task::new(
            "self-signal-unreadable".to_string(),
            TaskType::Custom(SIGNAL_TASK_TYPE.into()),
            serde_json::json!({
                "goal": "g",
                "signal": {"kind": "persisted_alert", "rule": "PoolDown"},
            }),
        );
        row.status = TaskStatus::Pending;
        let orch = Arc::new(FilingOrchestrator::holding(vec![row.clone()]));
        orch.fail_read_of(&row.id);
        let orch: Arc<dyn OrchestratorControl> = orch;
        let mut settled = SettledSignals::default();

        fill_signal_criteria(&orch, std::slice::from_ref(&row), &mut settled).await;

        assert_eq!(settled.criteria, 0, "{settled:?}");
        assert_eq!(settled.failed, 0, "读不到不是「写失败」：{settled:?}");
        assert_eq!(settled.remaining, 1, "读不到的行要留到下一拍：{settled:?}");
        let after = orch.get_all_tasks().await;
        assert!(
            after[0].how_it_ends().is_empty(),
            "读不到的一行什么都没写，不该凭空长出一条判据"
        );
    }

    /// 「先读后判」那一问答不上来时，不能当作「库里没有这一行」。
    ///
    /// 读的结果决定这一投是 Tracked 还是 Submit；读失败被读成 None，就会照着同一
    /// 个固定 id 再投一次，而真实 store 对重复 id 是直接报错的——此后每拍都投、
    /// 每拍都报错。所以它按一次失败的上报处理（下一拍重试），不重投。
    #[tokio::test]
    async fn an_intent_whose_row_cannot_be_read_is_reported_failed_not_resubmitted() {
        let id = "self-signal-backlog".to_string();
        let mut row = Task::new(
            id.clone(),
            TaskType::Custom(SIGNAL_TASK_TYPE.into()),
            serde_json::json!({}),
        );
        row.status = TaskStatus::Running;
        let orch = Arc::new(FilingOrchestrator::holding(vec![row]));
        orch.fail_read_of(&id);
        let orch: Arc<dyn OrchestratorControl> = orch;

        let outcome = submit_intent(
            &orch,
            id.clone(),
            SIGNAL_TASK_TYPE,
            "goal".to_string(),
            serde_json::json!({"kind": "queue_backlog"}),
            true,
            None,
            None,
        )
        .await;

        assert!(
            matches!(outcome, IntentOutcome::Failed(_)),
            "读不到在手的行时这一投要报失败、下一拍重试：{outcome:?}"
        );
        assert_eq!(
            orch.get_all_tasks().await.len(),
            1,
            "读不到在手的行时不该再投一次（真实 store 会按重复 id 报错）"
        );
    }

    /// A signal whose task is already in hand still closes the arrival it just
    /// wrote: tracked and re-driven attempts must each leave one `intent_triaged`.
    #[tokio::test]
    async fn a_signal_already_in_hand_still_triages_its_arrival() {
        #[derive(Default)]
        struct Rec(std::sync::Mutex<Vec<cog_core::FactEvent>>);
        #[async_trait::async_trait]
        impl cog_core::EventStore for Rec {
            fn writer(&self) -> &str {
                "probe"
            }
            fn next_event_id(&self) -> String {
                format!("01SIG{:020}", self.0.lock().unwrap().len())
            }
            async fn append(&self, event: cog_core::FactEvent) -> cog_core::SFResult<()> {
                self.0.lock().unwrap().push(event);
                Ok(())
            }
        }
        let mut row = Task::new(
            "self-signal-backlog".to_string(),
            TaskType::Custom(SIGNAL_TASK_TYPE.into()),
            serde_json::json!({}),
        );
        row.status = TaskStatus::Running;
        let orch = Arc::new(FilingOrchestrator::holding(vec![row]));
        let orch: Arc<dyn OrchestratorControl> = orch;
        let events = Arc::new(Rec::default());
        let sink: Arc<dyn cog_core::EventStore> = events.clone();

        let outcome = submit_intent(
            &orch,
            "self-signal-backlog".to_string(),
            SIGNAL_TASK_TYPE,
            "goal".to_string(),
            serde_json::json!({"kind": "queue_backlog"}),
            true,
            Some("01ARRIVAL"),
            Some(&sink),
        )
        .await;
        assert!(matches!(outcome, IntentOutcome::Tracked), "{outcome:?}");
        let rows = events.0.lock().unwrap();
        assert_eq!(rows.len(), 1, "one triage fact for the tracked arrival");
        match &rows[0].payload {
            cog_core::EventPayload::IntentTriaged(fact) => {
                assert_eq!(fact.decision, "task");
                assert_eq!(fact.task_id, "self-signal-backlog");
                assert_eq!(fact.causation.as_deref(), Some("01ARRIVAL"));
            }
            other => panic!("{}", other.kind()),
        }
    }

    /// The intent batch filed by the watcher is a triage+planning task, not a
    /// self-evolution change: its row must not carry the change-generation
    /// marker that would swap the planner contract and the execution route.
    #[tokio::test]
    async fn a_chat_intent_batch_is_filed_as_planning_not_self_evolution() {
        let orch: Arc<dyn OrchestratorControl> = Arc::new(FilingOrchestrator::holding(vec![]));
        let outcome = submit_intent(
            &orch,
            "self-signal-chat-intent-1".to_string(),
            cog_core::CHAT_INTENT_TASK_KIND,
            "Take up arrived messages".to_string(),
            serde_json::json!({"kind": cog_core::CHAT_INTENT_TASK_KIND, "intents": []}),
            true,
            None,
            None,
        )
        .await;
        assert!(matches!(outcome, IntentOutcome::Registered), "{outcome:?}");
        let filed = orch.get_all_tasks().await;
        let row = filed
            .iter()
            .find(|t| t.id == "self-signal-chat-intent-1")
            .expect("the batch task is in the graph");
        assert!(row.is_chat_intent_batch());
        assert!(
            !row.is_self_evolution(),
            "the batch would otherwise get the change-generation contract and route"
        );
        assert!(row.input.get(cog_core::INPUT_EVOLUTION_MODE).is_none());
    }

    /// 周期性自审不是「不再成立」那一族：它每一期都会再提交一次，所以
    /// 「下一轮不再为它建行」永远为真，等于给这一行写了一句恒真的判据——那和
    /// 空判据一样关不掉。关掉它的是它本该产出的那条变更。
    #[tokio::test]
    async fn the_periodic_audit_is_closed_by_the_change_it_produces() {
        let audit = serde_json::json!({"kind": SELF_AUDIT_SIGNAL_KIND, "period": "20261030"});
        let written = signal_acceptance(&audit, None);
        assert!(
            written.contains("20261030") && written.contains("落地"),
            "自审的判据要点名这一期，并指向一条落地的变更：{written}"
        );
        assert!(
            !written.contains("不再"),
            "下一期照样会建行，所以「不再成立」对自审是恒真的：{written}"
        );
    }

    /// 每一种信号都写下「做完」是什么意思，而且写的是**它自己那一次读数**。
    ///
    /// 这一格挡住两种退化：整格空着（现网 1194 条信号行全是空的，项目视图里
    /// 每一条都是关不掉的活），或者三种信号共用一句套话（那就谁也清不掉谁）。
    #[tokio::test]
    async fn every_signal_row_states_what_done_means_in_its_own_terms() {
        let alert = serde_json::json!({"kind": "persisted_alert", "rule": "CognevaHostReadingProducerDown"});
        let failure = serde_json::json!({
            "kind": "failure_recurrence",
            "signature": "panic: index out of bounds",
            "window_secs": 3600,
        });
        let backlog = serde_json::json!({"kind": "queue_backlog", "threshold": 100});
        let unknown = serde_json::json!({"kind": "some_future_signal"});

        let written = [
            signal_acceptance(&alert, signal_project_key(&alert).as_deref()),
            signal_acceptance(&failure, signal_project_key(&failure).as_deref()),
            signal_acceptance(&backlog, signal_project_key(&backlog).as_deref()),
            signal_acceptance(&unknown, signal_project_key(&unknown).as_deref()),
        ];
        for (index, one) in written.iter().enumerate() {
            assert!(
                one.contains("不再"),
                "第 {index} 条没有说清什么算做完：{one}"
            );
        }
        assert!(
            written[0].contains("CognevaHostReadingProducerDown") && written[0].contains("firing"),
            "告警那条要点名规则、说清判据是 firing 集合：{}",
            written[0]
        );
        assert!(
            written[1].contains("panic: index out of bounds") && written[1].contains("3600"),
            "复发失败那条要点名签名与窗口：{}",
            written[1]
        );
        assert!(
            written[2].contains("100"),
            "积压那条要用它自己报的那个阈值：{}",
            written[2]
        );
        assert!(
            written[3].contains("some_future_signal"),
            "落不到具体种类时至少要点名那个项目：{}",
            written[3]
        );
        let distinct: std::collections::BTreeSet<&String> = written.iter().collect();
        assert_eq!(distinct.len(), written.len(), "四种信号写出了同一句话");

        // 端到端：写到图上的那一行确实带着它。
        let orch: Arc<dyn OrchestratorControl> = Arc::new(FilingOrchestrator::holding(vec![]));
        submit_intent(
            &orch,
            "self-signal-alert-producer-down".to_string(),
            "self_signal",
            "修掉 CognevaHostReadingProducerDown".to_string(),
            alert,
            true,
            None,
            None,
        )
        .await;
        let filed = orch.get_all_tasks().await;
        let row = filed
            .iter()
            .find(|t| t.id == "self-signal-alert-producer-down")
            .expect("这一轮该写出这一行");
        assert_eq!(row.how_it_ends().len(), 1, "{:?}", row.how_it_ends());
        assert!(row.how_it_ends()[0].contains("CognevaHostReadingProducerDown"));
    }

    /// One firing rule is one project, however many subjects it fires on.
    ///
    /// The watcher submits one task per signal, and the goal path mints an id
    /// per submission when the task carries none -- so without this grouping a
    /// task row and a project row are the same thing, and the listing cannot
    /// answer "what keeps breaking". The pairing is what is asserted: same rule
    /// shares, different rules do not, the subject inside the rule does not
    /// split it, and a detail that names no condition gets no project at all
    /// rather than an invented one.
    #[test]
    fn one_firing_rule_is_one_project() {
        let alert = |rule: &str, subject: &str| {
            serde_json::json!({
                "kind": "persisted_alert",
                "rule": rule,
                "dedup_key": format!("{rule}:{subject}"),
            })
        };
        let agent = signal_project_key(&alert("agent_unhealthy", "squad:a"));
        assert_eq!(
            agent,
            signal_project_key(&alert("agent_unhealthy", "squad:b")),
            "two subjects of one rule are one project"
        );
        assert_ne!(
            agent,
            signal_project_key(&alert("llm_upstream_pool_down", "squad:a")),
            "two rules are two projects"
        );
        let key = agent.expect("an alert-driven signal must name its project");
        assert!(key.starts_with(SIGNAL_PROJECT_PREFIX));
        assert!(key.ends_with("agent_unhealthy"));
        // A recurring failure recurs by signature, not by rule.
        assert_eq!(
            signal_project_key(&serde_json::json!({
                "kind": "failure_recurrence",
                "signature": "panic: index out of bounds",
            })),
            Some(format!(
                "{SIGNAL_PROJECT_PREFIX}failure_recurrence/panic: index out of bounds"
            ))
        );
        // A condition with no subject of its own still groups by what it is.
        assert_eq!(
            signal_project_key(&serde_json::json!({"kind": "queue_backlog"})),
            Some(format!("{SIGNAL_PROJECT_PREFIX}queue_backlog"))
        );
        // Nothing named, nothing invented.
        assert_eq!(signal_project_key(&serde_json::json!({})), None);
        assert_eq!(signal_project_key(&serde_json::json!({"kind": "  "})), None);
    }

    /// The audit's id carries the day it was due for, which is what keeps it out
    /// of the premise above: with a stable id an audit would be re-driven a week
    /// later against a record the store reaped days earlier.
    #[test]
    fn the_audit_id_carries_its_period() {
        let monday = DateTime::parse_from_rfc3339("2026-10-05T03:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let same_day = DateTime::parse_from_rfc3339("2026-10-05T23:59:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let next_day = DateTime::parse_from_rfc3339("2026-10-06T03:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        assert_eq!(self_audit_task_id(monday), self_audit_task_id(same_day));
        assert_ne!(self_audit_task_id(monday), self_audit_task_id(next_day));
    }

    /// A gate that pauses exactly one class, so the answer says which class the
    /// caller asked about and not merely that something is paused.
    struct OneClassGate(cog_core::TaskClass);

    impl cog_core::SchedulerGate for OneClassGate {
        fn is_paused(&self) -> bool {
            false
        }

        fn pause(&self) -> bool {
            false
        }

        fn resume(&self) -> bool {
            false
        }

        fn is_paused_kind(&self, class: cog_core::TaskClass) -> bool {
            class == self.0
        }

        fn pause_kind(&self, _class: cog_core::TaskClass) -> bool {
            false
        }

        fn resume_kind(&self, _class: cog_core::TaskClass) -> bool {
            false
        }
    }

    /// The watcher stands down on the pool's verdict about its own class, and
    /// on nothing else: no gate is a deployment without a supervisor, and a
    /// paused mechanical class is not the pool's business.
    #[test]
    fn held_off_answers_the_llm_class_not_any_pause() {
        assert!(!llm_held_off(None));

        let mechanical: Arc<dyn cog_core::SchedulerGate> =
            Arc::new(OneClassGate(cog_core::TaskClass::Mechanical));
        assert!(!llm_held_off(Some(&mechanical)));

        let llm: Arc<dyn cog_core::SchedulerGate> =
            Arc::new(OneClassGate(cog_core::TaskClass::LlmDependent));
        assert!(llm_held_off(Some(&llm)));
    }

    /// The first round is one period out, not immediate: an immediate first
    /// round runs before the pool guard has published its verdict, which is how
    /// a restart redrove four alerts the gate was holding. The period after it
    /// is unchanged, so the round a restart costs is the round it waits for.
    #[tokio::test(start_paused = true)]
    async fn the_first_round_waits_one_period() {
        let interval = Duration::from_secs(300);
        let mut ticker = round_ticker(interval);

        // A second short of the period: the round has not run.
        tokio::time::advance(interval - Duration::from_secs(1)).await;
        assert!(
            tokio::time::timeout(Duration::from_millis(1), ticker.tick())
                .await
                .is_err(),
            "the first round ran before the period had elapsed"
        );

        // On the period: it runs, and the next one is a period behind it.
        tokio::time::advance(Duration::from_secs(1)).await;
        tokio::time::timeout(Duration::from_millis(1), ticker.tick())
            .await
            .expect("the first round never ran");

        tokio::time::advance(interval - Duration::from_secs(1)).await;
        assert!(
            tokio::time::timeout(Duration::from_millis(1), ticker.tick())
                .await
                .is_err(),
            "the rounds after the first are not a period apart"
        );
        tokio::time::advance(Duration::from_secs(1)).await;
        tokio::time::timeout(Duration::from_millis(1), ticker.tick())
            .await
            .expect("the second round never ran");
    }

    /// A held-off round stamps one tick and counts one stood-down round, and it
    /// counts neither twice.
    ///
    /// The round stamps itself, because a held-off round is not an empty one --
    /// it still takes the alerts in -- so the stand-down count must add only the
    /// second series. A pause has to be readable as itself: the tick alone would
    /// leave it looking like the quiet system the gate was added to tell it
    /// apart from, freezing the tick would leave it looking like a loop that
    /// died, and stamping it here as well as in the round would halve every rate
    /// computed against it.
    #[tokio::test]
    async fn a_held_off_round_is_stamped_once_and_counted_as_stood_down() {
        let readings = SignalWatcherReadings::new();
        readings.mark_running();

        for _ in 0..2 {
            readings.tick();
            readings.held_round();
        }

        use cog_core::Observable;
        let metrics = readings.collect_metrics("").await.unwrap();
        let value = |name: &str| {
            metrics
                .iter()
                .find(|m| m.name == name)
                .map(|m| m.value)
                .unwrap_or(-1.0)
        };
        assert_eq!(value(crate::signal_readings::SIGNAL_TICKS_METRIC), 2.0);
        assert_eq!(value(crate::signal_readings::SIGNAL_HELD_METRIC), 2.0);
    }

    fn judgement(subject: &str, preferred: &str) -> cog_core::TasteIntent {
        cog_core::TasteIntent {
            id: uuid::Uuid::new_v4(),
            subject: subject.into(),
            submitted_by: "reviewer".into(),
            submitted_at: Utc::now(),
            payload: cog_core::TasteIntentPayload::DirectionPreference(
                cog_core::DirectionPreferenceIntent {
                    preferred: preferred.into(),
                    alternative: "the other way".into(),
                    rationale: "it is the one the queue can absorb".into(),
                },
            ),
            evidence_refs: Vec::new(),
        }
    }

    fn filed_row(intent: cog_core::TasteIntent, task_id: &str) -> cog_core::StoredTasteIntent {
        cog_core::StoredTasteIntent {
            intent,
            task_id: Some(task_id.into()),
        }
    }

    fn pending_row(intent: cog_core::TasteIntent) -> cog_core::StoredTasteIntent {
        cog_core::StoredTasteIntent {
            intent,
            task_id: None,
        }
    }

    fn taste_row(intent: &cog_core::TasteIntent, status: TaskStatus) -> Task {
        let mut task = Task::new(
            taste_task_id(intent),
            TaskType::Custom("self_signal".into()),
            serde_json::json!({}),
        );
        task.status = status;
        task
    }

    /// The key is the pair, so two judgements of one kind about one subject are
    /// one signal however they are worded — and a judgement *about* a subject is
    /// not the same signal as a preference *over* it, which is what makes the
    /// kind part of the key rather than something the reader folds in later.
    #[test]
    fn the_taste_key_is_the_kind_and_the_subject_together() {
        let subject = "the retry policy";
        let mut verdict = judgement(subject, "the cheap one");
        verdict.payload =
            cog_core::TasteIntentPayload::EvaluatorVerdict(cog_core::EvaluatorVerdictIntent {
                verdict: cog_core::EvaluatorVerdict::Contradicted,
                rationale: "the failures come from the workload".into(),
            });

        assert_eq!(
            taste_signal_key(&judgement(subject, "the cheap one")),
            taste_signal_key(&judgement(subject, "a different wording")),
            "同一种判定针对同一个对象就是同一个信号，措辞不同不算两回事"
        );
        assert_ne!(
            taste_signal_key(&judgement(subject, "the cheap one")),
            taste_signal_key(&verdict),
            "对同一个对象「判定它对不对」和「偏好哪一个」是两种输入"
        );
        assert_ne!(
            taste_signal_key(&judgement(subject, "the cheap one")),
            taste_signal_key(&judgement("another subject", "the cheap one"))
        );
    }

    /// Every submission owns one task row, derived from its own id. Two
    /// submissions of the same judgement are two pieces of evidence and get two
    /// rows: filed under a shared name, the second would land on the first one's
    /// finished history, which `submit_intent` answers by clearing the row and
    /// running a one-shot judgement a second time.
    #[test]
    fn each_submission_owns_its_own_task_row() {
        let first = judgement("the retry policy", "the cheap one");
        let second = judgement("the retry policy", "the cheap one");

        assert_ne!(
            taste_task_id(&first),
            taste_task_id(&second),
            "同一个判定提交两次是两条证据，不能共用一个任务名"
        );
        assert_ne!(
            taste_task_id(&first),
            alert_batch_task_id(&["k".to_string()]),
            "两条通道的任务名不能撞在一起"
        );
    }

    /// The judgement is quoted, not paraphrased: the reason is the whole input,
    /// and a squad acting on a summary would be acting on the summary. What the
    /// goal says about it is what kind of thing it is — a stated judgement, not
    /// an instruction — because the reader of this goal is an agent that will
    /// otherwise read a preference as an order.
    #[test]
    fn the_goal_quotes_the_judgement_and_says_it_is_one() {
        let intent = judgement("the retry policy", "the cheap one");
        let rationale = "it is the one the queue can absorb".to_string();
        let (goal, detail) = taste_intent(&intent);

        assert!(goal.contains(&intent.subject));
        assert!(
            goal.contains(&rationale),
            "提交者给的理由要原样进 goal，转述一次就是丢一次输入"
        );
        assert!(goal.contains("reviewer"), "提交者要出现在 goal 里");
        assert!(
            goal.contains("stated judgement"),
            "goal 要说明这是一条陈述出来的判定，而不是一条指令"
        );
        assert_eq!(detail["kind"], "taste_intent");
        assert_eq!(detail["taste_kind"], intent.payload.kind());
        assert_eq!(detail["intent_id"], intent.id.to_string());
        assert_eq!(detail["submitted_by"], "reviewer");
        assert_eq!(
            detail["payload"].get("preferred").and_then(|v| v.as_str()),
            Some("the cheap one"),
            "判定本身要原样随活带下去，产出才能对着当初要求的东西被读"
        );
    }

    /// Unfinished work goes first, ahead of the cap, for the same reason it does
    /// on the alert channel: a failed attempt is not a repeat, and the cap must
    /// not be the reason it stays failed while a fresh announcement spends the
    /// round.
    #[test]
    fn unfinished_taste_work_comes_before_a_fresh_announcement() {
        let now = Utc::now();
        let broken = judgement("the retry policy", "the cheap one");
        let announced = judgement("the review rubric", "the stricter one");
        let filed = vec![filed_row(broken.clone(), &taste_task_id(&broken))];
        let pending = vec![pending_row(announced)];
        let tasks = [taste_row(&broken, TaskStatus::Failed)];
        let by_id: HashMap<&str, &Task> = tasks.iter().map(|t| (t.id.as_str(), t)).collect();

        let picked = select_taste(
            &pending,
            &filed,
            &by_id,
            &SignalGuardState::default(),
            86_400,
            1,
            now,
        );

        assert_eq!(
            picked
                .selected
                .iter()
                .map(|row| row.intent.subject.as_str())
                .collect::<Vec<_>>(),
            vec!["the retry policy"],
            "上限花在没做完的活上，不是花在先冒出来的那一条上"
        );
        assert!(picked.superseded.is_empty());
    }

    /// A submission whose work is still running has nothing to do and nothing to
    /// close: the row is not a repeat and not unfinished either. Selecting it
    /// would file a second task for one judgement.
    #[test]
    fn a_taste_submission_already_in_flight_is_left_alone() {
        let now = Utc::now();
        let intent = judgement("the retry policy", "the cheap one");
        let filed = vec![filed_row(intent.clone(), &taste_task_id(&intent))];
        let tasks = [taste_row(&intent, TaskStatus::Running)];
        let by_id: HashMap<&str, &Task> = tasks.iter().map(|t| (t.id.as_str(), t)).collect();

        let picked = select_taste(
            &[],
            &filed,
            &by_id,
            &SignalGuardState::default(),
            86_400,
            5,
            now,
        );

        assert!(picked.selected.is_empty(), "在跑的活不该被再投一次");
        assert!(picked.superseded.is_empty(), "它也不是一条重复的判定");
    }

    /// Work that ran to a terminal state is history. It is not selected here at
    /// all: handing it to the task layer would go through the path that clears a
    /// finished row and resubmits, which is a second run of a one-shot
    /// judgement. Closing the row is the caller's job, and it does it before it
    /// gets here.
    #[test]
    fn finished_taste_work_is_not_selected() {
        let now = Utc::now();
        let intent = judgement("the retry policy", "the cheap one");
        let filed = vec![filed_row(intent.clone(), &taste_task_id(&intent))];
        let tasks = [taste_row(&intent, TaskStatus::Completed)];
        let by_id: HashMap<&str, &Task> = tasks.iter().map(|t| (t.id.as_str(), t)).collect();

        let picked = select_taste(
            &[],
            &filed,
            &by_id,
            &SignalGuardState::default(),
            86_400,
            5,
            now,
        );

        assert!(picked.selected.is_empty());
        assert!(picked.superseded.is_empty());
    }

    /// A repeat is closed, not postponed. Left pending, the same row would be
    /// read as a fresh announcement the moment the cooldown ran out and would
    /// then file a duplicate of work that had already been done — the whole
    /// reason the closing exists is that the row will otherwise outlive the
    /// clock that held it back.
    #[test]
    fn a_repeat_judgement_is_closed_rather_than_postponed() {
        let now = Utc::now();
        let intent = judgement("the retry policy", "the cheap one");
        let pending = vec![pending_row(intent.clone())];
        let mut state = SignalGuardState::default();
        state.reported.insert(
            taste_signal_key(&intent),
            now - chrono::Duration::seconds(60),
        );

        let picked = select_taste(&pending, &[], &HashMap::new(), &state, 86_400, 5, now);

        assert!(picked.selected.is_empty(), "还在冷却里的判定不该被驱动");
        assert_eq!(picked.superseded.len(), 1);
        assert_eq!(picked.superseded[0].intent.id, intent.id);
    }

    /// And the same judgement once its own clock has run out is driven again —
    /// the cooldown holds a repeat back, it does not forbid one forever.
    #[test]
    fn a_repeat_is_driven_once_its_clock_has_run_out() {
        let now = Utc::now();
        let intent = judgement("the retry policy", "the cheap one");
        let pending = vec![pending_row(intent.clone())];
        let mut state = SignalGuardState::default();
        state.reported.insert(
            taste_signal_key(&intent),
            now - chrono::Duration::seconds(86_401),
        );

        let picked = select_taste(&pending, &[], &HashMap::new(), &state, 86_400, 5, now);

        assert_eq!(picked.selected.len(), 1);
        assert!(picked.superseded.is_empty());
    }

    /// The cap bounds one round, not the queue: submissions behind it are left
    /// pending rather than closed, because nothing has decided anything about
    /// them yet. Closing them would turn a busy round into a round that threw
    /// away the submissions it did not have budget for.
    #[test]
    fn the_taste_cap_leaves_the_rest_pending() {
        let now = Utc::now();
        let pending = vec![
            pending_row(judgement("subject a", "x")),
            pending_row(judgement("subject b", "x")),
            pending_row(judgement("subject c", "x")),
        ];

        let picked = select_taste(
            &pending,
            &[],
            &HashMap::new(),
            &SignalGuardState::default(),
            86_400,
            2,
            now,
        );

        assert_eq!(
            picked
                .selected
                .iter()
                .map(|row| row.intent.subject.as_str())
                .collect::<Vec<_>>(),
            vec!["subject a", "subject b"]
        );
        assert!(
            picked.superseded.is_empty(),
            "超上限的那一条不是重复，下一轮还要读它"
        );
    }

    /// 两条通道的每拍上限是一件事：改常量两处一起动，源码里不再各写一个数。
    #[test]
    fn both_channels_share_one_per_tick_cap() {
        let cfg = SignalWatcherConfig::default();
        assert_eq!(cfg.taste_channel_max_per_tick, MAX_SIGNALS_PER_TICK);
        assert_eq!(cfg.intent_channel_max_per_tick, MAX_SIGNALS_PER_TICK);

        let source = include_str!("signal_watcher.rs");
        let bare: Vec<&str> = source
            .lines()
            .map(str::trim)
            .filter(|line| {
                (line.starts_with("taste_channel_max_per_tick:")
                    || line.starts_with("intent_channel_max_per_tick:"))
                    && line
                        .split_once(':')
                        .map(|(_, value)| {
                            value.trim_start().starts_with(|c: char| c.is_ascii_digit())
                        })
                        .unwrap_or(false)
            })
            .collect();
        assert!(bare.is_empty(), "每拍上限不该各写一个数：{bare:?}");
    }

    /// 其余具名常量也要真的被读到。
    #[test]
    fn the_watcher_reads_its_named_defaults() {
        let cfg = SignalWatcherConfig::default();
        assert_eq!(
            cfg.failure_recurrence_threshold,
            FAILURE_RECURRENCE_THRESHOLD
        );
        assert_eq!(cfg.backlog_threshold, BACKLOG_THRESHOLD);
    }

    fn chat_row(identity: &str, text: &str) -> cog_core::IntentRow {
        cog_core::IntentRow {
            event_id: identity.to_string(),
            idempotency_key: None,
            source: "chat".into(),
            said_by: "owner".into(),
            addressed_to: String::new(),
            text: text.to_string(),
            parent: None,
            session: None,
            model_text: None,
            at: Utc::now(),
        }
    }

    /// 交给 triage 任务的是属主原话：不缩写、不改写，一句一行；任务身份跟着
    /// 这批的第一句走，重读同一批落回同一个任务而不是第二个。
    #[test]
    fn the_triage_task_quotes_the_owner_verbatim_and_keeps_one_identity() {
        let batch = vec![
            chat_row("chat:s1:aa", "员工和角色要解绑"),
            chat_row("chat:s1:bb", "今天几号"),
        ];
        let (goal, detail) = intent_triage(&batch);
        assert!(goal.contains("员工和角色要解绑"));
        assert!(goal.contains("今天几号"));
        assert!(
            goal.contains("[chat] owner"),
            "the quoted line names the source and speaker: {goal}"
        );
        let mut a2a = chat_row("a2a:s1:cc", "帮我看一下外部请求");
        a2a.source = "a2a".into();
        a2a.said_by = "peer-agent".into();
        let (mixed_goal, _) = intent_triage(&[a2a]);
        assert!(
            mixed_goal.contains("[a2a] peer-agent"),
            "an asynchronous source entering the same batch keeps its origin: {mixed_goal}"
        );
        assert_eq!(
            detail.get("kind").and_then(|v| v.as_str()),
            Some(cog_core::CHAT_INTENT_TASK_KIND)
        );
        assert_eq!(
            detail
                .get("intents")
                .and_then(|v| v.as_array())
                .map(Vec::len),
            Some(2)
        );
        assert_eq!(
            detail.get("intent_id").and_then(|v| v.as_str()),
            Some("chat:s1:aa")
        );
        // 「不再有新行」这一类默认验收在这条活上是空话——接手侧每拍都在读，新的一批
        // 随时会来；这条活的止损条件必须是每句都有去向。
        let acceptance = signal_acceptance(&detail, None);
        assert!(
            acceptance.contains("每一句都各有去向"),
            "chat 批次的验收不该退回默认那句：{acceptance}"
        );

        let again = vec![
            chat_row("chat:s1:aa", "员工和角色要解绑"),
            chat_row("chat:s1:cc", "第三句"),
        ];
        assert_eq!(intent_triage_task_id(&batch), intent_triage_task_id(&again));
        assert_ne!(
            intent_triage_task_id(&batch),
            intent_triage_task_id(&[chat_row("chat:s2:aa", "别的会话里的一句话")])
        );
    }

    /// 一批正在办时按住下一批；办完了才读——否则连着说十句就派十个 squad。
    #[test]
    fn a_batch_in_hand_holds_the_next_one() {
        let mut batch_task = Task::new(
            "self-signal-chat-intent-x",
            TaskType::Custom(cog_core::CHAT_INTENT_TASK_KIND.to_string()),
            serde_json::json!({ cog_core::INPUT_TASK_KIND: cog_core::CHAT_INTENT_TASK_KIND }),
        );
        batch_task.status = TaskStatus::Running;
        assert!(chat_triage_in_hand(&[batch_task.clone()]));
        batch_task.status = TaskStatus::Completed;
        assert!(!chat_triage_in_hand(&[batch_task.clone()]));

        // 别的活不算：按住下一批的只有对话批次这一类。
        let mut alert = Task::new(
            "self-signal-alert-x",
            TaskType::Custom(SIGNAL_TASK_TYPE.to_string()),
            serde_json::json!({ cog_core::INPUT_TASK_KIND: SIGNAL_TASK_TYPE }),
        );
        alert.status = TaskStatus::Running;
        assert!(!chat_triage_in_hand(&[alert]));
    }

    fn firing_alert(key: &str) -> cog_core::PersistedAlert {
        cog_core::PersistedAlert {
            rule: "test_rule".into(),
            dedup_key: key.into(),
            severity: "warning".into(),
            state: "firing".into(),
            message: format!("alert {key}"),
            labels: serde_json::json!({}),
            fired_at: Utc::now(),
            last_seen_at: None,
            acknowledged_at: None,
            acknowledged_by: None,
        }
    }

    #[derive(Clone, Default)]
    struct BatchBodies {
        next: Arc<std::sync::atomic::AtomicU32>,
        rows: Arc<std::sync::Mutex<HashMap<u32, Vec<u8>>>>,
    }

    struct BatchBodyWriter {
        oid: u32,
        rows: Arc<std::sync::Mutex<HashMap<u32, Vec<u8>>>>,
        buf: std::sync::Mutex<Vec<u8>>,
    }

    #[async_trait::async_trait]
    impl cog_core::BodyWriter for BatchBodyWriter {
        async fn write(&self, chunk: &[u8]) -> cog_core::SFResult<()> {
            self.buf.lock().unwrap().extend_from_slice(chunk);
            Ok(())
        }

        fn oid(&self) -> u32 {
            self.oid
        }

        async fn seal(&self) -> cog_core::SFResult<(String, u64)> {
            let bytes = self.buf.lock().unwrap().clone();
            let len = bytes.len() as u64;
            self.rows.lock().unwrap().insert(self.oid, bytes.clone());
            Ok((format!("{:x}", Sha256::digest(&bytes)), len))
        }

        async fn discard(&self) -> cog_core::SFResult<()> {
            Ok(())
        }
    }

    #[async_trait::async_trait]
    impl cog_core::BodyStore for BatchBodies {
        async fn open(&self) -> cog_core::SFResult<Box<dyn cog_core::BodyWriter>> {
            let oid = self.next.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            Ok(Box::new(BatchBodyWriter {
                oid,
                rows: self.rows.clone(),
                buf: std::sync::Mutex::new(Vec::new()),
            }))
        }

        async fn read(&self, oid: u32) -> cog_core::SFResult<Vec<u8>> {
            self.rows
                .lock()
                .unwrap()
                .get(&oid)
                .cloned()
                .ok_or_else(|| cog_core::SFError::Validation(format!("no memory body {oid}")))
        }
    }

    struct BatchAlerts {
        answer: Option<Vec<cog_core::PersistedAlert>>,
    }

    #[async_trait::async_trait]
    impl cog_core::ActiveAlertSource for BatchAlerts {
        async fn list_active_alerts(&self, _limit: i64) -> Option<Vec<cog_core::PersistedAlert>> {
            self.answer.clone()
        }

        async fn acknowledge_alert(
            &self,
            _dedup_key: &str,
            _by: &str,
        ) -> Result<Option<chrono::DateTime<chrono::Utc>>, String> {
            Ok(None)
        }
    }

    async fn alert_batch_row(id: &str, keys: &[&str], status: TaskStatus) -> Task {
        let alerts: Vec<cog_core::PersistedAlert> =
            keys.iter().map(|key| firing_alert(key)).collect();
        let bodies: Arc<dyn cog_core::BodyStore> = Arc::new(BatchBodies::default());
        let mut task = build_alert_batch_task(id.to_string(), &alerts, alerts.len(), &bodies)
            .await
            .expect("the alert batch snapshot must be sealable");
        task.status = status;
        task
    }

    fn alert_batch_config() -> SignalWatcherConfig {
        SignalWatcherConfig::default()
    }

    #[test]
    fn the_alert_batch_id_does_not_move_when_the_firing_order_moves() {
        let first = alert_batch_keys(&[firing_alert("b"), firing_alert("a")]);
        let second = alert_batch_keys(&[firing_alert("a"), firing_alert("b")]);

        assert_eq!(first, second);
        assert_eq!(alert_batch_task_id(&first), alert_batch_task_id(&second));
        assert!(is_alert_batch_work(&alert_batch_task_id(&first)));
    }

    #[tokio::test]
    async fn an_in_flight_alert_batch_never_absorbs_new_alerts() {
        let existing = alert_batch_row(
            "self-signal-alert-batch-0123456789abcdef",
            &["a"],
            TaskStatus::Pending,
        )
        .await;
        let orch: Arc<dyn OrchestratorControl> =
            Arc::new(FilingOrchestrator::holding(vec![existing.clone()]));
        let source: Arc<dyn cog_core::ActiveAlertSource> = Arc::new(BatchAlerts {
            answer: Some(vec![firing_alert("a"), firing_alert("b")]),
        });
        let bodies: Arc<dyn cog_core::BodyStore> = Arc::new(BatchBodies::default());
        let mut state = SignalGuardState::default();
        let mut dirty = false;
        let readings = SignalWatcherReadings::new();
        let tasks = orch.get_all_tasks().await;

        take_alerts_in(
            &orch,
            &alert_batch_config(),
            &source,
            Some(&bodies),
            None,
            &tasks,
            &mut state,
            &mut dirty,
            Utc::now(),
            &readings,
            true,
        )
        .await;

        let filed = orch.get_all_tasks().await;
        assert_eq!(filed.len(), 1, "the second alert waits for the next batch");
        assert_eq!(alert_task_keys(&filed[0]), vec!["a".to_string()]);
        assert_eq!(filed[0].status, TaskStatus::Pending);
    }

    #[tokio::test]
    async fn a_failed_alert_batch_is_retried_without_absorbing_new_alerts() {
        let fixed_id = alert_batch_task_id(&alert_batch_keys(&[firing_alert("a")]));
        let existing = alert_batch_row(&fixed_id, &["a"], TaskStatus::Failed).await;
        let orch: Arc<dyn OrchestratorControl> =
            Arc::new(FilingOrchestrator::holding(vec![existing]));
        let source: Arc<dyn cog_core::ActiveAlertSource> = Arc::new(BatchAlerts {
            answer: Some(vec![firing_alert("a"), firing_alert("b")]),
        });
        let bodies: Arc<dyn cog_core::BodyStore> = Arc::new(BatchBodies::default());
        let mut state = SignalGuardState::default();
        let mut dirty = false;
        let readings = SignalWatcherReadings::new();
        let tasks = orch.get_all_tasks().await;

        take_alerts_in(
            &orch,
            &alert_batch_config(),
            &source,
            Some(&bodies),
            None,
            &tasks,
            &mut state,
            &mut dirty,
            Utc::now(),
            &readings,
            true,
        )
        .await;

        let filed = orch.get_all_tasks().await;
        assert_eq!(
            filed.len(),
            1,
            "the failed batch keeps its own fixed key set"
        );
        assert_eq!(filed[0].id, fixed_id);
        assert_eq!(alert_task_keys(&filed[0]), vec!["a".to_string()]);
        assert_eq!(filed[0].status, TaskStatus::Pending);
    }

    #[tokio::test]
    async fn cleared_alert_work_retires_with_a_reason_even_without_a_body_store() {
        let cleared = alert_batch_row(
            "self-signal-alert-batch-0123456789abcdef",
            &["a"],
            TaskStatus::Pending,
        )
        .await;
        let orch: Arc<dyn OrchestratorControl> =
            Arc::new(FilingOrchestrator::holding(vec![cleared]));
        let source: Arc<dyn cog_core::ActiveAlertSource> = Arc::new(BatchAlerts {
            answer: Some(vec![firing_alert("b")]),
        });
        let mut state = SignalGuardState::default();
        let mut dirty = false;
        let readings = SignalWatcherReadings::new();
        let tasks = orch.get_all_tasks().await;

        take_alerts_in(
            &orch,
            &alert_batch_config(),
            &source,
            None,
            None,
            &tasks,
            &mut state,
            &mut dirty,
            Utc::now(),
            &readings,
            true,
        )
        .await;

        let filed = orch.get_all_tasks().await;
        assert_eq!(filed[0].status, TaskStatus::Cancelled);
        assert_eq!(filed[0].error.as_deref(), Some(CLEARED_ALERT_REASON));
        assert_eq!(filed.len(), 1, "no batch is filed without a body store");
    }

    #[tokio::test]
    async fn cleared_alert_work_protects_durable_submissions_and_reviews() {
        let mut live_batch = alert_batch_row(
            "self-signal-alert-batch-0000000000000001",
            &["a"],
            TaskStatus::Pending,
        )
        .await;
        let mut submitted = alert_batch_row(
            "self-signal-alert-batch-0000000000000002",
            &["a"],
            TaskStatus::Pending,
        )
        .await;
        submitted.result = Some(serde_json::json!({ "change_ids": ["change-1"] }));
        let mut reviewed = alert_batch_row(
            "self-signal-alert-batch-0000000000000003",
            &["a"],
            TaskStatus::Pending,
        )
        .await;
        reviewed.result = Some(serde_json::json!({
            "completion_review": { "state": "waiting", "change_ids": [] }
        }));
        let mut nested = alert_batch_row(
            "self-signal-alert-batch-0000000000000004",
            &["a"],
            TaskStatus::Pending,
        )
        .await;
        nested.result = Some(serde_json::json!({
            "completion_review": { "state": "waiting", "change_ids": ["change-2"] }
        }));
        let running = alert_batch_row(
            "self-signal-alert-batch-0000000000000005",
            &["a"],
            TaskStatus::Running,
        )
        .await;
        let still_firing = alert_batch_row(
            "self-signal-alert-batch-0000000000000006",
            &["still"],
            TaskStatus::Pending,
        )
        .await;
        let legacy = Task::new(
            "self-signal-alert-0000000000000007",
            TaskType::Custom(SIGNAL_TASK_TYPE.into()),
            serde_json::json!({ cog_core::INPUT_SIGNAL: { "dedup_key": "a" } }),
        );
        let mut scheduled = alert_batch_row(
            "self-signal-alert-batch-0000000000000008",
            &["a"],
            TaskStatus::Scheduled,
        )
        .await;
        scheduled.status = TaskStatus::Scheduled;
        live_batch.status = TaskStatus::Pending;

        let firing = HashSet::from(["still".to_string()]);
        let tasks = vec![
            live_batch.clone(),
            submitted,
            reviewed,
            nested,
            running,
            still_firing,
            legacy,
            scheduled.clone(),
        ];
        let cleared = cleared_alert_work_batches(&tasks, &firing);
        let ids: Vec<&str> = cleared.iter().map(|task| task.id.as_str()).collect();

        assert_eq!(
            ids,
            vec![
                live_batch.id.as_str(),
                "self-signal-alert-0000000000000007",
                scheduled.id.as_str()
            ],
            "only untouched pending/scheduled rows whose alerts cleared are retired"
        );
    }

    #[tokio::test]
    async fn a_waiting_alert_batch_wakes_only_when_its_firing_set_changes() {
        let mut task = alert_batch_row(
            "self-signal-alert-batch-00000000000000aa",
            &["a", "b"],
            TaskStatus::Running,
        )
        .await;
        task.result = Some(serde_json::json!({
            "completion_review": {
                "state": "waiting",
                "facts": { "still_firing": ["a", "b"] }
            }
        }));
        let unchanged = HashSet::from(["a".to_string(), "b".to_string()]);
        assert!(
            alert_wait_source_changed(&task, &unchanged).is_none(),
            "the same firing set is not a source change"
        );

        let orch = Arc::new(FilingOrchestrator::holding(vec![task.clone()]));
        let control: Arc<dyn OrchestratorControl> = orch.clone();
        wake_alert_batches_whose_source_changed(&control, &[task.clone()], &unchanged).await;
        assert!(
            orch.requeued.lock().unwrap().is_empty(),
            "no clock or unchanged source may wake the batch"
        );

        let changed = HashSet::from(["a".to_string()]);
        let reason = alert_wait_source_changed(&task, &changed)
            .expect("a key leaving the firing set changes the source");
        assert!(reason.contains("[\"a\", \"b\"] -> [\"a\"]"), "{reason}");
        wake_alert_batches_whose_source_changed(&control, &[task.clone()], &changed).await;
        let requeued = orch.requeued.lock().unwrap().clone();
        assert_eq!(requeued.len(), 1, "{requeued:?}");
        assert_eq!(requeued[0].0, task.id);
        assert!(requeued[0].1.contains("firing state"));

        let mut not_waiting = task.clone();
        not_waiting.result = Some(serde_json::json!({
            "completion_review": { "state": "passed", "facts": { "still_firing": ["a", "b"] } }
        }));
        assert!(
            alert_wait_source_changed(&not_waiting, &changed).is_none(),
            "a settled direct employee is not woken"
        );
    }

    #[tokio::test]
    async fn the_alert_batch_and_the_verifier_close_the_loop() {
        use crate::task_verification::ReflectionTaskVerificationRegistry;
        use cog_core::contract::verification::{TaskVerificationRegistry, TaskVerificationState};

        let alerts = vec![firing_alert("b"), firing_alert("a")];
        let bodies = Arc::new(BatchBodies::default());
        let task_id = alert_batch_task_id(&alert_batch_keys(&alerts));
        let batch_bodies: Arc<dyn cog_core::BodyStore> = bodies.clone();
        let task = build_alert_batch_task(task_id, &alerts, alerts.len(), &batch_bodies)
            .await
            .unwrap();
        assert_eq!(
            task.orchestration(),
            cog_core::TaskOrchestration::DirectEmployee
        );
        assert_eq!(
            alert_task_keys(&task),
            vec!["a".to_string(), "b".to_string()]
        );
        let body_ref = task
            .input
            .get(cog_core::INPUT_EVIDENCE)
            .and_then(|value| value.get(0))
            .and_then(|item| item.get("body"))
            .and_then(|body| serde_json::from_value::<cog_core::BodyRef>(body.clone()).ok())
            .expect("the batch carries a body pointer");
        assert_eq!(
            cog_core::BodyStore::read(bodies.as_ref(), body_ref.oid)
                .await
                .unwrap(),
            serde_json::to_vec(&alerts).unwrap(),
            "the firing snapshot is lossless"
        );

        let verifier_bodies: Arc<dyn cog_core::BodyStore> = bodies.clone();
        let registry = ReflectionTaskVerificationRegistry::new(
            Some(Arc::new(BatchAlerts {
                answer: Some(vec![firing_alert("a"), firing_alert("b")]),
            }) as Arc<dyn cog_core::ActiveAlertSource>),
            Some(verifier_bodies.clone()),
        );
        assert_eq!(
            registry.verify(&task).await.unwrap().state,
            TaskVerificationState::Waiting
        );

        let cleared = ReflectionTaskVerificationRegistry::new(
            Some(Arc::new(BatchAlerts {
                answer: Some(vec![]),
            }) as Arc<dyn cog_core::ActiveAlertSource>),
            Some(verifier_bodies),
        );
        assert_eq!(
            cleared.verify(&task).await.unwrap().state,
            TaskVerificationState::Passed,
            "the fixed batch closes only after every key leaves the firing set"
        );
    }
}
