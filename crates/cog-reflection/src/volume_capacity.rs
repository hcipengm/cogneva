//! principle: feedback_a_counter_over_a_rolling_process_cannot_reach_a_window_threshold
//!
//! Grows a volume's declaration to the size the volume turned out to need.
//!
//! A claim's declared size is arithmetic done at install time; what the volume
//! actually holds is measured at run time. Nothing joined the two: the walker
//! publishes `cogneva_data_volume_used_bytes`, one rule divides it by the
//! declared request, and that rule paging someone was the whole loop. The
//! rollout loop never replays a claim (`STORAGE_CLAIM_KINDS`), so a declaration
//! that turns out to be too small stays too small for the life of the install
//! while the only party that can measure the shortfall reports it and stops
//! there.
//!
//! This is the missing half: the same process that walks the volume decides
//! whether the declaration still covers what was measured and, when it does
//! not, raises the request. Three things make that a decision rather than a
//! reflex, and all three are stated here so the rule beside them can be read
//! against the code:
//!
//! - **Trigger.** The measured footprint is compared with the declaration once
//!   per round, and only the *peak* over the last [`PEAK_ROUNDS`] walks counts.
//!   A build target directory breathes: a sweep that lands just after a link
//!   step reads high and one after a `cargo clean` reads low, and a single
//!   sample would resize a volume on the way past.
//! - **Criterion.** The new request is the peak with the same headroom the
//!   chart's own declarations are sized by ([`HEADROOM_PERCENT`]), rounded up
//!   to a whole GiB. If that number is not larger than the request already in
//!   the cluster, nothing is written -- the declaration is already big enough
//!   and a patch would only churn the object.
//! - **Clamps.** A request is admission-controlled: the LimitRange's per-claim
//!   maximum and what the ResourceQuota has left are read from the cluster
//!   before the patch, and a target above either is reported as clamped rather
//!   than attempted and refused. The two numbers are what makes a correct
//!   decision unfixable by this loop alone, so they are named in the reading
//!   instead of being discovered as an admission error.
//!
//! Growth only. A volume that has been written to cannot be shrunk by the API,
//! and the peak it reached is a fact about what this deployment does rather than
//! about one noisy afternoon, so `declared` is monotone for as long as the
//! volume exists.
//!
//! The loop acts only on volumes this process both mounts and measures: the
//! `claim=path` list the deployment declares is also the list of claims whose
//! request it may raise, because a claim it cannot walk is a claim it cannot
//! have a criterion for. Everything else is another process's reading.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use cog_core::build_cache_readings::BuildCacheReadings;
use cog_core::claim_footprint::{self, quantity_bytes, ClaimFootprint};
use cog_core::observability::{DimensionSpec, Observable, RawMetric, TraceFragment};
use cog_core::{ResourceEvent, ResourceEventKind, ResourceEventOutcome, SFResult, ShutdownSignal};
use tracing::{debug, info, warn};

/// What became of one claim in one round, counted per outcome.
pub const OUTCOME_METRIC: &str = "cogneva_volume_capacity_outcome_total";

/// The measured peak and the request in force, per claim.
pub const BYTES_METRIC: &str = "cogneva_volume_capacity_bytes";

/// Label naming the claim a row is about.
///
/// Declared in `cog_core::claim_footprint`, which the walker that publishes the
/// footprint reads: the deployed rules divide one series by the other joined
/// `on(namespace, persistentvolumeclaim)`, so the two emitters have to spell
/// the label the same way. Spelled twice, the join matches nothing and the
/// result is an empty series — which the rule reads as "no claim is over
/// budget", not as "the join broke".
pub const CLAIM_LABEL: &str = cog_core::claim_footprint::CLAIM_LABEL;

/// Label naming which quantity a row carries: `declared` or `peak`.
pub const STATE_LABEL: &str = "state";

/// The request the cluster holds for this claim.
pub const STATE_DECLARED: &str = "declared";

/// The highest footprint measured across the peak window.
pub const STATE_PEAK: &str = "peak";

/// What the claim's status says it was actually given.
///
/// Distinct from `declared` on purpose: the request is what this loop or the
/// chart asked for, and this is what the storage side handed back. On a class
/// that cannot carry an expansion the two never converge, and a volume whose
/// granted size is below what it already holds has no bound at all -- the pair
/// is what makes that readable without going to the claim object.
pub const STATE_GRANTED: &str = "granted";

/// The bound a claim was clamped by, and its size.
pub const CEILING_METRIC: &str = "cogneva_volume_capacity_ceiling_bytes";

/// Which admission object set the bound.
pub const BOUND_LABEL: &str = "bound";

/// The per-claim maximum a LimitRange declares.
pub const BOUND_LIMIT_RANGE: &str = "limit_range";

/// The room left under the namespace ResourceQuota.
pub const BOUND_QUOTA: &str = "quota";

/// The label naming what became of a claim this round.
pub const OUTCOME_LABEL: &str = crate::LABEL_OUTCOME;

/// The label naming the class a claim binds to, when it names one itself.
pub const STORAGE_CLASS_LABEL: &str = crate::LABEL_STORAGE_CLASS;

/// The request already covers the peak with its headroom; nothing was written.
pub const OUTCOME_AT_TARGET: &str = "at_target";

/// The request was raised to the computed target.
pub const OUTCOME_GREW: &str = "grew";

/// The target is above what admission allows; the request was left alone.
///
/// Distinct from a refusal: the number this loop would have written is not
/// acceptable to the cluster at all, so the repair is in the LimitRange or the
/// quota, and no amount of retrying here changes it.
pub const OUTCOME_CLAMPED: &str = "clamped";

/// The patch was sent and the API server refused it.
pub const OUTCOME_REFUSED: &str = "refused";

/// The claim announces more than its status has been given back yet, so an
/// expansion is already in flight and a second one would be refused.
pub const OUTCOME_EXPANDING: &str = "expanding";

/// The claim announces more than it has been given, and nothing in the cluster
/// is working on it.
///
/// Separate from [`OUTCOME_EXPANDING`] because the two are the same pair of
/// numbers and opposite facts. An expansion in flight is a size that arrives;
/// a declaration ahead of a capacity that has stopped moving, with no resize
/// condition on the claim, is a promise nothing will keep -- the StorageClass
/// may declare `allowVolumeExpansion` and have no resizer answering it, which
/// is what `local-path` does on this installation. The request is the number
/// most size readings divide by, so while the two are apart every one of those
/// readings is diluted by a size the volume does not have; naming the difference
/// is what stops that from being read as "the volume has room".
pub const OUTCOME_ORPHANED: &str = "orphaned";

/// Nothing could be measured this round: the walk failed or the claim could not
/// be read. Distinct from `at_target`, which is a measurement that agreed.
pub const OUTCOME_UNMEASURED: &str = "unmeasured";

/// The volume needs more room than it declares, and the class it sits on has
/// already shown that it will not carry an expansion out.
///
/// The request is deliberately left alone. A request that has been raised on
/// such a class stays raised forever -- the API has no way to lower it again --
/// while the size the volume was granted never moves, so what the raise buys is
/// a permanent shortfall and one more number for every size reading to be
/// diluted by. The room has to arrive from outside this loop: a bigger volume,
/// or a class that can expand.
///
/// Distinct from [`OUTCOME_CLAMPED`], which is an admission bound this loop
/// could be given room under, and from [`OUTCOME_ORPHANED`], which is a claim
/// already carrying a request nothing is working on -- that claim is the
/// evidence this outcome is decided from, not the same finding.
pub const OUTCOME_NOT_EXPANDABLE: &str = "not_expandable";

/// Every value the outcome label takes, in slot order.
pub const OUTCOMES: &[&str] = &[
    OUTCOME_AT_TARGET,
    OUTCOME_GREW,
    OUTCOME_CLAMPED,
    OUTCOME_REFUSED,
    OUTCOME_EXPANDING,
    OUTCOME_ORPHANED,
    OUTCOME_UNMEASURED,
    OUTCOME_NOT_EXPANDABLE,
];

/// One claim's fate in a round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapacityOutcome {
    AtTarget,
    Grew,
    Clamped,
    Refused,
    Expanding,
    Orphaned,
    Unmeasured,
    NotExpandable,
}

impl CapacityOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AtTarget => OUTCOME_AT_TARGET,
            Self::Grew => OUTCOME_GREW,
            Self::Clamped => OUTCOME_CLAMPED,
            Self::Refused => OUTCOME_REFUSED,
            Self::Expanding => OUTCOME_EXPANDING,
            Self::Orphaned => OUTCOME_ORPHANED,
            Self::Unmeasured => OUTCOME_UNMEASURED,
            Self::NotExpandable => OUTCOME_NOT_EXPANDABLE,
        }
    }

    fn index(self) -> usize {
        match self {
            Self::AtTarget => 0,
            Self::Grew => 1,
            Self::Clamped => 2,
            Self::Refused => 3,
            Self::Expanding => 4,
            Self::Orphaned => 5,
            Self::Unmeasured => 6,
            Self::NotExpandable => 7,
        }
    }
}

/// Headroom the declaration is sized with, as a percentage of the peak.
///
/// The same factor the chart's volumes are declared by, and stated once here so
/// the loop that repairs a declaration and the numbers in `values.yaml` cannot
/// drift apart into two standards for "big enough".
///
/// 它是 `values.yaml` 里写定的那条约定（卷声明与 cpu/memory 上限的 why 都写着
/// 「times the 120% headroom」），不是某次测量推出来的数：改它要先改那张表。
// cap: fixed — `deploy/helm/cogneva/values.yaml` 的卷与资源上限都按这条 120% 余量声明（why 行点名）
// keep: 删掉后卷与资源上限不再按 120% 余量声明，声明值与代码里的判据脱钩；由「values.yaml 的 why 行点名」兜住
pub const HEADROOM_PERCENT: u64 = 120;

/// Walks whose peak is kept. Six is about an hour at the default cadence, which
/// is longer than any one build and shorter than the day a mis-sized
/// declaration otherwise survives.
// cap: fixed — 峰值要盖过任何一次构建，又要短于「填错一次能活一整天」
// keep: 删掉后峰值窗口要么盖不住一次构建，要么长到填错一次能活一整天；由「盖过任何一次构建、短于一天」兜住
pub const PEAK_ROUNDS: usize = 6;

/// Cadence of the loop when the deployment states none.
// cap: fixed — 部署没给节拍时的默认声明值：真正的节拍由部署写，这里只是不说自己节拍的部署的退路
// keep: 删掉后不说自己节拍的部署没有重决的时刻，卷在无人看的情况下变满；由「没给节拍时的退路」兜住
pub const DEFAULT_INTERVAL_SECS: u64 = 600;

/// Floor on that cadence: a walk and an API read are cheap, but a loop that
/// re-decides faster than the volume changes is just a busier way to be wrong.
// cap: fixed — 节拍下限：比卷的变化更快地重决只是在更忙地犯错
// keep: 删掉后节拍可以比卷的变化还快，重决变成更忙地犯错；由「节拍下限」兜住
pub const MIN_INTERVAL_SECS: u64 = 300;

/// How long a claim that refused the patch is left alone before it is tried
/// again. An API refusal is usually a property of the StorageClass and will not
/// change by asking again next round.
// cap: fixed — API 拒绝通常是 StorageClass 的属性，再问一遍不会变
// keep: 删掉后 StorageClass 的固定拒绝被每拍重问，同一次拒绝占满日志；由「再问一遍不会变」兜住
pub const REFUSAL_COOLDOWN_SECS: u64 = 3600;

/// How long a claim may announce more than it has been given, with no resize
/// condition on it, before the shortfall is called orphaned.
///
/// A resizer that is working adds a condition to the claim's status; how long
/// it takes to appear is not something this loop can bound, so the threshold
/// sits far out rather than close, and an hour is long enough that no resizer
/// is merely slow to announce itself. Below it the claim still reads as
/// [`OUTCOME_EXPANDING`], because a patch accepted a minute ago and never
/// carried out is the ordinary state of an expansion that is about to happen.
///
/// It is seconds rather than rounds on purpose. The cadence is a knob
/// (`COGNEVA_VOLUME_CAPACITY_INTERVAL_SECS`) and a count of rounds would make
/// the bound move with it: the same six would be an hour at the default and
/// half an hour at the floor, so a resizer that takes forty minutes would be
/// called missing on a loop that merely decided more often. The fact being
/// judged is how long nothing has answered, and that is time.
// cap: fixed — 一个钟头还没有任何 resize 条件，就不是「慢」而是「没人应答」
// keep: 删掉后一个钟头没有 resize 条件的卷永远读成「慢」，没人应答的扩容不被发现；由「慢与没人应答的分界」兜住
pub const ORPHAN_AFTER_SECS: u64 = 3600;

/// Where the shortfall's start time is kept: unix seconds, on the claim itself.
///
/// The bound above is a fact about how long the claim has been ahead of what it
/// was given, so the stamp that measures it belongs where the claim is. Kept in
/// the process, it measured the age of the process instead: measured
/// 2026-10-31, the pod running this loop was replaced 43 minutes in, so a
/// one-hour bound never elapsed and the verdict it gates never appeared on an
/// installation that was in exactly the state it exists to report. Written once
/// per shortfall and read by every process that mounts the claim, which is also
/// what makes two reporters agree instead of each counting from its own start.
pub const SHORTFALL_SINCE_ANNOTATION: &str = "cogneva.io/volume-shortfall-since";

/// The size to request for a claim that peaked at `peak_bytes` and currently
/// asks for `declared_bytes`, or `None` when the declaration already covers it.
///
/// Rounded up to a whole GiB: a request spelled in bytes reads like a
/// measurement rather than a declaration, and every quantity the deployment
/// declares for storage is a whole number of GiB.
pub fn growth_target(peak_bytes: u64, declared_bytes: u64) -> Option<u64> {
    if peak_bytes == 0 {
        return None;
    }
    let gib = 1024u128 * 1024 * 1024;
    let wanted = (peak_bytes as u128) * (HEADROOM_PERCENT as u128) / 100;
    let rounded = wanted.div_ceil(gib) * gib;
    let rounded = u64::try_from(rounded).ok()?;
    if rounded > declared_bytes {
        Some(rounded)
    } else {
        None
    }
}

/// What a claim that announces more than it has been given is doing this round.
///
/// The two numbers are the same in both branches; what separates them is
/// whether anything in the cluster says it is working on the claim. A resize
/// condition is written by the resizer, so its absence is not proof of
/// inactivity on the first round -- the patch has to be observed, queued and
/// picked up first. Hence the stamp: the shortfall is only called orphaned once
/// it has outlived [`ORPHAN_AFTER_SECS`] without one.
///
/// The stamp is read off the claim, not carried in this process, so a restarted
/// reporter asks how old the shortfall is rather than how long it has been
/// watching. A claim with no stamp yet is inside the window by definition: the
/// round that first sees it writes one, and the same round is the shortest any
/// shortfall could be.
fn shortfall_outcome(
    resizing: bool,
    shortfall_since: Option<u64>,
    now_unix: u64,
) -> CapacityOutcome {
    if resizing {
        return CapacityOutcome::Expanding;
    }
    let Some(since) = shortfall_since else {
        return CapacityOutcome::Expanding;
    };
    if now_unix.saturating_sub(since) >= ORPHAN_AFTER_SECS {
        CapacityOutcome::Orphaned
    } else {
        CapacityOutcome::Expanding
    }
}

/// The classes this namespace already holds a claim on that asked for more than
/// it was given and never got it.
///
/// The fact that decides whether a raise is worth writing is a property of the
/// class, and no object states it: `local-path` declares
/// `allowVolumeExpansion: true` and has no resizer behind it on this
/// installation, so the declaration is a promise with nobody to keep it. What
/// the cluster does state is the outcome that promise produced -- a claim whose
/// request has been ahead of its capacity for longer than
/// [`ORPHAN_AFTER_SECS`] with no resize condition on it. That claim is the
/// evidence, and it is read from the cluster every round rather than remembered
/// here, so a restart neither loses it nor invents it.
///
/// Reading it from the whole namespace rather than from the claims this round
/// happens to have already looked at is what keeps the answer independent of the
/// order the round walks its targets in: the claim that carries the evidence is
/// usually not the claim about to be raised, and a per-claim state read after
/// the raise would be a record written one round too late.
pub fn classes_that_do_not_expand(
    claims: &[LiveClaim],
    now_unix: u64,
) -> std::collections::BTreeSet<String> {
    let mut blocked = std::collections::BTreeSet::new();
    for claim in claims {
        if claim.capacity >= claim.declared {
            continue;
        }
        let Some(class) = claim.class.as_deref() else {
            continue;
        };
        if shortfall_outcome(claim.resizing, claim.shortfall_since, now_unix)
            == CapacityOutcome::Orphaned
        {
            blocked.insert(class.to_string());
        }
    }
    blocked
}

/// Whether this round may write a larger request for a claim on `class`.
///
/// A claim that names no class binds to the installation's default, which this
/// loop never reads: blocking it would mean guessing which class it landed on.
/// The cost of that gap is one raise on the default class, which is the same
/// thing every claim mounted here does today.
pub fn may_raise(class: Option<&str>, blocked: &std::collections::BTreeSet<String>) -> bool {
    class.is_none_or(|class| !blocked.contains(class))
}

/// Where the bound counts from when a round sees a shortfall whose claim
/// carries no stamp of its own.
///
/// Only reached while the write cannot reach the claim. The round that first
/// saw the shortfall is what the bound ages from -- returning `now` each round
/// instead would be a shortfall that never gets any older, which is the same
/// "always still expanding" this record exists to end, only now with no
/// surface at all saying the write is failing.
fn shortfall_anchor(local: &mut Option<u64>, now_unix: u64) -> u64 {
    *local.get_or_insert(now_unix)
}

/// What the round must do to the claim's stamp, if anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StampWork {
    Nothing,
    /// A resize condition answered, so a stamp left by an earlier shortfall
    /// would be measuring a different one.
    Clear,
    /// The claim carries no record of when this shortfall began, and every
    /// process that reads it should count from `first_seen`.
    Write(u64),
}

/// What this round's shortfall ages from, and what it owes the claim so the
/// next round -- possibly in another process -- ages from the same point.
///
/// This is the one place the age's origin is decided. Both ways of deciding it
/// in the process were measured on this installation: a start held only here
/// never reaches a bound longer than the pod's life (2026-10-31, replaced at 43
/// minutes), and re-stamping `now` every round is a shortfall that never gets
/// older. The claim's stamp answers both, because the fact it records belongs
/// to the claim: a reporter that started a minute ago reads the age off it, and
/// the write failing does not restart the clock.
///
/// `local` is the fallback for a claim that cannot take the stamp, and is
/// dropped the moment the claim carries one, so a stamp left over from an
/// earlier shortfall cannot age the next one.
fn shortfall_start(
    resizing: bool,
    claim_stamp: Option<u64>,
    local: &mut Option<u64>,
    now_unix: u64,
) -> (Option<u64>, StampWork) {
    match (resizing, claim_stamp) {
        // A resize condition is the resizer answering, so the question this
        // bound asks does not apply this round.
        (true, Some(_)) => {
            *local = None;
            (None, StampWork::Clear)
        }
        (true, None) => {
            *local = None;
            (None, StampWork::Nothing)
        }
        // The claim's own answer. Reading `now` here instead is the 2026-10-31
        // shape: the bound then measures this process's age, not the claim's.
        (false, Some(since)) => {
            *local = None;
            (Some(since), StampWork::Nothing)
        }
        (false, None) => {
            let first_seen = shortfall_anchor(local, now_unix);
            (Some(first_seen), StampWork::Write(first_seen))
        }
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The most a build cache may occupy of a claim it shares with the rest of a
/// pod, or of the part of it that no co-tenant holds.
///
/// The same [`HEADROOM_PERCENT`] as [`growth_target`], read from the other side.
/// That function keeps the claim one headroom above its peak, so a claim whose
/// declaration is right is one the volume can still grow by a fifth into. A
/// cache allowed to fill the declaration outright breaks that for itself: it
/// reaches the number the claim may not exceed, the loop asks for a bigger one
/// on the next pass, and where the claim already sits on an admission bound the
/// ask is refused -- leaving a volume that reads as full with a request nobody
/// can grant and a cap that was never what made it full. The declaration is the
/// wall, so the share taken of it is the declaration divided by the headroom
/// the declaration is required to keep.
///
/// A co-tenant's bytes come out first because they are not the cache's to
/// spend: the claim has to hold the rest of the pod whether or not the cache
/// wants the room.
pub fn cache_share_of(declared_bytes: u64, co_tenant_bytes: u64) -> u64 {
    let remaining = declared_bytes.saturating_sub(co_tenant_bytes) as u128;
    u64::try_from(remaining * 100 / (HEADROOM_PERCENT as u128)).unwrap_or(u64::MAX)
}

/// The claim the build cache sits on: the innermost mounted claim whose path
/// contains the cache's directory.
///
/// Innermost rather than the first match, because the mounts nest -- one claim
/// holds `.../sandbox` and another holds `.../sandbox/src` -- so every ancestor
/// of the cache's directory is a prefix of it and each one would answer for
/// room the cache cannot use. The claim a directory is billed to is the
/// smallest that contains it; the outer claim's declaration belongs to the
/// sources and the workspaces that share it.
pub fn cache_claim(cache: &BuildCacheReadings, targets: &[ClaimTarget]) -> Option<String> {
    targets
        .iter()
        .filter_map(|t| t.dir().map(|dir| (dir, t)))
        .filter(|(dir, _)| cache.dir().starts_with(dir))
        .max_by_key(|(dir, _)| dir.as_os_str().len())
        .map(|(_, t)| t.claim.clone())
}

/// Tell the build cache how much of this claim it may fill, when the cache sits
/// on this claim.
///
/// Both halves are readings this loop already has: the claim's declaration comes
/// from the same API read that decides a raise, and what the claim holds beyond
/// the cache is its walk's peak less the cache's own last walk. Nothing here is
/// computed once and kept -- a claim raised on a later pass raises the cap on
/// that pass, and a co-tenant that grows takes its bytes back on the next one.
///
/// Withheld until both readings exist. A gap between them would read as a share
/// of a claim nobody measured, and a ceiling set from half a fact is one no
/// reader can trace back to a number.
fn offer_cache_ceiling(
    cache: Option<&BuildCacheReadings>,
    on_claim: Option<&str>,
    target: &ClaimTarget,
    state: &ClaimState,
) {
    let Some(cache) = cache else {
        return;
    };
    if on_claim != Some(target.claim.as_str()) {
        return;
    }
    let Some(declared) = state.declared else {
        return;
    };
    let Some(cache_bytes) = cache
        .measured()
        .map(|layers| layers.values().copied().sum::<u64>())
    else {
        return;
    };
    let peak = state.peak.iter().copied().max().unwrap_or(0);
    cache.set_cap_ceiling(Some(cache_share_of(
        declared,
        peak.saturating_sub(cache_bytes),
    )));
}

/// The request in force for one claim, as the cluster holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveClaim {
    pub name: String,
    /// 这一张是数据库的卷吗（按固定标签判，不看名字）。
    pub database_volume: bool,
    pub declared: u64,
    /// What the volume has actually been given. Behind `declared` while an
    /// expansion is being carried out by whoever owns the StorageClass.
    pub capacity: u64,
    /// The class the claim binds to, when it names one by hand. Missing means
    /// the installation's default class, which is a fact about the cluster and
    /// not something this claim's own object states.
    pub class: Option<String>,
    /// Whether the claim's status says a resize is under way. This is the one
    /// signal that separates a shortfall someone is working on from one nobody
    /// is: the resizer is what writes these conditions, so a claim that has
    /// been ahead of its capacity for many rounds and carries neither has no
    /// resizer answering it.
    pub resizing: bool,
    /// When this shortfall was first seen, as unix seconds stamped on the claim
    /// by whichever process saw it first. `None` means no process has recorded
    /// one, which is the state of a shortfall that has not yet had a round.
    pub shortfall_since: Option<u64>,
}

/// Condition types a controller sets while it is carrying out a resize.
///
/// `FileSystemResizePending` is the one the kubelet sets when the volume needs
/// a filesystem grow; `Resizing` is the newer controller-side one. Either means
/// something in the cluster is working on this claim, which is the whole of
/// what this loop needs to tell the two kinds of shortfall apart.
const RESIZE_CONDITIONS: &[&str] = &["FileSystemResizePending", "Resizing"];

/// Read `kubectl get pvc <name> -o json` into the two sizes this loop needs.
///
/// An unreadable object is an error rather than a zero: a claim whose request
/// could not be parsed must not read as asking for nothing, because the answer
/// to "does the declaration cover the peak" would then always be yes after one
/// successful patch.
pub fn parse_claim(json: &str) -> Result<LiveClaim, String> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("claim is not JSON: {e}"))?;
    claim_from_value(&v)
}

/// Read the whole namespace's claims out of `kubectl get pvc -o json`.
///
/// The list is what makes a raise decidable: whether a class carries expansions
/// out is answered by another claim than the one about to be raised, and a
/// per-claim read can only see itself.
pub fn parse_claims(json: &str) -> Result<Vec<LiveClaim>, String> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("claim list is not JSON: {e}"))?;
    let items = v
        .pointer("/items")
        .and_then(|i| i.as_array())
        .ok_or("claim list carries no items")?;
    let claims: Vec<LiveClaim> = items
        .iter()
        .map(claim_from_value)
        .collect::<Result<_, _>>()?;
    let mut seen = std::collections::BTreeSet::new();
    for claim in &claims {
        if !seen.insert(claim.name.as_str()) {
            return Err(format!("claim list repeats claim {:?}", claim.name));
        }
    }
    Ok(claims)
}

fn claim_from_value(v: &serde_json::Value) -> Result<LiveClaim, String> {
    let name = v
        .pointer("/metadata/name")
        .and_then(|s| s.as_str())
        .ok_or("claim carries no name")?
        .to_string();
    let storage = |p: &str| -> Result<u64, String> {
        let text = v
            .pointer(p)
            .and_then(|s| s.as_str())
            .ok_or_else(|| format!("claim {name} carries no {p}"))?;
        let bytes =
            quantity_bytes(text).ok_or_else(|| format!("{p} = {text} is not a quantity"))?;
        if bytes < 0.0 || bytes >= u64::MAX as f64 {
            return Err(format!(
                "{p} = {text} is outside the representable byte range"
            ));
        }
        Ok(bytes as u64)
    };
    let declared = storage("/spec/resources/requests/storage")?;
    // A claim the scheduler has not bound has no status yet; it announces more
    // than it has been given, and this loop leaves an unbound claim to the
    // party that is about to bind it.
    let capacity = match v.pointer("/status/capacity/storage") {
        None | Some(serde_json::Value::Null) => declared,
        Some(serde_json::Value::String(text)) => {
            let bytes = quantity_bytes(text).ok_or_else(|| {
                format!("claim {name} status.capacity.storage = {text} is not a quantity")
            })?;
            if bytes < 0.0 || bytes >= u64::MAX as f64 {
                return Err(format!(
                    "claim {name} status.capacity.storage = {text} is outside the representable byte range"
                ));
            }
            bytes as u64
        }
        Some(other) => {
            return Err(format!(
                "claim {name} status.capacity.storage is not a string: {other}"
            ))
        }
    };
    let resizing = v
        .pointer("/status/conditions")
        .and_then(|c| c.as_array())
        .is_some_and(|conditions| {
            conditions.iter().any(|c| {
                c.pointer("/type")
                    .and_then(|t| t.as_str())
                    .is_some_and(|t| RESIZE_CONDITIONS.contains(&t))
            })
        });
    let class = v
        .pointer("/spec/storageClassName")
        .and_then(|s| s.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());
    // A stamp that does not parse is treated as no stamp rather than as an
    // error: the field is written by this loop, and a claim whose annotation a
    // person edited by hand must not take the whole reading down. The cost is
    // one more round of the window, which is what an absent stamp already
    // means.
    let shortfall_since = v
        .pointer("/metadata/annotations/cogneva.io~1volume-shortfall-since")
        .and_then(|s| s.as_str())
        .and_then(|s| s.trim().parse::<u64>().ok());
    let label_key = cog_core::topology::LABEL_DATABASE_VOLUME.replace('/', "~1");
    let database_volume = v
        .pointer(&format!("/metadata/labels/{label_key}"))
        .and_then(|s| s.as_str())
        .is_some_and(|s| s == cog_core::topology::DATABASE_VOLUME_LABEL_VALUE);
    Ok(LiveClaim {
        name,
        database_volume,
        declared,
        capacity,
        class,
        resizing,
        shortfall_since,
    })
}

/// Which of the two admission objects set the bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bound {
    LimitRange,
    Quota,
}

impl Bound {
    pub fn as_str(self) -> &'static str {
        match self {
            Bound::LimitRange => BOUND_LIMIT_RANGE,
            Bound::Quota => BOUND_QUOTA,
        }
    }
}

/// The largest request admission would accept for one claim, and which object
/// set that number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ceiling {
    pub bytes: u64,
    pub bound: Bound,
}

/// The largest request admission would accept for one claim, or `None` when the
/// cluster states no bound.
///
/// Two objects bound it and both are read here: the LimitRange's per-claim
/// maximum, and what the namespace quota has left once this claim's own current
/// request is taken back out of the total it is already counted in.
///
/// The tighter one is reported together with its name rather than as a bare
/// number: "above what admission accepts" does not say which of the two objects
/// has to move, and the operator reading a clamp had to compare the peak with
/// the declaration to guess. The choice is already made here -- it is this
/// function's whole job -- so it travels rather than being recomputed.
pub fn admission_ceiling(limit_range_max: Option<u64>, quota_free: Option<u64>) -> Option<Ceiling> {
    let out = match (limit_range_max, quota_free) {
        (Some(a), Some(b)) if a <= b => Ceiling {
            bytes: a,
            bound: Bound::LimitRange,
        },
        (Some(_), Some(b)) => Ceiling {
            bytes: b,
            bound: Bound::Quota,
        },
        (Some(a), None) => Ceiling {
            bytes: a,
            bound: Bound::LimitRange,
        },
        (None, Some(b)) => Ceiling {
            bytes: b,
            bound: Bound::Quota,
        },
        (None, None) => return None,
    };
    Some(out)
}

/// The per-claim storage maximum a LimitRange declares, if it declares one.
pub fn limit_range_max_storage(json: &str) -> Result<Option<u64>, String> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("limit ranges are not JSON: {e}"))?;
    let mut best: Option<u64> = None;
    let items = v
        .get("items")
        .and_then(|i| i.as_array())
        .ok_or("limit range list carries no items")?;
    for item in items {
        let limits = item
            .pointer("/spec/limits")
            .and_then(|l| l.as_array())
            .into_iter()
            .flatten();
        for limit in limits {
            if limit.get("type").and_then(|t| t.as_str()) != Some("PersistentVolumeClaim") {
                continue;
            }
            let Some(text) = limit.pointer("/max/storage").and_then(|s| s.as_str()) else {
                continue;
            };
            let Some(bytes) = quantity_bytes(text) else {
                return Err(format!("max.storage = {text} is not a quantity"));
            };
            if bytes < 0.0 || bytes >= u64::MAX as f64 {
                return Err(format!("max.storage = {text} is outside the byte range"));
            }
            let bytes = bytes as u64;
            best = Some(best.map_or(bytes, |b| b.min(bytes)));
        }
    }
    Ok(best)
}

/// The storage left under a namespace quota, given how much of it this claim
/// already accounts for.
///
/// `used` is the sum of every claim's request, this one included, so the room
/// this claim can grow into is `hard - used + its own current request`.
pub fn quota_free_storage(json: &str, own_request: u64) -> Result<Option<u64>, String> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("quota is not JSON: {e}"))?;
    let items = v
        .get("items")
        .and_then(|i| i.as_array())
        .ok_or("quota list carries no items")?;
    let mut free: Option<u64> = None;
    for item in items {
        let Some(hard) = item
            .pointer("/status/hard")
            .and_then(|h| h.get("requests.storage"))
        else {
            continue;
        };
        let used = item
            .pointer("/status/used/requests.storage")
            .and_then(|s| s.as_str())
            .ok_or("quota used requests.storage is missing")?;
        let Some(hard) = hard.as_str().and_then(quantity_bytes) else {
            return Err("quota hard requests.storage is not a quantity".into());
        };
        let Some(used) = quantity_bytes(used) else {
            return Err("quota used requests.storage is not a quantity".into());
        };
        if hard < 0.0 || hard >= u64::MAX as f64 || used < 0.0 || used >= u64::MAX as f64 {
            return Err("quota storage quantity is outside the byte range".into());
        }
        let room = (hard as u64)
            .saturating_sub(used as u64)
            .checked_add(own_request)
            .ok_or("quota room exceeds the representable byte range")?;
        free = Some(free.map_or(room, |f: u64| f.min(room)));
    }
    Ok(free)
}

/// This process's view of one claim's decision history.
struct ClaimState {
    peak: Vec<u64>,
    declared: Option<u64>,
    /// What the storage side has given back, as the claim's status reports it.
    granted: Option<u64>,
    /// The class the claim binds to, published beside the outcome so a reader
    /// who has to change one object is told which. `None` is the default class,
    /// which this claim's own object does not name.
    class: Option<String>,
    // The shortfall stamp used to live here, as an `Instant` this process set on
    // its first round. It is on the claim now -- see
    // [`SHORTFALL_SINCE_ANNOTATION`] -- because the fact it records is about the
    // claim and not about this process: measured 2026-10-31, the evolution pod
    // was replaced 43 minutes after it started, so a one-hour in-process bound
    // was never reached and the verdict it gates never appeared at all.
    /// The round this process first saw a shortfall it could not stamp, used
    /// only while the claim carries no stamp of its own. A record that cannot be
    /// written where the claim is must still age somewhere, or the bound it
    /// measures can never elapse.
    local_shortfall_since: Option<u64>,
    /// The bound that stopped the last round, kept only while it is the current
    /// conclusion: a claim that grew or reached its target has no bound to name.
    ceiling: Option<Ceiling>,
    refused_until: Option<std::time::Instant>,
    /// What the last round concluded, so the account gets one row per change of
    /// state rather than one per tick. A claim that has been above the ceiling
    /// for a week is one fact about the deployment, not a thousand events; the
    /// round counters already say how long it has been going on.
    last_outcome: Option<CapacityOutcome>,
}

impl ClaimState {
    fn new() -> Self {
        Self {
            peak: Vec::new(),
            declared: None,
            granted: None,
            class: None,
            local_shortfall_since: None,
            ceiling: None,
            refused_until: None,
            last_outcome: None,
        }
    }

    /// Records this round's conclusion and answers whether it is a fact worth
    /// writing down: a bound that moved, or an ask that was turned away, and
    /// only when that differs from what the previous round concluded. A round
    /// that decided to do nothing is not an event -- the account records what
    /// happened, and a row per quiet round would bury the rows that matter.
    fn note(&mut self, outcome: CapacityOutcome) -> bool {
        let changed = self.last_outcome != Some(outcome);
        self.last_outcome = Some(outcome);
        changed
            && matches!(
                outcome,
                CapacityOutcome::Grew | CapacityOutcome::Clamped | CapacityOutcome::Refused
            )
    }

    /// The same, for a conclusion that is never an event, returning it so the
    /// round can end on one line.
    fn quiet(&mut self, outcome: CapacityOutcome) -> CapacityOutcome {
        let _ = self.note(outcome);
        outcome
    }

    fn observe(&mut self, used: u64) -> u64 {
        self.peak.push(used);
        if self.peak.len() > PEAK_ROUNDS {
            self.peak.remove(0);
        }
        *self.peak.iter().max().unwrap_or(&used)
    }
}

/// The loop's readings: closed-set counters per claim, plus the two sizes the
/// decision was made from.
#[derive(Default)]
pub struct VolumeCapacityReadings {
    claims: Mutex<HashMap<String, Vec<AtomicU64>>>,
    declared: Mutex<HashMap<String, AtomicU64>>,
    peak: Mutex<HashMap<String, AtomicU64>>,
    granted: Mutex<HashMap<String, AtomicU64>>,
    class: Mutex<HashMap<String, String>>,
    ceiling: Mutex<HashMap<String, Ceiling>>,
}

impl VolumeCapacityReadings {
    pub fn new() -> Self {
        Self::default()
    }

    /// Count one round's outcome for a claim, seeding the whole closed set the
    /// first time the claim is seen.
    ///
    /// The seeding is the point: a rule asking whether this loop ever clamped
    /// has to be able to tell "never" from "this claim is not watched", and
    /// only a zero on a series that exists can do that.
    pub fn record(&self, claim: &str, outcome: CapacityOutcome) {
        let mut claims = self.claims.lock().unwrap();
        let slots = claims
            .entry(claim.to_string())
            .or_insert_with(|| (0..OUTCOMES.len()).map(|_| AtomicU64::new(0)).collect());
        slots[outcome.index()].fetch_add(1, Ordering::Relaxed);
    }

    /// Publish the sizes the decision was read from. Zero bytes is a measured
    /// volume that is empty, so it is published as such rather than withheld.
    pub fn observe_sizes(&self, claim: &str, declared: u64, peak: u64, granted: u64) {
        for (table, value) in [
            (&self.declared, declared),
            (&self.peak, peak),
            (&self.granted, granted),
        ] {
            table
                .lock()
                .unwrap()
                .insert(claim.to_string(), AtomicU64::new(value));
        }
    }

    /// Publish which class the claim binds to, so the outcome rows carry the
    /// object a reader would have to change rather than only the claim that is
    /// affected. A claim naming no class is left without the label: the
    /// installation's default is not a fact about this claim's own object.
    pub fn observe_class(&self, claim: &str, class: Option<&str>) {
        let mut table = self.class.lock().unwrap();
        match class {
            Some(class) => {
                table.insert(claim.to_string(), class.to_string());
            }
            None => {
                table.remove(claim);
            }
        }
    }

    /// Publish the bound that stopped this claim, or take it back down.
    ///
    /// Withheld rather than published as a zero when the claim is no longer
    /// clamped: a zero bound is "admission allows nothing at all", which is a
    /// different and much louder statement than "nothing is in the way".
    pub fn observe_ceiling(&self, claim: &str, ceiling: Option<Ceiling>) {
        let mut table = self.ceiling.lock().unwrap();
        match ceiling {
            Some(ceiling) => {
                table.insert(claim.to_string(), ceiling);
            }
            None => {
                table.remove(claim);
            }
        }
    }

    pub fn outcome_count(&self, claim: &str, outcome: CapacityOutcome) -> u64 {
        self.claims
            .lock()
            .unwrap()
            .get(claim)
            .map(|slots| slots[outcome.index()].load(Ordering::Relaxed))
            .unwrap_or(0)
    }

    pub fn claims(&self) -> Vec<String> {
        let mut names: Vec<String> = self.claims.lock().unwrap().keys().cloned().collect();
        names.sort();
        names
    }
}

#[async_trait]
impl Observable for VolumeCapacityReadings {
    async fn collect_metrics(&self, _dimension: &str) -> SFResult<Vec<RawMetric>> {
        let mut out = Vec::new();
        let claims = self.claims();
        for claim in claims {
            let counters = self.claims.lock().unwrap();
            let Some(slots) = counters.get(&claim) else {
                continue;
            };
            let class = self.class.lock().unwrap().get(&claim).cloned();
            for (i, name) in OUTCOMES.iter().enumerate() {
                let mut metric =
                    RawMetric::new(OUTCOME_METRIC, slots[i].load(Ordering::Relaxed) as f64)
                        .with_label(CLAIM_LABEL, claim.clone())
                        .with_label(OUTCOME_LABEL, *name);
                if let Some(class) = &class {
                    metric = metric.with_label(STORAGE_CLASS_LABEL, class.clone());
                }
                out.push(metric);
            }
            drop(counters);
            for (state, table) in [
                (STATE_DECLARED, &self.declared),
                (STATE_PEAK, &self.peak),
                (STATE_GRANTED, &self.granted),
            ] {
                let value = table
                    .lock()
                    .unwrap()
                    .get(&claim)
                    .map(|v| v.load(Ordering::Relaxed) as f64);
                if let Some(value) = value {
                    out.push(
                        RawMetric::new(BYTES_METRIC, value)
                            .with_label(CLAIM_LABEL, claim.clone())
                            .with_label(STATE_LABEL, state),
                    );
                }
            }
            if let Some(ceiling) = self.ceiling.lock().unwrap().get(&claim).copied() {
                out.push(
                    RawMetric::new(CEILING_METRIC, ceiling.bytes as f64)
                        .with_label(CLAIM_LABEL, claim.clone())
                        .with_label(BOUND_LABEL, ceiling.bound.as_str()),
                );
            }
        }
        Ok(out)
    }

    async fn collect_trace(&self, _task_id: &str) -> SFResult<Vec<TraceFragment>> {
        Ok(Vec::new())
    }

    fn available_dimensions(&self) -> Vec<DimensionSpec> {
        Vec::new()
    }
}

/// Where a claim's occupancy comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Occupancy {
    /// This process mounts the claim and walks its own view of it. A directory
    /// below the mount that is itself a mount belongs to another claim, and its
    /// bytes would otherwise be counted against both.
    Walked { dir: PathBuf, exclude: Vec<PathBuf> },
    /// Somebody else writes this claim. Its occupancy is the figure the process
    /// that walks the node's storage root publishes for the whole claim, and a
    /// round that did not read that figure has nothing to decide on.
    Published,
}

impl Occupancy {
    fn as_str(&self) -> &'static str {
        match self {
            Occupancy::Walked { .. } => "walked",
            Occupancy::Published => "published",
        }
    }
}

/// What one round needs to read from the cluster.
#[derive(Debug, Clone)]
pub struct ClaimTarget {
    pub claim: String,
    pub occupancy: Occupancy,
}

impl ClaimTarget {
    /// The directory this process walks, for the claims it walks.
    ///
    /// `None` is a claim measured from the published figure: it has no path
    /// here, and a stand-in path would be read as one — the longest prefix
    /// match on it decides who pays for the build cache, and a claim that is a
    /// prefix of everything would take an unrelated cache's ceiling.
    pub fn dir(&self) -> Option<&Path> {
        match &self.occupancy {
            Occupancy::Walked { dir, .. } => Some(dir),
            Occupancy::Published => None,
        }
    }
}

/// The `claim=path` list this process both mounts and measures.
///
/// The application directory is named separately from the mount list in the
/// deployment, so both are read: a process that declares only one of them is
/// still a process whose volume is measured, and the one it declared is the one
/// this loop may raise.
pub fn targets_from_env() -> Vec<ClaimTarget> {
    let mounts = match std::env::var(claim_footprint::MOUNTS_ENV) {
        Ok(raw) if !raw.trim().is_empty() => match claim_footprint::parse_claim_paths(&raw) {
            Ok(m) => m,
            Err(e) => {
                warn!(error = %e, "volume capacity: mount declaration unreadable; no claim is acted on");
                Vec::new()
            }
        },
        _ => Vec::new(),
    };
    if let Some(claim) = std::env::var(claim_footprint::CLAIM_ENV)
        .ok()
        .filter(|c| !c.trim().is_empty())
    {
        // The application directory's claim is declared without its path: the
        // path is the configured data dir, which this process may not mount at
        // the same place as the deployment that names the claim.
        if !mounts.iter().any(|m| m.claim == claim) {
            warn!(
                claim = %claim,
                "volume capacity: the claim behind the data directory has no mounted path \
                 in this process; only claims declared with a path can be measured and raised"
            );
        }
    }
    let all = claim_footprint::current_mounts();
    mounts
        .into_iter()
        .map(|m| {
            let dir = PathBuf::from(&m.path);
            let exclude = claim_footprint::nested_mounts_under(&dir, &all);
            ClaimTarget {
                claim: m.claim,
                occupancy: Occupancy::Walked { dir, exclude },
            }
        })
        .collect()
}

/// Variable naming the endpoint that publishes per-claim occupancy for volumes
/// no process of ours writes.
///
/// Empty or absent turns the channel off. The claims it would have covered are
/// then unmeasured every round rather than decided on a figure nobody read —
/// and `unmeasured` is counted, so a channel that was never wired up reads as a
/// series that stays empty instead of a deployment that is fine.
pub const OCCUPANCY_URL_ENV: &str = cog_core::env::ENV_CLAIM_STORE_METRICS_URL;

/// How long the scrape may go without receiving a byte before it is judged stuck.
///
/// Not a total time: what arrives is already up to one scan interval old, so a
/// scrape that is still delivering is worth finishing even when it outlives a
/// round, while a connection that has produced nothing for this long is the
/// shape a dead endpoint has.
// cap: fixed — 一拍内没有新字节＝这条连接不是慢，是不动了；判据是字节，不是总时长
// keep: 删掉后一条不再来字节的连接一直挂着，抓取永远不结束；由「一拍内没有新字节就是不动了」兜住
// wall: 等=这条连接上的新字节 / 等不到=这一拍读作「不动了」，与「慢」分开——判据是字节，不是总时长 / 续跑=能，下一拍重新连上再读
pub const OCCUPANCY_SCRAPE_TIMEOUT_SECS: u64 = 10;

/// How long curl may spend before the connection is up.
// cap: fixed — 连不上与连上不动是两件事，这一条只管握手
// keep: 删掉后握手没有上限，连不上的抓取会一直重试；由「连不上与连上不动是两件事」兜住
const CURL_CONNECT_TIMEOUT_SECS: &str = "15";

/// 只要有字节进来就算在动。写成 1 而不是 0，因为 0 在 curl 里不是「任何速率都算在动」。
// not-a-bound: 单位换算（定义性常量：改它只改单位，不改任何阈值行为）
const CURL_SPEED_LIMIT_BYTES_PER_SEC: &str = "1";

/// The label the published series names its namespace with.
const NAMESPACE_LABEL: &str = "namespace";

/// Every claim's published occupancy in one scrape, keyed by claim name.
///
/// Scoped to this deployment's own namespace: the same series names every claim
/// on the node, and a claim of another namespace is not one this deployment was
/// given to change.
pub fn published_occupancy(
    exposition: &str,
    namespace: &str,
) -> std::collections::BTreeMap<String, u64> {
    let mut out: std::collections::BTreeMap<String, u64> = std::collections::BTreeMap::new();
    for line in exposition.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(split) = line.find(|c: char| c.is_ascii_whitespace()) else {
            continue;
        };
        let (head, values) = line.split_at(split);
        let Some(labels) = head
            .strip_prefix(claim_footprint::USED_METRIC)
            .and_then(|rest| rest.strip_prefix('{'))
            .and_then(|rest| rest.strip_suffix('}'))
        else {
            continue;
        };
        let mut claim: Option<&str> = None;
        let mut owner: Option<&str> = None;
        for pair in labels.split(',') {
            let Some((k, v)) = pair.split_once('=') else {
                continue;
            };
            let v = v.trim().trim_matches('"');
            if k.trim() == claim_footprint::CLAIM_LABEL {
                claim = Some(v);
            } else if k.trim() == NAMESPACE_LABEL {
                owner = Some(v);
            }
        }
        if owner != Some(namespace) {
            continue;
        }
        let Some(bytes) = values
            .split_whitespace()
            .next()
            .and_then(|value| value.parse::<u64>().ok())
        else {
            continue;
        };
        let Some(claim) = claim else {
            continue;
        };
        if claim.is_empty() {
            continue;
        }
        // One claim, one figure. Two walkers reporting the same claim is a
        // deployment where the volume was seen from two nodes; taking the larger
        // fails towards a declaration that is too big, while the smaller one
        // would read a full volume as comfortable.
        out.entry(claim.to_string())
            .and_modify(|held| *held = (*held).max(bytes))
            .or_insert(bytes);
    }
    out
}

/// What one round decides on.
///
/// Two answers to two questions: what this process mounts (measured by walking
/// it) and what the node-wide walker published (the only occupancy available for
/// a claim no process here writes).
///
/// `seen` is every claim that walker has published a figure for since this
/// process started, not only the ones in this round's scrape. A figure that
/// stops arriving is exactly the failure this widening can introduce, and a
/// round with no figure for a claim it measured last round counts `unmeasured` —
/// which is counted, visible, and gated by a rule — where dropping the claim
/// would read like a volume whose declaration had stopped needing anything.
///
/// A claim that has never been published is not in the round: nothing here can
/// decide it, and the rule that reports a directory-backed claim with no reading
/// at all already names that population, class by class. Counting it here as
/// well would put a permanently firing alert on the profile whose storage the
/// node walker cannot see.
///
/// A walked claim keeps its walk even when a figure was published for it: the
/// walk excludes the mounts nested inside it, and the published figure counts
/// the whole claim, so the two are not the same quantity.
pub fn round_targets(
    walked: &[ClaimTarget],
    seen: &std::collections::BTreeSet<String>,
    published: &std::collections::BTreeMap<String, u64>,
) -> Vec<ClaimTarget> {
    let mut by_claim: std::collections::BTreeMap<String, ClaimTarget> = walked
        .iter()
        .map(|t| (t.claim.clone(), t.clone()))
        .collect();
    for name in seen.iter().chain(published.keys()) {
        by_claim.entry(name.clone()).or_insert_with(|| ClaimTarget {
            claim: name.clone(),
            occupancy: Occupancy::Published,
        });
    }
    by_claim.into_values().collect()
}

/// Read the published occupancy off the endpoint that walks the node's storage
/// root.
///
/// `curl` rather than an HTTP client: it is already in this image and this is
/// one request per round, the same shape as the cluster reads beside it.
async fn scrape_occupancy(
    url: &str,
    namespace: &str,
) -> Result<std::collections::BTreeMap<String, u64>, String> {
    // 判据是字节，不是总时长：`--max-time` 会砍掉一条慢但一直在送字节的连接，
    // 而这条读数要的正是「它在不在送」。`--speed-time` 是 curl 自己的「不动」判据。
    let stall = OCCUPANCY_SCRAPE_TIMEOUT_SECS.to_string();
    let mut cmd = tokio::process::Command::new("curl");
    cmd.args([
        "-sSf",
        "--connect-timeout",
        CURL_CONNECT_TIMEOUT_SECS,
        "--speed-limit",
        CURL_SPEED_LIMIT_BYTES_PER_SEC,
        "--speed-time",
        &stall,
        url,
    ])
    .kill_on_drop(true);
    let out = match cog_core::progress::run_child_watched(cmd, &format!("curl {url}")).await {
        Ok(cog_core::progress::ChildOutcome::Exited(out)) => out,
        Err(e) => return Err(format!("curl {url} could not run: {e}")),
    };
    if !out.status.success() {
        return Err(format!(
            "curl {url} exited {}: {}",
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(published_occupancy(
        &String::from_utf8_lossy(&out.stdout),
        namespace,
    ))
}

/// 判的是它还在不在产出，不是它跑了多久：一次 `kubectl get` 在 API 服务器忙时可能
/// 走上很久，而一份卡住的读与它按秒的界眼里是同一个读数。
async fn kubectl(args: &[&str]) -> Result<String, String> {
    let cmdline = format!("kubectl {args:?}");
    let mut cmd = tokio::process::Command::new("kubectl");
    cmd.args(args).kill_on_drop(true);
    let out = match cog_core::progress::run_child_watched(cmd, &cmdline).await {
        Ok(cog_core::progress::ChildOutcome::Exited(out)) => out,
        Err(e) => return Err(format!("{cmdline} could not run: {e}")),
    };
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "kubectl {args:?} exited {}: {}",
            out.status.code().unwrap_or(-1),
            stderr.trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

fn namespace() -> String {
    cog_core::topology::namespace()
}

/// The selector the `postgres` Service uses for the writable instance.
const PRIMARY_SELECTOR: &str = "role=primary";

/// The claim the primary Pod mounts, from the pods list.
///
/// `None` when the list is empty or the Pod mounts more than one claim: two
/// candidates is a question this loop cannot answer, not a claim to guess.
pub fn primary_claim_from_pods(json: &str) -> Result<Option<String>, String> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("pods list is not JSON: {e}"))?;
    let items = v
        .pointer("/items")
        .and_then(|i| i.as_array())
        .ok_or("pods list carries no items")?;
    let Some(pod) = items.first() else {
        return Ok(None);
    };
    let claims: Vec<String> = pod
        .pointer("/spec/volumes")
        .and_then(|v| v.as_array())
        .map(|volumes| {
            volumes
                .iter()
                .filter_map(|v| {
                    v.pointer("/persistentVolumeClaim/claimName")
                        .and_then(|s| s.as_str())
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(match claims.as_slice() {
        [only] => Some(only.clone()),
        _ => None,
    })
}

/// The claim the primary runs on, read from the cluster this round.
async fn primary_database_claim(ns: &str) -> Result<Option<String>, String> {
    let json = kubectl(&[
        "get",
        "pods",
        "-n",
        ns,
        "-l",
        PRIMARY_SELECTOR,
        "-o",
        "json",
    ])
    .await?;
    primary_claim_from_pods(&json)
}

/// 这一拍数据库卷的声明量：带固定标签的 claim 里，恰好是 primary 正在用的那一张。
///
/// `None` 表示这一拍量不到（调用方要清槽，让清扫退回种子、来源标签说出 `seed`）：
/// 没有带标签的卷、primary 解析不出来、或者 primary 挂的不是带标签的卷，三种都
/// 不能拿上一次的值冒充这一拍的测量。
pub fn database_volume_declaration(
    claims: Option<&[LiveClaim]>,
    primary: Result<Option<String>, String>,
) -> Option<u64> {
    let primary = primary.ok().flatten()?;
    claims?
        .iter()
        .find(|c| c.database_volume && c.name == primary)
        .map(|c| c.declared)
}

/// This loop's name in the process liveness registry, and the value of
/// `cogneva_loop_tick_age_seconds{loop=...}`.
pub const LOOP: &str = "volume_capacity";

/// The name this loop writes its decisions under, both as the account's
/// `subject` prefix and in the log.
pub const SUBJECT_PREFIX: &str = "volume_capacity.";

/// The reading a decision in this loop was made on.
pub const READING: &str = BYTES_METRIC;

/// The account's row for one round, or `None` for a round that changed nothing.
///
/// Only three conclusions are facts about the deployment: a request that was
/// raised, a request the admission ceiling would not let through, and a request
/// the API refused. The other three are the absence of one -- `at_target`,
/// `expanding` and `unmeasured` are read from the round counters, which is where
/// a reader asking "how is this volume doing" looks anyway.
///
/// `to_value` is `None` on a refusal because nothing moved. Writing the size it
/// wanted there would let a reader of the table add up a bound that was never
/// asked for; the size it wanted and the wall it hit are in `detail`, where a
/// reader who wants the decision rather than the state goes.
pub fn capacity_event(
    target: &ClaimTarget,
    actor: &str,
    peak: u64,
    declared: u64,
    wanted: Option<u64>,
    ceiling: Option<u64>,
    outcome: CapacityOutcome,
) -> Option<ResourceEvent> {
    let (kind, ended, subject) = match outcome {
        CapacityOutcome::Grew => (
            ResourceEventKind::BoundChange,
            ResourceEventOutcome::Applied,
            format!("{SUBJECT_PREFIX}{}", target.claim),
        ),
        CapacityOutcome::Clamped => (
            ResourceEventKind::AdmissionRefusal,
            ResourceEventOutcome::Refused,
            format!("{SUBJECT_PREFIX}{}@admission_ceiling", target.claim),
        ),
        CapacityOutcome::Refused => (
            ResourceEventKind::AdmissionRefusal,
            ResourceEventOutcome::Refused,
            format!("{SUBJECT_PREFIX}{}@api", target.claim),
        ),
        // `NotExpandable` is quiet for the same reason the two halves of a
        // shortfall are: nothing changed here, and the state it describes lasts
        // until somebody replaces the volume. The counter and the round's own
        // warning carry it; an account row would repeat that once per round for
        // as long as the volume lives, and neither of the two kinds this ledger
        // has -- a bound that moved, an asker that was turned away -- is what
        // happened.
        CapacityOutcome::AtTarget
        | CapacityOutcome::Expanding
        | CapacityOutcome::Orphaned
        | CapacityOutcome::Unmeasured
        | CapacityOutcome::NotExpandable => return None,
    };
    let as_i64 = |v: u64| i64::try_from(v).unwrap_or(i64::MAX);
    Some(ResourceEvent {
        kind,
        occurred_at: chrono::Utc::now(),
        subject,
        actor: actor.to_string(),
        reading: READING.to_string(),
        reading_value: Some(peak as f64),
        from_value: Some(as_i64(declared)),
        to_value: wanted
            .map(as_i64)
            .filter(|_| outcome == CapacityOutcome::Grew),
        outcome: ended,
        detail: serde_json::json!({
            "claim": target.claim,
            "dir": target.dir().map(|dir| dir.display().to_string()),
            "measured": target.occupancy.as_str(),
            "peak_bytes": peak,
            "declared_bytes": declared,
            "wanted_bytes": wanted,
            "ceiling_bytes": ceiling,
            "outcome": outcome.as_str(),
        }),
        count: 1,
    })
}

/// Hands one event to the resource account's carrier in this process.
///
/// The carrier is the build gate's ring, which only exists where a gate is in
/// force. That is the same process that spawns this loop, so an answer of
/// `false` is a defect rather than a configuration: the decision happened and
/// nowhere will hold it. It is said in the log rather than dropped quietly.
fn report(event: ResourceEvent) {
    if !cog_core::contract::build_gate::record_resource_event(event) {
        warn!(
            "volume capacity: this process keeps no resource-event ring, so a decision it just \
             made was not written to the account -- it is only in the log line beside this"
        );
    }
}

/// Records a round's conclusion and writes it to the account when it is one of
/// the three that are facts. Returns the conclusion so the caller can return it.
#[allow(clippy::too_many_arguments)]
fn settle(
    state: &mut ClaimState,
    target: &ClaimTarget,
    peak: u64,
    declared: u64,
    wanted: Option<u64>,
    ceiling: Option<u64>,
    outcome: CapacityOutcome,
) -> CapacityOutcome {
    if state.note(outcome) {
        if let Some(event) = capacity_event(
            target,
            &crate::build_gate::gate_actor(),
            peak,
            declared,
            wanted,
            ceiling,
            outcome,
        ) {
            report(event);
        }
    } else {
        debug!(
            claim = %target.claim,
            outcome = outcome.as_str(),
            "volume capacity: unchanged conclusion, not written to the account again"
        );
    }
    outcome
}

/// One full decision for one claim.
async fn reconcile(
    target: &ClaimTarget,
    state: &mut ClaimState,
    published: &std::collections::BTreeMap<String, u64>,
    blocked_classes: &std::collections::BTreeSet<String>,
) -> CapacityOutcome {
    let used = match &target.occupancy {
        Occupancy::Walked { dir, exclude } => {
            let footprint = ClaimFootprint::new(target.claim.clone(), dir.clone(), exclude.clone());
            let walked =
                tokio::task::spawn_blocking(move || footprint.measure().map(|_| footprint.value()))
                    .await;
            match walked {
                Ok(Ok(Some(bytes))) => bytes,
                Ok(Ok(None)) | Ok(Err(_)) | Err(_) => {
                    return state.quiet(CapacityOutcome::Unmeasured)
                }
            }
        }
        // A claim nobody here mounts: the only reading of it this process can
        // have. Absent means the round did not read one, which is a round with
        // nothing to decide — never a zero, which would read as an empty volume.
        Occupancy::Published => match published.get(&target.claim) {
            Some(bytes) => *bytes,
            None => return state.quiet(CapacityOutcome::Unmeasured),
        },
    };
    let peak = state.observe(used);

    let ns = namespace();
    let json = match kubectl(&["get", "pvc", &target.claim, "-n", &ns, "-o", "json"]).await {
        Ok(json) => json,
        Err(e) => {
            warn!(claim = %target.claim, error = %e, "volume capacity: claim unreadable");
            return state.quiet(CapacityOutcome::Unmeasured);
        }
    };
    let live = match parse_claim(&json) {
        Ok(live) => live,
        Err(e) => {
            warn!(claim = %target.claim, error = %e, "volume capacity: claim unparsable");
            return state.quiet(CapacityOutcome::Unmeasured);
        }
    };
    state.declared = Some(live.declared);
    state.granted = Some(live.capacity);
    state.class = live.class.clone();
    // The bound is a conclusion about the round that just ended, so it is taken
    // back down here and set again only if this round is clamped. A claim that
    // stopped being clamped must not keep naming a wall it no longer stands at.
    state.ceiling = None;

    // An expansion that has been asked for and not yet carried out: the request
    // is already ahead of the capacity, and a second patch while the class is
    // still working would be refused by the API. Whether anything is working on
    // it is the claim's own answer -- see [`shortfall_outcome`].
    if live.capacity < live.declared {
        let now = unix_now();
        let (since, stamp) = shortfall_start(
            live.resizing,
            live.shortfall_since,
            &mut state.local_shortfall_since,
            now,
        );
        match stamp {
            StampWork::Nothing => {}
            StampWork::Clear => clear_shortfall_stamp(&target.claim, &ns).await,
            // A stamp that cannot be written must not restart the bound every
            // round: that would be a claim which reads as still expanding for as
            // long as anybody watches it, which is the failure this whole
            // record exists to end. Falling back to the round this process first
            // saw the shortfall costs the age of the process and nothing more.
            StampWork::Write(first_seen) => {
                if stamp_shortfall(&target.claim, &ns, first_seen).await {
                    // The claim carries the record now, so this process keeps no
                    // second copy of it.
                    state.local_shortfall_since = None;
                }
            }
        }
        let outcome = shortfall_outcome(live.resizing, since, now);
        if outcome == CapacityOutcome::Orphaned && state.last_outcome != Some(outcome) {
            warn!(
                claim = %target.claim,
                class = state.class.as_deref().unwrap_or("(the installation's default class)"),
                declared = live.declared,
                granted = live.capacity,
                short_of_its_declaration_since = since.unwrap_or(now),
                "volume capacity: the claim asks for more than it was given and nothing in the \
                 cluster is working on it; the class's allowVolumeExpansion is a promise with no \
                 implementer here, so the declaration, not the volume, is what has to change"
            );
        }
        return state.quiet(outcome);
    }
    // The declaration covers what the volume was given, so there is no
    // shortfall to date. A stamp left behind would make the next one read as
    // however old this one was, which is the one way this record can lie, so it
    // is cleared on the healthy path too -- every round, until the clear
    // succeeds.
    state.local_shortfall_since = None;
    if live.shortfall_since.is_some() {
        clear_shortfall_stamp(&target.claim, &ns).await;
    }

    let Some(wanted) = growth_target(peak, live.declared) else {
        return state.quiet(CapacityOutcome::AtTarget);
    };

    // The room this claim needs exists on paper only if its class carries an
    // expansion out, and a raise is the one action here the API cannot undo.
    // Checked before the admission bound below because it is the older fact:
    // a bound can be lifted by changing a LimitRange, a class that does not
    // implement expansion cannot be changed from here at all.
    if !may_raise(state.class.as_deref(), blocked_classes) {
        // Said once per change of conclusion, not once per round: this is a
        // state that lasts as long as the class does, and a line every tick
        // would bury the rounds where something did move.
        if state.last_outcome != Some(CapacityOutcome::NotExpandable) {
            warn!(
                claim = %target.claim,
                class = state.class.as_deref().unwrap_or("(none named)"),
                declared = live.declared,
                wanted,
                peak,
                "volume capacity: the peak needs a larger request and this claim's class has \
                 already shown it will not carry an expansion out; the request is left alone \
                 rather than raised into a shortfall nothing can close"
            );
        }
        return settle(
            state,
            target,
            peak,
            live.declared,
            Some(wanted),
            None,
            CapacityOutcome::NotExpandable,
        );
    }

    if let Some(until) = state.refused_until {
        if std::time::Instant::now() < until {
            return settle(
                state,
                target,
                peak,
                live.declared,
                Some(wanted),
                None,
                CapacityOutcome::Refused,
            );
        }
    }

    let ceiling = read_ceiling(&ns, live.declared).await;
    if let Some(ceiling) = ceiling {
        if wanted > ceiling.bytes {
            warn!(
                claim = %target.claim,
                wanted,
                ceiling = ceiling.bytes,
                bound = ceiling.bound.as_str(),
                "volume capacity: the size this volume needs is above what admission allows"
            );
            state.ceiling = Some(ceiling);
            return settle(
                state,
                target,
                peak,
                live.declared,
                Some(wanted),
                Some(ceiling.bytes),
                CapacityOutcome::Clamped,
            );
        }
    }

    let patch = format!(
        "{{\"spec\":{{\"resources\":{{\"requests\":{{\"storage\":\"{}\"}}}}}}}}",
        wanted
    );
    match kubectl(&[
        "patch",
        "pvc",
        &target.claim,
        "-n",
        &ns,
        "--type=merge",
        "-p",
        &patch,
    ])
    .await
    {
        Ok(_) => {
            info!(
                claim = %target.claim,
                from = live.declared,
                to = wanted,
                peak,
                "volume capacity: request raised to cover the measured peak"
            );
            settle(
                state,
                target,
                peak,
                live.declared,
                Some(wanted),
                ceiling.map(|c| c.bytes),
                CapacityOutcome::Grew,
            )
        }
        Err(e) => {
            warn!(claim = %target.claim, wanted, error = %e, "volume capacity: patch refused");
            state.refused_until =
                Some(std::time::Instant::now() + Duration::from_secs(REFUSAL_COOLDOWN_SECS));
            settle(
                state,
                target,
                peak,
                live.declared,
                Some(wanted),
                ceiling.map(|c| c.bytes),
                CapacityOutcome::Refused,
            )
        }
    }
}

/// Record on the claim the round that first saw it short with nothing answering.
///
/// Written with `--overwrite` because the write is reached only when this round
/// read a claim carrying no stamp: the flag is what keeps a second writer that
/// raced the same round to a refusal that is not one. Two processes can only
/// collide on the first stamp of a shortfall, and the loser moves the clock by
/// the length of one round -- every later round reads the value that landed.
///
/// A failure is loud on purpose: without a stamp the bound below can never
/// elapse, so the claim reads as "still expanding" for as long as the process
/// that watches it lives, and nothing else on any surface says so.
async fn stamp_shortfall(claim: &str, ns: &str, now_unix: u64) -> bool {
    let pair = format!("{SHORTFALL_SINCE_ANNOTATION}={now_unix}");
    if let Err(e) = kubectl(&["annotate", "pvc", claim, "-n", ns, &pair, "--overwrite"]).await {
        warn!(
            claim,
            error = %e,
            "volume capacity: could not stamp the shortfall on the claim; the caller keeps the \
             age in this process instead, so the bound still elapses -- it just stops surviving \
             a restart of this loop"
        );
        return false;
    }
    true
}

async fn clear_shortfall_stamp(claim: &str, ns: &str) {
    let removal = format!("{SHORTFALL_SINCE_ANNOTATION}-");
    if let Err(e) = kubectl(&["annotate", "pvc", claim, "-n", ns, &removal]).await {
        warn!(
            claim,
            error = %e,
            "volume capacity: could not clear the shortfall stamp; a later shortfall on this \
             claim will read as older than it is until the clear succeeds"
        );
    }
}

/// The bound admission would enforce, read fresh each time it is needed: the
/// quota moves as other claims are created, and a cached ceiling would let this
/// loop write a request the namespace can no longer accept.
async fn read_ceiling(ns: &str, own_request: u64) -> Option<Ceiling> {
    let limit = kubectl(&["get", "limitrange", "-n", ns, "-o", "json"])
        .await
        .ok()
        .and_then(|json| match limit_range_max_storage(&json) {
            Ok(v) => v,
            Err(e) => {
                warn!(error = %e, "volume capacity: limit range unreadable; ceiling unknown");
                None
            }
        });
    let quota = kubectl(&["get", "resourcequota", "-n", ns, "-o", "json"])
        .await
        .ok()
        .and_then(|json| match quota_free_storage(&json, own_request) {
            Ok(v) => v,
            Err(e) => {
                warn!(error = %e, "volume capacity: quota unreadable; ceiling unknown");
                None
            }
        });
    admission_ceiling(limit, quota)
}

/// Run the loop until shutdown.
///
/// Spawned only by the process that builds, because that is the process that
/// mounts and measures these volumes; a control plane raising requests on
/// claims it cannot measure would be deciding from a criterion it does not
/// hold. For the claims it does not mount, the criterion is a figure published
/// by a process that can measure them — the declaration is still this
/// deployment's to raise, and the node-wide walker is what makes that possible
/// without mounting the node's storage root into a workload.
pub fn spawn_volume_capacity_loop(
    readings: std::sync::Arc<VolumeCapacityReadings>,
    // The build cache on one of these claims, if this process has one. This
    // loop is the only place that knows what a claim's declaration leaves, and
    // the cache's own derivation can see nothing but the node's free space --
    // on a directory-backed volume that is the whole host disk, several claims
    // larger than the one the cache actually lives on.
    cache: Option<std::sync::Arc<BuildCacheReadings>>,
    shutdown: ShutdownSignal,
) -> Option<tokio::task::JoinHandle<()>> {
    let walked = targets_from_env();
    let occupancy_url = std::env::var(OCCUPANCY_URL_ENV)
        .ok()
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty());
    if walked.is_empty() && occupancy_url.is_none() {
        info!(
            "volume capacity: no mounted claim is declared for measurement and no endpoint \
             publishes one; no claim is acted on by this process"
        );
        return None;
    }
    let interval = std::env::var("COGNEVA_VOLUME_CAPACITY_INTERVAL_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_INTERVAL_SECS)
        .max(MIN_INTERVAL_SECS);
    // Registered, not merely spawned: every number this loop publishes is a
    // measurement it took, so a task that died would leave a reading that says
    // the declaration is still fine rather than one that says nothing is being
    // measured. The liveness has to come from outside the loop for that reason.
    let cache_claim = cache.as_deref().and_then(|c| cache_claim(c, &walked));
    Some(cog_core::loop_health::spawn(
        LOOP,
        cog_core::loop_health::Cadence::Periodic(Duration::from_secs(interval)),
        shutdown.clone(),
        move |beat| {
            let shutdown = shutdown.clone();
            let readings = readings.clone();
            let walked = walked.clone();
            let occupancy_url = occupancy_url.clone();
            let cache = cache.clone();
            let cache_claim = cache_claim.clone();
            async move {
                let ns = namespace();
                let mut states: HashMap<String, ClaimState> = HashMap::new();
                // Every claim a figure has arrived for since this process
                // started. Kept across a failed scrape on purpose: dropping the
                // claims for one unreadable round would take them out of the
                // surface they are counted on, and a channel that went down
                // would read as a deployment with fewer volumes.
                let mut seen: std::collections::BTreeSet<String> =
                    std::collections::BTreeSet::new();
                let mut said_no_channel = false;
                let mut ticker = tokio::time::interval(Duration::from_secs(interval));
                loop {
                    // One stamp per pass, whatever the pass measured: a volume
                    // that did not grow is not a loop that stopped.
                    beat.beat();
                    tokio::select! {
                        // select-sleep: pace — 一拍一次：那一支取消的是等待本身（读或 tick，重来即可），不是一段做了一半的活
                        _ = ticker.tick() => {}
                        _ = shutdown.wait() => break,
                    }
                    let published = match occupancy_url.as_deref() {
                        Some(url) => match scrape_occupancy(url, &ns).await {
                            Ok(map) => map,
                            Err(e) => {
                                warn!(
                                    error = %e,
                                    "volume capacity: the published occupancy could not be read; \
                                     claims no process here writes are unmeasured this round"
                                );
                                std::collections::BTreeMap::new()
                            }
                        },
                        None => std::collections::BTreeMap::new(),
                    };
                    seen.extend(published.keys().cloned());
                    let targets = round_targets(&walked, &seen, &published);
                    if !said_no_channel && occupancy_url.is_none() {
                        said_no_channel = true;
                        warn!(
                            "volume capacity: this process walks only the claims named in its \
                             own mount list, and no endpoint publishes the rest; \
                             `{OCCUPANCY_URL_ENV}` is what gives this loop a reading for the \
                             claims other workloads write"
                        );
                    }
                    // One list read per round, before anything is written: the
                    // classes that will not carry an expansion out are named by
                    // a claim other than the one about to be raised, and a read
                    // taken after the first raise would be answering the
                    // question too late to be acted on.
                    let listed = kubectl(&["get", "pvc", "-n", &ns, "-o", "json"])
                        .await
                        .map_err(|e| e.to_string())
                        .and_then(|json| parse_claims(&json));
                    let blocked_classes = match &listed {
                        Ok(claims) => classes_that_do_not_expand(claims, unix_now()),
                        Err(e) => {
                            // The same API read that decides every claim's
                            // sizes below; if it fails they fail too and nothing
                            // is raised this round anyway. Kept as a warning
                            // rather than treated as evidence: an unreadable
                            // list says nothing about any class.
                            warn!(
                                error = %e,
                                "volume capacity: the namespace's claims could not be listed; \
                                 no class is taken to be unable to expand this round"
                            );
                            std::collections::BTreeSet::new()
                        }
                    };
                    // 数据库卷的声明每拍写给清扫：名字不写死（Patroni 每实例一张），
                    // 判据是 claim 的固定标签 + 它是当前 primary 挂的那一张。量不到就
                    // 清槽：上一次的值不能冒充这一拍的测量。
                    let primary = primary_database_claim(&ns).await;
                    match database_volume_declaration(listed.as_deref().ok(), primary) {
                        Some(bytes) => cog_core::retention::observe_database_volume(bytes),
                        None => cog_core::retention::clear_database_volume(),
                    }
                    for target in &targets {
                        let state = states
                            .entry(target.claim.clone())
                            .or_insert_with(ClaimState::new);
                        let outcome = reconcile(target, state, &published, &blocked_classes).await;
                        if let Some(declared) = state.declared {
                            let peak = state.peak.iter().copied().max().unwrap_or(0);
                            readings.observe_sizes(
                                &target.claim,
                                declared,
                                peak,
                                state.granted.unwrap_or(declared),
                            );
                        }
                        readings.observe_class(&target.claim, state.class.as_deref());
                        readings.observe_ceiling(&target.claim, state.ceiling);
                        offer_cache_ceiling(
                            cache.as_deref(),
                            cache_claim.as_deref(),
                            target,
                            state,
                        );
                        readings.record(&target.claim, outcome);
                    }
                }
            }
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1024 * 1024 * 1024;

    fn claim_json(request: &str, capacity: &str) -> String {
        format!(
            r#"{{"metadata":{{"name":"cogneva-evolution-source-pvc"}},
                "spec":{{"resources":{{"requests":{{"storage":"{request}"}}}}}},
                "status":{{"capacity":{{"storage":"{capacity}"}}}}}}"#
        )
    }

    /// A claim on a named class whose status carries `conditions` verbatim.
    fn claim_json_with(
        request: &str,
        capacity: &str,
        class: &str,
        conditions: serde_json::Value,
    ) -> String {
        serde_json::json!({
            "metadata": {"name": "cogneva-evolution-source-pvc"},
            "spec": {
                "storageClassName": class,
                "resources": {"requests": {"storage": request}},
            },
            "status": {
                "capacity": {"storage": capacity},
                "conditions": conditions,
            },
        })
        .to_string()
    }

    /// 数据库卷按标签认，不按名字认：解析器把标签读成一格布尔量。
    #[test]
    fn a_claim_says_whether_it_is_the_database_volume() {
        let labeled = serde_json::json!({
            "metadata": {"name": "data-patroni-0",
                         "labels": {"cogneva.io/database-volume": "true"}},
            "spec": {"resources": {"requests": {"storage": "10Gi"}}},
            "status": {"capacity": {"storage": "10Gi"}}
        })
        .to_string();
        let claim = parse_claim(&labeled).expect("labeled claim parses");
        assert!(claim.database_volume);
        assert_eq!(claim.declared, 10 * GIB);

        let plain = claim_json("10Gi", "10Gi");
        assert!(
            !parse_claim(&plain)
                .expect("plain claim parses")
                .database_volume
        );
    }

    /// primary Pod 恰好挂一张 claim 时才是它；空列表或多张候选都答「判不了」。
    #[test]
    fn the_primary_claim_is_the_one_claim_its_pod_mounts() {
        let one = r#"{"items":[{"spec":{"volumes":[
            {"name":"data","persistentVolumeClaim":{"claimName":"data-patroni-0"}},
            {"name":"config","configMap":{"name":"c"}}
        ]}}]}"#;
        assert_eq!(
            primary_claim_from_pods(one).expect("pods list parses"),
            Some("data-patroni-0".to_string())
        );
        assert_eq!(
            primary_claim_from_pods(r#"{"items":[]}"#).expect("empty parses"),
            None
        );
        let two = r#"{"items":[{"spec":{"volumes":[
            {"persistentVolumeClaim":{"claimName":"a"}},
            {"persistentVolumeClaim":{"claimName":"b"}}
        ]}}]}"#;
        assert_eq!(
            primary_claim_from_pods(two).expect("two claims parse"),
            None,
            "两张候选是判不了，不是猜一张"
        );
    }

    fn live(name: &str, database_volume: bool) -> LiveClaim {
        LiveClaim {
            name: name.to_string(),
            database_volume,
            declared: 10 * GIB,
            capacity: 10 * GIB,
            class: None,
            resizing: false,
            shortfall_since: None,
        }
    }

    /// 声明只从「带标签 + 是 primary 挂的那一张」读出来；其它三种情形都是量不到，
    /// 调用方要把槽清成「未测量」，不能让上一次的值冒充这一拍。
    #[test]
    fn the_declaration_comes_only_from_the_labeled_primary_claim() {
        let claims = [live("data-patroni-0", true), live("data-patroni-1", true)];
        assert_eq!(
            database_volume_declaration(Some(&claims), Ok(Some("data-patroni-0".into()))),
            Some(10 * GIB)
        );
        assert_eq!(
            database_volume_declaration(Some(&claims), Ok(Some("elsewhere".into()))),
            None,
            "primary 挂的不是带标签的卷"
        );
        assert_eq!(database_volume_declaration(Some(&claims), Ok(None)), None);
        assert_eq!(
            database_volume_declaration(Some(&claims), Err("api down".into())),
            None,
            "解析不到 primary 不是拿到了一张卷"
        );
        let unlabeled = [live("data-patroni-0", false)];
        assert_eq!(
            database_volume_declaration(Some(&unlabeled), Ok(Some("data-patroni-0".into()))),
            None
        );
        assert_eq!(
            database_volume_declaration(None, Ok(Some("c".into()))),
            None
        );
    }

    #[test]
    fn a_declaration_that_covers_the_peak_with_headroom_is_left_alone() {
        // 100Gi declared, peak 80Gi: 80 * 1.2 = 96 < 100.
        assert_eq!(growth_target(80 * GIB, 100 * GIB), None);
        // Exactly at the headroom the two are equal, and equality is not a
        // reason to write.
        assert_eq!(growth_target(100 * GIB, 120 * GIB), None);
    }

    #[test]
    fn a_declaration_below_the_peak_is_raised_to_the_headroom_rounded_up() {
        // 149GiB peak, 72Gi declared: 149 * 1.2 = 178.8 -> 179Gi.
        assert_eq!(growth_target(149 * GIB, 72 * GIB), Some(179 * GIB));
        // A peak that lands exactly on a GiB boundary is not rounded past it.
        assert_eq!(growth_target(10 * GIB, 5 * GIB), Some(12 * GIB));
    }

    #[test]
    fn an_empty_volume_never_asks_for_more() {
        assert_eq!(growth_target(0, 10 * GIB), None);
    }

    /// The declaration is a function of one measured input: the used bytes the
    /// loop read this round. Feed it a different reading and the target moves;
    /// that is what separates a derived declaration from a pinned one.
    ///
    /// It also pins the direction: a claim is only ever raised. A reading that
    /// came back below the declaration announces nothing, because a PVC cannot
    /// be shrunk -- the loop must not report a target it cannot carry out.
    #[test]
    fn a_claim_target_follows_the_measured_used_bytes() {
        let declared = 20 * GIB;
        assert_eq!(
            growth_target(4 * GIB, declared),
            None,
            "4 * 1.2 is inside 20Gi"
        );
        assert_eq!(
            growth_target(30 * GIB, declared),
            Some(36 * GIB),
            "30 * 1.2 = 36: the same claim, a different reading, a different target"
        );
        assert_eq!(
            growth_target(50 * GIB, declared),
            Some(60 * GIB),
            "the target has to keep following the reading, not stop at the first raise"
        );
        // Once raised, the new declaration is the baseline: the same reading
        // does not ask again, so the loop converges instead of re-patching.
        assert_eq!(growth_target(30 * GIB, 36 * GIB), None);
        let huge_peak = 8_000_000_000_000_000_000u64;
        let huge = growth_target(huge_peak, 0).expect("representable growth target");
        assert!(
            huge >= huge_peak,
            "headroom target must not drop below the peak"
        );
        assert_eq!(
            growth_target(u64::MAX, 0),
            None,
            "an unrepresentable growth target is not reported as a smaller size"
        );
        let large_declared = u64::MAX;
        let share = cache_share_of(large_declared, 0);
        assert_eq!(
            share,
            (large_declared as u128 * 100 / HEADROOM_PERCENT as u128) as u64
        );
    }

    /// One scrape names every claim on the node. This deployment may only
    /// change its own namespace's, and a line it cannot attribute exactly — a
    /// foreign namespace, another series, a value that is not a number — must
    /// not become a figure for some claim.
    #[test]
    fn a_scrape_is_read_into_one_figure_per_claim_of_this_namespace() {
        let page = "# HELP cogneva_data_volume_used_bytes ...\n\
                    cogneva_data_volume_used_bytes{namespace=\"cogneva\",node=\"cogneva\",persistentvolumeclaim=\"cogneva-registry-pvc\"} 5643412336\n\
                    cogneva_data_volume_used_bytes{persistentvolumeclaim=\"cogneva-data-pvc\",namespace=\"cogneva\"} 2180756889\n\
                    cogneva_data_volume_used_bytes{namespace=\"kube-system\",persistentvolumeclaim=\"elsewhere\"} 99\n\
                    cogneva_data_volume_used_bytes{namespace=\"cogneva\"} 7\n\
                    cogneva_data_volume_used_bytes{namespace=\"cogneva\",persistentvolumeclaim=\"unreadable\"} NaN\n\
                    cogneva_data_volume_something_else{namespace=\"cogneva\",persistentvolumeclaim=\"other-metric\"} 5\n";
        let figures = published_occupancy(page, "cogneva");
        assert_eq!(figures.len(), 2, "read: {figures:?}");
        assert_eq!(figures.get("cogneva-registry-pvc"), Some(&5_643_412_336));
        assert_eq!(figures.get("cogneva-data-pvc"), Some(&2_180_756_889));
        assert!(!figures.contains_key("elsewhere"));
        assert!(!figures.contains_key("other-metric"));
        let tabbed = "cogneva_data_volume_used_bytes{namespace=\"cogneva\",persistentvolumeclaim=\"cogneva-data-pvc\"}\t1234\n";
        assert_eq!(
            published_occupancy(tabbed, "cogneva").get("cogneva-data-pvc"),
            Some(&1234)
        );
    }

    /// What one round decides on: the claims this process walks, and the claims
    /// a figure has arrived for. A claim that was measured in an earlier round
    /// and not in this one is still a target — its round is counted `unmeasured`,
    /// which is the reading that says the channel went quiet. A claim nothing has
    /// ever published is not in the round, because nothing here can decide it.
    #[test]
    fn a_round_keeps_a_claim_whose_figure_stopped_arriving_and_keeps_the_walk_it_has() {
        let walked = vec![ClaimTarget {
            claim: "cogneva-evolution-pvc".to_string(),
            occupancy: Occupancy::Walked {
                dir: PathBuf::from("/opt/cogneva/sandbox"),
                exclude: vec![PathBuf::from("/opt/cogneva/sandbox/src")],
            },
        }];
        let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        seen.insert("cogneva-postgres-pvc".to_string());
        seen.insert("cogneva-evolution-pvc".to_string());
        let mut published: std::collections::BTreeMap<String, u64> =
            std::collections::BTreeMap::new();
        // A figure for the walked claim as well: the walk excludes the mount
        // nested inside it, the published figure counts the whole claim, so the
        // two are different quantities and the walk is the one kept.
        published.insert("cogneva-evolution-pvc".to_string(), 42);
        published.insert("cogneva-only-published-pvc".to_string(), 7);

        let targets = round_targets(&walked, &seen, &published);
        let names: Vec<&str> = targets.iter().map(|t| t.claim.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "cogneva-evolution-pvc",
                "cogneva-only-published-pvc",
                // Measured last round, absent from this scrape: still a target,
                // decided as `unmeasured`.
                "cogneva-postgres-pvc"
            ]
        );
        assert_eq!(
            targets[0].occupancy,
            Occupancy::Walked {
                dir: PathBuf::from("/opt/cogneva/sandbox"),
                exclude: vec![PathBuf::from("/opt/cogneva/sandbox/src")],
            }
        );
        assert_eq!(targets[1].occupancy, Occupancy::Published);
        assert_eq!(targets[2].occupancy, Occupancy::Published);
        // A claim measured from a published figure has no path here, so nothing
        // that asks a target for its directory can bill it to the wrong volume.
        assert_eq!(targets[1].dir(), None);

        // Nothing published and nothing walked: an empty round, not a round that
        // decided the namespace's claims were fine.
        assert!(round_targets(
            &[],
            &std::collections::BTreeSet::new(),
            &std::collections::BTreeMap::new()
        )
        .is_empty());
    }

    /// A published claim whose figure did not reach the round has nothing to
    /// decide, and an absent figure is not a zero: a zero would read as an empty
    /// volume and leave its declaration alone for a reason that is not true.
    #[tokio::test]
    async fn a_published_claim_with_no_figure_is_unmeasured_rather_than_empty() {
        let target = ClaimTarget {
            claim: "cogneva-postgres-pvc".to_string(),
            occupancy: Occupancy::Published,
        };
        let mut state = ClaimState::new();
        let outcome = reconcile(
            &target,
            &mut state,
            &std::collections::BTreeMap::new(),
            &std::collections::BTreeSet::new(),
        )
        .await;
        assert_eq!(outcome, CapacityOutcome::Unmeasured);
        assert!(state.peak.is_empty(), "nothing was recorded as a peak");
    }

    #[test]
    fn a_claim_reads_both_sizes_and_a_missing_status_is_not_a_shrink_claim() {
        let live = parse_claim(&claim_json("192Gi", "192Gi")).unwrap();
        assert_eq!(live.declared, 192 * GIB);
        assert_eq!(live.capacity, 192 * GIB);
        // Unbound: status has no capacity, so the claim is not read as having
        // been given less than it announced.
        let unbound =
            r#"{"metadata":{"name":"x"},"spec":{"resources":{"requests":{"storage":"10Gi"}}}}"#;
        let live = parse_claim(unbound).unwrap();
        assert_eq!(live.declared, 10 * GIB);
        assert_eq!(live.capacity, 10 * GIB);
    }

    #[test]
    fn a_claim_reads_the_class_it_binds_and_whether_a_resize_is_under_way() {
        let quiet = parse_claim(&claim_json_with(
            "21Gi",
            "20Gi",
            "local-path",
            serde_json::json!([{"type": "Resizing", "status": "True"}]),
        ))
        .unwrap();
        assert_eq!(quiet.class.as_deref(), Some("local-path"));
        assert!(quiet.resizing);

        let pending = parse_claim(&claim_json_with(
            "21Gi",
            "20Gi",
            "standard",
            serde_json::json!([{"type": "FileSystemResizePending", "status": "True"}]),
        ))
        .unwrap();
        assert!(pending.resizing);

        // The claim in the field: ahead of its capacity, and the status carries
        // no conditions at all -- nothing has announced itself as working on it.
        let orphan = parse_claim(&claim_json_with(
            "21Gi",
            "20Gi",
            "local-path",
            serde_json::Value::Null,
        ))
        .unwrap();
        assert_eq!(orphan.class.as_deref(), Some("local-path"));
        assert!(!orphan.resizing);

        // A claim that names no class is not attributed to one here: the
        // default is the installation's, not this claim's own answer.
        let unnamed = parse_claim(&claim_json("21Gi", "20Gi")).unwrap();
        assert_eq!(unnamed.class, None);
    }

    /// The field claim, round by round: an hour with nothing answering it is a
    /// promise nobody keeps, and one round short of that is still an expansion
    /// that may yet land. The rounds here are the default cadence; the bound is
    /// the wall clock, so a loop that ticks faster reaches it at the same age.
    #[test]
    fn a_shortfall_nobody_answers_becomes_orphaned_only_after_the_bound() {
        let start = 1_800_000_000u64;
        let at = |secs: u64| start + secs;
        let cadence = DEFAULT_INTERVAL_SECS;
        let stamped = Some(start);

        let mut secs = 0;
        while secs < ORPHAN_AFTER_SECS {
            assert_eq!(
                shortfall_outcome(false, stamped, at(secs)),
                CapacityOutcome::Expanding,
                "{secs}s is still inside the window a resizer may take"
            );
            secs += cadence;
        }
        assert_eq!(
            shortfall_outcome(false, stamped, at(ORPHAN_AFTER_SECS)),
            CapacityOutcome::Orphaned
        );

        // The same claim judged by a loop that ticks at the floor: the round
        // count doubles, the verdict does not move.
        assert_eq!(
            shortfall_outcome(false, stamped, at(0)),
            CapacityOutcome::Expanding
        );
        assert_eq!(
            shortfall_outcome(false, stamped, at(ORPHAN_AFTER_SECS - 1)),
            CapacityOutcome::Expanding,
            "a second short of the bound is still an expansion"
        );
        assert_eq!(
            shortfall_outcome(false, stamped, at(ORPHAN_AFTER_SECS)),
            CapacityOutcome::Orphaned
        );

        // A condition on the claim is the cluster saying it is on it.
        assert_eq!(
            shortfall_outcome(true, stamped, at(ORPHAN_AFTER_SECS + 60)),
            CapacityOutcome::Expanding
        );

        // No stamp yet is the shortest a shortfall can be: the round that
        // reads this is the one that writes one.
        assert_eq!(
            shortfall_outcome(false, None, at(0)),
            CapacityOutcome::Expanding
        );
    }

    /// The bound has to measure the claim's shortfall, not this process's age.
    ///
    /// A reporter restarted in the last minute reads the claim's stamp and must
    /// conclude from it alone. Carried in the process instead, the same round
    /// would answer `expanding` -- which is what happened on 2026-10-31: the
    /// pod running this loop was replaced 43 minutes in, so a one-hour bound
    /// never elapsed and the verdict never appeared on an installation that was
    /// in exactly the state it reports.
    #[test]
    fn a_restarted_reporter_reads_the_age_of_the_shortfall_off_the_claim() {
        let started_long_ago = 1_800_000_000u64;
        let now = started_long_ago + ORPHAN_AFTER_SECS;
        // A process that has just started carries no round of its own to count
        // from, so the answer can only come off the claim.
        let mut local = None;
        let (since, stamp) = shortfall_start(false, Some(started_long_ago), &mut local, now);
        assert_eq!(
            since,
            Some(started_long_ago),
            "the round counted from the process's first sight instead of the claim's stamp"
        );
        assert_eq!(
            stamp,
            StampWork::Nothing,
            "a claim that already carries the stamp was asked to carry another"
        );
        assert_eq!(
            shortfall_outcome(false, since, now),
            CapacityOutcome::Orphaned,
            "the first round of a restarted reporter must answer from the claim's stamp"
        );
        // The fallback belongs to a claim with no stamp; carrying it forward
        // would age the next shortfall by the one before it.
        assert_eq!(
            local, None,
            "a first-seen round survived a claim that has one"
        );
    }

    /// A stamp the loop cannot write must not push the start forward every round.
    ///
    /// The fallback is the round this process first saw the shortfall, and this
    /// test walks four hours of rounds in which every write fails. Under a
    /// `now`-per-round fallback each round answers `expanding` and the bound has
    /// no round on which to elapse; under the first-seen fallback the bound
    /// elapses on the same hour it would have with the claim carrying the stamp.
    #[test]
    fn a_stamp_that_never_lands_still_lets_the_bound_elapse() {
        let first_round = 1_800_000_000u64;
        let mut local = None;
        let rounded = |round: u64| first_round + round * DEFAULT_INTERVAL_SECS;
        assert_eq!(
            shortfall_anchor(&mut local, first_round),
            first_round,
            "the first round that sees the shortfall is the one the bound counts from"
        );

        let mut elapsed_at = None;
        for round in 1..=24u64 {
            let now = rounded(round);
            let anchor = shortfall_anchor(&mut local, now);
            assert_eq!(
                anchor, first_round,
                "round {round} moved a start that no write ever landed"
            );
            let outcome = shortfall_outcome(false, Some(anchor), now);
            if outcome == CapacityOutcome::Orphaned && elapsed_at.is_none() {
                elapsed_at = Some(now - first_round);
            }
        }
        let elapsed_at = elapsed_at.expect("the bound never elapsed across four hours of rounds");
        assert!(
            elapsed_at >= ORPHAN_AFTER_SECS,
            "the verdict came at {elapsed_at}s, before the bound it gates"
        );
        assert!(
            elapsed_at < ORPHAN_AFTER_SECS + DEFAULT_INTERVAL_SECS,
            "the verdict came at {elapsed_at}s, later than the bound plus one round"
        );
    }

    #[test]
    fn the_stamp_is_read_off_the_claim_and_not_guessed() {
        let claim = |annotations: &str| {
            format!(
                r#"{{"metadata":{{"name":"pvc-a"{annotations}}},
                     "spec":{{"storageClassName":"local-path",
                               "resources":{{"requests":{{"storage":"21Gi"}}}}}},
                     "status":{{"capacity":{{"storage":"20Gi"}}}}}}"#
            )
        };
        let stamped = parse_claim(&claim(
            r#","annotations":{"cogneva.io/volume-shortfall-since":"1793000000"}"#,
        ))
        .expect("stamped claim");
        assert_eq!(stamped.shortfall_since, Some(1_793_000_000));

        let bare = parse_claim(&claim("")).expect("claim without the annotation");
        assert_eq!(bare.shortfall_since, None);

        // A hand-edited annotation is not a reason to lose the whole reading:
        // it reads as no stamp, which costs one more window.
        let garbled = parse_claim(&claim(
            r#","annotations":{"cogneva.io/volume-shortfall-since":"yesterday"}"#,
        ))
        .expect("claim with an unreadable stamp");
        assert_eq!(garbled.shortfall_since, None);
    }

    #[tokio::test]
    async fn the_outcome_rows_name_the_class_the_claim_binds_to() {
        let readings = VolumeCapacityReadings::new();
        readings.record("pvc-a", CapacityOutcome::Orphaned);
        readings.record("pvc-b", CapacityOutcome::AtTarget);
        readings.observe_class("pvc-a", Some("local-path"));
        readings.observe_class("pvc-b", None);
        let metrics = readings.collect_metrics("").await.expect("collect");
        let row = |claim: &str, outcome: &str| {
            metrics
                .iter()
                .find(|m| {
                    m.name == OUTCOME_METRIC
                        && m.labels.get(CLAIM_LABEL).map(String::as_str) == Some(claim)
                        && m.labels.get(OUTCOME_LABEL).map(String::as_str) == Some(outcome)
                })
                .unwrap_or_else(|| panic!("no {outcome} row for {claim}"))
        };
        assert_eq!(
            row("pvc-a", OUTCOME_ORPHANED)
                .labels
                .get(STORAGE_CLASS_LABEL)
                .map(String::as_str),
            Some("local-path"),
            "the row that says nobody is expanding this claim has to name the class to change"
        );
        assert!(
            !row("pvc-b", OUTCOME_AT_TARGET)
                .labels
                .contains_key(STORAGE_CLASS_LABEL),
            "a claim that names no class is not attributed to one"
        );
    }

    #[test]
    fn an_unparsable_request_is_an_error_rather_than_zero() {
        assert!(parse_claim(&claim_json("lots", "1Gi")).is_err());
        assert!(parse_claim(&claim_json("1Gi", "lots")).is_err());
        assert!(parse_claim("not json").is_err());
    }

    #[test]
    fn the_ceiling_is_the_tighter_of_the_two_admission_bounds() {
        let tighter = |bytes, bound| Some(Ceiling { bytes, bound });
        assert_eq!(
            admission_ceiling(Some(200), Some(480)),
            tighter(200, Bound::LimitRange)
        );
        assert_eq!(
            admission_ceiling(Some(480), Some(200)),
            tighter(200, Bound::Quota)
        );
        assert_eq!(
            admission_ceiling(Some(200), None),
            tighter(200, Bound::LimitRange)
        );
        assert_eq!(
            admission_ceiling(None, Some(480)),
            tighter(480, Bound::Quota)
        );
        assert_eq!(admission_ceiling(None, None), None);
    }

    #[test]
    fn a_bound_named_apart_from_its_size_reaches_the_reading() {
        // The reading carries the name of the object that has to move, because
        // "above what admission accepts" does not say which one it is. The
        // series is withheld once the claim stops being clamped: a zero here
        // would mean admission allows nothing, not that nothing is in the way.
        let readings = VolumeCapacityReadings::new();
        readings.record("cogneva-evolution-source-pvc", CapacityOutcome::Clamped);
        readings.observe_sizes(
            "cogneva-evolution-source-pvc",
            192 * GIB,
            149 * GIB,
            72 * GIB,
        );
        readings.observe_ceiling(
            "cogneva-evolution-source-pvc",
            admission_ceiling(Some(200 * GIB), Some(90 * GIB)),
        );
        let metrics = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(readings.collect_metrics(""));
        let metrics = metrics.unwrap();
        let ceiling = metrics
            .iter()
            .find(|m| m.name == CEILING_METRIC)
            .expect("a clamped claim names its bound");
        assert_eq!(
            ceiling.labels.get(BOUND_LABEL).map(String::as_str),
            Some(BOUND_QUOTA)
        );
        assert_eq!(ceiling.value, (90 * GIB) as f64);

        let granted = metrics
            .iter()
            .find(|m| {
                m.name == BYTES_METRIC
                    && m.labels.get(STATE_LABEL).map(String::as_str) == Some(STATE_GRANTED)
            })
            .expect("the size the storage side gave back is published");
        assert_eq!(granted.value, (72 * GIB) as f64);

        readings.observe_ceiling("cogneva-evolution-source-pvc", None);
        let metrics = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(readings.collect_metrics(""))
            .unwrap();
        assert!(metrics.iter().all(|m| m.name != CEILING_METRIC));
    }

    #[test]
    fn a_quota_without_used_storage_is_unreadable_not_completely_free() {
        let json = r#"{"items":[{"status":{"hard":{"requests.storage":"480Gi"}}}]}"#;
        let error =
            quota_free_storage(json, 72 * GIB).expect_err("missing used must not read as zero");
        assert!(error.contains("used requests.storage"), "{error}");
    }

    #[test]
    fn a_limit_range_carries_its_pvc_maximum_and_ignores_other_types() {
        let json = r#"{"items":[{"spec":{"limits":[
            {"type":"Container","max":{"cpu":"2","memory":"4Gi"}},
            {"type":"PersistentVolumeClaim","max":{"storage":"200Gi"}}]}}]}"#;
        assert_eq!(limit_range_max_storage(json).unwrap(), Some(200 * GIB));
        let none = r#"{"items":[{"spec":{"limits":[{"type":"Container","max":{"cpu":"2"}}]}}]}"#;
        assert_eq!(limit_range_max_storage(none).unwrap(), None);
    }

    #[test]
    fn quota_room_rejects_an_unrepresentable_sum() {
        let json = r#"{"items":[{"status":{
            "hard":{"requests.storage":"480Gi"},
            "used":{"requests.storage":"0"}}}]}"#;
        let error = quota_free_storage(json, u64::MAX).expect_err("overflow must be unreadable");
        assert!(error.contains("representable"));
    }

    #[test]
    fn quota_room_counts_this_claims_own_request_back_in() {
        // 480Gi hard, 149Gi used of which this claim is 72Gi: it may ask for
        // up to 480 - 149 + 72 = 403Gi.
        let json = r#"{"items":[{"status":{
            "hard":{"requests.storage":"480Gi"},
            "used":{"requests.storage":"149Gi"}}}]}"#;
        assert_eq!(quota_free_storage(json, 72 * GIB).unwrap(), Some(403 * GIB));
    }

    #[test]
    fn every_outcome_has_its_own_slot_and_a_name() {
        for (i, outcome) in [
            CapacityOutcome::AtTarget,
            CapacityOutcome::Grew,
            CapacityOutcome::Clamped,
            CapacityOutcome::Refused,
            CapacityOutcome::Expanding,
            CapacityOutcome::Orphaned,
            CapacityOutcome::Unmeasured,
            CapacityOutcome::NotExpandable,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(outcome.index(), i);
            assert_eq!(OUTCOMES[i], outcome.as_str());
        }
    }

    /// A claim that asked for more than it was given and never got it is the
    /// only evidence the cluster holds that its class does not carry expansions
    /// out. This is that specimen, taken from what `local-path` did to the
    /// evolution claim, measured 2026-10-31 on this host: 21Gi asked, 20Gi
    /// granted, no resize condition, stamped two hours ago.
    #[test]
    fn a_class_that_stranded_a_claim_is_the_one_a_raise_must_not_touch() {
        let now = 1_800_000_000u64;
        let stranded = serde_json::json!({
            "metadata": {
                "name": "cogneva-evolution-pvc",
                "annotations": {"cogneva.io/volume-shortfall-since": (now - 7200).to_string()},
            },
            "spec": {
                "storageClassName": "local-path",
                "resources": {"requests": {"storage": "21Gi"}},
            },
            "status": {"capacity": {"storage": "20Gi"}},
        })
        .to_string();
        let stranded = parse_claim(&stranded).unwrap();
        let blocked = classes_that_do_not_expand(std::slice::from_ref(&stranded), now);
        assert!(blocked.contains("local-path"), "{blocked:?}");
        assert!(!may_raise(Some("local-path"), &blocked));

        // Just raised this round: still inside the window where a resizer is
        // merely slow to announce itself, so it is not evidence about the class.
        let mut young = stranded.clone();
        young.shortfall_since = Some(now - 60);
        assert!(classes_that_do_not_expand(&[young], now).is_empty());

        // A resize condition on the claim says something in the cluster is
        // working on it, which is the opposite of a class that cannot.
        let mut answering = stranded.clone();
        answering.resizing = true;
        assert!(classes_that_do_not_expand(&[answering], now).is_empty());

        // A claim that never asked for more than it has says nothing either way.
        assert!(classes_that_do_not_expand(
            &[parse_claim(&claim_json_with(
                "20Gi",
                "20Gi",
                "local-path",
                serde_json::json!([]),
            ))
            .unwrap()],
            now
        )
        .is_empty());
    }

    /// The raise is what this guard exists to stop, so the decision itself has
    /// to be readable without a cluster: a blocked class refuses, an unblocked
    /// one and a claim that names no class both go ahead.
    #[test]
    fn a_raise_is_allowed_on_every_class_but_the_one_that_stranded_a_claim() {
        let blocked: std::collections::BTreeSet<String> =
            ["local-path".to_string()].into_iter().collect();
        assert!(!may_raise(Some("local-path"), &blocked));
        assert!(may_raise(Some("cogneva-local-retain"), &blocked));
        assert!(may_raise(None, &blocked));
    }

    /// The whole namespace in one read is what makes the guard independent of
    /// the order a round walks its targets in.
    #[test]
    fn a_namespace_list_reads_back_every_claim_it_holds() {
        let mut second: serde_json::Value =
            serde_json::from_str(&claim_json("21Gi", "20Gi")).unwrap();
        second["metadata"]["name"] = serde_json::json!("other-pvc");
        let list = serde_json::json!({
            "items": [
                serde_json::from_str::<serde_json::Value>(&claim_json("192Gi", "192Gi")).unwrap(),
                second,
            ]
        })
        .to_string();
        let claims = parse_claims(&list).unwrap();
        assert_eq!(claims.len(), 2);
        assert_eq!(claims[0].declared, 192 * GIB);
        assert_eq!(claims[1].capacity, 20 * GIB);
        assert!(parse_claims(r#"{"kind":"List"}"#).is_err());
        let duplicate = r#"{"items":[
            {"metadata":{"name":"x"},"spec":{"resources":{"requests":{"storage":"1Gi"}}}},
            {"metadata":{"name":"x"},"spec":{"resources":{"requests":{"storage":"2Gi"}}}}
        ]}"#;
        assert!(parse_claims(duplicate).is_err());
    }

    #[test]
    fn a_claim_seeds_the_whole_outcome_set_on_its_first_round() {
        let readings = VolumeCapacityReadings::new();
        readings.record("cogneva-evolution-source-pvc", CapacityOutcome::AtTarget);
        for outcome in OUTCOMES {
            let _ = outcome;
        }
        for o in [
            CapacityOutcome::AtTarget,
            CapacityOutcome::Grew,
            CapacityOutcome::Clamped,
            CapacityOutcome::Refused,
            CapacityOutcome::Expanding,
            CapacityOutcome::Orphaned,
            CapacityOutcome::Unmeasured,
            CapacityOutcome::NotExpandable,
        ] {
            let expected = if o == CapacityOutcome::AtTarget { 1 } else { 0 };
            assert_eq!(
                readings.outcome_count("cogneva-evolution-source-pvc", o),
                expected
            );
        }
    }

    /// 目标不变的一拍仍然是一拍：连续两拍记下同一个结果，计数必须往上走。
    ///
    /// 界没动时，`outcome_count` 是唯一能说这条回路还在走的东西；没有它，
    /// 一个安静卷与一条停摆的回路发布的是同一个形状。
    #[test]
    fn a_beat_whose_target_does_not_move_still_counts() {
        let readings = VolumeCapacityReadings::new();
        for expected in 1..=2 {
            readings.record("cogneva-evolution-source-pvc", CapacityOutcome::AtTarget);
            assert_eq!(
                readings.outcome_count("cogneva-evolution-source-pvc", CapacityOutcome::AtTarget),
                expected,
                "a steady clock is still a round"
            );
        }
    }

    fn target() -> ClaimTarget {
        ClaimTarget {
            claim: "cogneva-evolution-source-pvc".to_string(),
            occupancy: Occupancy::Walked {
                dir: PathBuf::from("/data"),
                exclude: Vec::new(),
            },
        }
    }

    /// A raised request is a bound that moved: `from` is what the cluster held,
    /// `to` is what it holds now, and the subject names the claim rather than a
    /// wall, because no wall refused anything.
    #[test]
    fn a_raised_request_is_a_bound_change_from_the_old_declaration_to_the_new() {
        let event = capacity_event(
            &target(),
            "pod-a",
            GIB * 80,
            GIB * 64,
            Some(GIB * 96),
            Some(GIB * 200),
            CapacityOutcome::Grew,
        )
        .expect("a raised request is an event");
        assert_eq!(event.kind, ResourceEventKind::BoundChange);
        assert_eq!(event.outcome, ResourceEventOutcome::Applied);
        assert_eq!(
            event.subject,
            "volume_capacity.cogneva-evolution-source-pvc"
        );
        assert_eq!(event.reading, READING);
        assert_eq!(event.reading_value, Some((GIB * 80) as f64));
        assert_eq!(event.from_value, Some((GIB * 64) as i64));
        assert_eq!(event.to_value, Some((GIB * 96) as i64));
        assert_eq!(event.actor, "pod-a");
        assert_eq!(event.detail["peak_bytes"], (GIB * 80) as i64);
    }

    /// A refusal has no "after": writing the size it wanted into `to_value`
    /// would let a reader add up a bound that was never asked for.
    #[test]
    fn a_clamped_round_names_the_wall_and_claims_no_move() {
        let event = capacity_event(
            &target(),
            "pod-a",
            GIB * 180,
            GIB * 64,
            Some(GIB * 216),
            Some(GIB * 200),
            CapacityOutcome::Clamped,
        )
        .expect("a clamp is an event");
        assert_eq!(event.kind, ResourceEventKind::AdmissionRefusal);
        assert_eq!(event.outcome, ResourceEventOutcome::Refused);
        assert!(
            event.subject.ends_with("@admission_ceiling"),
            "the subject must name the wall that answered: {}",
            event.subject
        );
        assert_eq!(event.to_value, None, "a refusal claimed a move");
        assert_eq!(event.detail["wanted_bytes"], (GIB * 216) as i64);
        assert_eq!(event.detail["ceiling_bytes"], (GIB * 200) as i64);
    }

    /// The quiet conclusions are the absence of an event, and each has to say so
    /// on its own: a test that only checked one would pass a builder that
    /// answered `None` for the wrong reason.
    #[test]
    fn a_round_that_changed_nothing_writes_no_row() {
        for outcome in [
            CapacityOutcome::AtTarget,
            CapacityOutcome::Expanding,
            CapacityOutcome::Unmeasured,
            CapacityOutcome::NotExpandable,
        ] {
            assert!(
                capacity_event(&target(), "pod-a", 1, 1, None, None, outcome).is_none(),
                "{outcome:?} was written to the account"
            );
        }
    }

    /// One fact, one row: a claim that stays above the ceiling for a week is a
    /// single event, and the round counters carry how long it has lasted.
    #[test]
    fn a_standing_clamp_is_written_once_and_a_new_one_after_it_clears() {
        let mut state = ClaimState::new();
        assert!(
            state.note(CapacityOutcome::Clamped),
            "the first clamp was not reported"
        );
        assert!(
            !state.note(CapacityOutcome::Clamped),
            "an unchanged clamp was reported again"
        );
        // It clears, then clamps again at a larger size: a second fact.
        assert!(!state.note(CapacityOutcome::AtTarget));
        assert!(
            state.note(CapacityOutcome::Clamped),
            "a clamp that cleared and came back was not reported"
        );
    }

    /// A patch the API refused is a fact, and a quiet round after it is not.
    #[test]
    fn a_refusal_is_written_on_entry_and_not_on_every_round_of_the_cooldown() {
        let mut state = ClaimState::new();
        assert!(state.note(CapacityOutcome::Refused));
        for _ in 0..10 {
            assert!(!state.note(CapacityOutcome::Refused));
        }
    }

    #[test]
    fn the_peak_window_forgets_an_older_spike() {
        let mut state = ClaimState::new();
        state.observe(10);
        for _ in 0..PEAK_ROUNDS {
            state.observe(1);
        }
        // The oldest sample has rolled out of the window, so the spike no
        // longer sizes a request.
        assert_eq!(*state.peak.iter().max().unwrap(), 1);
    }

    /// A cache's share is the declaration read from the other side of the
    /// headroom the declaration is kept at, so the two rules cannot ask for
    /// different things: whatever this returns, sizing a declaration that
    /// covers it leaves the declaration where `growth_target` wants it.
    #[test]
    fn a_cache_may_not_fill_the_claim_its_declaration_is_sized_for() {
        let declared = 192 * GIB;
        let share = cache_share_of(declared, 0);
        assert_eq!(share, declared * 100 / HEADROOM_PERCENT);
        assert!(share < declared);
        // The claim still has the room the declaration rule expects it to keep.
        assert_eq!(growth_target(share, declared), None);
        // Co-tenants come out before the share is taken: a claim shared with a
        // pod's other mounts leaves the cache only what is left of it.
        assert_eq!(
            cache_share_of(declared, 32 * GIB),
            160 * GIB * 100 / HEADROOM_PERCENT
        );
        assert!(cache_share_of(declared, 32 * GIB) < share);
        // A claim nothing has been granted yet leaves nothing to spend.
        assert_eq!(cache_share_of(0, 0), 0);
        assert_eq!(cache_share_of(10 * GIB, 20 * GIB), 0);
    }

    /// The cache's cap follows the claim the cache actually sits on: a walk of
    /// a neighbouring volume must not answer for room this cache cannot use,
    /// and a claim nobody has declared yet leaves the cache unbounded rather
    /// than bounded by a guess.
    #[tokio::test]
    async fn the_cache_is_capped_by_the_claim_it_sits_on_and_not_by_its_own_peak() {
        let root = std::env::temp_dir().join(format!(
            "cog-cache-ceiling-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let claim_dir = root.join("claim");
        let target_dir = claim_dir.join("target");
        let elsewhere = root.join("elsewhere");
        std::fs::create_dir_all(target_dir.join("debug")).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(target_dir.join("debug").join("one"), vec![0u8; 4096]).unwrap();
        std::fs::write(target_dir.join("debug").join("two"), vec![0u8; 4096]).unwrap();

        let cache = BuildCacheReadings::new(&target_dir).with_auto_cap(300);
        // The mounts nest the way this deployment's do: one claim holds the
        // sandbox and another holds the source tree inside it.
        let outer = ClaimTarget {
            claim: "cogneva-evolution-pvc".to_string(),
            occupancy: Occupancy::Walked {
                dir: root.clone(),
                exclude: Vec::new(),
            },
        };
        let target = ClaimTarget {
            claim: "cogneva-evolution-source-pvc".to_string(),
            occupancy: Occupancy::Walked {
                dir: claim_dir.clone(),
                exclude: Vec::new(),
            },
        };
        let elsewhere = ClaimTarget {
            claim: "cogneva-registry-pvc".to_string(),
            occupancy: Occupancy::Walked {
                dir: elsewhere.clone(),
                exclude: Vec::new(),
            },
        };
        let targets = vec![outer.clone(), target.clone(), elsewhere.clone()];

        // The innermost claim that contains the cache is the one it is billed
        // to; every ancestor is also a prefix and answers for room this cache
        // cannot use.
        assert_eq!(
            cache_claim(&cache, &targets).as_deref(),
            Some("cogneva-evolution-source-pvc")
        );

        let mut state = ClaimState::new();
        // A declaration smaller than the peak's headroom, so the claim is what
        // binds -- the shape a claim on an admission bound is in.
        state.declared = Some(4096);
        state.observe(8192);

        // No ceiling yet: the cap is the cache's own peak plus its headroom,
        // which measured 228 GiB against a 192 GiB declaration here.
        cache.measure_and_enforce(None).await;
        let by_peak = 8192 * HEADROOM_PERCENT / 100;
        assert_eq!(cache.cap_bytes(), Some(by_peak));

        // A ceiling offered for a claim the cache is not on changes nothing.
        offer_cache_ceiling(
            Some(&cache),
            Some(elsewhere.claim.as_str()),
            &target,
            &state,
        );
        cache.measure_and_enforce(None).await;
        assert_eq!(cache.cap_bytes(), Some(by_peak));

        // On its own claim the declaration's share binds instead.
        offer_cache_ceiling(Some(&cache), Some(target.claim.as_str()), &target, &state);
        cache.measure_and_enforce(None).await;
        let share = cache_share_of(4096, 0);
        assert!(share < by_peak);
        assert_eq!(cache.cap_bytes(), Some(share));

        // A declaration raised on a later pass raises the cap on that pass,
        // back up to what the peak alone allows.
        state.declared = Some(192 * GIB);
        offer_cache_ceiling(Some(&cache), Some(target.claim.as_str()), &target, &state);
        cache.measure_and_enforce(None).await;
        assert_eq!(cache.cap_bytes(), Some(by_peak));

        // Nothing measured on the claim yet: no ceiling is asserted at all,
        // rather than one computed from half a fact.
        let unmeasured = BuildCacheReadings::new(&target_dir).with_auto_cap(300);
        offer_cache_ceiling(
            Some(&unmeasured),
            Some(target.claim.as_str()),
            &target,
            &state,
        );
        assert_eq!(unmeasured.cap_bytes(), None);

        cog_core::ignore_lost!(std::fs::remove_dir_all(&root));
    }
}
