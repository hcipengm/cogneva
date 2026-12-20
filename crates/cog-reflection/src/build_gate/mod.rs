//! principle: feedback_a_caller_must_record_the_answer_to_its_write_not_its_intent
//! principle: feedback_a_takeover_is_not_a_renewal_so_the_interval_belongs_to_the_claim_it_replaced
//! A host-wide gate on how many builds run at once.
//!
//! The gate lives here, beside the builds it bounds, and not in `cog-core`:
//! what it does is take locks and sample the host, which is the business of the
//! crate that runs builds. The names it publishes under, the identity of the
//! slot directory and the registration point through which the rest of the
//! workspace reaches the installed gate are in `cog_core::contract::build_gate`
//! -- a crate that only reads these series must not have to depend on the
//! machinery that produces them.
//!
//! Builds and the cluster share one host, and a `cargo build --release` plus a
//! `cargo test --workspace` in parallel is enough to take that host to its
//! knees: the machine pages instead of refusing, so every workload on it
//! degrades at once, including the event loops that would have reported the
//! problem. The count of concurrent builds is the thing to bound, and it is a
//! **per-host** quantity, not a per-process one — the deployer, the change
//! verification, the baseline porter and the image builder all run on the same
//! machine, in different processes, and each of them spawning a build whenever
//! it has one to run is how the sum gets there.
//!
//! The gate is `flock` on a slot file per permitted build, so the bound lives in
//! the kernel rather than in a pid file this process has to keep honest:
//!
//! - A crashed or killed builder releases its slot when its file descriptors
//!   close. A pid file has to be aged out by a heuristic afterwards, and until
//!   that heuristic fires the host stays one build short of the bound it thinks
//!   it has.
//! - A second *process* is excluded as surely as a second task here. An
//!   in-process semaphore would leave the other builder processes unbounded,
//!   which is the case that matters — the sum is what takes the host down.
//!
//! How many builds that bound admits is **derived from what the machine the
//! builds run on is measured doing**, not configured: cpu, memory and the disk
//! each say how many more builds they can absorb right now, the container's own
//! memory limit says the same about the cgroup the builds run in, and the
//! tightest of them sets the ceiling. Configuration keeps an override for the
//! operator who knows the machine better than the derivation does; it is not how
//! the number is arrived at. The derivation is a reading of the dimension that
//! is binding, so a bound that is at one because the disk is saturated reads
//! differently from one that is at one because memory is, and the same host
//! gives a different answer when it is idle. Nothing here is a constant about
//! which machine this is.
//!
//! Two ways to ask, because the callers disagree about what a busy gate means:
//!
//! - [`BuildGate::try_acquire`] refuses immediately. A polling loop (the
//!   mainline deployer's cycle) is better off skipping this tick than waiting
//!   inside it, since it comes back on its own.
//! - [`BuildGate::acquire`] waits up to the configured budget and then refuses.
//!   A one-shot build has nowhere to come back to, so a refusal there is a real
//!   outcome, and it must not be reported as the change having failed.
//!
//! And two kinds of holder, which want different things from the gate. A build
//! wants one slot: it is one of the things the bound bounds. The two callers
//! that are not builds — restarting the registry a build is pushing to, and
//! removing cache files from under a build that would then fail for a reason
//! that has nothing to do with it — want *every* build out, and a slot cannot
//! promise that: a slot is a share of the bound, so a holder of one keeps the
//! others out only while the bound happens to be one, and a bound that moves
//! with the host would arm and disarm them without moving a single reading.
//! Exclusions therefore take a lock of their own, which every build holds for as
//! long as it runs: the exclusion is a property of the file rather than of how
//! many slots there are, and it says the same thing at any bound.
//!
//! That lock is also what makes an exclusion *reachable*. Asking for every slot
//! meant winning a race against the builders, and on a host where builds run
//! back to back with each other the sweep never won: it lost its turn to each
//! build that arrived while it was asking, which is every build, so the cache it
//! was there to trim grew without bound while its refusals all read as "the host
//! is busy building". A single lock can be asked for and *waited* on instead of
//! raced for, and the kernel hands it to the waiter as soon as the running build
//! releases it — ahead of builds that ask later. [`BuildGate::try_acquire_exclusive`]
//! and [`BuildGate::acquire_exclusive`] are those two asks, and what such a hold
//! counts as is its own reading rather than a build's.
//!
//! What the gate cannot do is tell whether the builders it excludes are on this
//! host or not — that depends on the slot directory being one directory for
//! every process on the machine. If two deployments point at different
//! directories, each gets its own bound and nothing in any log would say so, so
//! the directory's identity is published alongside the readings: two processes
//! that print the same `dev:ino` are gating each other, and two that do not are
//! not.
//!
//! Only the process that runs builds installs a gate. A process that runs none
//! would take a lock on its own copy of the directory — the same path in a
//! different container is a different directory — and publish a bound that
//! excludes nobody, which is the one reading an operator cannot afford to
//! misread. Such a process still publishes the series, at zero: a series that is
//! simply absent and a gate that bounds nothing read identically, and the whole
//! point of the readings is to tell those apart. Every series carries the role
//! it was published by, so a rule can ask about builders alone.
//!
//! What no reading here can show is a builder that never asked: the token only
//! bounds the build paths that call it, and a path nobody wired up produces no
//! series at all rather than a zero.
//!
//! How long the bound costs is measured over the builds that took a slot, and
//! over those alone: how long they queued, and how long they then held the host.
//! A wait that ended in a refusal is deliberately outside both — it is not a
//! build that ran, and its length is not a reading at all: a refusal has either
//! waited the whole budget or, for a caller that will come back later, not
//! waited at all, so its duration is fixed by which of the two it was, which
//! [`BUILD_GATE_REFUSED_TOTAL`] already says. Folding those waits into the mean
//! would drag it towards zero every time a polling caller asked and was turned
//! away, which is the one number a reader would then use to size the bound.
//! Counting them into the maximum instead would compare two different events
//! under one name.

pub mod arming;

pub use arming::effective_gate_for;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;

use cog_core::admission::{sample, Pressure};
use cog_core::build_cache_readings::CacheSlot;
use cog_core::config::BuildGateConfig;
use cog_core::contract::build_gate::*;
use cog_core::contract::observability::{DimensionSpec, Observable, RawMetric, TraceFragment};
use cog_core::contract::resource_ledger::{ResourceEvent, ResourceEventKind, ResourceEventOutcome};
use cog_core::{SFError, SFResult};

/// The host readings a bound is derived from, as this deployment declares them.
///
/// Every one of these used to be a `const` sampled off one host, which made a
/// claim about *that* host and shipped it to every other one: a gate on a
/// 96-core machine derived its ceiling by dividing by 4.1 cores per build, and a
/// deployment whose build is heavier than this workspace's was told there was
/// room for one more than there was. They are this deployment's numbers, so they
/// are declared where the deployment's other numbers are (`BuildGateConfig`) and
/// read here. The measurements behind each shipped default are on the field.
///
/// Converted once, at construction, into the units this module works in: the
/// config speaks MiB and seconds because that is what an operator writes, and
/// the derivation speaks bytes and `Duration` because that is what it compares.
#[derive(Debug, Clone, Copy)]
struct Tuning {
    build_demand_cores: f64,
    build_peak_rss_bytes: u64,
    mem_floor_bytes: u64,
    io_stall_budget_pct: f64,
    cpu_calm_pct: f64,
    io_calm_pct: f64,
    mem_calm_pct: f64,
    bound_window: Duration,
    cpu_sample_gap: Duration,
    reserve_fresh: Duration,
}

impl Tuning {
    /// The declaration as written, in this module's units.
    fn raw(cfg: &BuildGateConfig) -> Self {
        Self {
            build_demand_cores: cfg.build_demand_cores,
            build_peak_rss_bytes: cfg.build_peak_rss_mib << 20,
            mem_floor_bytes: cfg.mem_floor_mib << 20,
            io_stall_budget_pct: cfg.io_stall_budget_pct,
            cpu_calm_pct: cfg.cpu_calm_pct,
            io_calm_pct: cfg.io_calm_pct,
            mem_calm_pct: cfg.mem_calm_pct,
            bound_window: Duration::from_secs(cfg.bound_window_secs),
            cpu_sample_gap: Duration::from_millis(cfg.cpu_sample_gap_ms),
            reserve_fresh: Duration::from_secs(cfg.reserve_fresh_secs),
        }
    }

    /// What the deployment declares when nobody says otherwise.
    ///
    /// Read out of the config default rather than written again here: two
    /// declarations of the same reading is how they drift apart.
    fn shipped() -> Self {
        Self::raw(&BuildGateConfig::default())
    }

    /// The declaration with its zeroes read as the shipped value.
    ///
    /// Zero is not something an operator can mean in any of these: a build that
    /// costs no cores, a floor of no memory, a window of no seconds, a claim on
    /// the next build that is stale the instant it is written. Each of those
    /// would disable the very thing it is a dial for, and a dial whose zero
    /// silently turns the gate off is the failure mode a config file is supposed
    /// to make impossible. A missing value never gets here — the container is
    /// `serde(default)` — so this is only ever an explicit zero.
    fn from_config(cfg: &BuildGateConfig) -> Self {
        let t = Self::raw(cfg);
        let d = Self::shipped();
        Self {
            build_demand_cores: if t.build_demand_cores > 0.0 {
                t.build_demand_cores
            } else {
                d.build_demand_cores
            },
            build_peak_rss_bytes: if t.build_peak_rss_bytes > 0 {
                t.build_peak_rss_bytes
            } else {
                d.build_peak_rss_bytes
            },
            mem_floor_bytes: if t.mem_floor_bytes > 0 {
                t.mem_floor_bytes
            } else {
                d.mem_floor_bytes
            },
            io_stall_budget_pct: if t.io_stall_budget_pct > 0.0 {
                t.io_stall_budget_pct
            } else {
                d.io_stall_budget_pct
            },
            cpu_calm_pct: if t.cpu_calm_pct > 0.0 {
                t.cpu_calm_pct
            } else {
                d.cpu_calm_pct
            },
            io_calm_pct: if t.io_calm_pct > 0.0 {
                t.io_calm_pct
            } else {
                d.io_calm_pct
            },
            mem_calm_pct: if t.mem_calm_pct > 0.0 {
                t.mem_calm_pct
            } else {
                d.mem_calm_pct
            },
            bound_window: if !t.bound_window.is_zero() {
                t.bound_window
            } else {
                d.bound_window
            },
            cpu_sample_gap: if !t.cpu_sample_gap.is_zero() {
                t.cpu_sample_gap
            } else {
                d.cpu_sample_gap
            },
            reserve_fresh: if !t.reserve_fresh.is_zero() {
                t.reserve_fresh
            } else {
                d.reserve_fresh
            },
        }
    }

    /// The declaration as the host it landed on can honour it.
    ///
    /// Two of these inputs describe a machine rather than a build: how many
    /// cores one build takes out of the box, and how much memory has to be free
    /// before another may start. The shipped reading of both was taken on one
    /// host, and on any other host the same numbers stop being answers to this
    /// gate's question. A build cannot demand more cores than the box has -- with
    /// a divisor above the core count the cpu dimension reads below one, the
    /// dimension becomes the wall on every sample, and the gate spends its day
    /// admitting one build at a time for a reason that is not true there. A floor
    /// above what the box can have free after one build is a wall that never
    /// clears, so the memory dimension says "one" forever and hides whichever
    /// dimension really is tight.
    ///
    /// Both are fitted down, never up: the declaration is a measurement of what
    /// a build costs and this is only the limit of what the box can pay. A host
    /// bigger than the one that was measured keeps the declared figure -- the
    /// cost of a build does not rise just because there is more room around it,
    /// and raising these would be inventing a measurement nobody took.
    fn on_host(mut self, host: HostFacts) -> Self {
        let cores = host.cores.max(1) as f64;
        if self.build_demand_cores > cores {
            self.build_demand_cores = cores;
        }
        let after_one_build = host
            .mem_total_bytes
            .saturating_sub(self.build_peak_rss_bytes);
        if self.mem_floor_bytes > after_one_build {
            self.mem_floor_bytes = after_one_build;
        }
        self
    }
}

/// The two facts about the machine this process landed on that can make a
/// declared input impossible here: its cores, and the memory it has in total.
///
/// Read from the host rather than passed in from the chart, because a value the
/// chart carries is the chart author's machine again -- the same mistake one
/// level up. The container the gate runs in is handed a limit the kernel cannot
/// see, so `/proc/meminfo` is the box, and the box is what a floor is measured
/// against; a deployment that would rather bound the gate by the container's
/// limit declares `mem_floor_mib` itself and the smaller of the two wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HostFacts {
    cores: u64,
    mem_total_bytes: u64,
}

impl HostFacts {
    /// `None` when the box cannot be read, which leaves the declaration exactly
    /// as written rather than substituting a guess for a reading.
    fn read() -> Option<Self> {
        let cores = std::thread::available_parallelism().ok()?.get() as u64;
        let meminfo = std::fs::read_to_string("/proc/meminfo").ok()?;
        // The parse lives in `cog_core::host`, so the node this gate fits against
        // is read the same way the install that sized it read that node: two
        // spellings of the same field would let one of them read a machine the
        // other did not.
        let kib = cog_core::host::mem_total_kb(&meminfo)?;
        Some(Self {
            cores,
            mem_total_bytes: kib << 10,
        })
    }
}

/// The declaration fitted to `host`, or as written when the host cannot be read.
///
/// The reading is an argument rather than taken here so the gate can keep the
/// one reading its figures were fitted to: the labels published beside those
/// figures describe *that* fit, and a second reading taken at publication time
/// would answer about a fit that may never have happened (or one that did).
fn fit_to_host(t: Tuning, host: Option<HostFacts>) -> Tuning {
    match host {
        Some(host) => t.on_host(host),
        None => t,
    }
}

/// Where the derived bound is persisted, so every process on the host enforces
/// the same number and a process that just started does not spend its first
/// window building against a bound it has not derived yet.
const BOUND_FILE: &str = "buildgate.bound";
/// The file whose lock elects the one process that moves the bound.
///
/// One writer because the derivation is a reading of the host and the host is
/// one machine: two processes each writing their own sample would leave two
/// builders enforcing two different numbers.
const CONTROLLER_FILE: &str = "buildgate.controller";
/// The file every build holds shared and every exclusion holds alone.
///
/// Its own file rather than the slot files, so an exclusion is a promise the
/// caller can wait on rather than a race it has to win against whoever asks for
/// a slot next.
const CLAIM_FILE: &str = "builds.claim";
/// The file a work that keeps being turned away leaves to claim the next build.
///
/// A caller that comes back on its own — the deployer's cycle, the cache sweep's
/// walk — takes its turn by asking again, and on a host where builds run back to
/// back the answer is taken every time by whoever asks a moment earlier. The
/// work that is *waiting* is the one that never wins that race, and it is the one
/// with the most standing to run: it has been waiting longest. So a refusal is
/// not the end of the ask — the refused work says here that it is still waiting,
/// builds that find this fresh stand down rather than start, and the running
/// build finishing frees the field for the work that was waiting instead of for
/// the next arrival.
///
/// Freshness is the whole liveness rule, and it is a good one here: what this
/// file claims is that its author is still asking, and an author that stops
/// asking stops refreshing it, so the claim lapses on its own. The cost is
/// bounded by that window — a work that goes away mid-claim holds builds out for
/// no more than the window — and it is paid only while some build is turned away
/// by it, which is the state this exists to end.
const RESERVE_FILE: &str = "builds.reserve";
/// When each work was last served a build -- took a slot, or took the field --
/// by the name it asks and claims under.
///
/// This is the half of the takeover rule that says a claim has been honoured:
/// a work stands down for another work's claim while that work has not been
/// served since the stand-down began, and takes the turn once it has. A claim
/// is kept fresh by being rewritten, so freshness alone cannot tell a work
/// waiting its turn from one taking every turn (2026-10-20: the host's clippy
/// producer rewrote its claim every twenty seconds while it built, and the
/// deployer stood down on all fourteen rounds).
///
/// A file rather than this process's memory, because the gate is two
/// programs and both serve slots: the host's shell client
/// (`deploy/scripts/lib/build-slot.sh`) takes a slot by `flock`ing it and
/// writes its holder record, and this process never sees that happen. The
/// served fact used to live in an array here, keyed by [`asker_index`], and
/// both halves of that were wrong for the shell client: its names
/// (`gate: 名字契约（告警规则契约）`, `gate: clippy …`) are not in
/// [`BUILD_GATE_ASKERS`], so they all collapsed into the unnamed cell, and
/// nothing in this process ever moved that cell. The claim therefore looked
/// unanswered forever and the mainline advance stood down on every round for
/// three hours on 2026-11-10 -- thirteen deferrals, no advance, while the
/// shell gate held the slot. The record is by name, not by cell, because the
/// name is what a claim carries; see [`served_at`] and [`record_served`].
const SERVED_FILE: &str = "builds.served";

/// How many works [`SERVED_FILE`] keeps, as a bound.
///
/// A name leaves only after this many other works have been served since: the
/// question the record answers is always "was *this* name served after an
/// instant within the last [`TURN_STAND_DOWN_SECS`]", so entries older than
/// the whole stand-down window are dead weight. The number is well above the
/// distinct names that exist -- the ten asker cells plus the host's gate step
/// labels -- because the cost of a missing line is one more stand-down, and
/// the cost of a large file is a scan on every takeover question.
// cap: fixed — 远超实际不同名字数的上界：丢一行只多让一轮，文件大了是每次仲裁都扫一遍
// keep: 删掉这个界：远超实际不同名字数的上界：丢一行只多让一轮，文件大了是每次仲裁都扫一遍
// not-a-bound: 远超实际不同名字数的上界：丢一行只多让一轮，文件大了是每次仲裁都扫一遍
const SERVED_RECORD_CAP: usize = 64;

/// How many cargo jobs one build gets, from the same measurement the gate uses
/// to decide how many builds fit: the host's cores divided by what one build
/// demands of them.
///
/// Declared here rather than in the contract half beside the other gate names:
/// nothing outside this crate reads it yet, and a new metric name is not a
/// reason to make every crate rebuild.
pub const BUILD_GATE_CARGO_JOBS: &str = "cogneva_build_gate_cargo_jobs";

/// Windows in which [`BUILD_GATE_CARGO_JOBS`] was recomputed.
///
/// The width can stay the same for days on a host whose core count and build
/// demand do not move, so "the reading is live" needs a count rather than the
/// gauge: without it, a width frozen because the derivation stopped looks
/// exactly like a stable host.
pub const BUILD_GATE_CARGO_JOBS_EVALUATIONS_TOTAL: &str =
    "cogneva_build_gate_cargo_jobs_evaluations_total";

/// Claims on the next build that lapsed before anyone used them, as a counter
/// carrying the `asker` that made the claim.
///
/// A claim past [`BuildGateConfig::reserve_fresh_secs`] is dropped without a word: the work that asked
/// loses its turn, the field goes to whoever arrives next, and the refusal it
/// gets afterwards looks exactly like the refusal it got before the claim. That
/// is how the mainline's 14:55 claim on 2026-10-19 left no trace beyond a log
/// line -- the claim expired at 15:10:24 and a change verification took the
/// field one second later. This counter is that fact as a value, so "the
/// handover was asked for and never arrived" is countable instead of inferred.
///
/// Counted where the staleness is first *observed* -- by an arrival, by a walk,
/// or by the asker coming back -- because no code runs at the expiry instant. A
/// claim is identified by the pair it was written with (its author and its
/// timestamp), so one stale file is counted once however many times it is read,
/// while the same work lapsing again on a later claim is a second count.
///
/// Declared here rather than beside the other gate names in the contract half:
/// nothing outside this crate reads it yet, and the project rule is that a new
/// metric name is not a reason to make every crate rebuild.
pub const BUILD_GATE_RESERVATION_LAPSED_TOTAL: &str = "cogneva_build_gate_reservation_lapsed_total";

/// The seconds between the claim on the next build that a work held and the one
/// it wrote over it, per asker, on a fixed series set with zero included.
///
/// The lapse counter answers "was a claim ever read after it expired", which
/// needs somebody to look. A work that renews every ten minutes keeps its claim
/// alive and still crowds every other builder out, and at zero lapses that is
/// invisible. This reading is the renewal interval itself: a value approaching
/// [`BuildGateConfig::reserve_fresh_secs`] is a wake where the claim came close
/// to lapsing, and rows
/// climbing toward it say the renewal cadence, not the build, sets the margin.
/// A renewal that actually crosses the line is not seen here -- the claim reads
/// as stale, the reservation is dropped, and the lapse counter takes the count
/// instead -- so this gauge stays below the freshness window and the pair of
/// readings covers the two sides of the same line.
///
/// Zero is "this work has not rewritten a claim it already held" rather than
/// "it renewed instantly"; the pair with the lapse counter separates them.
pub const BUILD_GATE_RESERVATION_RENEW_GAP_SECONDS: &str =
    "cogneva_build_gate_reservation_renew_gap_seconds";

/// Exclusions that met another work's claim on the next build, per asker and
/// per ending, on a fixed series set with zero included.
///
/// The two endings used to live only in the log and in the account's events:
/// "was the claim honoured, and how often was it overruled" meant grepping a
/// file that rotates. One total would not answer it either -- a reservation
/// that nothing honoured and one that protected every turn both read as "the
/// walk met a claim" -- so the pair is published as one series with an
/// `outcome` label, and the stand-down rows beside the takeover rows are the
/// reading an operator can hold against the wait the claim was written to
/// shorten.
pub const BUILD_GATE_WALK_YIELD_TOTAL: &str = "cogneva_build_gate_walk_yield_total";

/// How an exclusion's meeting with another work's claim on the next build
/// ended: it stood down, or it took the field after its turns.
///
/// A closed set indexed into the counter, for the same reason the refusal
/// walls are one: a new ending is an entry here and a row in the reading, not
/// a second metric name a reader has to know to add up.
#[derive(Clone, Copy, PartialEq, Eq)]
enum WalkOutcome {
    Yielded,
    TookOver,
}

impl WalkOutcome {
    const ALL: [WalkOutcome; 2] = [WalkOutcome::Yielded, WalkOutcome::TookOver];

    fn as_str(self) -> &'static str {
        match self {
            WalkOutcome::Yielded => "yielded",
            WalkOutcome::TookOver => "took_over",
        }
    }

    fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|outcome| *outcome == self)
            .expect("every ending is in ALL")
    }
}

/// How often a waiter looks again. Builds run for minutes, so this only decides
/// how promptly a freed slot is picked up.
// cap: fixed — 构建以分钟计，它只决定一个空出来的槽多快被捡走
// keep: 删掉后等待槽位的循环会空转，槽位空出来也没人按时捡；由「构建以分钟计，只决定多快被捡走」兜住
const POLL_INTERVAL: Duration = Duration::from_millis(500);

/// The registry key this gate's wait budget is declared under, and the name its
/// reading is published under.
pub const WAIT_PACING: &str = "evolution.buildGate.waitSecs";

/// The shortest wait worth handing a caller: two polls. A budget under one poll
/// never re-asks, which is `try_acquire` under another name, and the gate would
/// report a refusal it never actually waited for. This is a floor on what a
/// measurement may derive, not a value anybody configures.
fn wait_floor() -> Duration {
    POLL_INTERVAL * 2
}

/// How many turns in a row an exclusion stands down for someone else's claim on
/// the next build before it takes the field anyway.
///
/// Two, because the two failure directions are not symmetric. A reservation that
/// nothing honours is a sentence in a log: the work that asked for the next
/// build is passed over every time a walk arrives, which is how the mainline
/// lost the field for forty minutes on 2026-10-19. A walk that never runs
/// starves the reading it exists to take, and it is the only thing that measures
/// whether builds interfere with the cluster. Two turns is enough for the waiter
/// to come round and take what it asked for, and short enough that a waiter that
/// cannot take it does not hold the field off builds it never runs.
// cap: fixed — 拿不走的人不能一直占着这一手，让该轮到的人来拿
// keep: 删掉后拿不走的一方一直占着这一手，轮到的人也拿不到；由「让该轮到的人来拿」兜住
const WALK_YIELD_LIMIT: u32 = 2;

/// How long a work's stand-down for another work's claim on the next build is
/// remembered, in seconds.
///
/// The turn is asked for by works that come round on their own schedule -- the
/// deployer looks once every ten minutes or so -- so the grievance cannot be
/// scoped to one call: it is the work that keeps losing, not the call. An hour
/// is longer than any of those rounds and shorter than a work that has stopped
/// asking has any claim to a turn it no longer wants.
// cap: fixed — 比那些回合都长，又短于一个已经不再提问的工作还有资格要的那一手
// keep: 删掉后一个已经不再提问的工作永远占着它那一手，活的那一方等不到回合；由「短于一个不再提问的工作还有资格要的那一手」兜住
const TURN_STAND_DOWN_SECS: u64 = 3600;

/// 等构建场空出来再做进程切换的上限：1 小时。
///
/// 构建最长可跑一小时，所以等不到就让这一版留在暂存处——在别人的构建上切一刀
/// 的代价是一个半完成的部署；而无限期等待会让调用它的管理端永远挂着。
// cap: fixed — 构建最长一小时；等不到就让这一版留在暂存处，在别人的构建上切一刀是一个半完成的部署
// keep: 删掉后在别人的构建上进行切换，切出一次半完成的部署；由「等不到就留在暂存处」兜住
pub(crate) const SWITCH_FIELD_WAIT: Duration = Duration::from_secs(3600);

static GLOBAL: OnceLock<Arc<BuildGate>> = OnceLock::new();

/// Installs the process-wide gate from configuration.
///
/// The first call wins and later ones are ignored: the bound is a property of
/// the host, and two components of one process disagreeing about it would each
/// enforce their own. A gate that cannot be installed is reported and left
/// uninstalled rather than silently binding to nothing — the readings say
/// whether it is in force.
pub fn install(cfg: &BuildGateConfig) -> Arc<BuildGate> {
    GLOBAL
        .get_or_init(|| {
            let gate = Arc::new(BuildGate::new(cfg));
            // The same object, reachable from `cog-core`: the cache pass reads
            // it as its slot and the resource account drains the events it
            // queued, and neither of them can name this crate.
            install_global(Arc::new(RegisteredGate(Arc::clone(&gate))));
            if gate.in_force() {
                tracing::info!(
                    configured = cfg.max_concurrent,
                    derived = gate.fixed.is_none(),
                    wait_secs = gate.wait.as_secs(),
                    dir = %gate.dir.display(),
                    identity = %gate.identity(),
                    "host build gate installed"
                );
            } else {
                tracing::warn!(
                    enabled = cfg.enabled,
                    dir = %cfg.lock_dir,
                    "host build gate is not in force; concurrent builds are unbounded"
                );
            }
            gate
        })
        .clone()
}

/// The process-wide gate, when one has been installed.
pub fn global() -> Option<Arc<BuildGate>> {
    GLOBAL.get().cloned()
}

/// How many cargo jobs one build should fan out over, from the latest window's
/// measurement of the host.
///
/// `None` means this process has no gate in force or no window has measured a
/// host yet: the caller keeps its declared seed, exactly as the gate itself
/// falls back to the declaration when the host cannot be read. The width is
/// read at the moment a build is spawned, so a build started after the window
/// that changed the host uses the new share without a restart.
pub fn cargo_jobs() -> Option<u64> {
    let width = global()?.job_width.load(Ordering::Relaxed);
    (width > 0).then_some(width)
}

/// Per-job memory budget for a site source-build, derived from the same
/// calibrated build cost the gate uses: one full release build's peak RSS
/// divided by the cores one build fans out over.  A site Job passes this to
/// its shell so it can size cargo parallelism from its own cgroup limit and
/// the node's current available memory instead of guessing a constant.
fn job_peak_mib_for(peak_rss_mib: u64, demand_cores: f64) -> u64 {
    if peak_rss_mib == 0 || !demand_cores.is_finite() || demand_cores <= 0.0 {
        return 0;
    }
    ((peak_rss_mib as f64 / demand_cores).ceil() as u64).max(1)
}

pub(crate) fn job_peak_mib() -> u64 {
    let value = global()
        .map(|gate| {
            let (tuning, _) = gate.tuning_in_force();
            job_peak_mib_for(
                (tuning.build_peak_rss_bytes >> 20) as u64,
                tuning.build_demand_cores,
            )
        })
        .unwrap_or(0);
    if value > 0 {
        return value;
    }
    let shipped = Tuning::shipped();
    job_peak_mib_for(
        (shipped.build_peak_rss_bytes >> 20) as u64,
        shipped.build_demand_cores,
    )
}

/// Records the peak resident memory of a build this process ran.
///
/// A free function rather than a method reached through the deployer, because
/// the deployer does not hold the gate: the process-wide one is the object that
/// derives the bound, and handing the deployer a second gate would be a second
/// place for the divisor to live. Nothing is recorded when no gate is installed,
/// which is the same state in which nothing is bounded.
pub fn observe_build_memory(bytes: u64) {
    if let Some(gate) = global() {
        gate.observe_build_peak_rss(bytes);
    }
}

/// The host-wide build gate, handed to the cache pass as its exclusion.
///
/// The wrapper rather than a bare `Arc<BuildGate>` because `CacheSlot` is
/// `cog-core`'s trait and neither it nor `Arc` is this crate's to implement
/// against: the hold, the lock it takes and the refusal it reports are the
/// gate's own, and this only names them.
pub struct Exclusion(pub Arc<BuildGate>);

/// The host-wide build gate *is* the slot for the process that runs a
/// deployment's own builds: it is what bounds how many of them run at once,
/// and a pass excludes itself from all of them rather than from one, because
/// the files it deletes are ones any build could be reading.
#[async_trait]
impl CacheSlot for Exclusion {
    fn in_force(&self) -> bool {
        self.0.in_force()
    }

    async fn take(&self) -> Option<Box<dyn Send + Sync>> {
        match self
            .0
            .try_acquire_exclusive(BUILD_CACHE_RECLAIM_ASKER)
            .await
        {
            Ok(permit) => Some(Box::new(permit)),
            Err(_) => None,
        }
    }
}

struct RegisteredGate(Arc<BuildGate>);

#[async_trait]
impl ProcessGate for RegisteredGate {
    fn in_force(&self) -> bool {
        self.0.in_force()
    }

    /// The host-wide build gate *is* the slot for the process that runs a
    /// deployment's own builds: it is what bounds how many of them run at once,
    /// and a pass excludes itself from all of them rather than from one,
    /// because the files it deletes are ones any build could be reading.
    async fn take_for_reclaim(&self) -> Option<Box<dyn Send + Sync>> {
        match self
            .0
            .try_acquire_exclusive(BUILD_CACHE_RECLAIM_ASKER)
            .await
        {
            Ok(permit) => Some(Box::new(permit)),
            Err(_) => None,
        }
    }

    fn drain_events(&self) -> Vec<ResourceEvent> {
        BuildGate::drain_events(&self.0)
    }

    fn record_event(&self, event: ResourceEvent) {
        BuildGate::record_event(&self.0, event)
    }

    fn events_dropped(&self) -> u64 {
        BuildGate::events_dropped(&self.0)
    }
}

/// What a process should publish about the build bound, given whether it runs
/// builds at all.
///
/// Two processes on one host sharing a slot directory bound each other; a
/// process that runs no builds has nothing to bound and must not take a lock
/// that looks like one, so it publishes zeros instead. Both publish the same
/// series names, so a reader can compare a bound that is not in force against a
/// bound that was never asked for.
pub fn install_for(cfg: &BuildGateConfig, runs_builds: bool) -> Arc<dyn Observable> {
    if runs_builds {
        install(cfg)
    } else {
        tracing::info!(
            dir = %cfg.lock_dir,
            "this process runs no builds; publishing the build gate readings as not in force"
        );
        Arc::new(InactiveBuildGate {
            dir: cfg.lock_dir.clone(),
        })
    }
}

/// The build gate readings of a process that runs no builds.
///
/// Not a gate: [`acquire`] in this process finds nothing installed and lets the
/// caller build ungated, and this type exists so that state is a reading rather
/// than an absence.
struct InactiveBuildGate {
    dir: String,
}

#[async_trait]
impl Observable for InactiveBuildGate {
    async fn collect_metrics(&self, _dimension: &str) -> SFResult<Vec<RawMetric>> {
        // No slots held either: a process that runs no builds takes no lock, so
        // the count of locks is not its to report -- and it counts locks in a
        // directory it does not mount.
        Ok(readings(
            0,
            0,
            0,
            DIM_NONE,
            Counters::default(),
            Origin {
                dir: &dir_identity(Path::new(&self.dir)),
                role: BUILD_GATE_ROLE_CONTROL_PLANE,
            },
            0,
            0,
            0,
        ))
    }

    async fn collect_trace(&self, _task_id: &str) -> SFResult<Vec<TraceFragment>> {
        Ok(Vec::new())
    }

    fn available_dimensions(&self) -> Vec<DimensionSpec> {
        Vec::new()
    }
}

/// Everything a gate counts, gathered in one value so the series set has one
/// source. A gate that is not in force publishes [`Counters::default`] — the
/// zero of every counter is also the reading of a process that runs nothing.
#[derive(Default)]
struct Counters {
    in_flight: u64,
    excluded: u64,
    waiting: u64,
    acquired: u64,
    /// Milliseconds in which the disk was stalled and no build ran. See
    /// [`BUILD_GATE_IO_OUTSIDE_SECONDS`].
    io_outside_ms: u64,
    /// One count per ask and per wall, indexed by [`asker_index`] and
    /// [`RefusedBy::index`], so the refusal counter publishes a fixed series set
    /// rather than one that grows with the walls a process happens to have hit
    /// or the works it happens to have refused.
    refused: [[u64; RefusedBy::ALL.len()]; ASKER_CELLS],
    /// One count per asker cell: claims on the next build that lapsed unused.
    lapsed: [u64; ASKER_CELLS],
    /// The seconds between a work's previous claim on the next build and this
    /// one, per asker cell: zero until that work rewrites its own claim. The
    /// lapse counter only fires when somebody reads a claim after it expired, so
    /// a work that renews every ten minutes and a work that renews every fifteen
    /// read alike at zero -- this is the reading that separates them.
    renew_gap_seconds: [u64; ASKER_CELLS],
    /// One count per asker cell and per ending: exclusions that stood down for
    /// another work's claim on the next build, and the ones that took the field
    /// over it after their turns. Indexed by [`asker_index`] and
    /// [`WalkOutcome::index`], so the pair publishes a fixed series set.
    walk_yield: [[u64; WalkOutcome::ALL.len()]; ASKER_CELLS],
    wait_ms_total: u64,
    wait_ms_max: u64,
    held_ms_total: u64,
    held_ms_max: u64,
}

/// What the host is doing, as the dimensions the bound is derived from.
struct HostLoad {
    pressure: Pressure,
    /// Cores the host was busy with over the sample, counting neither a core that
    /// was idle nor one that was waiting on the disk: a core blocked on IO is a
    /// core a build can have, and folding it in would read a disk problem as a
    /// cpu one and hold the bound down for the wrong reason.
    ///
    /// This is the reading as taken, and it is what the host series publishes.
    /// The cpu dimension is sized from [`Self::sustained_busy_cores`] instead:
    /// see [`READING_HORIZON_WINDOWS`].
    busy_cores: f64,
    /// [`Self::busy_cores`] as the median of the last
    /// [`READING_HORIZON_WINDOWS`] samples of it, filled in by the caller
    /// that keeps the history between windows.
    ///
    /// `None` means this sample has no history behind it: the first window of a
    /// process, or a sample taken by a caller that is not deriving a bound. The
    /// dimension then reads the instant, which is what a gate that has watched
    /// nothing can honestly do.
    sustained_busy_cores: Option<f64>,
    /// The cgroup dimension's answer as the median of the last
    /// [`READING_HORIZON_WINDOWS`] windows, filled in by the caller that keeps
    /// the history between windows.
    ///
    /// The raw answer is in [`Self::cgroup_memory`]. `None` means this sample
    /// has no history behind it, and the dimension then reads the instant --
    /// the same rule as the cpu one above.
    sustained_cgroup_memory: Option<f64>,
    /// Cores this host has, counted from the same file the busy time came from.
    cores: usize,
    /// The ceiling of the cgroup the builds run in, when they run in one.
    ///
    /// None for a process whose cgroup has no limit of its own, which is the
    /// case on a host shell and the case the host's own dimensions already
    /// describe.
    budget: Option<BuildBudget>,
    /// Free bytes of the filesystem the gate's own directory is on, or None when
    /// it cannot be read.
    ///
    /// A reading rather than a dimension of the ceiling. The other four divide
    /// the host by what one build costs of it, and there is no measured cost of
    /// one build in bytes to divide by -- the build cache is shared across
    /// revisions and its own cap is already derived from its measured peak, so
    /// a per-build byte figure invented here would be the one number in this
    /// derivation that no measurement stands behind. What the disk needs is to
    /// be visible where the decision is made, so an operator reading a bound
    /// that stopped moving can see whether the volume is what stopped it.
    disk_free_bytes: Option<u64>,
    /// The deployment's declaration of what a build costs and what counts as
    /// quiet, carried with the sample so a reading and the number derived from
    /// it are described by one declaration.
    tuning: Tuning,
    /// Percentage points of `io some avg60` one build has been measured to
    /// charge the device, learned over the windows this gate has watched.
    ///
    /// The io reading is the one dimension whose per-build cost is not in the
    /// deployment's declaration: cores and peak resident bytes are properties of
    /// the workspace that were measured once and written down, while what a
    /// build costs the disk moves with what the build does and with what else is
    /// writing to the same device. So it is learned instead, which is also what
    /// makes the dimension comparable across a build: the raw reading answers
    /// "many" between builds and "one" during them, and a remembered cost is
    /// what removes the build from its own measurement.
    ///
    /// `None` means no window with a build in it has been seen yet, which is the
    /// state of a process that has just started. The dimension then reads the
    /// device directly, as it did before there was a cost to remember.
    per_build_io: Option<f64>,
    /// How many of this gate's own builds the io reading's window has had
    /// running, averaged over that window.
    ///
    /// The other three dimensions read an instant -- cores busy now, memory
    /// available now -- and pair it with the builds running now. The io reading
    /// is an average over a minute, so it is paired with an average over the
    /// same minute; see [`next_occupancy_avg`]. Zero before the gate has
    /// watched a window, which reads the device as carrying nothing of ours.
    occupancy_avg60: f64,
}

/// Free bytes of the filesystem `dir` is on.
///
/// `f_bavail` rather than `f_bfree`: the space an unprivileged write may still
/// use is what a build can spend, and the root reserve is exactly the part of
/// the volume a non-root build must not plan on. A filesystem that cannot be
/// read contributes no reading rather than a zero -- "this volume is full" and
/// "nothing could be asked about this volume" are different facts.
pub(crate) fn disk_bytes(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: `statvfs` writes into the `statvfs` it is given and retains
    // neither the pointer nor the struct, and `path` is a NUL-terminated string
    // that outlives the call. The struct is only read after the call returns
    // zero, which is the C contract for it having been filled in.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    let unit = if stat.f_frsize > 0 {
        stat.f_frsize as u64
    } else {
        stat.f_bsize as u64
    };
    if unit == 0 {
        return None;
    }
    Some(stat.f_bavail as u64 * unit)
}

/// The ceiling of the cgroup this process's builds run in.
///
/// Only the memory limit is read, and that is a decision rather than a
/// simplification. The two cgroup ceilings fail differently: a cpu quota is a
/// throttle, so a build that has to share it runs slower and still finishes,
/// which is the queue's business and shows up in the wait readings; a memory
/// limit is a wall, so a build over it is killed, which is a change that failed
/// for a reason that has nothing to do with the change. A bound set from the
/// host alone would not see that wall: measured on this deployment's evolution
/// cgroup — 4 cores and, when this was measured, 8 GiB — one build of the
/// workspace peaks at 4.7 GiB of summed `VmRSS` with 1.7 GiB of anonymous
/// memory already resident, which put a
/// second concurrent build past that limit while the host had tens of gigabytes
/// free. The peak is the wall this dimension is sized against, and it does not
/// move when the limit does: what the limit decides is how many builds fit under
/// it. The manifest's own number is therefore the whole of the fix here — this
/// dimension reports the wall, it cannot open it.
struct BuildBudget {
    /// Bytes the cgroup may use in total, and bytes charged to it now.
    mem_max: u64,
    mem_current: u64,
    /// How much of `mem_current` the kernel can take back on demand: the page
    /// cache the cgroup holds as a result of having read files, which is what a
    /// cgroup that has built before is mostly holding.
    mem_reclaimable: u64,
}

/// Bytes of a cgroup's charge the kernel can give back on demand, read out of
/// the cgroup's own `memory.stat`.
///
/// The whole `file` line, not the `inactive_file` part of it. Which pages sit on
/// the kernel's active list says what reclaim would cost — a page read recently
/// enough to be kept is one that has to be read again — and not whether the
/// memory is available: under pressure the kernel demotes the active list and
/// gives those pages back the same way. Reading the narrow line as the free part
/// is what pinned this dimension at one on this deployment: measured
/// 2026-10-13 on the evolution cgroup, a 16 GiB limit held 15.5 GiB charged, of
/// which 14.0 GiB was file pages — 3.5 inactive and 10.5 active — so the
/// arithmetic left 0.93 of a build. One build of the workspace peaks at 4481
/// MiB, the cgroup had never reached its limit once (`memory.events max 0`), and
/// the bound was one against a wall no reading showed.
///
/// Zero when the file does not name it, which counts the whole charge as
/// unreclaimable — the reading this dimension used before it knew the
/// difference, so nothing loses a bound it had.
fn reclaimable_file_bytes(stat: &str) -> u64 {
    stat.lines()
        .find_map(|line| line.strip_prefix("file "))
        .and_then(|bytes| bytes.trim().parse().ok())
        .unwrap_or(0)
}

/// The mount the cgroup filesystem is read from on this host.
///
/// A cgroup namespace makes the process's own cgroup be `/` inside this mount, so
/// joining the path out of `/proc/self/cgroup` onto it is right whether the
/// container has a namespace of its own or not.
const CGROUP_ROOT: &str = "/sys/fs/cgroup";

impl BuildBudget {
    /// Reads this process's cgroup, if it has one and it is bounded.
    ///
    /// The builds are this process's children and inherit its cgroup, which is
    /// what makes this the limit that kills them. That inheritance is the whole
    /// of the reason the two are the same, so a builder that moved its children
    /// into a cgroup of their own — a scope per build, a sidecar — would leave
    /// this reading a limit nothing runs under, and the label would go on saying
    /// `cgroup_memory` about a number that had stopped describing the builds.
    fn read() -> Option<Self> {
        // Either a full path (`/kubepods.slice/...`) or `/` when the container
        // has its own cgroup namespace.
        let text = std::fs::read_to_string("/proc/self/cgroup").ok()?;
        let path = text
            .lines()
            .find_map(|l| l.strip_prefix("0::"))
            .unwrap_or("/");
        Self::read_at(Path::new(CGROUP_ROOT), path.trim())
    }

    /// Reads one cgroup out of a given filesystem root.
    ///
    /// The root is an argument rather than the constant itself so a test can aim
    /// it at a fixture and move the limit between two reads. Nothing is
    /// remembered between calls: the limit is re-derived from the files every
    /// time, which is what lets a container whose memory limit is raised
    /// mid-life stop being bound by the number it started with.
    fn read_at(root: &Path, cgroup_path: &str) -> Option<Self> {
        let base = root.join(cgroup_path.trim_start_matches('/'));
        let mem_max = read_u64_file(&base.join(crate::rollout_resources::CGROUP_MEMORY_MAX_FILE))?;
        let mem_current = read_u64_file(&base.join("memory.current"))?;
        // A cgroup whose accounting cannot be read is charged in full, which is
        // the reading this dimension had before it could tell cache apart.
        let mem_reclaimable = std::fs::read_to_string(base.join("memory.stat"))
            .map(|stat| reclaimable_file_bytes(&stat))
            .unwrap_or(0);
        Some(Self {
            mem_max,
            mem_current,
            mem_reclaimable,
        })
    }

    /// How many more builds the cgroup's limit can hold.
    ///
    /// What is left of the limit less what the kernel cannot take back, rather
    /// than what is left of the limit less everything charged to it: on a cgroup
    /// that has built before, most of `memory.current` is the page cache of the
    /// files the build itself read back — read against a 16 GiB limit, 14 GiB of
    /// it charged and 12 GiB of that page cache, so the charge the kernel cannot
    /// hand back is 2 GiB and what is left is room for three builds. The same
    /// reading taken against everything charged leaves 0.45 of a build, which is
    /// room for none of one.
    ///
    /// A dimension pinned at one is not a reading: it would name itself the wall
    /// on every settled cgroup and hide the dimensions that do move, and
    /// reclaiming that cache is IO, which the io dimension is the one charged
    /// for — spending only one budget for it is what keeps that charge from
    /// being paid twice.
    fn ceiling(&self, build_peak_rss_bytes: u64) -> f64 {
        self.mem_max
            .saturating_sub(self.mem_current.saturating_sub(self.mem_reclaimable)) as f64
            / build_peak_rss_bytes as f64
    }
}

/// A `u64` out of a one-value cgroup file, without a value it does not hold:
/// `max` means the cgroup is unbounded, which is not a ceiling of zero.
fn read_u64_file(path: &Path) -> Option<u64> {
    let text = std::fs::read_to_string(path).ok()?;
    text.trim().parse().ok()
}

impl HostLoad {
    /// Reads the host, or reports that it could not be read.
    ///
    /// There is no default here. A dimension that cannot be read is
    /// indistinguishable from one that is idle, and a bound derived from a
    /// stand-in would be exactly the kind of number this derivation exists to
    /// stop shipping, so the caller keeps the bound it already has instead.
    async fn measure(dir: &Path, tuning: Tuning) -> Option<Self> {
        let pressure = sample(dir)?;
        let (cores, busy, total) = cpu_times()?;
        // Two reads, one gap: the counters are cumulative since boot, so the
        // question "is the cpu busy" is only answered by a difference.
        tokio::time::sleep(tuning.cpu_sample_gap).await;
        let (_, busy_after, total_after) = cpu_times()?;
        let ticks = total_after.saturating_sub(total);
        if ticks == 0 {
            return None;
        }
        let busy_cores = busy_after.saturating_sub(busy) as f64 / ticks as f64 * cores as f64;
        Some(Self {
            pressure,
            busy_cores,
            sustained_busy_cores: None,
            sustained_cgroup_memory: None,
            cores,
            budget: BuildBudget::read(),
            disk_free_bytes: disk_bytes(dir),
            tuning,
            // Learned by the caller from earlier windows; this window's own
            // sample is what teaches the next one.
            per_build_io: None,
            // Likewise: a fresh sample knows of no build of ours in the window
            // it averages, and the gate replaces this with its own average
            // before deriving anything.
            occupancy_avg60: 0.0,
        })
    }

    /// The most builds this machine could take right now, and the dimension that
    /// is setting it.
    ///
    /// Each dimension answers "how many builds fit in what is left of me", and
    /// the smallest answer is what the machine can absorb. They are floored at
    /// one rather than at zero: a machine with no room runs one build and queues
    /// the rest, because a bound of zero refuses every build forever, and a
    /// machine that never does the work it has is a worse failure than a busy
    /// one. None of them is allowed to count above the number of cores, which is
    /// where builds stop adding throughput and start taking it from each other.
    ///
    /// The machine is the host for a deployment that builds on the host, and the
    /// narrower of the host and the cgroup for one that builds inside a
    /// container: the host's readings are the right answer to "paging the host",
    /// and the cgroup's limit is the right answer to "killing the build", and a
    /// bound has to answer both.
    fn ceiling(&self) -> (usize, &'static str) {
        self.ceiling_held_since(0)
    }

    /// The ceiling to enforce, given the integer the last window enforced.
    ///
    /// `previous = 0` means no window has run yet and takes the measurement as
    /// it stands, which is what [`HostLoad::ceiling`] is. A real `previous`
    /// holds a fall that has not cleared the dead band.
    ///
    /// The band exists because this measurement is taken *while the builds it
    /// admitted are running*: `io some avg60` is 30-58% under a single build and
    /// under 1% when none is, so the io factor swings between one and five over
    /// the life of one build. The window that derives the bound is a minute and
    /// a build is tens of minutes, so a bound that followed every reading was a
    /// square wave -- measured on this host, the one between one and two
    /// crossed 2,682 times in nine days, every edge a ledger row and every edge
    /// a different number for the builders on the host to read inside the same
    /// minute. A bound that alternates every ninety seconds protects nothing:
    /// by the time a slot taken back matters, the reading that took it has
    /// already swung the other way.
    ///
    /// The band is one-sided on purpose. Rising is left exactly as it was, so a
    /// host that really has room still grows on the first window and a reading
    /// pinned at an integer can never hold the bound below what it measures.
    /// Only the fall waits, and only until the reading is clearly below the
    /// integer in force -- one build's worth of the factor is a wide margin,
    /// and the room a held slot keeps is bounded by one.
    fn ceiling_held_since(&self, previous: usize) -> (usize, &'static str) {
        let dimensions = self.dimensions();
        let mut tightest = dimensions[0];
        for factor in &dimensions[1..] {
            if factor.1 < tightest.1 {
                tightest = *factor;
            }
        }
        let measured = tightest.1.floor().max(1.0) as usize;
        let held = if previous == 0
            || measured >= previous
            || tightest.1 < previous as f64 - CEILING_DEAD_BAND
        {
            measured
        } else {
            previous
        };
        (held, tightest.0)
    }

    /// What each dimension answers on its own, in the order the ceiling breaks
    /// ties.
    ///
    /// One property holds every dimension together, and it is why the bound
    /// settles: the answer does not depend on how many of the gate's own builds
    /// are running. A capacity is a fact about the host, and a reading that
    /// falls because the gate admitted a build counts that build twice -- once
    /// in the reading, once in the occupancy the bound is enforced against.
    ///
    /// Published beside the ceiling rather than folded into it: the ceiling is
    /// one number and names one dimension, so a reader looking at it cannot tell
    /// a host with one tight wall from a host with four nearly-tight ones, and
    /// cannot see the wall that was second-closest and will bind next. The
    /// ledger row for a bound move says which reading moved it; these are the
    /// readings it is chosen from, taken in the same sample.
    fn dimensions(&self) -> [(&'static str, f64); 4] {
        let cores = self.cores.max(1) as f64;
        // Each dimension answers "how many builds in total", and the bound it is
        // compared against counts the builds already running, so the ones in
        // flight are added back to the room the reading finds. Without that, a
        // reading of what is *left* was read as the whole: every build the gate
        // admitted lowered the ceiling by one, the bound fell to it, and the
        // gate spent the day taking back the slot it had just handed out.
        // Measured on this host over ten days, the bound moved 231-409 times a
        // day in that loop, a median 148 seconds apart against a window of 60.
        let in_flight = self.pressure.builds_in_flight as f64;
        // Over the horizon rather than at the instant: the sample is a fifth of
        // a second of this host, and what the bound is a decision about is the
        // next tens of minutes.
        let busy_cores = self.sustained_busy_cores.unwrap_or(self.busy_cores);
        let cpu =
            (in_flight + (cores - busy_cores) / self.tuning.build_demand_cores).clamp(1.0, cores);
        let memory = (in_flight
            + self
                .pressure
                .mem_available_bytes
                .saturating_sub(self.tuning.mem_floor_bytes) as f64
                / self.tuning.build_peak_rss_bytes as f64)
            .clamp(1.0, cores);
        // The disk is the one dimension whose cost of a build is measured rather
        // than declared, so it is charged that way: the budget divided by what
        // one build has been seen to cost the device, plus whatever load the
        // builds in flight do not explain -- which is somebody else's writeback,
        // and it costs the room a build would.
        //
        // Charging the raw reading instead, as this did, made the dimension a
        // square wave of its own admissions: `io some avg60` is 30-58% under one
        // of our builds and under 1% with none running, so the same device
        // answered "one" while the build ran and "many" the moment it finished,
        // and the build that moved it was the gate's own. A cost learned across
        // windows is the reading that does not contain its own output.
        //
        // The share of that reading the gate's own builds account for is counted
        // over the same sixty seconds the reading covers, not at the instant the
        // window is closed. `io some avg60` is a kernel average, so a count taken
        // at one moment is not what went into it: a build that had just finished
        // still had its writes in the average while the count already read zero,
        // the whole of that minute was charged to somebody else's writeback, and
        // the gate took back the slot it had just handed out. Measured on
        // 2026-10-30 in thirty-second scrapes of one host: in flight 1 with io
        // 46.50 answered two, in flight 0 with io 46.77 answered one one window
        // later, and the only input that had moved was the count.
        let occupied = self.occupancy_avg60.max(0.0);
        let shown = self.pressure.io_avg60.max(0.0);
        let per_build = self.per_build_io.map(|cost| {
            let unexplained = (shown - cost * occupied).max(0.0);
            cost + unexplained
        });
        let io = (self.tuning.io_stall_budget_pct / per_build.unwrap_or(shown).max(0.01))
            .clamp(1.0, cores);
        // Sizable from an instant it is not: the cgroup's charge carries the page
        // cache of whatever was just built -- and, measured on a day with none of
        // our builds running, of whatever else was -- so the raw answer steps by
        // a whole build and back. See [`READING_HORIZON_WINDOWS`].
        let cgroup_memory = self
            .sustained_cgroup_memory
            .or_else(|| self.cgroup_memory())
            .unwrap_or(cores);
        [
            (DIM_CPU, cpu),
            (DIM_MEMORY, memory),
            (DIM_IO, io),
            (DIM_CGROUP_MEMORY, cgroup_memory),
        ]
    }

    /// The cgroup dimension's answer from this window alone, before it is
    /// handed to the horizon.
    ///
    /// Separate from [`Self::dimensions`] because the caller that keeps the
    /// history has to see the raw answer to record it: a median of numbers that
    /// had already been through the median would never follow the cgroup again.
    fn cgroup_memory(&self) -> Option<f64> {
        let cores = self.cores.max(1) as f64;
        let in_flight = self.pressure.builds_in_flight as f64;
        self.budget
            .as_ref()
            .map(|b| (in_flight + b.ceiling(self.tuning.build_peak_rss_bytes)).clamp(1.0, cores))
    }

    /// What this sample saw, in the form the readings are published from.
    ///
    /// Every field is a value taken by [`measure`](Self::measure), including the
    /// per-dimension answers, so the published readings and the ceiling are one
    /// sample rather than two readings of one moment that could disagree.
    fn reading(&self) -> HostReading {
        HostReading {
            busy_cores: self.busy_cores,
            cores: self.cores,
            cpu_avg60: self.pressure.cpu_avg60,
            io_avg60: self.pressure.io_avg60,
            mem_avg60: self.pressure.mem_avg60,
            mem_available_bytes: self.pressure.mem_available_bytes,
            disk_free_bytes: self.disk_free_bytes,
            dimensions: self.dimensions(),
        }
    }

    /// Whether the host has been quiet enough for the bound to be allowed to
    /// rise.
    ///
    /// Rising is the direction that has to be earned: the cost of a bound that is
    /// one too high is the whole host degrading at once, and the cost of one that
    /// is one too low is a build waiting, so the bound comes down to the ceiling
    /// the moment the host is busy and goes back up only once it has been quiet
    /// on every dimension that can be watched.
    ///
    /// The container's own memory limit is not among those dimensions, and does
    /// not need to be: it is a cap on the ceiling rather than a sign of how busy
    /// the machine is, and it is already folded into the ceiling this decides
    /// whether to rise to. A ceiling the container has brought down to one stays
    /// one whichever way this goes, so consulting it here would only be a second
    /// place for the same number to be read from.
    ///
    /// What this costs, measured on the host the constants were sampled from:
    /// `io_calm_pct` is 1.0 while a single build's cold compile has driven
    /// `io some avg10` to 30-58%, so while any build runs the host is not calm
    /// and the bound cannot rise: it rises in the gaps between builds. Those
    /// gaps are not rare -- over seven days all three conditions held 65.5% of
    /// the time (`io some avg60` under 1% alone accounted for 69.9%) -- so a
    /// ceiling above the bound is reached within the hour, not never. They are
    /// written here because whoever next asks why the bound does not move will
    /// re-derive them from these numbers, and the ceiling and the bound alone do
    /// not show it.
    fn is_calm(&self) -> bool {
        self.pressure.cpu_avg60 < self.tuning.cpu_calm_pct
            && self.pressure.io_avg60 < self.tuning.io_calm_pct
            && self.pressure.mem_avg60 < self.tuning.mem_calm_pct
            && self.pressure.mem_available_bytes
                > self
                    .tuning
                    .mem_floor_bytes
                    .saturating_add(self.tuning.build_peak_rss_bytes)
    }
}

/// The dimension a ceiling was last set by, as the `dimension` label.
const DIM_CPU: &str = "cpu";
const DIM_MEMORY: &str = "memory";
const DIM_IO: &str = "io";
/// The memory limit of the cgroup the builds run in. Its own dimension rather
/// than another `memory`: a bound of one because the host is short of memory and
/// one because the container's own limit is in sight are fixed by different
/// things — the first by whoever else is on the host, the second by the limit in
/// the deployment's own manifest — and the number alone cannot tell them apart.
const DIM_CGROUP_MEMORY: &str = "cgroup_memory";
/// Not a dimension of the host: a bound the operator set, which is the one bound
/// that is not derived from a measurement.
const DIM_OVERRIDE: &str = "override";
/// The label of a gate that has to measure the host before it can say what the
/// host can take. Different from a ceiling of zero, which is a measurement.
const DIM_UNMEASURED: &str = "unmeasured";
/// The label for a process that derives nothing because it bounds nothing.
const DIM_NONE: &str = "none";

/// The host, as the gate measured it for its last derivation.
///
/// One sample of every quantity the bound is derived from, kept so the readings
/// and the bound describe the same moment. A gate that published its inputs from
/// a second reading would let a reader see a cpu figure that never entered the
/// decision it is shown beside.
#[derive(Clone, Copy)]
struct HostReading {
    busy_cores: f64,
    cores: usize,
    cpu_avg60: f64,
    io_avg60: f64,
    mem_avg60: f64,
    mem_available_bytes: u64,
    disk_free_bytes: Option<u64>,
    dimensions: [(&'static str, f64); 4],
}

/// Cores busy over the sample, counting neither idle nor io-waiting ones.
const HOST_CPU_BUSY_CORES: &str = "cogneva_host_cpu_busy_cores";
/// Cores the host has, from the file the busy time came from.
const HOST_CPU_CORES: &str = "cogneva_host_cpu_cores";
/// `MemAvailable`: what the host can hand to a new build without paging.
const HOST_MEMORY_AVAILABLE_BYTES: &str = "cogneva_host_memory_available_bytes";
/// Pressure stall information, `some avg60`, split by the resource it names.
/// Both the percent and the seconds it stands for are derivable from it; the
/// percent is what the thresholds are written in.
const HOST_PRESSURE_AVG60: &str = "cogneva_host_pressure_avg60";
/// Free bytes of the volume the build gate's directory is on.
///
/// The free count and not a usage percentage: what a build needs is an amount of
/// room, and a share of the volume says nothing about it — half of a small
/// volume is less room than a tenth of a large one. The volume's size is the
/// node's own filesystem reading, which the deployment already publishes for
/// every mountpoint; a second copy here would be a second producer for it.
const HOST_DISK_FREE_BYTES: &str = "cogneva_host_disk_free_bytes";
/// How far one dimension's answer must fall below the integer in force before
/// the ceiling gives that build back.
///
/// A fraction of one build rather than a count of windows: what is being damped
/// is the reading's own noise across the integer it floors to, not a trend, and
/// the noise is measured in the same unit the answer is.
// cap: fixed — 死区宽度就是读数在它取整的那个整数上的自身噪声，不是趋势
// keep: 删掉这个界：死区宽度就是读数在它取整的那个整数上的自身噪声，不是趋势
// not-a-bound: 死区宽度就是读数在它取整的那个整数上的自身噪声，不是趋势
const CEILING_DEAD_BAND: f64 = 0.15;
/// How many windows a dimension read at an instant is taken over before it may
/// size a bound.
///
/// The bound is a decision about the next tens of minutes, because that is how
/// long a build takes. Two dimensions are read at an instant and both were sized
/// from the sample the window closed on.
///
/// The cpu one first: two `/proc/stat` reads 200 ms apart, which on this host is
/// the whole range of the machine rather than the machine --
/// `cogneva_host_cpu_busy_cores` spans 1.9 to 24.0 cores of a 24-core host
/// within twenty-four hours, and the published answer of this dimension moves
/// between 1 and 5 across the same day, because that is the range of a fifth of
/// a second on this machine. The bound followed it: on 2026-11-03, of the 209
/// falls in a day 171 came from this dimension, and the ledger wrote 456 bound
/// changes -- taking back the slot it had just handed out every few minutes.
///
/// Then the cgroup one, which the cpu median left as the only flapping input:
/// the same day, once the cpu dimension had settled, the bound still moved 19
/// times an hour and every one of those moves was this dimension's -- sampled at
/// thirty seconds it read 3, 3, 3, 4, 4, 4, 3, 3, over a host whose other
/// dimensions were answering 4 and up. What moves it is the page cache charged
/// to the cgroup: the charge steps by about a whole build's worth of headroom
/// and back on a six-minute period while the room the box actually has does not
/// change. A step of exactly one build is larger than [`CEILING_DEAD_BAND`], so
/// the dead band does not hold it either.
///
/// That this window was measured while this deployment had nothing in flight --
/// 2026-11-03 from 09:40 the ready queue admitted no task at all, the pool being
/// out of quota -- is the half that rules out the obvious answer. The step is
/// not ours to stop: it is another writer's charge on the same cgroup, so
/// reducing it to "a build of ours fills the cache and the kernel hands it back"
/// would name a cause that was not running, and any repair that keys on our own
/// builds would leave it moving.
///
/// A median over the horizon rather than over the last sample, because the
/// quantity being estimated is "how many builds this host carries", which is a
/// property of the next build's lifetime and not of the instant the window
/// closed. The horizon is longer than one build on purpose: a build's own start
/// and finish must not be able to move the bound, and one build is the shortest
/// span that guarantees it. It is a count of windows rather than a duration
/// because the window is the unit the derivation already runs in.
// cap: fixed — 窗口数由「一次构建的时长」定，不是由收紧告警的阈值反推
// keep: 删掉后读数回看没有尽头，一次古老的构建一直留在基线里；由「窗口数由一次构建的时长定」兜住
const READING_HORIZON_WINDOWS: usize = 30;
/// What each dimension answers on its own, beside the ceiling that takes the
/// smallest of them.
///
/// `pub` because it is a series this build serves, and the tree-wide name
/// census reads a producer's name only from a `pub const` or a `RawMetric::new`
/// call: a private one leaves the name in no table at all, so what reads it
/// goes unchecked.
pub const BUILD_GATE_DIMENSION_CEILING: &str = "cogneva_build_gate_dimension_ceiling";
/// The rule that watches whether the bound settles at all.
///
/// Kept as a name rather than only a string in the deployment: the rule is the
/// reading that says the derivation converged, so the test that pins it to the
/// series it counts has to name it, and a rule renamed in one place and not the
/// other is a reading nobody has.
pub const BUILD_GATE_BOUND_RULE: &str = "build_gate_bound_not_converging";

/// How far one window's sample moves the remembered cost of a build's io.
///
/// A build's own io is bursty -- compiling reads and writes in runs, linking
/// hardly touches the disk -- and the window is a minute while a build is tens
/// of minutes, so a per-window sample is a reading of which phase the build is
/// in as much as of what it costs. Taken as it comes, one quiet minute would
/// halve the remembered cost and let the bound double. Smoothed, it takes two
/// windows to cover half the distance to a new steady state and seven to cover
/// nine tenths, which is inside the life of one build: the cost follows a
/// workspace that got cheaper, without following a build that got quieter for a
/// minute.
// cap: fixed — 跟住变便宜的工作区，又不跟一个只是安静了一分钟的构建跑
// keep: 删掉后跟随没有平滑，一次只是安静了一分钟的构建就被读成变便宜；由「跟住变便宜的工作区、不跟一分钟的安静」兜住
// not-a-bound: 单位换算（定义性常量：改它只改单位，不改任何阈值行为）
const IO_PER_BUILD_SMOOTHING: f64 = 0.3;

/// The kernel's averaging window for the `avg60` pressure figures, in seconds.
///
/// Not a dial. It is the definition of the reading the io dimension explains:
/// the occupancy charged against that reading has to be averaged over the same
/// period, or the two describe different minutes. See [`next_occupancy_avg`].
// cap: fixed — 记在这条读数上的占用必须按同一段窗口平均，否则两边说的是不同的分钟
// keep: 删掉后两边按不同的窗口平均，同一个占用在两个读数里说的是不同的分钟；由「同一条读数的同一段窗口」兜住
const PSI_AVG60_WINDOW_SECONDS: f64 = 60.0;

/// The build occupancy an io reading's window ends on, given the average it
/// started from and the builds running at the end of it.
///
/// The reading being explained, `pressure/io`'s `avg60`, is an exponential
/// average with a sixty-second time constant. This applies the same decay over
/// the time that actually elapsed, so the share of the reading credited to the
/// gate's own builds fades exactly as fast as the reading it is subtracted
/// from. Sampled with a slower constant -- the sort a smoother estimate would
/// use -- it would leave windows where the reading had already faded and the
/// count had not, which is the same defect one window later.
fn next_occupancy_avg(previous: f64, in_flight: usize, elapsed: Duration) -> f64 {
    let decay = (-elapsed.as_secs_f64() / PSI_AVG60_WINDOW_SECONDS).exp();
    previous * decay + in_flight as f64 * (1.0 - decay)
}

/// The remembered io cost of one build after one window.
///
/// `sample` is what this window measured, and is `None` when no build of ours
/// was running: a window with no build in it says nothing about what a build
/// costs, so it leaves the estimate exactly where it was. That is the other half
/// of why the dimension stopped waving -- the quiet gaps between builds used to
/// be read as "the disk is free, take five", and now they are read as "no build
/// ran, so nothing was learned".
///
/// A first sample is taken as it stands rather than smoothed toward a default:
/// there is no previous estimate to move from, and a default (a fraction of the
/// budget, say) would be a number no measurement stands behind.
fn next_per_build_io(previous: Option<f64>, sample: Option<f64>) -> Option<f64> {
    match (previous, sample) {
        (None, sample) => sample,
        (previous, None) => previous,
        (Some(previous), Some(sample)) => {
            Some(previous + (sample - previous) * IO_PER_BUILD_SMOOTHING)
        }
    }
}

/// The bound to enforce next, from the bound in force and what the host is
/// showing.
///
/// Falling is immediate and rising is not: a bound above the ceiling comes down
/// to it at once, and a bound at or below it climbs by one per window -- or
/// straight to the ceiling on a calm host. Everything it moves on is the
/// ceiling's own reading, taken again each window, so there is no second opinion
/// about the host to disagree with the first.
///
/// The one-step climb is what keeps a busy host from being a host that can never
/// recover. Requiring calm to rise at all made the queue the reason the bound
/// could not grow: the gate is worth having exactly when something else is using
/// the machine, and on a host where another tenant keeps the disk busy, `calm`
/// never holds, so a bound that started at one stayed at one however much room
/// the ceiling reported. Rising one step per window is bounded by that same
/// ceiling -- the measurement that already charges the builds against the disk
/// and the memory they take -- so a host with no room still reads a ceiling of
/// one and does not grow.
fn next_bound(bound: usize, ceiling: usize, calm: bool) -> usize {
    if calm {
        ceiling
    } else {
        bound.saturating_add(1).min(ceiling)
    }
    .max(1)
}

/// The integer a window's ceiling is damped against.
///
/// `held` is what this process last enforced, and it is the right answer for every
/// window after the first. Zero means this process has enforced nothing yet, and
/// that is not the same as "the host had no bound": the file the host reads is
/// still there, written by whoever ran the previous window, and it is the number
/// the builds are running under right now. Taking the measurement undamped in that
/// state makes every restart -- a rollout, a crash, a pod moving -- a free fall,
/// because falling is the direction that needs no permission.
///
/// Absent is the other case, and it stays zero: on a host that has never published
/// a bound there is nothing to hold against, and the first measurement is the
/// first answer.
fn previous_ceiling(held: usize, persisted: Option<usize>) -> usize {
    match held {
        0 => persisted.map(|p| p.max(1)).unwrap_or(0),
        held => held,
    }
}

/// Cores this host has, and its cpu time so far as `(busy, total)`.
///
/// `busy` excludes idle and IO wait, since a host whose cores are idle while
/// processes queue on the disk has spare cpu whatever its load average says.
fn cpu_times() -> Option<(usize, u64, u64)> {
    let text = std::fs::read_to_string("/proc/stat").ok()?;
    let mut cores = 0usize;
    let mut busy = 0u64;
    let mut total = 0u64;
    for line in text.lines() {
        let Some(label) = line.split_whitespace().next() else {
            continue;
        };
        let times: Vec<u64> = line
            .split_whitespace()
            .skip(1)
            .filter_map(|f| f.parse().ok())
            .collect();
        if times.len() < 4 {
            continue;
        }
        if label == "cpu" {
            let idle = times[3];
            let iowait = times.get(4).copied().unwrap_or(0);
            // The first eight fields only. The line continues with `guest` and
            // `guest_nice`, which are time already counted inside `user` and
            // `nice`: adding them again would inflate the denominator and read a
            // busy host as a quieter one, on exactly the hosts where the number
            // matters most.
            total = times.iter().take(8).sum();
            busy = total.saturating_sub(idle).saturating_sub(iowait);
        } else if label.len() > 3 && label.starts_with("cpu") {
            cores += 1;
        }
    }
    if cores == 0 || total == 0 {
        return None;
    }
    Some((cores, busy, total))
}

/// Where a set of readings came from: the directory the gate bounds and the side
/// of the gate this process is on.
///
/// One value rather than two, because the two label every metric in the set and
/// neither means anything without the other: a `role` with no `dir` names a side
/// of no particular gate, and two gates on one host would merge into one series.
#[derive(Clone, Copy)]
struct Origin<'a> {
    dir: &'a str,
    role: &'a str,
}

/// The host side of the readings, from the sample the bound was last derived
/// from.
///
/// Empty when nothing has been measured yet, and empty for a process that does
/// not build: those processes publish the gate's own readings at zero with
/// `role="control-plane"`, and a host figure from a process that never derives a
/// bound would be a reading with no consumer that could disagree with the one
/// that has one.
fn host_metrics(reading: Option<HostReading>, origin: Origin<'_>) -> Vec<RawMetric> {
    let Some(reading) = reading else {
        return Vec::new();
    };
    let label = |m: RawMetric| {
        m.with_label(
            crate::evolution_queue_readings::DIR_LABEL,
            origin.dir.to_string(),
        )
        .with_label(crate::LABEL_ROLE, origin.role.to_string())
    };
    let mut out = vec![
        label(RawMetric::new(HOST_CPU_BUSY_CORES, reading.busy_cores)),
        label(RawMetric::new(HOST_CPU_CORES, reading.cores as f64)),
        label(RawMetric::new(
            HOST_MEMORY_AVAILABLE_BYTES,
            reading.mem_available_bytes as f64,
        )),
    ];
    // All three resources, always, even the ones that are not the tightest
    // dimension: which of them is quiet is what says a bound that is not moving
    // is not moving for a reason, and a resource that only appears when it is
    // tight makes "quiet" and "not measured" the same absent series.
    for (resource, value) in [
        ("cpu", reading.cpu_avg60),
        ("io", reading.io_avg60),
        ("memory", reading.mem_avg60),
    ] {
        out.push(
            label(RawMetric::new(HOST_PRESSURE_AVG60, value))
                .with_label(crate::LABEL_RESOURCE, resource.to_string()),
        );
    }
    if let Some(free) = reading.disk_free_bytes {
        out.push(label(RawMetric::new(HOST_DISK_FREE_BYTES, free as f64)));
    }
    // Every dimension, not only the one the ceiling took: the second-closest
    // wall is the one that binds next, and a reader who can only see the winner
    // cannot tell a host with one wall from a host with four.
    for (dimension, factor) in reading.dimensions {
        out.push(
            label(RawMetric::new(
                BUILD_GATE_DIMENSION_CEILING,
                factor.floor().max(1.0),
            ))
            .with_label(crate::LABEL_DIMENSION, dimension.to_string()),
        );
    }
    out
}

/// The numbers the ceiling is computed with: the `Tuning` field each one comes
/// from, the configuration key a reader sees it under, and its value in the
/// units the configuration writes.
///
/// The published name is the configuration key rather than the field name
/// because the reader's next step after seeing one of these is to compare it
/// with what the deployment declares, and a name matching neither side would
/// make that a lookup. The field name travels beside it so the census below can
/// hold this table to the struct: a field added, renamed or removed without a
/// row here fails that test instead of going quiet.
/// How many measured builds the divisor has to agree over before it is used.
///
/// One build can be unrepresentative in either direction — a link-only rebuild
/// touches a fraction of the workspace, a build a cold cache follows touches
/// all of it — and the number this replaces is the divisor of a bound that
/// decides how many builds run at once. Three is the smallest count at which
/// "they agree" can be true of a sequence rather than of a pair.
// cap: fixed — 三是「它们彼此一致」能对一串而不只是对一对成立的最小个数
// keep: 删掉后只有两份样本也要判「彼此一致」，一对当然一致，判据永远亮；由「三份才谈得上一串」兜住
const MEASURED_BUILD_COST_SAMPLES: usize = 3;

/// How close the measured builds must be to each other, as a fraction of their
/// median, before they count as agreeing.
// cap: fixed — 按中位数的比例算「算一致」的容差
// keep: 删掉后容差为零，正常的编译抖动被读成不一致，实测永远用不上；由「按中位数的比例算一致」兜住
const MEASURED_BUILD_COST_AGREEMENT: f64 = 0.10;

/// How far the measured divisor must be from the declared one before it is used
/// in its place, as a fraction of the declared one.
///
/// Without this the label would flip between `calibrated` and `derived` on
/// differences smaller than the measurement's own noise, and every flip would
/// be a bound move: the same square wave the ceiling's dead band exists to
/// stop, one level down.
// cap: fixed — 界别跟着方波跳，与天花板那条死区同一个理由，低一层
// keep: 删掉后界跟着实测的方波跳，每一次抖动都改写一次请求；由「与天花板那条死区同一个理由」兜住
const MEASURED_BUILD_COST_DEAD_BAND: f64 = 0.20;

/// The divisor the measurements have earned, if they have earned one.
///
/// `None` means "keep the declared number": not enough measurements yet, they
/// do not agree with each other, or they agree with the declaration closely
/// enough that replacing it would only relabel it.
fn settled_build_cost(samples: &std::collections::VecDeque<u64>, declared: u64) -> Option<u64> {
    if samples.len() < MEASURED_BUILD_COST_SAMPLES || declared == 0 {
        return None;
    }
    let mut sorted: Vec<u64> = samples.iter().copied().filter(|b| *b > 0).collect();
    if sorted.len() < MEASURED_BUILD_COST_SAMPLES {
        return None;
    }
    sorted.sort_unstable();
    let median = sorted[sorted.len() / 2];
    let agree =
        |v: u64| (v as f64 - median as f64).abs() / median as f64 <= MEASURED_BUILD_COST_AGREEMENT;
    if !sorted.iter().all(|v| agree(*v)) {
        return None;
    }
    let drift = (median as f64 - declared as f64).abs() / declared as f64;
    if drift <= MEASURED_BUILD_COST_DEAD_BAND {
        return None;
    }
    Some(median)
}

fn model_inputs(t: &Tuning) -> Vec<(&'static str, &'static str, f64)> {
    vec![
        (
            "build_demand_cores",
            "build_demand_cores",
            t.build_demand_cores,
        ),
        (
            "build_peak_rss_bytes",
            "build_peak_rss_mib",
            (t.build_peak_rss_bytes >> 20) as f64,
        ),
        (
            "mem_floor_bytes",
            "mem_floor_mib",
            (t.mem_floor_bytes >> 20) as f64,
        ),
        (
            "io_stall_budget_pct",
            "io_stall_budget_pct",
            t.io_stall_budget_pct,
        ),
        ("cpu_calm_pct", "cpu_calm_pct", t.cpu_calm_pct),
        ("io_calm_pct", "io_calm_pct", t.io_calm_pct),
        ("mem_calm_pct", "mem_calm_pct", t.mem_calm_pct),
    ]
}

/// The value is the calibration this build carries: measured once on a host and
/// written down. `calibrated` rather than `derived`, because `derived` already
/// means "computed from a measurement taken now" in this crate's label
/// vocabulary, and this one is exactly the case where no such measurement is
/// being taken.
const SOURCE_CALIBRATED: &str = "calibrated";

/// The value was not chosen by anybody and was not measured here: it is the
/// shipped reading lowered to what this box can actually pay for.
///
/// Its own word rather than `configured`, because the two ask a reader to do
/// opposite things. `configured` means somebody looked at this deployment and
/// picked a number, and a number of theirs is theirs to defend. This one means
/// nobody picked it: the box is smaller than the one the reading came from, and
/// the only thing that would change it back is a bigger box or a lighter build.
const SOURCE_FITTED: &str = "fitted";

/// Somebody looked at this deployment and picked the number.
const SOURCE_CONFIGURED: &str = "configured";

/// Nobody picked it: it is computed from a measurement taken on this host. The
/// measured build peak is the one input that moves on its own, so its own word
/// is the only thing that says which input the loop moved.
const SOURCE_DERIVED: &str = "derived";

/// This input describes a machine, and this process could not read the machine
/// it is running on.
///
/// The other four words all answer "where did this number come from" about a
/// host that was read. For the two inputs [`Tuning::on_host`] computes, that is
/// the wrong question on a box that could not be read: the declared figure is in
/// force not because it is the right one for this machine but because nobody
/// asked the machine. Read as `calibrated` it says the opposite -- that this box
/// was measured and this is what it gave -- and read as `configured` it says a
/// person settled it, when a person may have set it and the box never got its
/// say. [`fit_to_host`] falls back to the declaration in that case, which is the
/// right number to run with; the label's whole job is that the fallback is
/// visible, because "量不到" and "量到就是这个值" must not look alike.
const SOURCE_UNMEASURED: &str = "unmeasured";

/// Which model inputs [`Tuning::on_host`] computes from the host.
///
/// Found by fitting the shipped declaration to a host that can pay for nothing
/// and taking whatever moves, rather than naming the two fields here: a list of
/// names would be a second declaration of what `on_host` reads, and the two
/// would drift the first time it governs a third input.
fn host_shaped_inputs() -> Vec<&'static str> {
    let nothing = HostFacts {
        cores: 1,
        mem_total_bytes: 0,
    };
    let shipped = model_inputs(&Tuning::shipped());
    let starved = model_inputs(&Tuning::shipped().on_host(nothing));
    shipped
        .into_iter()
        .zip(starved)
        .filter(|((_, _, before), (_, _, after))| (before - after).abs() > f64::EPSILON)
        .map(|((field, _, _), _)| field)
        .collect()
}

/// The model inputs as series, one per input, labelled by which one it is and
/// by where the value came from.
///
/// A bound that sits still while the host moves under it reads, on the ceiling
/// and dimension series alone, exactly like a bound that is right: those say
/// which wall is tightest, never what the wall was computed with. Publishing the
/// inputs is what lets a reader see that the divisor has not been re-measured,
/// and the `source` label is the word for it — `calibrated` is a number nobody
/// has looked at since it was taken, `configured` is one somebody chose,
/// `fitted` is one this box lowered on its own.
fn tuning_readings(
    t: &Tuning,
    measured_peak: Option<u64>,
    origin: Origin<'_>,
    host: Option<HostFacts>,
) -> Vec<RawMetric> {
    let shipped = model_inputs(&Tuning::shipped());
    // What the same declaration reads as on this box, so a value that moved can
    // be told apart: lowered by the host, or picked by a person.
    let fitted = match host {
        Some(host) => model_inputs(&Tuning::shipped().on_host(host)),
        None => shipped.clone(),
    };
    let label = |m: RawMetric| {
        m.with_label(
            crate::evolution_queue_readings::DIR_LABEL,
            origin.dir.to_string(),
        )
        .with_label(crate::LABEL_ROLE, origin.role.to_string())
    };
    // A host that could not be read leaves the declaration in force through
    // `fit_to_host`, and for the inputs that are a reading of the machine that
    // is a fact about the reading, not a fact about the number.
    let unmeasured = if host.is_none() {
        host_shaped_inputs()
    } else {
        Vec::new()
    };
    model_inputs(t)
        .into_iter()
        .map(|(field, key, value)| {
            // A field with no shipped row cannot happen while the census holds
            // this table to `Tuning`, and reading it as the shipped value is the
            // fail-safe direction: it says "unchanged" about a number the table
            // could not compare.
            let source = if unmeasured.contains(&field) {
                SOURCE_UNMEASURED
            } else {
                match shipped.iter().find(|(f, _, _)| *f == field) {
                    // The measured divisor is neither of the other two: nobody
                    // chose it and it was not frozen at build time. It says
                    // which input the loop moved on its own, which is the one
                    // thing the other two words cannot say.
                    Some(_) if field == "build_peak_rss_bytes" && measured_peak.is_some() => {
                        SOURCE_DERIVED
                    }
                    Some((_, _, s)) if (*s - value).abs() > f64::EPSILON => {
                        match fitted.iter().find(|(f, _, _)| *f == field) {
                            Some((_, _, f)) if (*f - value).abs() <= f64::EPSILON => SOURCE_FITTED,
                            _ => SOURCE_CONFIGURED,
                        }
                    }
                    _ => SOURCE_CALIBRATED,
                }
            };
            label(
                RawMetric::new(BUILD_GATE_TUNING, value)
                    .with_label(crate::LABEL_INPUT, key.to_string())
                    .with_label(crate::LABEL_SOURCE, source.to_string()),
            )
        })
        .collect()
}

/// How far back one io sample speaks: the window the kernel itself averaged
/// over for `full avg60`.
///
/// The interval between two looks is not the same quantity. A scrape that
/// arrives ten minutes after the last one is still one observation of the last
/// minute, and charging those ten minutes to it would invent nine minutes of
/// stall nobody measured. Capping at the sample's own horizon makes the counter
/// a floor rather than a total, which is the safe direction for a rule that
/// fires on it being large.
// cap: fixed — 取的是下限而不是总量，这对「它大就触发」的规则是安全方向
// keep: 删掉后一个采样窗口没有边界，构建期间的尖峰与空闲被平均成同一个数；由「取的是下限、对触发规则是安全方向」兜住
const IO_SAMPLE_HORIZON: Duration = Duration::from_secs(60);

/// What share of `since` a look at the disk may charge to [`BUILD_GATE_IO_OUTSIDE_SECONDS`].
///
/// Both conditions or nothing, and the absence of the reading is not the
/// absence of the condition: a kernel with no `full` line answers `None`, so
/// the caller records nothing and the published zero stays "not measured".
fn io_outside_credit(
    builds_on_host: usize,
    since: Duration,
    io_calm_pct: f64,
    io_full_avg60: Option<f64>,
) -> Option<Duration> {
    if builds_on_host > 0 {
        return None;
    }
    let full = io_full_avg60?;
    if full < io_calm_pct {
        return None;
    }
    Some(since.min(IO_SAMPLE_HORIZON))
}

/// How many cargo jobs one build gets, from the host's cores and the share one
/// build is booked for.
///
/// The gate already measured both numbers for its own question: how many builds
/// the CPU can host at once is cores divided by one build's demand. Giving each
/// admitted build that same share is what makes the two readings agree -- cargo
/// fans a build out over exactly the cores the gate booked for it, so the gate's
/// admission arithmetic and the build's own parallelism are the same measurement
/// rather than two guesses. A width wider than the box is never useful, so the
/// result is capped at the core count.
///
/// `None` when either reading is missing or impossible (no cores, a demand of
/// zero): the caller then keeps its declared seed instead of inventing a width.
fn cargo_jobs_for(cores: f64, demand_cores: f64) -> Option<u64> {
    if !cores.is_finite() || cores < 1.0 || !demand_cores.is_finite() || demand_cores <= 0.0 {
        return None;
    }
    let width = (cores / demand_cores).floor().max(1.0);
    Some(width.min(cores.floor()) as u64)
}

/// The whole series set, in one place: a reader that has to tell "no bound here"
/// from "this deployment never reported" cannot do it if the two sources of the
/// set can drift.
// One parameter per reading, and each one is read off a different place (the
// slot census, the gate's own counters, the cargo derivation, the origin). A
// struct here would only move the same list one level down and make the gate's
// shape unreadable at the call site.
#[allow(clippy::too_many_arguments)]
fn readings(
    slots: usize,
    occupied: usize,
    ceiling: usize,
    dimension: &str,
    c: Counters,
    origin: Origin<'_>,
    wait_budget_ms: u64,
    cargo_jobs: u64,
    cargo_job_evaluations: u64,
) -> Vec<RawMetric> {
    let label = |m: RawMetric| {
        m.with_label(
            crate::evolution_queue_readings::DIR_LABEL,
            origin.dir.to_string(),
        )
        .with_label(crate::LABEL_ROLE, origin.role.to_string())
    };
    let mut out = vec![
        label(RawMetric::new(BUILD_GATE_SLOTS, slots as f64)),
        label(RawMetric::new(BUILD_GATE_CEILING, ceiling as f64))
            .with_label(crate::LABEL_DIMENSION, dimension.to_string()),
        label(RawMetric::new(BUILD_GATE_OCCUPIED, occupied as f64)),
        label(RawMetric::new(BUILD_GATE_IN_FLIGHT, c.in_flight as f64)),
        label(RawMetric::new(BUILD_GATE_EXCLUDED, c.excluded as f64)),
        label(RawMetric::new(BUILD_GATE_WAITING, c.waiting as f64)),
        label(RawMetric::new(BUILD_GATE_ACQUIRED_TOTAL, c.acquired as f64)),
        // Always a row, zero included. A series that appears only once it moves
        // makes "quiet" and "not measured" the same absence, and the rule that
        // reads this one fires on a value rather than on a presence. The zero is
        // not proof of quiet either -- a kernel with no `full` line in
        // /proc/pressure/io can never move this counter -- so what the row does
        // mean is bounded by who published it: the selector names the process
        // that holds slots, and only that process looks.
        label(RawMetric::new(
            BUILD_GATE_IO_OUTSIDE_SECONDS,
            c.io_outside_ms as f64 / 1000.0,
        )),
    ];
    // One row per wall and per ask, all of them always, so a reader summing the
    // counter over either label gets the same total the one-number version
    // published and the series set depends on neither the walls this process has
    // hit nor the works it has refused. The ask is the outer loop because the
    // wall is the older axis and its rows keep their order.
    for wall in RefusedBy::ALL {
        for (asker, by_wall) in c.refused.iter().enumerate() {
            out.push(
                label(RawMetric::new(
                    BUILD_GATE_REFUSED_TOTAL,
                    by_wall[wall.index()] as f64,
                ))
                .with_label(crate::LABEL_REASON, wall.as_str().to_string())
                .with_label(crate::LABEL_ASKER, asker_label(asker).to_string()),
            );
        }
    }
    // Every cell, at zero if its work never lost a claim: a row that appears
    // only once the counter moves would read as "this work never asked for the
    // next build" and "this work never lost its turn" the same way, and the
    // second is the one an operator has to notice.
    for (asker, lapsed) in c.lapsed.iter().enumerate() {
        out.push(
            label(RawMetric::new(
                BUILD_GATE_RESERVATION_LAPSED_TOTAL,
                *lapsed as f64,
            ))
            .with_label(crate::LABEL_ASKER, asker_label(asker).to_string()),
        );
    }
    // The same closed set again: a work that never rewrote a claim it held has
    // no interval to report, and publishing nothing for it would make "my
    // renewal runs at 890 seconds" and "this work never asked" the same absent
    // row. Zero is the "no renewal yet" value here, and the pair with the lapse
    // counter is what tells the two apart.
    for (asker, gap) in c.renew_gap_seconds.iter().enumerate() {
        out.push(
            label(RawMetric::new(
                BUILD_GATE_RESERVATION_RENEW_GAP_SECONDS,
                *gap as f64,
            ))
            .with_label(crate::LABEL_ASKER, asker_label(asker).to_string()),
        );
    }
    // The walk's two endings, on the same closed set: every cell and every
    // ending, at zero if it never happened. A row that appears only once the
    // counter moves would read "this walk never met a claim" and "this walk
    // never stood down" the same way, and the second is the one that says a
    // reservation was written and then ignored.
    for (asker, by_outcome) in c.walk_yield.iter().enumerate() {
        for outcome in WalkOutcome::ALL {
            out.push(
                label(RawMetric::new(
                    BUILD_GATE_WALK_YIELD_TOTAL,
                    by_outcome[outcome.index()] as f64,
                ))
                .with_label(crate::LABEL_ASKER, asker_label(asker).to_string())
                .with_label(crate::LABEL_OUTCOME, outcome.as_str().to_string()),
            );
        }
    }
    out.extend([
        label(RawMetric::new(
            BUILD_GATE_WAIT_MS_TOTAL,
            c.wait_ms_total as f64,
        )),
        label(RawMetric::new(BUILD_GATE_WAIT_MS_MAX, c.wait_ms_max as f64)),
        label(RawMetric::new(
            BUILD_GATE_HELD_MS_TOTAL,
            c.held_ms_total as f64,
        )),
        label(RawMetric::new(BUILD_GATE_HELD_MS_MAX, c.held_ms_max as f64)),
        label(RawMetric::new(
            BUILD_GATE_WAIT_BUDGET_MS,
            wait_budget_ms as f64,
        )),
        // Zero means no window has derived a width yet, not "cargo gets no
        // jobs": the consumers fall back to their declared seed until this
        // moves, and the counter beside it is what separates "stable" from
        // "stopped".
        label(RawMetric::new(BUILD_GATE_CARGO_JOBS, cargo_jobs as f64)),
        label(RawMetric::new(
            BUILD_GATE_CARGO_JOBS_EVALUATIONS_TOTAL,
            cargo_job_evaluations as f64,
        )),
    ]);
    out
}

/// Takes a slot for a build that has nowhere to come back to, waiting within the
/// configured budget.
///
/// `Ok(None)` means no gate is in force in this process (unconfigured, disabled,
/// or a platform without `flock`), and the caller should build ungated. `Err`
/// means a slot was refused, and the build must not run: reported as anything
/// else, a gate that refuses would show up as a build that failed.
pub async fn acquire(what: &str) -> SFResult<Option<BuildPermit>> {
    match global() {
        Some(gate) => gate.acquire(what).await.map(Some),
        None => Ok(None),
    }
}

/// Takes a slot, waiting for one up to `budget` rather than the configured one.
///
/// For a caller whose own cycle sets the horizon: the mainline polls every few
/// seconds and reports on the wait itself, so it can afford to stand in line for
/// a while but not for the whole configured budget -- a poll parked for half an
/// hour stops reporting the very thing it is waiting for. `Ok(None)` and `Err`
/// keep the meanings they have in [`acquire`].
pub async fn acquire_within(what: &str, budget: Duration) -> SFResult<Option<BuildPermit>> {
    match global() {
        Some(gate) => gate.acquire_within(what, budget).await.map(Some),
        None => Ok(None),
    }
}

/// Takes a slot for a build that will be retried later, refusing at once when
/// none is free.
pub async fn try_acquire(what: &str) -> SFResult<Option<BuildPermit>> {
    match global() {
        Some(gate) => gate.try_acquire(what).await.map(Some),
        None => Ok(None),
    }
}

/// Takes every slot for work that must not overlap a build, refusing at once
/// when any slot is taken.
///
/// For a caller that is not a build and whose exclusion is the point of the
/// work: while the permit is held no build can start, and the ones already
/// running have finished. `Ok(None)` means no gate is in force here, so there
/// is nothing to exclude builds from — the caller proceeds, as it does for
/// [`try_acquire`], since a deployment that bounds no builds has no bound to
/// take a turn on either.
pub async fn try_acquire_exclusive(what: &str) -> SFResult<Option<BuildPermit>> {
    match global() {
        Some(gate) => gate.try_acquire_exclusive(what).await.map(Some),
        None => Ok(None),
    }
}

/// Takes every slot for work that must not overlap a build, waiting for a
/// running build to finish.
///
/// The waiting form of [`try_acquire_exclusive`], for work whose turn cannot be
/// lost: a caller that is retried by something else can refuse and come back, a
/// process switch cannot -- its staged binary stays staged until some later
/// change asks for another switch.
pub async fn await_exclusive(what: &str, budget: Duration) -> SFResult<Option<BuildPermit>> {
    match global() {
        Some(gate) => gate.await_exclusive(what, budget).await.map(Some),
        None => Ok(None),
    }
}

/// Which wall turned a build away, as the values the refusal counter carries.
///
/// The counter used to be one number, and the walls behind it do not have the
/// same owner: a host whose slots are all busy is a capacity reading, a sweep or
/// a registry restart holding the field is maintenance standing the builds down
/// on purpose, and another work's reservation is the queue working as it should.
/// One number over all four says "a build was refused" and cannot say which —
/// the same shape the CI reader's no-verdict counter carries its reasons to
/// avoid. The set is closed at four so the series set stays fixed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefusedBy {
    /// The caller asked not to wait, and no slot was free.
    Busy,
    /// The wait budget ran out with every slot still taken.
    WaitedOut,
    /// A build-cache sweep or a registry restart was holding the field.
    Excluded,
    /// Another work had been turned away and claimed the next build.
    Reserved,
}

impl RefusedBy {
    /// Every wall, in the order the counter publishes them.
    const ALL: [RefusedBy; 4] = [Self::Busy, Self::WaitedOut, Self::Excluded, Self::Reserved];

    /// This wall's own words, said the same way every time it causes a refusal.
    ///
    /// `slots` and `wait` are the two walls that are a matter of counts; the
    /// other two are walls in name only and say their sentence regardless.
    fn reason(self, slots: usize, wait: Duration) -> String {
        match self {
            RefusedBy::Busy => format!("all {slots} build slots are taken"),
            RefusedBy::WaitedOut => format!(
                "all {slots} build slots were taken for the whole {}s wait budget",
                wait.as_secs()
            ),
            RefusedBy::Excluded => {
                "a build-cache sweep or a registry restart is holding the field".to_string()
            }
            RefusedBy::Reserved => "another work claimed the next build".to_string(),
        }
    }

    /// The value a reader sees, which is the whole of what an alert says about
    /// the cause: a bare token with no sentence around it.
    ///
    /// Named for what happened rather than for the variant, because the two
    /// walls that are not slot counts say nothing on their own.
    /// `maintenance_hold` rather than `excluded` because the
    /// `cogneva_build_gate_excluded` gauge is a different subject: it counts
    /// builds held out of the gate at this instant, where this label says why
    /// one build was turned away. A refused build found the field held, it was
    /// not itself held out of the gate, and one word for the two would say they
    /// are the same thing.
    fn as_str(self) -> &'static str {
        match self {
            RefusedBy::Busy => "busy",
            RefusedBy::WaitedOut => "waited_out",
            RefusedBy::Excluded => "maintenance_hold",
            RefusedBy::Reserved => "queue_ahead",
        }
    }

    fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|wall| *wall == self)
            .expect("every wall is in ALL")
    }
}

/// The words a cache sweep asks under.
///
/// Named here because two places have to agree on them: the exclusive slot the
/// sweep takes (it excludes itself from every build) and this gate's rule that a
/// sweep claims no turn on the next build. Two literals meant to be one name is
/// how the second rule silently stops applying to the sweep it was written for.
pub const BUILD_CACHE_RECLAIM_ASKER: &str = "build-cache-reclaim";

/// The works that ask this gate for a slot, and the value each is counted
/// under.
///
/// The `reason` label says which wall turned an ask away and cannot say who was
/// asking, and the walls do not fall on the works alike. On a host with one
/// slot, a single long `change verification` hold refuses `mainline advance`
/// every time it comes back: the rollout is held for as long as that hold lasts
/// and the counter cannot tell that from a build that merely arrived early.
/// Read the other way it is the same gap — refusals under `maintenance_hold`
/// say the sweeps and the builds are racing, but not which of the builds paid
/// for it, and a work starved every round is exactly the one a reader has to
/// find.
///
/// The set is closed, which is what makes the label admissible where the
/// caller's own words are not. `what` is free text — it is also the name a
/// holder writes into its slot file and the name in the refusal's warn line —
/// and a free text as a label value would grow the series set with every new
/// call site, which is the growth the closed set exists to bound. A `what` that
/// is not one of these words is counted under [`BUILD_GATE_ASKER_UNNAMED`]
/// rather than dropped: summed over `asker` the counter is then the number it
/// carried before this label existed, and a call site asking under words that
/// are not here shows up as an unnamed row with a number in it instead of
/// vanishing into the whole. The host's own clients are the exception, and
/// matched by the shape of their names rather than by these words: see
/// [`asker_index`].
///
/// Each pair is `(the words the call site asks with, the value the reading
/// carries)`. It is a table rather than a type because `what` is a `&str` at
/// every call site and most of them are tests asking as themselves — a test
/// that asks as `"a build in the first slot"` is counted under the unnamed
/// cell, which is what it is. The table is the whole of the vocabulary, so a
/// caller that starts asking under new words is a reader's problem and not a
/// silent one: the unnamed cell moves.
pub const BUILD_GATE_ASKERS: [(&str, &str); 10] = [
    ("evolution build", "evolution_build"),
    ("baseline evaluation", "baseline_evaluation"),
    ("change verification", "change_verification"),
    ("change lint verification", "change_lint_verification"),
    ("mainline advance", "mainline_advance"),
    ("registry gc reissue", "registry_gc_reissue"),
    ("registry maintenance", "registry_maintenance"),
    ("buildah store reclaim", "buildah_store_reclaim"),
    (BUILD_CACHE_RECLAIM_ASKER, "build_cache_reclaim"),
    // The host's own builder asks through the same files from outside this
    // process tree; its refusals are counted here like any other work's, and
    // without this row they were the one refusal in the reading that named no
    // work at all.
    (BUILD_GATE_HOST_ASKER, "host_build"),
];

/// The value an ask carries when it asks under words
/// [`BUILD_GATE_ASKERS`] does not list.
pub const BUILD_GATE_ASKER_UNNAMED: &str = "unnamed";

/// The words the host's own builder asks under.
pub const BUILD_GATE_HOST_ASKER: &str = "host build";

/// What the host's pre-push gate prefixes the step it is running with.
///
/// That client asks as `gate: <the step>`, one name per step it runs, so the
/// only fixed part of its name is the prefix. Matched by shape because there is
/// no list to match against: a closed vocabulary cannot hold a name that is
/// free text by construction.
const HOST_STEP_ASKER_PREFIX: &str = "gate: ";

/// How many asks the refusal counter publishes per wall: the named works and
/// the unnamed one.
// cap: fixed — one cell per named asker plus the unnamed one; the +1 is that cell, not a dial
// keep: 删掉后没有名字的那个问者没有自己的格，它的请求从读数上消失；由「每个点名的问者一格、再加无名的一格」兜住
const ASKER_CELLS: usize = BUILD_GATE_ASKERS.len() + 1;

/// The cell an ask is counted in, in the order [`BUILD_GATE_ASKERS`] lists the
/// works; anything else is the last cell.
///
/// The host's clients are matched by the shape of their names as well as by the
/// exact words, because their names carry the step (`gate: 名字契约（告警规则契约）`)
/// or the worktree (`host build (wt-emp2)`). Until they did, every host ask fell
/// into the unnamed cell -- so the reading could not name the work that held
/// the mainline advance off for three hours on 2026-11-10, which is the one
/// question a refusal counter exists to answer.
fn asker_index(what: &str) -> usize {
    if let Some(index) = BUILD_GATE_ASKERS
        .iter()
        .position(|(words, _)| *words == what)
    {
        return index;
    }
    let host_shaped =
        what.starts_with(HOST_STEP_ASKER_PREFIX) || what.starts_with(BUILD_GATE_HOST_ASKER);
    let host_cell = BUILD_GATE_ASKERS
        .iter()
        .position(|(words, _)| *words == BUILD_GATE_HOST_ASKER);
    match (host_shaped, host_cell) {
        (true, Some(cell)) => cell,
        _ => BUILD_GATE_ASKERS.len(),
    }
}

/// The value the ask in cell `index` is published under.
fn asker_label(index: usize) -> &'static str {
    match BUILD_GATE_ASKERS.get(index) {
        Some((_, label)) => label,
        None => BUILD_GATE_ASKER_UNNAMED,
    }
}

/// Says that this process's work is waiting for the next build.
///
/// The free-function half of [`BuildGate::reserve_build_field`], for a caller
/// that reaches the gate through [`global`] rather than by holding it.
pub fn reserve_build_field(what: &str) -> bool {
    match global() {
        Some(gate) => gate.reserve_build_field(what),
        None => false,
    }
}

/// How many events a gate holds before it starts dropping the oldest.
///
/// Sized for a consumer that ticks every few minutes: a refusal burst is a few
/// dozen asks, and a bound moves at most once per measurement window. The number
/// is not a policy about how many events matter -- anything this large means the
/// consumer is not running, which is what the dropped count is for.
// cap: fixed — 不是关于多少事件算重要的策略：大到这个数说明消费端没在跑，那正是 dropped 计数要报的
// keep: 删掉后消费端不跑时事件环无界地长，问题从 dropped 计数变成内存；由「大到这个数说明消费端没在跑」兜住
const EVENT_RING_CAPACITY: usize = 256;

/// The process that made a decision about the host, as the account records it.
///
/// In a pod `HOSTNAME` is the pod name, which is the identity a reader can find
/// in the cluster. Without one this falls back to the host's own name, and only
/// then to a word that says the identity is unknown rather than inventing one.
pub(crate) fn gate_actor() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty())
        .or_else(|| {
            std::fs::read_to_string("/etc/hostname")
                .ok()
                .map(|h| h.trim().to_string())
                .filter(|h| !h.is_empty())
        })
        .unwrap_or_else(|| "unknown".to_string())
}

/// The account's event for an exclusion that met another work's reservation.
///
/// The ask is the walk's ("may no build start while I measure"), so the kind is
/// the admission one and the outcome says what it got: stood down, or took the
/// field anyway after its turns. The two are one row each, because the reading
/// someone needs is "how often was a reservation honoured, and how often was it
/// overruled" -- a total would not tell those apart, and a log line is gone long
/// before anyone asks why the mainline waited forty minutes.
fn walk_yield_event(
    what: &str,
    reserved_by: &str,
    streak: u32,
    took_the_field: bool,
    dir: &Path,
) -> ResourceEvent {
    ResourceEvent {
        kind: ResourceEventKind::AdmissionRefusal,
        occurred_at: chrono::Utc::now(),
        subject: "build_gate.walk".to_string(),
        actor: gate_actor(),
        reading: BUILD_GATE_EXCLUDED.to_string(),
        reading_value: None,
        from_value: Some(i64::from(streak)),
        to_value: None,
        outcome: if took_the_field {
            ResourceEventOutcome::Applied
        } else {
            ResourceEventOutcome::Deferred
        },
        detail: serde_json::json!({
            "what": what,
            "reserved_by": reserved_by,
            "yield_streak": streak,
            "took_the_field": took_the_field,
            "dir": dir.display().to_string(),
        }),
        count: 1,
    }
}

/// What the window that moved the bound was looking at.
///
/// The ceiling alone does not say why it is what it is. The io dimension's answer
/// is the stall budget divided by what one build has been seen to cost the
/// device, plus whatever device load the builds in flight do not explain -- so
/// the same ceiling means one thing while a build of ours is running and another
/// while somebody else is writing. A row that carried only the ceiling and the
/// dimension could not tell those two apart, and telling them apart is the
/// question asked of the ledger when the bound is seen to move every few
/// minutes: whether the derivation is following the host or its own admissions.
///
/// Measured on 2026-10-30, thirty-second scrapes of one host: in flight 1 with io
/// 46.50 answered two, in flight 0 with io 46.77 answered one a window later, and
/// the only input that had moved was the count. Those two windows are one ceiling
/// with opposite meanings, and the numbers below are what separates them once the
/// log line is gone.
#[derive(Default, Clone, Copy)]
struct BoundInputs {
    cores: usize,
    busy_cores: f64,
    /// The median the cpu dimension was sized from, rather than the instant.
    sustained_busy_cores: Option<f64>,
    cpu_avg60: f64,
    io_avg60: f64,
    mem_avg60: f64,
    builds_in_flight: usize,
    /// What one build has been seen to cost the device, `None` before one has
    /// been watched.
    per_build_io: Option<f64>,
    /// Builds in flight averaged over the same minute the io reading covers.
    occupancy_avg60: f64,
}

impl BoundInputs {
    fn of(load: &HostLoad) -> Self {
        Self {
            cores: load.cores,
            busy_cores: load.busy_cores,
            sustained_busy_cores: load.sustained_busy_cores,
            cpu_avg60: load.pressure.cpu_avg60,
            io_avg60: load.pressure.io_avg60,
            mem_avg60: load.pressure.mem_avg60,
            builds_in_flight: load.pressure.builds_in_flight,
            per_build_io: load.per_build_io,
            occupancy_avg60: load.occupancy_avg60,
        }
    }
}

/// The account's event for a bound that moved, or `None` when it did not.
///
/// Stated apart from the measurement so the shape can be judged without a host:
/// the five things the account promises a reader -- who, when, on which reading,
/// from what to what, and how it ended -- are all here, and none of them can be
/// read off the log line this replaces after that line rotates away.
fn bound_move_event(
    current: usize,
    next: usize,
    ceiling: usize,
    dimension: &'static str,
    calm: bool,
    dir: &Path,
    inputs: &BoundInputs,
) -> Option<ResourceEvent> {
    if next == current {
        // A decision not to move is not an event: the account records what
        // happened, and a row per quiet window would bury the rows that matter
        // under the ones that say nothing did.
        return None;
    }
    Some(ResourceEvent {
        kind: ResourceEventKind::BoundChange,
        occurred_at: chrono::Utc::now(),
        subject: "build_gate.bound".to_string(),
        actor: gate_actor(),
        reading: BUILD_GATE_CEILING.to_string(),
        reading_value: Some(ceiling as f64),
        from_value: Some(current as i64),
        to_value: Some(next as i64),
        outcome: ResourceEventOutcome::Applied,
        detail: serde_json::json!({
            "dimension": dimension,
            "calm": calm,
            "dir": dir.display().to_string(),
            "cores": inputs.cores,
            "busy_cores": inputs.busy_cores,
            // Both numbers, because they answer different questions and only
            // one of them moved the bound: `busy_cores` is the instant the
            // window closed on, `sustained_busy_cores` is the median the cpu
            // dimension was sized from. A row that carried only the first would
            // leave a cpu-driven move unexplained by its own reading.
            "sustained_busy_cores": inputs.sustained_busy_cores,
            // The device reading beside the count of builds that could have
            // produced it. Without both, a ceiling read while our own build was
            // writing and one read while another tenant was writing are the
            // same row, and the difference is the whole question.
            "cpu_avg60": inputs.cpu_avg60,
            "io_avg60": inputs.io_avg60,
            "mem_avg60": inputs.mem_avg60,
            "builds_in_flight": inputs.builds_in_flight,
            "per_build_io": inputs.per_build_io,
            "occupancy_avg60": inputs.occupancy_avg60,
        }),
        count: 1,
    })
}

/// The host-wide build bound.
pub struct BuildGate {
    dir: PathBuf,
    /// The bound the operator set, or `None` to derive one.
    ///
    /// `Some` is a fixed bound and not a cap on the derivation: an operator who
    /// sets this is saying what this machine is, which is knowledge the
    /// derivation does not have, and a cap would leave them arguing with a
    /// measurement that cannot see the deployment's other users.
    fixed: Option<usize>,
    wait: Duration,
    /// The waits that actually happened, as the loop's one input. A wait
    /// shorter than one poll is not recorded: it says a slot was free, which is
    /// what "no wait" means, and a window full of those would drive the budget
    /// to its floor and turn every busy moment into an immediate refusal. What
    /// the budget is sized by is how long a caller had to wait when it did.
    wait_budget: Arc<cog_core::pacing::TailBudget>,
    pacing: Arc<cog_core::pacing::PacingReadings>,
    installed: bool,
    /// The bound this process derived last, as the number it is enforcing; 0
    /// before any measurement.
    derived: AtomicU64,
    /// The ceiling of that measurement: what the host could take if it stayed
    /// quiet, before the control law's say. 0 before any measurement.
    measured_ceiling: AtomicU64,
    /// The core count of the machine this process landed on, read once. The
    /// core count does not change while the process lives, so the pinned gate
    /// can derive the cargo width without taking a host sample of its own.
    host_cores: u64,
    /// The host reading the tuning was fitted to, kept beside it.
    ///
    /// `None` is the reading that failed, and it must travel with the figures:
    /// the published labels say whether each input was fitted to this box, and
    /// re-reading the box at publication time would describe a fit that did not
    /// happen rather than the one that produced the number in force.
    host_facts: Option<HostFacts>,
    /// The cargo job width the latest window derived; 0 before any window.
    job_width: AtomicU64,
    /// Windows in which that width was recomputed.
    job_width_evaluations: AtomicU64,
    /// The integer the last window held after the dead band, which is what the
    /// next window damps against. Kept apart from `measured_ceiling` because
    /// that one is the measurement as it stands, published as such: a reader
    /// looking at how much room the host reports must not be shown a number the
    /// damping moved.
    held_ceiling: AtomicU64,
    /// The io cost of one build, learned over the windows this process has
    /// watched, as the bits of an `f64`; zero means nothing has been learned and
    /// the io dimension reads the device directly.
    ///
    /// In memory rather than beside the bound in the file the builders read: it
    /// is this process's reading of what a build costs, not a decision about the
    /// host, and a restart relearning it costs one window with a build in it.
    /// What a restart does not do is publish a learned cost it never measured --
    /// a cost read back from a file would outlive the workspace it measured,
    /// which is the one thing this number has to follow.
    per_build_io: AtomicU64,
    /// How many of this process's builds the io average has had running, as the
    /// bits of an `f64`.
    ///
    /// The count in the slot directory is what the other dimensions pair with
    /// their instantaneous readings; the io reading is a sixty-second average,
    /// so it is paired with this instead. See [`next_occupancy_avg`] for why the
    /// two have to fade at the same rate, and why a count taken at the instant
    /// the window closes is not the same thing.
    occupancy_avg: AtomicU64,
    /// The busy-core readings of the last few windows, as each window measured
    /// them.
    ///
    /// The cpu dimension is sized from their median rather than from the sample
    /// the current window took: see [`READING_HORIZON_WINDOWS`]. In memory
    /// beside the io cost rather than in the slot directory, for the same reason
    /// -- it is this process's reading of the host, not a decision about it, and
    /// a restart pays one window to fill the history again.
    cpu_history: Mutex<VecDeque<f64>>,
    /// The cgroup dimension's answers over the same last few windows.
    ///
    /// Beside [`Self::cpu_history`] and for the same reason: the cgroup's
    /// charge moves by a whole build's worth of page cache while the room the
    /// box has does not, and a bound that follows it takes back the slot it
    /// just handed out. See [`READING_HORIZON_WINDOWS`].
    cgroup_memory_history: Mutex<VecDeque<f64>>,
    /// The dimension the ceiling came from.
    dimension: Mutex<&'static str>,
    /// The sample that derivation was made from, published beside it.
    host: Mutex<Option<HostReading>>,
    /// What the last few builds of this process were measured at, in bytes.
    ///
    /// Only the last few: this is the divisor of a bound, and one averaged over
    /// every build the process ever ran would follow the workspace into
    /// whatever it was weeks ago. The claim being made is "the recent builds
    /// agree", which needs a short window by construction.
    measured_build_cost: Mutex<VecDeque<u64>>,
    /// When the bound was last moved. A build is a tens-of-minutes event, so the
    /// window only has to damp the derivation against its own samples.
    window: Mutex<Option<Instant>>,
    /// Whether this process is the one elected to move the bound. Set once the
    /// lock is won and never cleared, so the election cannot flap while the
    /// winner lives; a process that lost keeps the right to ask again, because
    /// the winner exiting is the one event it cannot otherwise see.
    controller: AtomicBool,
    /// When a process that is not the controller last asked again. The retry is
    /// a failed `flock` rather than a decision, so it is cheap, but it runs on
    /// the path a build takes to get a slot: once a window is often enough for
    /// an exit, and keeps a scrape from becoming a lock attempt per request.
    controller_retry: Mutex<Option<Instant>>,
    in_flight: AtomicU64,
    excluded: AtomicU64,
    waiting: AtomicU64,
    acquired: AtomicU64,
    /// Milliseconds in which the disk was stalled and this host had no build
    /// running at all. See [`BUILD_GATE_IO_OUTSIDE_SECONDS`]: the pair of
    /// conditions is the whole point, so it is one counter rather than two.
    io_outside_ms: AtomicU64,
    /// When the disk was last looked at, so the interval charged to a stalled
    /// window is the interval that actually passed between two looks. `None`
    /// until the first look, which establishes the instant and charges nothing.
    io_outside_last: Mutex<Option<Instant>>,
    /// One counter per ask and per wall, indexed by [`asker_index`] and
    /// [`RefusedBy::index`].
    refused: [[AtomicU64; RefusedBy::ALL.len()]; ASKER_CELLS],
    wait_ms_total: AtomicU64,
    wait_ms_max: AtomicU64,
    held_ms_total: AtomicU64,
    held_ms_max: AtomicU64,
    /// Exclusions that stood down because a fresh reservation named another
    /// work, and the ones that took the field over such a reservation anyway.
    ///
    /// Two counters rather than one because they answer different questions:
    /// the first says the wait was honoured, the second says it had its turns
    /// and was overruled. A single "walk meets reservation" count would read the
    /// same whether the reservation ever protected anything or was ignored from
    /// the first turn. They are two cells of one series rather than two metric
    /// names, so a reader splits or sums them by the `outcome` label.
    walk_yield: [[AtomicU64; WalkOutcome::ALL.len()]; ASKER_CELLS],
    /// Claims on the next build that were read past their freshness, one count
    /// per asker cell, indexed by [`asker_index`]. See
    /// [`BUILD_GATE_RESERVATION_LAPSED_TOTAL`].
    lapsed_reservations: [AtomicU64; ASKER_CELLS],
    /// The claim each work has already been charged for, as the timestamp it was
    /// written with. One stale file is read by every arrival until it is
    /// overwritten, and each read is the same lapse: this is what keeps the
    /// counter from growing with the traffic instead of with the lapses. A work
    /// that lapses again on a newer claim carries a newer timestamp, so it is
    /// counted again.
    lapsed_counted: Mutex<std::collections::HashMap<String, u64>>,
    /// The seconds between each work's previous claim on the next build and the
    /// one it just wrote, per asker cell. Zero means that work has not rewritten
    /// a claim it already held. See
    /// [`BUILD_GATE_RESERVATION_RENEW_GAP_SECONDS`].
    renew_gap_seconds: [AtomicU64; ASKER_CELLS],
    /// When each work was first told, since it last won something, that the
    /// next build is another work's; zero when it is not standing down. Per
    /// asker cell. The stand-down is what the takeover rule is measured
    /// against, and it is deliberately a time rather than a count of turns:
    /// a work that looks once every ten minutes would need hours to collect
    /// the same number of turns that a work polling every half second collects
    /// in a second, and the turn it is losing is the same turn.
    turn_stand_down_since: [AtomicU64; ASKER_CELLS],
    /// How many turns in a row each work has stood down for someone else's
    /// reservation. Reset when it takes the field, so the bound counts one
    /// unbroken series of yields rather than a lifetime total that would
    /// eventually let every walk through regardless.
    walk_yield_streak: Mutex<std::collections::HashMap<String, u32>>,
    /// Events this process produced and has not handed to the account's
    /// consumer yet.
    ///
    /// In this process's memory rather than written to the database here: the
    /// gate is core, it has no store, and a producer that reached into storage
    /// would make a bound's move fail on a database that is down -- a decision
    /// about the host cannot wait on a database. The consumer drains this and
    /// appends; an event therefore survives until the process that saw it ends,
    /// which is longer than the counter it replaces survives (a counter loses
    /// its whole history at restart, this loses only what it has not yet
    /// handed over).
    events: Mutex<VecDeque<ResourceEvent>>,
    /// What this deployment declares a build costs the host and what counts as
    /// quiet. Carried on the gate because every derivation reads it.
    tuning: Tuning,
    /// Events pushed out of the ring before a consumer took them. Published,
    /// not hidden: a bounded queue that overflows silently turns "the account
    /// is complete" into a claim nobody can check.
    events_dropped: AtomicU64,
}

impl std::fmt::Debug for BuildGate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BuildGate")
            .field("dir", &self.dir)
            .field("fixed", &self.fixed)
            .field("wait", &self.wait)
            .field("installed", &self.installed)
            .field("build_demand_cores", &self.tuning.build_demand_cores)
            .field("derived", &self.derived.load(Ordering::Relaxed))
            .finish()
    }
}

impl BuildGate {
    /// Builds the gate from configuration, creating the slot directory.
    ///
    /// A gate that cannot create its directory is not in force: binding to a
    /// directory that does not exist would refuse every build, and refusing
    /// every build is a worse failure than running them unbounded. A configured
    /// `max_concurrent` of zero is not "off" but "work it out": a bound of zero
    /// is the one bound that refuses every build, so it cannot be what a field
    /// named "how many builds at once" means.
    pub fn new(cfg: &BuildGateConfig) -> Self {
        let dir = PathBuf::from(&cfg.lock_dir);
        let mut installed = false;
        if cfg.enabled {
            installed = create_slot_dir(&dir).is_ok();
        }
        let wait = Duration::from_secs(cfg.wait_secs);
        let host = HostFacts::read();
        let host_cores = host.map(|host| host.cores).unwrap_or(0);
        let pacing = Arc::new(cog_core::pacing::PacingReadings::new());
        // The seed is the declared budget and nothing else: a gate that has
        // never made anybody wait has no measurement to overrule it with. The
        // floor is structural (two polls), so a measured budget can be short
        // but never a budget that cannot poll.
        let wait_budget = pacing.tail(WAIT_PACING, wait, wait_floor(), 2.0);
        Self {
            fixed: (cfg.max_concurrent > 0).then_some(cfg.max_concurrent),
            wait,
            wait_budget,
            pacing,
            installed,
            dir,
            tuning: fit_to_host(Tuning::from_config(cfg), host),
            host_facts: host,
            derived: AtomicU64::new(0),
            measured_ceiling: AtomicU64::new(0),
            host_cores,
            job_width: AtomicU64::new(0),
            job_width_evaluations: AtomicU64::new(0),
            held_ceiling: AtomicU64::new(0),
            per_build_io: AtomicU64::new(0),
            occupancy_avg: AtomicU64::new(0),
            cpu_history: Mutex::new(VecDeque::new()),
            cgroup_memory_history: Mutex::new(VecDeque::new()),
            dimension: Mutex::new(DIM_UNMEASURED),
            host: Mutex::new(None),
            measured_build_cost: Mutex::new(VecDeque::new()),
            window: Mutex::new(None),
            controller: AtomicBool::new(false),
            controller_retry: Mutex::new(None),
            in_flight: AtomicU64::new(0),
            excluded: AtomicU64::new(0),
            waiting: AtomicU64::new(0),
            acquired: AtomicU64::new(0),
            io_outside_ms: AtomicU64::new(0),
            io_outside_last: Mutex::new(None),
            refused: std::array::from_fn(|_| std::array::from_fn(|_| AtomicU64::new(0))),
            wait_ms_total: AtomicU64::new(0),
            wait_ms_max: AtomicU64::new(0),
            held_ms_total: AtomicU64::new(0),
            held_ms_max: AtomicU64::new(0),
            walk_yield: std::array::from_fn(|_| std::array::from_fn(|_| AtomicU64::new(0))),
            lapsed_reservations: std::array::from_fn(|_| AtomicU64::new(0)),
            lapsed_counted: Mutex::new(std::collections::HashMap::new()),
            renew_gap_seconds: std::array::from_fn(|_| AtomicU64::new(0)),
            turn_stand_down_since: std::array::from_fn(|_| AtomicU64::new(0)),
            walk_yield_streak: Mutex::new(std::collections::HashMap::new()),
            events: Mutex::new(VecDeque::new()),
            events_dropped: AtomicU64::new(0),
        }
    }

    /// Records what one build of this process peaked at, in resident bytes.
    ///
    /// A zero is dropped rather than stored: "nothing could be measured" and
    /// "a build that used no memory" are different statements, and a zero in
    /// this window would pull the median down and, on a quiet workspace, be the
    /// measurement that earns a smaller divisor.
    pub fn observe_build_peak_rss(&self, bytes: u64) {
        if bytes == 0 {
            return;
        }
        let mut samples = self
            .measured_build_cost
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        samples.push_back(bytes);
        while samples.len() > MEASURED_BUILD_COST_SAMPLES {
            samples.pop_front();
        }
    }

    /// The tuning in force, and the measured divisor when one is in force.
    ///
    /// The declared number is not overwritten: the substitution is made on a
    /// copy, so a run of builds that stops agreeing falls back to what the
    /// deployment declares without anything having to remember to undo it.
    fn tuning_in_force(&self) -> (Tuning, Option<u64>) {
        let measured = {
            let samples = self
                .measured_build_cost
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            settled_build_cost(&samples, self.tuning.build_peak_rss_bytes)
        };
        match measured {
            Some(peak) => (
                Tuning {
                    build_peak_rss_bytes: peak,
                    ..self.tuning
                },
                Some(peak),
            ),
            None => (self.tuning, None),
        }
    }

    /// Queues one event for the account's consumer.
    ///
    /// The ring is bounded, and what it drops is counted rather than silently
    /// lost. A consumer that is not running is the case where the ring fills;
    /// the count is what lets a reading say "events are being produced and
    /// nothing is consuming them" instead of the account simply appearing
    /// smaller than the world.
    fn record_event(&self, event: ResourceEvent) {
        let mut events = self.events.lock().unwrap_or_else(|e| e.into_inner());
        if events.len() >= EVENT_RING_CAPACITY {
            events.pop_front();
            self.events_dropped.fetch_add(1, Ordering::Relaxed);
        }
        events.push_back(event);
    }

    /// Hands over everything queued so far, oldest first.
    ///
    /// Draining is the consumer's act, in one step: an event is either still
    /// here for the next consumer or already handed to this one. Two consumers
    /// cannot both take it, because the queue is taken rather than copied.
    pub fn drain_events(&self) -> Vec<ResourceEvent> {
        let mut events = self.events.lock().unwrap_or_else(|e| e.into_inner());
        events.drain(..).collect()
    }

    /// How many events were lost to a full ring since this process started.
    pub fn events_dropped(&self) -> u64 {
        self.events_dropped.load(Ordering::Relaxed)
    }

    /// Whether this gate is excluding anything at all.
    pub fn in_force(&self) -> bool {
        self.installed
    }

    /// The bound in force for the next acquisition.
    ///
    /// Read fresh every time rather than remembered: the bound moves with the
    /// host, and a build admitted against the number this process worked out
    /// before the last storm would be admitted against a reading nobody is
    /// standing behind. The operator's override is the one bound not re-read,
    /// because it is not derived: it says what the machine is, and only the
    /// operator knows when that changed.
    ///
    /// The value enforced is never above what this process itself measured: a
    /// process that is not the controller reads the controller's bound from the
    /// file, and one whose own reading of the host is worse than that file goes
    /// with its own, since holding a build back is always safe and admitting one
    /// on a stale number is the failure this is here to prevent.
    fn bound(&self) -> usize {
        if let Some(fixed) = self.fixed {
            return fixed;
        }
        let persisted = self.persisted_bound().unwrap_or(0);
        let derived = self.derived.load(Ordering::Relaxed) as usize;
        match (persisted, derived) {
            (0, 0) => 1,
            (0, d) | (d, 0) => d.max(1),
            (p, d) => p.min(d).max(1),
        }
    }

    /// The ceiling to publish: what the host can take, and what set it.
    fn ceiling(&self) -> (usize, &'static str) {
        if let Some(fixed) = self.fixed {
            return (fixed, DIM_OVERRIDE);
        }
        if !self.installed {
            return (0, DIM_NONE);
        }
        let ceiling = self.measured_ceiling.load(Ordering::Relaxed) as usize;
        let dimension = *self.dimension.lock().unwrap_or_else(|e| e.into_inner());
        (ceiling, dimension)
    }

    fn bound_path(&self) -> PathBuf {
        self.dir.join(BOUND_FILE)
    }

    fn persisted_bound(&self) -> Option<usize> {
        read_gate_file(&self.bound_path())?.trim().parse().ok()
    }

    /// Writes the derived bound where every process on the host reads it.
    ///
    /// A write that fails leaves the file at its previous value, which is a
    /// bound this process still enforces: the logger says so rather than the
    /// gate pretending the host was measured into a number nobody can read.
    fn persist_bound(&self, bound: usize) {
        let path = self.bound_path();
        if let Err(e) = write_gate_file(&path, &format!("{bound}\n")) {
            tracing::warn!(
                path = %path.display(),
                error = %e,
                bound,
                "could not persist the build bound; other processes on this host keep the bound they read"
            );
            return;
        }
        // The bound is what the gate admits; the files below it are what it hands
        // out. A bound that fell leaves the room above it on disk, where a reader
        // that counts the directory -- a person looking at the gate, or the
        // occupied reading -- takes it for room the gate does not have, and the
        // host is read as being allowed to build beside itself.
        lay_out_slots(&self.dir, bound);
    }

    /// Lays the slot directory out on a round where the bound did not move.
    ///
    /// The round that moves the bound lays the directory out beside the number
    /// it writes above; a round that does not still has a name to take back. A
    /// slot above the bound that was held when the bound last fell is skipped at
    /// that moment -- removing a held name is what puts two builds in one slot
    /// -- and nothing else comes back for it once its holder leaves, so the name
    /// outlives the bound that disowned it and reads to anyone counting the
    /// directory as room the host does not have. Only the controller runs this:
    /// the bound is one process's decision for the host, and so are the names
    /// under it.
    fn reconcile_slots(&self, bound: usize) {
        lay_out_slots(&self.dir, bound);
    }

    /// Whether this process is the one that moves the bound.
    ///
    /// The lock is taken once and kept for the life of the process, so the
    /// election cannot flap: the first builder to start is the controller until
    /// it exits. Anyone else enforces what the controller decided, and holds
    /// back below it when its own reading says the host is worse.
    ///
    /// A survivor asks again rather than keeping the answer it got: the
    /// non-controller enforces the smaller of its own derivation and the file,
    /// so once nobody is left writing the file the gate admits exactly that
    /// flat number, however much room the ceiling it keeps publishing reports.
    /// Nothing else on the family moves -- no refusal is counted, no hold is
    /// past its budget, the host readings are all arriving -- so the only way
    /// this is ever noticed is if the survivor eventually takes the field.
    fn is_controller(&self) -> bool {
        if self.controller.load(Ordering::Relaxed) {
            return true;
        }
        {
            let mut last = self
                .controller_retry
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(at) = *last {
                if at.elapsed() < self.tuning.bound_window {
                    return false;
                }
            }
            *last = Some(Instant::now());
        }
        if self.take_controller_lock() {
            self.controller.store(true, Ordering::Relaxed);
            true
        } else {
            false
        }
    }

    #[cfg(unix)]
    fn take_controller_lock(&self) -> bool {
        use std::os::unix::io::AsRawFd;
        let Some(file) = open_gate_file(&self.dir.join(CONTROLLER_FILE), true) else {
            return false;
        };
        // SAFETY: as in `lock_slot` — flock touches only this process's
        // descriptor table for a descriptor this scope owns, and EWOULDBLOCK is
        // the expected answer when another process got here first.
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc == 0 {
            // Held for the process, not for this call: the lock *is* the
            // election, and releasing it here would let a second process take
            // the field and start writing a second number for the same host.
            std::mem::forget(file);
            true
        } else {
            false
        }
    }

    #[cfg(not(unix))]
    fn take_controller_lock(&self) -> bool {
        false
    }

    /// Records this window's busy-core reading and answers the median of the
    /// last [`READING_HORIZON_WINDOWS`] of them.
    ///
    /// Median rather than mean: the quantity wanted is "how busy this host is
    /// over a build", and one window in which something else saturated the
    /// machine is not evidence that the host's capacity fell -- it is a spike,
    /// and a mean carries a third of a spike into the answer while a median
    /// carries none of it. Sorted on every window because the history is thirty
    /// numbers and the window runs once a minute.
    fn sustained_busy_cores(&self, measured: f64) -> f64 {
        let mut history = self.cpu_history.lock().unwrap_or_else(|e| e.into_inner());
        history.push_back(measured);
        while history.len() > READING_HORIZON_WINDOWS {
            history.pop_front();
        }
        let mut sorted: Vec<f64> = history.iter().copied().collect();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        sorted[sorted.len() / 2]
    }

    /// Records this window's cgroup answer and answers the median of the last
    /// [`READING_HORIZON_WINDOWS`] of them.
    ///
    /// The same shape as [`Self::sustained_busy_cores`] and for the same reason:
    /// what is being estimated is how many builds the cgroup carries over a
    /// build's life, not what one window's charge happened to be.
    fn sustained_cgroup_memory(&self, measured: f64) -> f64 {
        let mut history = self
            .cgroup_memory_history
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        history.push_back(measured);
        while history.len() > READING_HORIZON_WINDOWS {
            history.pop_front();
        }
        let mut sorted: Vec<f64> = history.iter().copied().collect();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        sorted[sorted.len() / 2]
    }

    /// The io cost of one build this process has learned, or `None` before a
    /// window with a build in it has been seen.
    fn learned_io_cost(&self) -> Option<f64> {
        match f64::from_bits(self.per_build_io.load(Ordering::Relaxed)) {
            0.0 => None,
            cost => Some(cost),
        }
    }

    /// Takes what one window measured as one build's io cost, smoothed against
    /// the estimate already held.
    ///
    /// The sample is the device's load divided by the builds in flight: those
    /// are this gate's own builds, and each of them is one build's worth of the
    /// reading. A window with none running carries no sample -- the load it
    /// shows is somebody else's -- so the estimate is left as it was rather than
    /// read as a build that got cheaper.
    fn learn_io_cost(&self, load: &HostLoad) {
        let builds = load.pressure.builds_in_flight;
        let sample = (builds > 0).then(|| load.pressure.io_avg60 / builds as f64);
        let next = next_per_build_io(self.learned_io_cost(), sample);
        self.per_build_io
            .store(next.unwrap_or(0.0).to_bits(), Ordering::Relaxed);
    }

    /// The build occupancy this process has watched, weighted the way the io
    /// average weights its own window.
    fn learned_occupancy(&self) -> f64 {
        f64::from_bits(self.occupancy_avg.load(Ordering::Relaxed))
    }

    /// Moves the occupancy average on by the window that just passed, and
    /// answers what it became.
    ///
    /// Sampled once per derivation rather than on a timer of its own, for the
    /// same reason the bound is: a process that is neither asking for slots nor
    /// being scraped has no reading anyone is waiting on, and the window this
    /// averages over is the one the bound is derived from anyway.
    fn learn_occupancy(&self, in_flight: usize, elapsed: Duration) -> f64 {
        let next = next_occupancy_avg(self.learned_occupancy(), in_flight, elapsed);
        self.occupancy_avg.store(next.to_bits(), Ordering::Relaxed);
        next
    }

    /// Derives the cargo job width from a host core count and publishes it.
    ///
    /// Called from every window (and from every ask on a pinned gate), so the
    /// evaluations counter answers "is this still being computed" even when the
    /// number itself has not moved for days.
    fn derive_cargo_jobs(&self, cores: f64) {
        if let Some(width) = cargo_jobs_for(cores, self.tuning.build_demand_cores) {
            self.job_width.store(width, Ordering::Relaxed);
            self.job_width_evaluations.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Re-derives the bound, at most once per window, and persists it where this
    /// process is the one elected to.
    ///
    /// Called where the bound is about to be used and where it is published, so
    /// the number a build is admitted against is never older than one window
    /// while the host is being watched. It runs on no timer of its own: a
    /// process that is neither asking for slots nor being scraped has no reader
    /// for a moved bound, and a task that polls the host for a reader that is not
    /// there is a cost this design has no reason to pay.
    async fn step(&self) {
        if !self.installed {
            return;
        }
        // Outside the derivation below, and before the pinned gate returns: a
        // gate holding a fixed bound lets builds in without deriving anything,
        // and a zero it published because it never looked would read exactly
        // like a disk that never stalled.
        self.record_io_outside_the_gate();
        // A pinned gate measures nothing, so there is no bound to derive -- but
        // the number it enforces is still the number every other builder on the
        // host reads, and the only place they read it is this file. A pin that
        // wrote nothing left the file saying whatever the last derived round
        // said: the gate admits the operator's number while a host-side builder
        // reading the directory holds itself to the old one, which is the two
        // facts disagreeing that this directory exists to prevent. Written by
        // the controller only, and only when it disagrees.
        if let Some(fixed) = self.fixed {
            // A pinned gate measures no bound, but the core count is a reading
            // the host gave once and the cargo width is a function of it. The
            // window still paces the derivation: an ask is not a beat.
            let due = {
                let window = self.window.lock().unwrap_or_else(|e| e.into_inner());
                window.is_none_or(|last| last.elapsed() >= self.tuning.bound_window)
            };
            if due {
                self.derive_cargo_jobs(self.host_cores as f64);
                *self.window.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
            }
            if self.is_controller() && self.persisted_bound() != Some(fixed) {
                self.persist_bound(fixed);
            }
            return;
        }
        // How long the window being closed actually was. The nominal one is the
        // right answer for the first derivation, which has no previous window to
        // measure from.
        let mut elapsed = self.tuning.bound_window;
        {
            let window = self.window.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(last) = *window {
                elapsed = last.elapsed();
                if elapsed < self.tuning.bound_window {
                    return;
                }
            }
        }
        let (tuning, _) = self.tuning_in_force();
        let Some(mut load) = HostLoad::measure(&self.dir, tuning).await else {
            // No move rather than a move to a default: a host this process
            // cannot read is not a host it may size a bound for.
            tracing::debug!(
                dir = %self.dir.display(),
                "host load unreadable; the build bound stays where it was"
            );
            return;
        };
        // Same window, same host reading: the width a build fans out over is
        // the share the CPU booked for it.
        self.derive_cargo_jobs(load.cores as f64);
        // The measurement and the number this window enforces, side by side:
        // the second one is the first held through the dead band against what
        // the previous window enforced, so a host whose reading straddles an
        // integer -- which is what a host building something does -- does not
        // hand the builders a new bound every ninety seconds.
        // What earlier windows taught this process about one build's io, carried
        // into this one's arithmetic before anything is derived from it. This
        // window's own reading is what teaches the next -- and the occupancy is
        // this window's own sample folded into the average that explains the io
        // reading, taken before the dimension reads it.
        load.occupancy_avg60 = self.learn_occupancy(load.pressure.builds_in_flight, elapsed);
        load.per_build_io = self.learned_io_cost();
        // The two dimensions read at an instant are sized from a history rather
        // than from this window's sample; see `READING_HORIZON_WINDOWS`. Filled
        // in before any ceiling is derived from the sample, so the reading
        // published beside the decision is the one the decision was made on.
        load.sustained_busy_cores = Some(self.sustained_busy_cores(load.busy_cores));
        load.sustained_cgroup_memory = load
            .cgroup_memory()
            .map(|answer| self.sustained_cgroup_memory(answer));
        // The dead band damps against the number the last window enforced, and a
        // process that has run no window yet has not enforced one -- but the host
        // has, and that number is in the file. Starting at zero there means the
        // first window of every process takes its measurement with no damping at
        // all, which is what a rollout is: on 2026-11-09 at 16:01:10 the bound
        // went 2 -> 1 eight minutes after the pod was replaced, on a window whose
        // io dimension answered 1.96 builds (70% budget over a 35.76% device
        // reading taken before any build had taught the process what one costs,
        // `per_build_io: null`). The falling side is the immediate one, so the
        // whole drop landed on the host that same window. Seeding from the file
        // costs nothing when the file is absent, and when it is present it makes
        // a restart continue the host's bound instead of re-deriving it blind.
        let previous = previous_ceiling(
            self.held_ceiling.load(Ordering::Relaxed) as usize,
            self.persisted_bound(),
        );
        let (measured_ceiling, dimension) = load.ceiling();
        let (ceiling, _) = load.ceiling_held_since(previous);
        self.held_ceiling.store(ceiling as u64, Ordering::Relaxed);
        // The window teaches the io dimension what one build costs, whether or
        // not the bound moved: the cost is a fact about the device, and the
        // dimension that reads it should not depend on this window having
        // changed the answer.
        self.learn_io_cost(&load);
        // Kept beside the ceiling it produced, from the same sample: the
        // readings published from here are the ones this decision was made on,
        // not a second look at a host that has moved since.
        *self.host.lock().unwrap_or_else(|e| e.into_inner()) = Some(load.reading());
        let calm = load.is_calm();
        let persisted = self.persisted_bound();
        let current = match (persisted, self.derived.load(Ordering::Relaxed) as usize) {
            (Some(p), d) if d > 0 => p.min(d).max(1),
            (Some(p), _) => p.max(1),
            (None, d) if d > 0 => d,
            (None, _) => ceiling,
        };
        let next = next_bound(current, ceiling, calm);
        // A process that is not the controller may hold back below what the
        // controller decided and may not go above it: the bound rising is a
        // decision about the host, and one process makes it.
        let enforce = if self.is_controller() {
            next
        } else {
            next.min(persisted.unwrap_or(next)).max(1)
        };
        *self.dimension.lock().unwrap_or_else(|e| e.into_inner()) = dimension;
        self.measured_ceiling
            .store(measured_ceiling as u64, Ordering::Relaxed);
        self.derived.store(enforce as u64, Ordering::Relaxed);
        *self.window.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        let controller = self.is_controller();
        // Written whenever the file disagrees with what is being enforced, not
        // only when the number moved: the first derivation of a directory is
        // exactly the case where the file is absent and the two look equal to
        // this process, and it is the case the file exists for — the next
        // process to start reads what the host was measured at instead of
        // deriving it again from a host it has not watched.
        if controller && persisted != Some(enforce) {
            self.persist_bound(enforce);
        } else if controller {
            self.reconcile_slots(enforce);
        }
        if enforce != current {
            tracing::info!(
                from = current,
                to = enforce,
                ceiling,
                dimension,
                calm,
                controller,
                busy_cores = load.busy_cores,
                // The reading the cpu dimension was sized from, which is the
                // median over the horizon rather than the sample above: a move
                // whose `dimension` is `cpu` is explained by this number.
                sustained_busy_cores = load.sustained_busy_cores,
                cores = load.cores,
                cpu_stall_avg60 = load.pressure.cpu_avg60,
                io_stall_avg60 = load.pressure.io_avg60,
                mem_stall_avg60 = load.pressure.mem_avg60,
                mem_available_mb = load.pressure.mem_available_bytes / (1024 * 1024),
                builds_running = load.pressure.builds_in_flight,
                dir = %self.dir.display(),
                "host build bound moved"
            );
            // The same move, into the account: a bound that moved at runtime
            // left no commit behind, and a log line has rotated away by the
            // time anyone asks why the bound is what it is. Only the controller
            // records it -- one process makes the decision, and a process that
            // merely held back below it did not make one.
            if controller {
                if let Some(event) = bound_move_event(
                    current,
                    enforce,
                    ceiling,
                    dimension,
                    calm,
                    &self.dir,
                    &BoundInputs::of(&load),
                ) {
                    self.record_event(event);
                }
            }
        }
    }

    /// Says that this work is waiting for the next build, so builds that arrive
    /// before it stand down.
    ///
    /// Called by a work that has just been refused and comes back on its own: a
    /// one-shot build waits in [`BuildGate::acquire`] instead and does not need
    /// this. The waiters are taken in the order they ask, each holding a claim of
    /// its own until its ask is answered or the claim lapses. A claim has one
    /// thing to accomplish — that the field stops being taken by arrivals — and a
    /// second claim does not add to it: it only takes the turn from the work that
    /// asked first, whose next ask then comes round on a field someone else is
    /// holding, so its claim never survives to the ask it was made for. A holder
    /// refreshing its own claim keeps its place in the queue, and the claim it
    /// rewrites keeps the date of the ask that is still unanswered: a renewal
    /// that moved the date would make the claim fresh forever, and a work that
    /// asks without ever being let in would wall the field off as long as it
    /// kept asking.
    /// Returns whether the next build is now this work's to take.
    ///
    /// A false is an answer, not a failure: the turn may belong to another work
    /// that asked first, and the field may not be usable at all. A caller that
    /// records "I claimed the next build" has to record this answer rather than
    /// its own intent -- on 2026-10-19 the mainline recorded a claim on every
    /// round after its third refusal while the file named `host build`, so the
    /// reading said the waiting work had a turn it never had.
    pub fn reserve_build_field(&self, what: &str) -> bool {
        if !self.installed {
            return false;
        }
        let now = unix_now();
        let path = self.dir.join(RESERVE_FILE);
        let previous = self.reservation();
        // A renewal is not a new claim: rewriting the line keeps the instant of
        // the ask it answers, so the freshness window counts from the ask that
        // went unanswered. Restarting the clock on every rewrite is how a work
        // that never gets the field holds it off for as long as it keeps
        // asking -- the claim stays fresh by being rewritten, and every build
        // that would have taken the slot is turned away instead. On 2026-11-05
        // the build-cache sweep renewed this way every 260s for forty minutes
        // while the mainline stood down on every round and the host rolled
        // nothing.
        let since = match previous.as_ref() {
            Some((holder, since)) if holder == what => *since,
            _ => now,
        };
        // A claim that is already here and fresh belongs to the work that asked
        // first, and it is left to it. Arrivals stand down on the claim itself
        // rather than on who left it, so this ask has nothing to gain by writing
        // over one, and the other work has its turn to lose.
        if let Some((holder, _)) = previous.as_ref() {
            if holder != what {
                // A claim is fresh by being rewritten, not by being earned, so
                // freshness alone cannot tell "the work that asked first is
                // about to take its turn" from "the work that asked first has
                // taken every turn since". The second one is not honoured: the
                // turn moves, and this work writes its own claim over it.
                if !self.may_take_the_turn(what, holder) {
                    tracing::info!(
                        what,
                        held_by = holder,
                        dir = %self.dir.display(),
                        "the next build is already claimed; leaving that turn to the work that asked first"
                    );
                    return false;
                }
                tracing::warn!(
                    what,
                    reserved_by = %holder,
                    dir = %self.dir.display(),
                    "taking the claim on the next build from a work that was served after this one first stood down"
                );
            }
        }
        if let Err(e) = write_gate_file(&path, &format!("{what}\t{since}\n")) {
            tracing::warn!(
                what,
                path = %path.display(),
                error = %e,
                "could not claim the next build; this work will be refused again until the host is free"
            );
            return false;
        }
        tracing::info!(
            what,
            previous = previous
                .as_ref()
                .map(|(holder, _)| holder.as_str())
                .unwrap_or("none"),
            fresh_secs = self.tuning.reserve_fresh.as_secs(),
            dir = %self.dir.display(),
            "claiming the next build: builds stand down until this work gets one"
        );
        // Reaching here means the claim just written replaced this work's own
        // fresh one, met an empty field, or took the turn over another work's
        // claim. Only the first is a renewal, and only a renewal measures this
        // work's cadence: over the second there is no interval, and after a
        // take-over the interval would be the length of *the other* work's
        // claim, published under this asker. The gauge is the only reading that
        // says whether a holder renews faster than builds can be served, so
        // crediting it to the wrong asker hides exactly the starvation it exists
        // to show.
        if let Some((previous_holder, previous_since)) = previous {
            if previous_holder == what {
                self.renew_gap_seconds[asker_index(what)]
                    .store(now.saturating_sub(previous_since), Ordering::Relaxed);
            }
        }
        true
    }

    /// Whether a claim `age` seconds old has left the window it was written in.
    ///
    /// The bound is strict: a claim exactly [`Tuning::reserve_fresh`] seconds old
    /// is still inside its window, because a claim is written to be honoured for
    /// that many seconds and one tick of the clock between the write and the read
    /// must not turn a live waiter into a loss. A lapse is charged from this one
    /// predicate and nowhere else, so the drop, the count and the answer to the
    /// arrival that read the claim are a single branch rather than two
    /// comparisons kept in step by hand.
    fn claim_expired(&self, age: u64) -> bool {
        age > self.tuning.reserve_fresh.as_secs()
    }

    /// The claim on the next build, when there is a fresh one.
    fn reservation(&self) -> Option<(String, u64)> {
        let text = read_gate_file(&self.dir.join(RESERVE_FILE))?;
        let mut fields = text.trim().splitn(2, '\t');
        let what = fields.next()?.to_string();
        let since: u64 = fields.next()?.parse().ok()?;
        if what.is_empty() {
            return None;
        }
        let age = unix_now().saturating_sub(since);
        if self.claim_expired(age) {
            // A claim that is not being refreshed is a work that stopped asking:
            // honoring it would hold builds out for a waiter that is gone.
            // Count it before dropping it: the work that asked loses this turn
            // here, and the refusal it gets next is indistinguishable from the
            // one it got before the claim.
            self.note_lapsed_reservation(&what, since);
            return None;
        }
        Some((what, since))
    }

    /// Charges one lapse to the work whose claim expired unused, once per claim.
    ///
    /// The pair `(what, since)` is the claim's identity: the file is read by
    /// every arrival while it is stale, and each read sees the same claim. A
    /// newer claim carries a newer `since`, so a work that loses its turn again
    /// is counted again. The counter is per asker cell, the same closed
    /// vocabulary the refusal counter uses, so a call site asking under words
    /// [`BUILD_GATE_ASKERS`] does not list lands in the unnamed cell rather than
    /// growing the series set.
    fn note_lapsed_reservation(&self, what: &str, since: u64) {
        let mut counted = self
            .lapsed_counted
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if counted.get(what).copied() == Some(since) {
            return;
        }
        counted.insert(what.to_string(), since);
        self.lapsed_reservations[asker_index(what)].fetch_add(1, Ordering::Relaxed);
    }

    /// Releases a claim held by `what`, which is done once its ask is answered.
    ///
    /// Someone else's claim is left alone, whether this is a build that took a
    /// slot or an exclusion that took the field: they are waiting too, and this
    /// ask being answered is not their turn. Taking it would be losing a turn
    /// rather than spending one — the other work asks again on its own cycle and
    /// finds the field free of its claim and busy with whoever came next, so a
    /// work on a longer cycle than the field's traffic never gets a turn at all.
    /// Its own holder releases it when its ask is answered, and a claim nobody
    /// refreshes lapses at [`Tuning::reserve_fresh`].
    fn release_reservation(&self, what: &str) {
        if !self.installed {
            return;
        }
        match self.reservation() {
            Some((holder, _)) if holder == what => {}
            _ => return,
        }
        let path = self.dir.join(RESERVE_FILE);
        if let Err(e) = std::fs::remove_file(&path) {
            if e.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(
                    path = %path.display(),
                    error = %e,
                    "could not release the claim on the next build; it lapses when it goes stale"
                );
            }
        }
    }

    /// One more turn stood down for someone else's reservation, and how many
    /// turns that makes for this work in a row.
    fn note_walk_yield(&self, what: &str) -> u32 {
        let mut streaks = self
            .walk_yield_streak
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let streak = streaks.entry(what.to_string()).or_insert(0);
        *streak += 1;
        *streak
    }

    /// This work took the field, so its run of yields is over. A bound that
    /// counted a lifetime total instead would let every walk through the moment
    /// it had stood down enough times, however long ago.
    fn forget_walk_yields(&self, what: &str) {
        let mut streaks = self
            .walk_yield_streak
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        streaks.remove(what);
    }

    /// Records that this work was served: it took a slot or the field.
    ///
    /// A work that has been served has had its turn, so a stand-down that
    /// outlives that service is no longer "the turn is not mine yet" -- it is
    /// the same work being passed over again and again. Written to
    /// [`SERVED_FILE`] rather than kept here, because the slot this work was
    /// served may have been given to it by the host's shell client, which this
    /// process will never hear from.
    fn note_served(&self, what: &str) {
        record_served(&self.dir, what, unix_now());
        self.turn_stand_down_since[asker_index(what)].store(0, Ordering::Relaxed);
    }

    /// Whether a work that keeps being told "the next build is somebody else's"
    /// may take that claim after all.
    ///
    /// Served, not elapsed. A claim is kept fresh by being rewritten every few
    /// seconds, so neither its freshness nor the number of renewals can say
    /// whether its holder is waiting its turn or taking every turn: on
    /// 2026-10-20 the host's clippy producer rewrote its claim every twenty
    /// seconds while it built, and the mainline deployer stood down on all
    /// fourteen rounds and never saw a turn it was entitled to. What separates
    /// the two is whether the holder was *served* since this work started
    /// standing down: a holder that takes its build and claims again is holding
    /// the turn for itself, and that is the only case this answers yes to.
    ///
    /// The service is read from [`SERVED_FILE`] by the claimant's own name, and
    /// not from a counter kept here keyed by [`asker_index`]: both halves of the
    /// gate serve slots, and the host's shell client asking as
    /// `gate: 名字契约（告警规则契约）` is not one of [`BUILD_GATE_ASKERS`], so a
    /// counter here could only ever have answered "never served" for it. That
    /// answer, returned on every round, is a stand-down with no end -- it held
    /// the mainline advance off for three hours on 2026-11-10.
    ///
    /// The stand-down is remembered across calls rather than within one, because
    /// the works that lose turns here ask on their own clocks -- the deployer
    /// gives up after a minute and comes back ten minutes later, so a rule
    /// scoped to a single call would never see the second half of its own
    /// grievance.
    fn may_take_the_turn(&self, what: &str, claimant: &str) -> bool {
        let cell = asker_index(what);
        let now = unix_now();
        let since = self.turn_stand_down_since[cell].load(Ordering::Relaxed);
        if since == 0 || now.saturating_sub(since) > TURN_STAND_DOWN_SECS {
            // First stand-down of this run, or one so old that this work cannot
            // be said to have been asking all along. Dated afresh either way.
            self.turn_stand_down_since[cell].store(now, Ordering::Relaxed);
            return false;
        }
        served_at(&self.dir, claimant).is_some_and(|served| served >= since)
    }

    /// How many exclusions stood down for another work's reservation, and how
    /// many took the field over one. Read by the tests and by the logs; the
    /// account carries them as events, and the scrape carries them per asker
    /// and per ending.
    ///
    /// The whole process, summed across asker cells: the callers asking this
    /// question are the stand-down bound's own tests, and a per-cell answer
    /// would make each of them restate the cell vocabulary to ask about one
    /// work.
    pub fn walk_yields(&self) -> u64 {
        self.walk_yield_total(WalkOutcome::Yielded)
    }

    pub fn walk_over_reservation(&self) -> u64 {
        self.walk_yield_total(WalkOutcome::TookOver)
    }

    fn walk_yield_total(&self, outcome: WalkOutcome) -> u64 {
        self.walk_yield
            .iter()
            .map(|cells| cells[outcome.index()].load(Ordering::Relaxed))
            .sum()
    }

    /// Records a window in which the disk was stalled and no build was running.
    ///
    /// Both conditions, or nothing: an io reading on its own is what a working
    /// host looks like while it builds, and "no build" on its own is what an
    /// idle host looks like. Only the pair says the disk is stuck with nothing
    /// of the gate's on it -- and that pair is the one fact about this host that
    /// neither the ceiling nor the bound can express, because both of them
    /// answer "what may I admit", not "may I admit nothing and still be in
    /// trouble".
    ///
    /// The builds counted are the slot locks, not this process's `in_flight`:
    /// a builder that is not this process takes a slot this process can see and
    /// does not count, and that outside builder is exactly the one this reading
    /// must not blame on nothing.
    ///
    /// The threshold is the control law's own `io_calm_pct` rather than a number
    /// of its own. The gate is holding the bound down because that line says the
    /// host is not calm; a reading that drew its own line could say "nothing is
    /// stalling" about the same window and leave two answers to one question.
    ///
    /// A kernel that publishes no `full` line records nothing. That is a missing
    /// face, not a quiet disk, and counting it as quiet would make this reading
    /// silently absent on exactly the hosts where nobody has looked.
    ///
    /// Taken at every step rather than inside the derivation window, because a
    /// gate pinned to a fixed bound returns before it derives anything and that
    /// gate is the one whose zero would otherwise mean "this process never
    /// looked". The interval charged is the time since the previous look, so
    /// two callers stepping in the same second split that second rather than
    /// both claiming it.
    fn record_io_outside_the_gate(&self) {
        let now = Instant::now();
        let since_last = {
            let mut last = self
                .io_outside_last
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let since = last.map(|t| now.saturating_duration_since(t));
            *last = Some(now);
            since
        };
        // The first look has no interval behind it to charge anything to, and
        // its opening instant is the only thing it establishes.
        let Some(since) = since_last else {
            return;
        };
        let Some(full) = cog_core::admission::io_full_avg60() else {
            return;
        };
        // This process's own count first, because it is an atomic read: a build
        // running here is on the host, so the lock scan below cannot add to it.
        let builds_on_host = if self.in_flight.load(Ordering::Relaxed) > 0 {
            1
        } else {
            cog_core::admission::build_slots_held(&self.dir)
        };
        let (tuning, _) = self.tuning_in_force();
        if let Some(credit) =
            io_outside_credit(builds_on_host, since, tuning.io_calm_pct, Some(full))
        {
            self.io_outside_ms
                .fetch_add(credit.as_millis() as u64, Ordering::Relaxed);
        }
    }

    /// The counters as they stand, for the reading.
    fn counters(&self) -> Counters {
        Counters {
            in_flight: self.in_flight.load(Ordering::Relaxed),
            excluded: self.excluded.load(Ordering::Relaxed),
            waiting: self.waiting.load(Ordering::Relaxed),
            acquired: self.acquired.load(Ordering::Relaxed),
            io_outside_ms: self.io_outside_ms.load(Ordering::Relaxed),
            refused: std::array::from_fn(|asker| {
                std::array::from_fn(|wall| self.refused[asker][wall].load(Ordering::Relaxed))
            }),
            lapsed: std::array::from_fn(|asker| {
                self.lapsed_reservations[asker].load(Ordering::Relaxed)
            }),
            renew_gap_seconds: std::array::from_fn(|asker| {
                self.renew_gap_seconds[asker].load(Ordering::Relaxed)
            }),
            walk_yield: std::array::from_fn(|asker| {
                std::array::from_fn(|outcome| {
                    self.walk_yield[asker][outcome].load(Ordering::Relaxed)
                })
            }),
            wait_ms_total: self.wait_ms_total.load(Ordering::Relaxed),
            wait_ms_max: self.wait_ms_max.load(Ordering::Relaxed),
            held_ms_total: self.held_ms_total.load(Ordering::Relaxed),
            held_ms_max: self.held_ms_max.load(Ordering::Relaxed),
        }
    }

    /// The budget a waiter is refused at, in milliseconds; 0 when no gate is in
    /// force, since nothing is being waited for.
    fn wait_budget_ms(&self) -> u64 {
        if self.in_force() {
            self.effective_wait().as_millis() as u64
        } else {
            0
        }
    }

    /// The budget this gate hands the next caller.
    ///
    /// Before the first measured wait it is the declared value: nothing has
    /// happened that could overrule it, and a gate that has never waited on
    /// anybody has no evidence that it should wait less. Afterwards it is the
    /// tail of the waits that did happen, times two, above a floor of two
    /// polls -- so a gate whose contention clears in milliseconds stops tying
    /// a caller up for half an hour, and one whose builders take twenty minutes
    /// to free a slot stops refusing at a budget that only ever fit the fast
    /// case.
    fn effective_wait(&self) -> Duration {
        if self.wait_budget.samples() == 0 {
            self.wait
        } else {
            self.wait_budget.target()
        }
    }

    /// Records a wait that ended in taking a slot, and hands back when the slot
    /// was taken so the hold can be measured when it is released.
    fn slot_taken(&self, waited: Duration) -> Instant {
        // The measurement the budget is derived from. Recorded at the moment a
        // slot was actually taken, so the sample is "how long a caller had to
        // wait to get one", which is the only question a wait budget answers.
        //
        // Only waits that outlasted a poll count. A caller that found the slot
        // on its first pass measured microseconds, and a window full of those
        // would pull the budget to the floor -- the gate would then refuse at
        // the first moment of contention, having "learned" from waits that were
        // not waits. Refusals are not recorded either: a caller that ran out of
        // budget says the budget was too short *for it*, and feeding that back
        // would let one unbroken build stretch the budget forever.
        if waited >= POLL_INTERVAL {
            self.wait_budget.observe(waited);
        }
        let waited_ms = waited.as_millis() as u64;
        self.wait_ms_total.fetch_add(waited_ms, Ordering::Relaxed);
        self.wait_ms_max.fetch_max(waited_ms, Ordering::Relaxed);
        Instant::now()
    }

    /// Records a slot being released after `held`.
    fn slot_released(&self, held: Duration) {
        let held_ms = held.as_millis() as u64;
        self.held_ms_total.fetch_add(held_ms, Ordering::Relaxed);
        self.held_ms_max.fetch_max(held_ms, Ordering::Relaxed);
    }

    /// Where the slot files live.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// `dev:ino` of the slot directory, or `absent` when it cannot be read.
    ///
    /// Two processes on one host that gate each other print the same value;
    /// two that do not, do not. Without it, a deployment whose builders each
    /// bound themselves separately looks exactly like one that bounds the host.
    pub fn identity(&self) -> String {
        dir_identity(&self.dir)
    }

    /// Takes a slot, waiting for one up to the configured budget.
    pub async fn acquire(self: &Arc<Self>, what: &str) -> SFResult<BuildPermit> {
        // Read per call, not stored at construction: the budget is a reading of
        // how long callers have had to wait, and a value frozen at start-up
        // would be the declaration wearing the measurement's name.
        let budget = self.effective_wait();
        self.acquire_within(what, budget).await
    }

    /// Takes a slot only if one is free right now.
    pub async fn try_acquire(self: &Arc<Self>, what: &str) -> SFResult<BuildPermit> {
        self.acquire_within(what, Duration::ZERO).await
    }

    /// Takes the build field alone, or none of it, refusing at once when a build
    /// holds it.
    ///
    /// The field rather than every slot, because a slot is a share of the bound
    /// and not an exclusion from it: with several builds permitted, holding one
    /// slot keeps the others out only while the bound happens to be one, and a
    /// bound that moves with the host would arm and disarm such a holder without
    /// moving a single reading. The claim says "no build is running, and none
    /// starts while I work" at any bound.
    ///
    /// A refusal takes nothing at all. There is nothing to take back here — the
    /// claim is one file — and that is the point of it: an ask that cannot
    /// succeed is not a partial hold that turns builds away while the work it was
    /// taken for does not run.
    pub async fn try_acquire_exclusive(self: &Arc<Self>, what: &str) -> SFResult<BuildPermit> {
        if !self.in_force() {
            // Nothing bounds builds here, so nothing can be excluded from them.
            return Ok(self.permit(what, Vec::new(), HoldKind::Excluding));
        }
        match lock_claim_exclusive(&self.dir) {
            Some(file) => {
                // A reservation says "the next build is mine". A walk does not
                // run a build, but it does take the field the reservation is
                // about, and taking it makes the waiting work's ask a sentence
                // nobody acts on: on 2026-10-19 the mainline's claim on the next
                // build was written at 14:55 and this path handed the field to a
                // change verification walk at 15:10 anyway, because it never
                // read the claim. Standing down is only safe with a bound --
                // a walk that always yields is a walk that never measures --
                // so a work gets [`WALK_YIELD_LIMIT`] turns and then the field.
                if let Some((claimant, _)) = self.reservation() {
                    if claimant != what {
                        let streak = self.note_walk_yield(what);
                        if streak <= WALK_YIELD_LIMIT {
                            drop(file);
                            self.walk_yield[asker_index(what)][WalkOutcome::Yielded.index()]
                                .fetch_add(1, Ordering::Relaxed);
                            self.record_event(walk_yield_event(
                                what, &claimant, streak, false, &self.dir,
                            ));
                            tracing::info!(
                                what,
                                reserved_by = %claimant,
                                streak,
                                dir = %self.dir.display(),
                                "the next build is reserved for another work; leaving it this turn"
                            );
                            return Err(SFError::ResourceExhausted(format!(
                                "the build field is reserved for {claimant}, so {what} cannot exclude builds this turn"
                            )));
                        }
                        self.walk_yield[asker_index(what)][WalkOutcome::TookOver.index()]
                            .fetch_add(1, Ordering::Relaxed);
                        self.record_event(walk_yield_event(
                            what, &claimant, streak, true, &self.dir,
                        ));
                        tracing::warn!(
                            what,
                            reserved_by = %claimant,
                            streak,
                            dir = %self.dir.display(),
                            "taking the build field over a reservation that has had its turns"
                        );
                    }
                }
                self.forget_walk_yields(what);
                record_holder(&file, what);
                // The field is this caller's now, so its own claim on the next
                // build has been answered and is released. Another work's is not:
                // this pass took the field without answering that work's ask, and
                // a claim released here would be gone before its holder's next
                // ask comes round.
                self.release_reservation(what);
                self.excluded.fetch_add(1, Ordering::Relaxed);
                self.note_served(what);
                Ok(self.permit(what, vec![file], HoldKind::Excluding))
            }
            None => {
                let held_by = name_holder(&self.dir, CLAIM_FILE);
                let reason =
                    format!("a build is running, so builds cannot be excluded ({held_by})");
                // An exclusion is retried by a caller on its own cycle, so a
                // refusal here is not a failure but the time between two walks —
                // and with builds arriving back to back, that cycle can be too
                // short ever to come round to an empty field: the walk after this
                // one finds the next build already started. The claim says so
                // instead, and the builds in the way stand down on their own, so
                // the next walk is not a race it loses.
                //
                // Only when a *build* is the obstacle. While another exclusion
                // holds the claim, builds are already kept out, so claiming the
                // next build would hold them out again after that exclusion ends
                // without anything to reclaim for. A shared lock is how the two
                // are told apart: it is compatible with the shared locks builds
                // hold and refused by the exclusive lock an exclusion holds.
                //
                // A cache sweep claims no turn either. Its work is deferrable —
                // a cache a while over its cap loses no build, and the alert for
                // a run that never ends is read by a person — while the work it
                // would stand in front of is the one that produces the artifact.
                // 实测 2026-11-07: the sweep took the next build every walk for
                // eighty minutes while `build-cache-reclaim` held it, and the
                // mainline advance stood down on eight rounds (six `waited_out`,
                // two `queue_ahead`) with mainline CI green and nothing rolled;
                // 本机实测 2026-11-07：the sweep had already reclaimed 26 GB. A sweep
                // that finds the field taken comes back on its next walk, and
                // `WALK_YIELD_LIMIT` still lets it take the field over a build's
                // reservation after two yields, so it is not starving either.
                if lock_claim_shared(&self.dir).is_some() && what != BUILD_CACHE_RECLAIM_ASKER {
                    self.reserve_build_field(what);
                }
                tracing::warn!(
                    what,
                    holder = %held_by,
                    dir = %self.dir.display(),
                    identity = %self.identity(),
                    "{reason}"
                );
                // Deliberately not counted as a refusal: the refusal counter is
                // read as "a build was refused a slot", and nothing was refused
                // here. What this call achieved is counted by its caller, at the
                // work that did not run.
                Err(SFError::ResourceExhausted(format!(
                    "build gate could not exclude builds for {what}: {reason}"
                )))
            }
        }
    }

    /// Takes the build field, waiting for a running build to finish.
    ///
    /// The waiting form of [`BuildGate::try_acquire_exclusive`], for a caller
    /// whose work has no next round to come back on. Refusing is the right
    /// answer for a sweep, which runs again on its own cycle; it is the wrong
    /// one for a process switch, which would leave the staged binary unswitched
    /// until some later change happens to ask for another switch.
    ///
    /// While it waits it claims the next build, so an arrival between two looks
    /// stands down instead of slipping into the gap a running build leaves. The
    /// claim lapses on its own if this process dies before its ask is answered,
    /// and it is released the moment the field is taken.
    ///
    /// `budget` is the caller's, not the gate's: only the caller knows how long
    /// its work can wait. A build on this host takes minutes, so a budget in the
    /// same order as the build timeout is the shape a caller wants; a budget
    /// short of one build turns every collision into a lost turn.
    pub async fn await_exclusive(
        self: &Arc<Self>,
        what: &str,
        budget: Duration,
    ) -> SFResult<BuildPermit> {
        if !self.in_force() {
            return Ok(self.permit(what, Vec::new(), HoldKind::Excluding));
        }
        let started = Instant::now();
        loop {
            let refusal = match self.try_acquire_exclusive(what).await {
                Ok(permit) => return Ok(permit),
                Err(error) => error,
            };
            if started.elapsed() >= budget {
                return Err(refusal);
            }
            // Asked for after the refusal, not before: the claim is what keeps
            // the field from being taken while this work is between looks, and a
            // claim made before the first look would stand down the very build
            // it is waiting for.
            self.reserve_build_field(what);
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// A permit with the accounting of one kind of hold.
    fn permit(self: &Arc<Self>, what: &str, held: Vec<GateLock>, kind: HoldKind) -> BuildPermit {
        BuildPermit {
            gate: Arc::clone(self),
            held,
            taken_at: None,
            what: what.to_string(),
            kind,
        }
    }

    async fn acquire_within(
        self: &Arc<Self>,
        what: &str,
        budget: Duration,
    ) -> SFResult<BuildPermit> {
        if !self.in_force() {
            // No bound to enforce: hand back a permit that holds nothing, so the
            // caller's shape does not depend on whether the gate is installed.
            return Ok(self.permit(what, Vec::new(), HoldKind::Building));
        }
        self.step().await;
        let waiting = self.waiting.fetch_add(1, Ordering::Relaxed) + 1;
        if waiting > 1 {
            tracing::info!(what, waiting, "build waiting for a slot");
        }
        let started = Instant::now();
        let deadline = started + budget;
        // The first pass is unconditional, so a zero budget still means "look
        // once" rather than "never look".
        loop {
            let bound = self.bound();
            // Why this pass got nowhere, when it was not the slot count that
            // stopped it: which wall, and who was holding what put it there.
            let mut blocked_by: Option<(RefusedBy, String)> = None;
            // A slot whose lock call failed for a reason that is not a holder.
            // Kept apart from `blocked_by` because the two say different things:
            // one is somebody working, the other is the gate not being able to
            // ask.
            let mut unavailable: Option<std::io::Error> = None;
            for slot in 0..bound {
                let file = match lock_slot(&self.dir, slot) {
                    Ok(file) => file,
                    Err(SlotLock::Held) => continue,
                    Err(SlotLock::Unavailable(error)) => {
                        unavailable = Some(error);
                        continue;
                    }
                };
                // The claim is what says a build is *running* as opposed to
                // having taken a slot: an exclusion holds it alone, and while it
                // does, no build starts. Given back at once when it is held, so
                // that a build never sits on a slot while a sweep finishes.
                let Some(claim) = lock_claim_shared(&self.dir) else {
                    drop(file);
                    blocked_by = Some((RefusedBy::Excluded, name_holder(&self.dir, CLAIM_FILE)));
                    break;
                };
                // A work that was turned away and said it is still waiting gets
                // the next build, and this arrival is not it.
                if let Some((claimant, _)) = self.reservation() {
                    if claimant != what {
                        drop(claim);
                        drop(file);
                        blocked_by = Some((RefusedBy::Reserved, format!("\"{claimant}\"")));
                        break;
                    }
                }
                record_holder(&file, what);
                record_holder(&claim, what);
                self.release_reservation(what);
                self.waiting.fetch_sub(1, Ordering::Relaxed);
                self.in_flight.fetch_add(1, Ordering::Relaxed);
                self.note_served(what);
                let total = self.acquired.fetch_add(1, Ordering::Relaxed) + 1;
                let waited = started.elapsed();
                let taken_at = self.slot_taken(waited);
                if waited.as_secs() > 0 {
                    tracing::info!(
                        what,
                        slot,
                        bound,
                        waited_secs = waited.as_secs(),
                        "build took a slot after waiting"
                    );
                }
                tracing::debug!(what, slot, bound, total, "build took a slot");
                return Ok(BuildPermit {
                    gate: Arc::clone(self),
                    held: vec![claim, file],
                    taken_at: Some(taken_at),
                    what: what.to_string(),
                    kind: HoldKind::Building,
                });
            }
            if Instant::now() >= deadline {
                self.waiting.fetch_sub(1, Ordering::Relaxed);
                let by = match blocked_by.as_ref() {
                    Some((wall, _)) => *wall,
                    None if budget.is_zero() => RefusedBy::Busy,
                    None => RefusedBy::WaitedOut,
                };
                // Counted against the ask as well as the wall: which work was
                // turned away is the half of a refusal a reader cannot get back
                // from the wall, and it is only known here, while the caller's
                // own words are still in hand.
                let asker = asker_index(what);
                let total = self.refused[asker][by.index()].fetch_add(1, Ordering::Relaxed) + 1;
                // Who is holding, read from the holders themselves. A refusal's
                // own duration is not a reading -- it is fixed by whether the
                // caller waited -- but the holder's is: it is the length of one
                // piece of work, and it is what tells a caller that came back
                // once too often from one that is queueing behind a single
                // unbroken hold. When the slots are not what stopped the ask, the
                // slots' holders are not who stopped it either, so the reason
                // carries what did instead.
                let held = match blocked_by.as_ref() {
                    Some((_, holder)) => holder.clone(),
                    // Neither a holder nor a wait: the kernel would not answer
                    // whether the slot is free. Saying so turns a refusal that
                    // would otherwise name the last work to have written its
                    // line into a refusal that names its own cause.
                    None => match &unavailable {
                        Some(error) => format!("the slot could not be locked: {error}"),
                        None => holder_report(&self.dir, bound),
                    },
                };
                // The wall's own sentence, whenever the wall is what stopped the
                // ask: four walls, four sentences, so the same wall reads the
                // same way in every refusal it causes. A build kept out by
                // something other than the slot count says so as well, because
                // the slots' holders are then not who stopped it.
                let opening = match blocked_by.as_ref() {
                    Some(_) => "the gate is not open to this build: ",
                    None => "",
                };
                let reason = format!("{opening}{} ({held})", by.reason(bound, budget));
                // The refusal, into the account. The counter beside this says
                // how many; it cannot say when, or which bound was in force, or
                // who was holding -- and it dies with this process. The subject
                // carries the wall as well as the ask, because the same work
                // turned away by two different walls is two facts, not one
                // counted twice.
                self.record_event(ResourceEvent {
                    kind: ResourceEventKind::AdmissionRefusal,
                    occurred_at: chrono::Utc::now(),
                    subject: format!("{what}:{}", by.as_str()),
                    actor: gate_actor(),
                    reading: BUILD_GATE_SLOTS.to_string(),
                    reading_value: Some(bound as f64),
                    from_value: None,
                    to_value: None,
                    outcome: ResourceEventOutcome::Refused,
                    detail: serde_json::json!({
                        "wall": by.as_str(),
                        "what": what,
                        "holder": held,
                        "bound": bound,
                        "ceiling": self.measured_ceiling.load(Ordering::Relaxed),
                        "dir": self.dir.display().to_string(),
                    }),
                    count: 1,
                });
                tracing::warn!(
                    what,
                    asker = asker_label(asker),
                    refusal = by.as_str(),
                    slots = bound,
                    holder = %held,
                    dir = %self.dir.display(),
                    identity = %self.identity(),
                    total,
                    "{reason}"
                );
                return Err(SFError::ResourceExhausted(format!(
                    "build gate refused a slot for {what}: {reason}"
                )));
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
}

/// What a permit's holder is doing with the host, which decides what it counts
/// as.
///
/// The two are accounted separately because they answer different questions: a
/// build's hold is a reading of how long the host is busy building, and an
/// exclusion is a reading of why a build that asked just then got nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HoldKind {
    /// A build: holds one slot, and counts in every build reading.
    Building,
    /// Work that is not a build and holds every slot. Counts in
    /// [`BUILD_GATE_EXCLUDED`] alone, because it is not a build that ran and it
    /// did not occupy the host for as long as a build does.
    Excluding,
}

/// A held slot, or every slot. Dropping it releases them to the next builder.
#[derive(Debug)]
pub struct BuildPermit {
    gate: Arc<BuildGate>,
    /// The locked files, when slots were actually taken. Their locks go when
    /// the permit does. Empty for one of two reasons, told apart by `taken_at`:
    /// the gate is not in force, or the permit is an exclusion over a gate that
    /// bounds nothing.
    held: Vec<GateLock>,
    /// When the slot was taken, set for a build that took one and read only
    /// there: a permit that holds nothing was never counted as a build that ran,
    /// so it contributes no hold to the readings either.
    taken_at: Option<Instant>,
    what: String,
    kind: HoldKind,
}

impl BuildPermit {
    /// Whether this permit holds anything.
    pub fn held(&self) -> bool {
        !self.held.is_empty()
    }
}

impl Drop for BuildPermit {
    fn drop(&mut self) {
        if self.held.is_empty() {
            return;
        }
        // The locks go with the values in `held`, by [`GateLock`]'s drop rather
        // than by these handles closing: see there for why the distinction is
        // the difference between a release and a wait.
        match self.kind {
            HoldKind::Building => {
                self.gate.in_flight.fetch_sub(1, Ordering::Relaxed);
                if let Some(taken_at) = self.taken_at {
                    self.gate.slot_released(taken_at.elapsed());
                }
            }
            HoldKind::Excluding => {
                self.gate.excluded.fetch_sub(1, Ordering::Relaxed);
            }
        }
        tracing::debug!(what = %self.what, kind = ?self.kind, "held slots released");
    }
}

/// Creates the slot directory, reporting why when it cannot.
/// Who is holding a slot, as the holder itself wrote it down.
///
/// The permission carries no identity: `flock` answers "someone has it" and
/// nothing else, so a caller refused a slot could only be told that the host was
/// busy, and learning *which* work held it took a `ps` inside the container —
/// the reading existed, but only on a machine you had to already be on. The
/// holder writes one line into the slot file it locked instead, and the refusing
/// side reads it, so the refusal says what was asked for and what is holding it.
///
/// A refusal raises exactly this question, and the refusal counter answers it
/// wrongly: that counter is per requester, so sixty refusals of one work read
/// the same whether they were sixty different holders or one work that never let
/// go. The holder's own `what` is what tells those apart, which is why it is
/// carried on the refusal; [`BUILD_GATE_HOLDER_SECONDS`] publishes the same
/// holder as a value, because a refusal only exists for an ask that was made
/// while the hold was in force, and the starved ask is the one that stopped
/// being made.
struct Holder {
    what: String,
    pid: u32,
}

/// Writes `holder` into a slot file this process has just locked.
///
/// Written after the lock, never before: a reader that finds a line here can
/// rely on the kernel to say whether its writer still lives, because a holder
/// that dies leaves the line behind and the lock released. Written at all only
/// because the lock cannot say it.
#[cfg(unix)]
fn record_holder(file: &std::fs::File, what: &str) {
    use std::io::{Seek, SeekFrom, Write};
    let since = unix_now();
    let line = format!("{}\t{since}\t{what}\n", std::process::id());
    let mut handle = file;
    if handle.set_len(0).is_ok() {
        let _ = handle
            .seek(SeekFrom::Start(0))
            .and_then(|_| handle.write_all(line.as_bytes()));
    }
}

/// Seconds since the epoch, as the clock both sides of a record agree on.
fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(not(unix))]
fn record_holder(_file: &std::fs::File, _what: &str) {}

/// Where the record above is read back from, plus the one thing the record
/// cannot say about itself: whether it is current.
///
/// The lock is asked, not the clock. A slot whose lock can be taken over holds
/// nobody, so whatever is written in it was left by a holder that is gone and
/// must not be named in a refusal — otherwise the report would outlive its
/// subject and the next starved caller would blame work that finished long ago.
#[cfg(unix)]
fn read_holder(dir: &Path, slot: usize) -> Option<(Holder, std::time::Duration)> {
    read_holder_at(&dir.join(format!("slot-{slot}.lock")))
}

#[cfg(not(unix))]
fn read_holder(_dir: &Path, _slot: usize) -> Option<(Holder, std::time::Duration)> {
    None
}

/// The record in one file, when the file is still held.
#[cfg(unix)]
fn read_holder_at(path: &Path) -> Option<(Holder, std::time::Duration)> {
    use std::io::Read;
    use std::os::unix::io::AsRawFd;

    let file = open_gate_file(path, false)?;
    loop {
        // SAFETY: as in `lock_slot` — flock touches only this process's
        // descriptor table for a descriptor this scope owns, and EWOULDBLOCK is
        // the expected answer.
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc == 0 {
            // Nobody holds it, so the line below is a leftover.
            unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
            return None;
        }
        // A signal is not a holder. Asked again rather than read as one: the
        // record below is only the truth about a file that is actually held, and
        // naming it otherwise blames whoever wrote the line last.
        if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
            continue;
        }
        break;
    }
    let mut text = String::new();
    (&file).read_to_string(&mut text).ok()?;
    let line = text.lines().next()?;
    let mut fields = line.splitn(3, '\t');
    let pid: u32 = fields.next()?.parse().ok()?;
    let since_unix: u64 = fields.next()?.parse().ok()?;
    let what = fields.next()?.to_string();
    if what.is_empty() {
        return None;
    }
    let held = std::time::Duration::from_secs(unix_now().saturating_sub(since_unix));
    Some((Holder { what, pid }, held))
}

#[cfg(not(unix))]
fn read_holder_at(_path: &Path) -> Option<(Holder, std::time::Duration)> {
    None
}

/// What to say about the holder of one named file, for the refusals whose cause
/// is a file rather than a slot count.
///
/// A file with no record is told apart from a free file on purpose: the caller
/// asking has already found the lock held, and "someone holds this and wrote
/// nothing down" is a different fact from "nobody holds this".
fn name_holder(dir: &Path, name: &str) -> String {
    match read_holder_at(&dir.join(name)) {
        Some((h, held)) => format!("\"{}\" (pid {}) for {}s", h.what, h.pid, held.as_secs()),
        None => "a holder that left no record".to_string(),
    }
}

/// When `name` was last served a build, from [`SERVED_FILE`].
///
/// The newest line carrying this name rather than the file's last line: the
/// record is per name, and an entry for another work says nothing about this
/// one. A malformed or half-written line is skipped, because the two mistakes
/// are not equal -- a missed service costs one more stand-down, while reading
/// a torn line as a service takes a turn from a work that was still waiting.
fn served_at(dir: &Path, name: &str) -> Option<u64> {
    read_gate_file(&dir.join(SERVED_FILE))?
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .filter(|(_, what)| *what == name)
        .filter_map(|(epoch, _)| epoch.parse::<u64>().ok())
        .max()
}

/// Says that `name` has just been served a build, keeping one line per name.
///
/// A read-modify-write of the whole file through [`write_gate_file`], whose
/// rename is what decides the contents at the name: two writers doing this at
/// once lose each other's line instead of interleaving half-lines, and that
/// loss is one more stand-down. It is bounded by [`SERVED_RECORD_CAP`] entries
/// per name in the vocabulary, so the whole file is a handful of lines.
fn record_served(dir: &Path, name: &str, now: u64) {
    let mut entries: Vec<(u64, String)> = read_gate_file(&dir.join(SERVED_FILE))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let (epoch, what) = line.split_once('\t')?;
            let epoch = epoch.parse::<u64>().ok()?;
            (!what.is_empty()).then(|| (epoch, what.to_string()))
        })
        .collect();
    entries.retain(|(_, what)| what != name);
    entries.push((now, name.to_string()));
    entries.sort_by_key(|(epoch, _)| *epoch);
    let excess = entries.len().saturating_sub(SERVED_RECORD_CAP);
    entries.drain(0..excess);
    let text: String = entries
        .iter()
        .map(|(epoch, what)| format!("{epoch}\t{what}\n"))
        .collect();
    cog_core::ignore_lost!(write_gate_file(&dir.join(SERVED_FILE), &text));
}

/// What a refusal can say about what is holding the slots it could not take.
///
/// Told apart from "no holder" on purpose: a slot taken by a holder that wrote
/// nothing — an older build of this gate, or a record the filesystem refused —
/// is not the same fact as a free slot, and a reader deciding whether the host
/// is busy or the gate is broken needs to see which one it has.
fn holder_report(dir: &Path, slots: usize) -> String {
    let held: Vec<String> = (0..slots)
        .filter_map(|slot| read_holder(dir, slot))
        .map(|(h, held)| format!("\"{}\" (pid {}) for {}s", h.what, h.pid, held.as_secs()))
        .collect();
    if held.is_empty() {
        format!("{} of {slots} slots taken, none of them named", slots)
    } else if held.len() == slots {
        format!("held by {}", held.join(", "))
    } else {
        format!("{} of {slots} slots named: {}", held.len(), held.join(", "))
    }
}

/// The same holders as [`holder_report`], as a series rather than a sentence.
///
/// Read at scrape time and not written by the holders: a holder that only
/// published at acquisition would leave its row behind after it died, and a
/// holder that publishes on a timer is a writer that has to be added to every
/// caller. The lock already says whether the record below it still has a
/// subject, so the reading is taken from the same place the refusal takes its
/// answer from.
///
/// Rows exist only for slots that are held: a free slot has no `what` to carry,
/// and `BUILD_GATE_OCCUPIED` already counts how many are taken.
fn holder_metrics(dir: &Path, slots: usize, origin: &Origin<'_>) -> Vec<RawMetric> {
    (0..slots)
        .filter_map(|slot| read_holder(dir, slot).map(|(h, held)| (slot, h, held)))
        .map(|(slot, holder, held)| {
            RawMetric::new(BUILD_GATE_HOLDER_SECONDS, held.as_secs_f64())
                .with_label(
                    crate::evolution_queue_readings::DIR_LABEL,
                    origin.dir.to_string(),
                )
                .with_label(crate::LABEL_ROLE, origin.role.to_string())
                .with_label(crate::LABEL_SLOT, slot.to_string())
                .with_label(crate::LABEL_WHAT, holder.what)
        })
        .collect()
}

fn create_slot_dir(dir: &Path) -> SFResult<()> {
    std::fs::create_dir_all(dir)
        .map_err(|e| SFError::IO(format!("create build gate dir {}: {e}", dir.display())))?;
    open_gate_dir(dir);
    Ok(())
}

/// Makes the slot files in the directory match the bound it publishes.
///
/// Which slots exist and which slots the gate admits are two facts that have to
/// agree wherever both can be read, because the directory outlives the bound
/// that made it: a bound that fell leaves the files it used to admit behind, and
/// the next reader of the directory -- a person, or a reading that counts held
/// slots -- sees a gate that hands out more room than it does.
///
/// The files below the bound are made here rather than left to the first build
/// that needs one, because not every builder may create a file: the host's own
/// client takes a slot by opening a file that is already there and will not
/// invent one, so a bound that rose over a directory without its files would be
/// room the host can never take. Writing the bound and making the room go
/// together, on the one side that publishes either.
///
/// The rule that a file someone holds is never unlinked is kept exactly: a slot
/// file's meaning is its lock, so a name removed from under a holder would let
/// the next arrival create a second file under it and two builds would sit in
/// one slot. The lock is taken first and the name is removed only while it is
/// held, so the file that goes is one no build is in. Best-effort throughout: a
/// name this process may not create or unlink is left as it is.
#[cfg(unix)]
fn lay_out_slots(dir: &Path, bound: usize) {
    for slot in 0..bound {
        // Opening for writing creates the file under the same mode a builder
        // would find it in, so nothing here is a slot only this user can use.
        let _ = open_gate_file(&dir.join(format!("slot-{slot}.lock")), true);
    }
    use std::os::unix::io::AsRawFd;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(slot) = name
            .to_string_lossy()
            .strip_prefix("slot-")
            .and_then(|rest| rest.strip_suffix(".lock"))
            .and_then(|index| index.parse::<usize>().ok())
        else {
            continue;
        };
        if slot < bound {
            continue;
        }
        let path = entry.path();
        let Some(file) = open_gate_file(&path, false) else {
            continue;
        };
        // SAFETY: as in `lock_slot` -- flock touches only this process's
        // descriptor table for a descriptor this scope owns, and EWOULDBLOCK is
        // the expected "a build is in this slot" answer.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            continue;
        }
        cog_core::ignore_lost!(std::fs::remove_file(&path));
    }
}

#[cfg(not(unix))]
fn lay_out_slots(_dir: &Path, _bound: usize) {}

/// Modes that make the gate directory usable by every builder on the host.
///
/// World-writable and sticky for the directory, world-writable for the files in
/// it. Nothing here is a secret -- a holder's name, a claim, a count -- so the
/// mode is not about who may read it; it is about who may *write* it, and the
/// answer has to be everyone who builds.
// cap: fixed — 这个模式管的不是谁能读，而是谁能写，答案必须是每个构建的人
// keep: 删掉后本机别的构建写不进判词目录，一次构建变成一次权限故障；由「每个构建的人都要能写」兜住
const GATE_DIR_MODE: u32 = 0o1777;
/// Mode a gate file is created with. World-writable on purpose: every user that
/// builds on this host has to be able to record a verdict, and the mode is about
/// who may write, not about who may read.
// cap: fixed — 同上：本机每个构建都要能写判词，模式管写不管读
// keep: 删掉后下一台构建读不到也写不回同一份判词文件；由「本机每个构建都要能写判词」兜住
const GATE_FILE_MODE: u32 = 0o666;

/// Opens the gate directory to every builder on this host, whichever user it
/// runs as.
///
/// The gate is a rendezvous between builders that are neither the same program
/// nor the same user: a shell on the host and the container both take slots
/// here. Each of them has to be able to create a lock file and to write its own
/// name into one, so the directory has to permit both -- a builder that cannot
/// create the file cannot ask for a slot at all, and the gate then bounds only
/// the builder that happened to create the directory. Sticky so that one
/// builder cannot unlink a file another is holding, which for a lock file is the
/// same as releasing it.
///
/// Set on the way in rather than left to creation, because the directory
/// outlives the process that made it: one created before this ran is owned by
/// whoever ran first with whatever mode the umask gave, and leaving it that way
/// keeps every other builder out while the gate goes on reading as installed.
/// The same argument applies to the files, and is made where they are opened.
///
/// Failing is not fatal and must not be silent: this may be a directory this
/// process does not own, in which case it can still gate itself, and the warning
/// says which builder was left out rather than the gate quietly bounding one of
/// several.
fn open_gate_dir(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(e) =
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(GATE_DIR_MODE))
        {
            tracing::warn!(
                dir = %dir.display(),
                error = %e,
                "could not open the build gate directory to every builder; a builder that runs as another user cannot take a slot here and nothing in the readings says so"
            );
        }
    }
}

/// Takes the exclusive lock on one slot file, or reports that someone else has it.
#[cfg(unix)]
fn lock_slot(dir: &Path, slot: usize) -> Result<GateLock, SlotLock> {
    file_lock(
        &dir.join(format!("slot-{slot}.lock")),
        libc::LOCK_EX | libc::LOCK_NB,
    )
}

/// Without `flock` there is no cross-process bound to enforce, so the gate
/// refuses to pretend it has one.
#[cfg(not(unix))]
fn lock_slot(_dir: &Path, _slot: usize) -> Result<GateLock, SlotLock> {
    Err(SlotLock::Held)
}

/// Takes the claim a build holds while it runs, shared with the other builds.
#[cfg(unix)]
fn lock_claim_shared(dir: &Path) -> Option<GateLock> {
    file_lock(&dir.join(CLAIM_FILE), libc::LOCK_SH | libc::LOCK_NB).ok()
}

#[cfg(not(unix))]
fn lock_claim_shared(_dir: &Path) -> Option<GateLock> {
    None
}

/// Takes the claim alone: while this is held no build can start.
#[cfg(unix)]
fn lock_claim_exclusive(dir: &Path) -> Option<GateLock> {
    file_lock(&dir.join(CLAIM_FILE), libc::LOCK_EX | libc::LOCK_NB).ok()
}

#[cfg(not(unix))]
fn lock_claim_exclusive(_dir: &Path) -> Option<GateLock> {
    None
}

/// Locks a file in the slot directory, creating it if it is not there yet.
///
/// Opens one of the gate's own files in the shared slot directory, refusing to
/// follow a symbolic link and refusing anything that is not a regular file.
///
/// The directory is writable by *every* builder, and the builders are not all the
/// same user: one of them runs as an unprivileged user while the process that
/// writes the bound runs as root. A name in here is therefore something that side
/// can plant. A link at one of these names would send the next writer's bytes
/// wherever it pointed — and for the bound that writer is the privileged side — while
/// a fifo at a name that is read would make the reader wait forever. `O_NOFOLLOW`
/// refuses the link outright and the metadata check refuses everything that is not
/// a file, so neither shape is reachable rather than merely survived.
#[cfg(unix)]
fn open_gate_file(path: &Path, write: bool) -> Option<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .read(!write)
        .write(write)
        .create(write)
        .truncate(false)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .ok()?;
    if write {
        // The files carry what a *holder* wrote: its name, its claim on the next
        // build. The holder is not always the process that created the file --
        // a slot the container made is written by the host's shell the next
        // time round -- so the mode has to be set rather than inherited from
        // whichever umask created it. Set here rather than at creation for the
        // same reason as the directory: an install that predates this keeps
        // files only one builder can write, and reopening one is the moment that
        // can be corrected without asking an operator to chmod a host path.
        // Best-effort: a file this process does not own refuses, and the holder
        // note it then cannot write is a reading it loses, not a lock it loses.
        use std::os::unix::fs::PermissionsExt;
        cog_core::ignore_lost!(
            file.set_permissions(std::fs::Permissions::from_mode(GATE_FILE_MODE))
        );
    }
    file.metadata().ok()?.is_file().then_some(file)
}

/// The contents of one of the gate's files, or nothing when it is absent, is not
/// a regular file, or is a link.
#[cfg(unix)]
fn read_gate_file(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut file = open_gate_file(path, false)?;
    let mut text = String::new();
    file.read_to_string(&mut text).ok()?;
    Some(text)
}

/// Replaces one of the gate's files by writing a sibling and renaming it over the
/// name.
///
/// The rename is what closes the last way a planted name could matter: a rename
/// replaces whatever sits at the destination instead of writing through it, so a
/// link left at the name is replaced by a regular file rather than followed. The
/// sibling carries this process's id because two works waiting on the next build
/// claim it at once and neither may read the other's half-written line; it is
/// hidden and pid-suffixed rather than shared so that the rename is always the
/// only thing that decides the contents at the name.
#[cfg(unix)]
fn write_gate_file(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}", std::process::id()));
    {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&tmp)?;
        // The temporary file is made under this process's umask and then
        // renamed onto the gate's name, so without this the file the rename
        // lands carries a mode only this process can write -- and the rename is
        // what makes it the gate's, not who performed it. That is the same
        // state `open_gate_file` corrects on open, and it has to be corrected
        // here too: the two writers of these files are different programs, so
        // setting it on one path leaves the other path's files unshareable, and
        // the reading that says so is a builder refused the right to claim its
        // own turn. Set before the write so the name never exists in the wrong
        // mode even for an instant.
        use std::os::unix::fs::PermissionsExt;
        cog_core::ignore_lost!(
            file.set_permissions(std::fs::Permissions::from_mode(GATE_FILE_MODE))
        );
        file.write_all(text.as_bytes())?;
    }
    std::fs::rename(&tmp, path)
}

#[cfg(not(unix))]
fn read_gate_file(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

#[cfg(not(unix))]
fn write_gate_file(path: &Path, text: &str) -> std::io::Result<()> {
    std::fs::write(path, text)
}

/// Creating is how a bound that rose takes effect: the slots above the bound that
/// existed when the directory was made are files nobody has written yet, and the
/// first build to reach one makes it. Lowering the bound never removes a file
/// that is held -- a slot file's meaning is its lock, so unlinking one another
/// process holds would hand the next arrival a second lock on the same slot. The
/// files the bound no longer admits are removed by [`lay_out_slots`], which
/// takes that lock before it removes anything, so the names go while each one is
/// provably empty.
#[cfg(unix)]
fn file_lock(path: &Path, how: libc::c_int) -> Result<GateLock, SlotLock> {
    let file = open_gate_file(path, true).ok_or(SlotLock::Held)?;
    use std::os::unix::io::AsRawFd;
    loop {
        // SAFETY: flock only touches the descriptor table of this process for a
        // descriptor this scope owns; EWOULDBLOCK is the expected "someone else
        // has it" answer and carries no memory obligations.
        let rc = unsafe { libc::flock(file.as_raw_fd(), how) };
        if rc == 0 {
            return Ok(GateLock(file));
        }
        let error = std::io::Error::last_os_error();
        match error.raw_os_error() {
            // Somebody else has it: the one answer that may be read as "busy".
            Some(code) if code == libc::EWOULDBLOCK => return Err(SlotLock::Held),
            // A signal arrived before the call could decide. This is a retry,
            // not a refusal: reading it as "taken" turned the gate's own next
            // ask into a refusal of a slot that was free, and the refusal named
            // whoever had written its line there last.
            Some(code) if code == libc::EINTR => continue,
            // Anything else -- a lock table with no room, a descriptor the
            // kernel will not act on -- is neither a holder nor a wait, and is
            // kept as itself so a refusal can say what it actually met.
            _ => return Err(SlotLock::Unavailable(error)),
        }
    }
}

/// Why a slot could not be taken.
///
/// The distinction is the whole point: [`Held`](Self::Held) is another work
/// doing something, and every reading built on a refusal means "the host is
/// busy" only for that one. A call the kernel refused is the gate failing to
/// ask, and folding it into "taken" produces a refusal that names the last work
/// to have written its line into the slot as though it were the cause.
#[derive(Debug)]
enum SlotLock {
    /// Somebody else holds it.
    Held,
    /// The kernel refused the call itself.
    Unavailable(std::io::Error),
}

/// One of the gate's locks, released when the value goes.
///
/// `flock` belongs to the open file description, and closing a handle is not the
/// same as releasing the lock: a child forked while it is held carries a copy of
/// the description into its own table until it reaches `exec` (close-on-exec
/// fires there, not at the fork), and a `dup` leaves a second reference for as
/// long as its owner keeps it. A lock released by closing therefore stays taken
/// until the last copy goes -- so the gate's own next ask, microseconds later,
/// is refused by the copy of a lock the gate has already given up. That is not a
/// theory: on a host with one slot a single leaked child pinned it indefinitely,
/// and the tests that drop a permit and immediately ask again failed in CI.
/// Unlocking here reaches the description itself, so the lock ends with the
/// value that took it.
#[derive(Debug)]
struct GateLock(std::fs::File);

impl std::ops::Deref for GateLock {
    type Target = std::fs::File;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Drop for GateLock {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            // SAFETY: `flock` touches only this process's descriptor table for
            // a descriptor this value owns, and an unlock carries no memory
            // obligations.
            unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
        }
    }
}

/// Publishes the gate's readings.
#[async_trait]
impl Observable for BuildGate {
    async fn collect_metrics(&self, _dimension: &str) -> SFResult<Vec<RawMetric>> {
        // The scrape is one of the two places the bound is re-derived: a reader
        // is looking at the host exactly then, and a bound published from a
        // reading nobody has refreshed is the reading this module is for.
        self.step().await;
        let slots = if self.in_force() { self.bound() } else { 0 };
        let (ceiling, dimension) = self.ceiling();
        // Read from the directory rather than counted here, because the question
        // is what the host is carrying and not what this process is doing with
        // it: a builder that is not this process does not report to this
        // process, and its hold is visible exactly where it put it.
        let identity = self.identity();
        let origin = Origin {
            dir: &identity,
            role: BUILD_GATE_ROLE_BUILDER,
        };
        let mut metrics = readings(
            slots,
            cog_core::admission::build_slots_held(&self.dir),
            ceiling,
            dimension,
            self.counters(),
            origin,
            self.wait_budget_ms(),
            self.job_width.load(Ordering::Relaxed),
            self.job_width_evaluations.load(Ordering::Relaxed),
        );
        // The sample the ceiling came from, published beside it. `step` above
        // may have just taken one; a scrape that arrives inside the bound
        // window publishes the last one, which is the one the bound in force is
        // still derived from.
        metrics.extend(host_metrics(
            *self.host.lock().unwrap_or_else(|e| e.into_inner()),
            origin,
        ));
        // The holds are read from the same directory the occupancy count comes
        // from, and for the same reason: what matters is who is on the host, not
        // who asked this process. Published as a value beside the refusal that
        // names the same holder, because the refusal only exists for an ask that
        // happened to be made while the hold was in force.
        metrics.extend(holder_metrics(&self.dir, slots, &origin));
        // The numbers the ceiling above was computed with. A reader that sees
        // the ceiling move can tell from these whether the host moved or the
        // assumption it is divided by did, and `source` says whether anyone has
        // looked at that assumption since it was measured.
        let (tuning, measured_peak) = self.tuning_in_force();
        metrics.extend(tuning_readings(
            &tuning,
            measured_peak,
            origin,
            self.host_facts,
        ));
        // The wait budget's own loop, on the shared pacing series: its target,
        // whether that came from the declaration or from a measured wait, and
        // how many waits have moved it. `wait_budget_ms` above carries the same
        // number for the panels and rules that already read it; these two are
        // what say whether the number is still being computed at all.
        metrics.extend(self.pacing.collect_metrics("").await?);
        Ok(metrics)
    }

    async fn collect_trace(&self, _task_id: &str) -> SFResult<Vec<TraceFragment>> {
        Ok(Vec::new())
    }

    /// The readings are the same for every dimension: they count builds on this
    /// host, and which task asked does not change that.
    fn available_dimensions(&self) -> Vec<DimensionSpec> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use crate::checkout::repo_root;

    /// 这套部署出厂声明的那份读数。测试拿它当「这台机器」，要证明某个数
    /// 是被读出来的就换掉其中一项，而不是再写一份同样的数。
    fn shipped() -> Tuning {
        Tuning::shipped()
    }

    /// 喂进 ceiling 的模型输入必须每一条都有一条序列，否则「界是算出来的」
    /// 这件事只在因果的上半段成立：读者看得到界动了，看不出它除以的那个数
    /// 从标定那天起就没再量过。判据读的是 `Tuning` 的字段表本身——新加一格
    /// 而不发布、或不声明它为什么不是模型输入，这里就红，而不是等下一次有人
    /// 翻代码才发现。
    #[test]
    fn every_tuning_field_is_a_published_model_input_or_a_declared_clock() {
        /// 我们的钟，不是机器的事实：它们是这条循环自己的节奏，改它们不改变
        /// 「一台构建要多少」这个判断，所以不进模型输入那一族。
        const CLOCKS: &[(&str, &str)] = &[
            (
                "bound_window",
                "控制律一拍的长度：它决定多久重新判一次，不决定判出来的数",
            ),
            (
                "cpu_sample_gap",
                "两次 cpu 采样之间隔多久：它是采样密度，不是被采到的量",
            ),
            (
                "reserve_fresh",
                "认领的有效期：它是我们给认领定的寿命，不是宿主的事实",
            ),
        ];

        let source = include_str!("mod.rs");
        let start = source
            .find("struct Tuning {")
            .expect("Tuning 的定义变了，这条判据会扫到一个空字段表");
        let end = start + source[start..].find("\n}").expect("Tuning 的花括号没闭合");
        let body = &source[start..end];
        let mut fields: Vec<&str> = Vec::new();
        for line in body.lines().skip(1) {
            let line = line.trim();
            if line.starts_with("//") || line.is_empty() {
                continue;
            }
            let Some((name, _)) = line.split_once(':') else {
                continue;
            };
            let name = name.trim();
            if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                fields.push(name);
            }
        }
        // 分母：字段表读空了，「没有缺的」就只是空话。
        assert!(
            fields.len() >= 10,
            "从 Tuning 里只读出了 {fields:?}，这条判据在空转"
        );

        let clocks: std::collections::BTreeSet<&str> = CLOCKS.iter().map(|(n, _)| *n).collect();
        // 豁免要指着还在的字段：改个名，原来的豁免就在给空气放行。
        for (name, why) in CLOCKS {
            assert!(
                fields.contains(name),
                "豁免表里的 `{name}` 已经不是 Tuning 的字段（理由：{why}）"
            );
            assert!(!why.trim().is_empty(), "`{name}` 的豁免没写理由");
        }

        let model: std::collections::BTreeSet<&str> = fields
            .iter()
            .copied()
            .filter(|f| !clocks.contains(f))
            .collect();
        let published: std::collections::BTreeSet<&str> = model_inputs(&shipped())
            .into_iter()
            .map(|(field, _, _)| field)
            .collect();
        assert_eq!(
            model, published,
            "Tuning 里喂进 ceiling 的字段与已发布的模型输入对不上：\
             左边是字段表，右边是 `model_inputs`。新加一格要么发布它，\
             要么在 CLOCKS 里说清它为什么只是我们的钟"
        );
    }

    /// 小于被测量的那台机器上，声明里描述机器的那两个数必须落到这台机器付得起
    /// 的范围内：例如一台 4 核的机器上，出厂地板比整机内存还大，它自己就永远
    /// 清不掉，出厂除数比整机核数还大，cpu 维度就永远算出一。两条都会让那一维
    /// 永远贴地，把真正紧的那面墙藏起来。
    #[test]
    fn a_smaller_host_gets_figures_it_can_actually_reach() {
        let gib = |n: u64| n << 30;
        let small = HostFacts {
            cores: 4,
            mem_total_bytes: gib(16),
        };
        let t = shipped().on_host(small);
        let peak = shipped().build_peak_rss_bytes;
        assert_eq!(t.build_demand_cores, 4.0, "一个构建不能要得比整机还多");
        assert_eq!(
            t.mem_floor_bytes,
            gib(16) - peak,
            "地板必须留得下一个构建，否则它自己就永远清不掉"
        );
        assert!(t.mem_floor_bytes < shipped().mem_floor_bytes);
    }

    /// 换到更大的机器上，声明值原样保留：一个构建的成本不因为旁边有空位就上涨，
    /// 往上调就是编一条没人量过的读数。
    #[test]
    fn a_larger_host_keeps_the_declared_figures() {
        let big = HostFacts {
            cores: 96,
            mem_total_bytes: 512u64 << 30,
        };
        let t = shipped().on_host(big);
        assert_eq!(t.build_demand_cores, shipped().build_demand_cores);
        assert_eq!(t.mem_floor_bytes, shipped().mem_floor_bytes);
    }

    /// 被机箱改小的读数不能读成「有人选过」：这两种读音要读者做的事正相反。
    #[test]
    fn a_figure_the_box_lowered_names_itself_fitted() {
        let gib = |n: u64| n << 30;
        let t = shipped().on_host(HostFacts {
            cores: 4,
            mem_total_bytes: gib(16),
        });
        let origin = Origin {
            dir: "d",
            role: BUILD_GATE_ROLE_BUILDER,
        };
        let host = HostFacts {
            cores: 4,
            mem_total_bytes: gib(16),
        };
        let series = tuning_readings(&t, None, origin, Some(host));
        let floor = series
            .iter()
            .find(|m| m.labels.get(crate::LABEL_INPUT).map(String::as_str) == Some("mem_floor_mib"))
            .expect("mem_floor_mib 没有出现在这一族里");
        assert_eq!(
            floor.labels.get(crate::LABEL_SOURCE).map(String::as_str),
            Some(SOURCE_FITTED)
        );
        // 同一份读法下没被机箱碰过的那几条仍是标定值。
        let calm = series
            .iter()
            .find(|m| m.labels.get(crate::LABEL_INPUT).map(String::as_str) == Some("cpu_calm_pct"))
            .expect("cpu_calm_pct 没有出现在这一族里");
        assert_eq!(
            calm.labels.get(crate::LABEL_SOURCE).map(String::as_str),
            Some(SOURCE_CALIBRATED)
        );
    }

    /// 被运维改过的模型输入要自己说自己是改过的：分不出「标定值」与
    /// 「有人选过」的读数，等于把一个人的判断读成一次测量。
    #[test]
    fn a_model_input_that_differs_from_the_shipped_one_names_itself_configured() {
        // 挑一条不由机器算出来的输入：那两条归 `unmeasured` 管，见下一个测试。
        let cfg = BuildGateConfig {
            cpu_calm_pct: 30.0,
            ..BuildGateConfig::default()
        };
        let tuned = Tuning::from_config(&cfg);
        let origin = Origin {
            dir: "d",
            role: BUILD_GATE_ROLE_BUILDER,
        };
        let series = tuning_readings(&tuned, None, origin, None);
        let calm_chosen = series
            .iter()
            .find(|m| m.labels.get(crate::LABEL_INPUT).map(String::as_str) == Some("cpu_calm_pct"))
            .expect("改过的 cpu_calm_pct 没有出现在这一族里");
        assert_eq!(calm_chosen.value, 30.0);
        assert_eq!(
            calm_chosen
                .labels
                .get(crate::LABEL_SOURCE)
                .map(String::as_str),
            Some(SOURCE_CONFIGURED)
        );
        // 同一份读法下没被改过的那几条仍是标定值：整族都翻成 configured
        // 就等于这个标签什么都没说。
        let untouched = series
            .iter()
            .find(|m| m.labels.get(crate::LABEL_INPUT).map(String::as_str) == Some("io_calm_pct"))
            .expect("io_calm_pct 没有出现在这一族里");
        assert_eq!(
            untouched
                .labels
                .get(crate::LABEL_SOURCE)
                .map(String::as_str),
            Some(SOURCE_CALIBRATED)
        );
    }

    /// 机器读不到时，那两条由机器算出来的输入必须自己说读不到：它们的声明值
    /// 之所以在生效，不是因为它是这台机器的答案，而是因为没人问过这台机器。
    ///
    /// 读成 `calibrated` 说的是反话（这台机器量过，就是这个值），读成
    /// `configured` 则把「没人问过机器」藏进「有人选过」里。
    #[test]
    fn an_input_computed_from_a_host_says_it_when_the_host_could_not_be_read() {
        let origin = Origin {
            dir: "d",
            role: BUILD_GATE_ROLE_BUILDER,
        };
        let shaped = host_shaped_inputs();
        assert_eq!(
            shaped,
            vec!["build_demand_cores", "mem_floor_bytes"],
            "由机器算的输入就是这个集合；它若变了，是 `on_host` 变了"
        );
        // 读数带的是配置里的键（`mem_floor_mib`），上面那个集合是字段名
        // （`mem_floor_bytes`）：翻译一次，别在两个坐标系之间比。
        let shaped_keys: Vec<&str> = model_inputs(&Tuning::shipped())
            .into_iter()
            .filter(|(field, _, _)| shaped.contains(field))
            .map(|(_, key, _)| key)
            .collect();

        let series = tuning_readings(&Tuning::shipped(), None, origin, None);
        for metric in &series {
            let input = metric.labels.get(crate::LABEL_INPUT).map(String::as_str);
            let source = metric.labels.get(crate::LABEL_SOURCE).map(String::as_str);
            let expected = if shaped_keys.contains(&input.unwrap_or_default()) {
                SOURCE_UNMEASURED
            } else {
                SOURCE_CALIBRATED
            };
            assert_eq!(source, Some(expected), "{input:?} 的出处说错了");
        }
    }

    /// 机器读得到时就没有「量不到」这回事：同一个词不能同时出现在两种情形里，
    /// 否则它读起来和没有一样。
    #[test]
    fn a_host_that_was_read_never_reads_as_unmeasured() {
        let origin = Origin {
            dir: "d",
            role: BUILD_GATE_ROLE_BUILDER,
        };
        let host = HostFacts {
            cores: 4,
            mem_total_bytes: 16u64 << 30,
        };
        let series = tuning_readings(&Tuning::shipped(), None, origin, Some(host));
        for metric in &series {
            assert_ne!(
                metric.labels.get(crate::LABEL_SOURCE).map(String::as_str),
                Some(SOURCE_UNMEASURED),
                "机器读到了，就不该有一行说读不到"
            );
        }
    }

    /// 一次测量不换除数。一次构建要么只链了个二进制、要么吃了个冷缓存，
    /// 两个方向都不代表一个工作区的成本，而这个数是一个界的除数。
    #[test]
    fn one_measured_build_never_moves_the_divisor() {
        let declared = 4481u64 << 20;
        let mut samples = VecDeque::from(vec![declared * 3, declared * 3]);
        assert_eq!(settled_build_cost(&samples, declared), None);
        samples.push_back(declared * 3);
        assert_eq!(settled_build_cost(&samples, declared), Some(declared * 3));
    }

    /// 三次互不相同时没有「它们一致」这件事可说，哪怕中位数离声明很远。
    #[test]
    fn measurements_that_disagree_earn_nothing() {
        let declared = 1000u64;
        let samples = VecDeque::from(vec![3000u64, 1000, 9000]);
        assert_eq!(settled_build_cost(&samples, declared), None);
    }

    /// 量出来的数与声明只差一点点时不换：换了也只是把标签从 calibrated 改成
    /// derived，界却跟着噪声上下动——那正是界自己的死区存在的那个方波。
    #[test]
    fn a_measurement_inside_the_dead_band_leaves_the_declaration_alone() {
        let declared = 1000u64;
        let samples = VecDeque::from(vec![1100u64, 1090, 1110]);
        assert_eq!(settled_build_cost(&samples, declared), None);
    }

    /// 采不到数的构建被丢掉，而不是当成 0 参与其中：一个 0 会把中位数拉下来，
    /// 而拉下来的方向恰好是「这台机器上的一次构建更便宜」。
    #[test]
    fn a_build_that_measured_nothing_is_not_a_sample() {
        let declared = 1000u64;
        let samples = VecDeque::from(vec![0u64, 0, 0, 3000, 3000, 3000]);
        assert_eq!(settled_build_cost(&samples, declared), Some(3000));
    }

    /// 三次一致的测量一旦成立，界用的就是量出来的那个数，而这一族读数把
    /// 除数标成 derived——它是这个环自己走出来的，不是谁选的、也不是出厂冻结的。
    #[test]
    fn three_agreeing_builds_move_the_divisor_and_the_label_says_where_it_came_from() {
        let dir = tempfile::tempdir().unwrap();
        let gate = BuildGate::new(&BuildGateConfig {
            lock_dir: dir.path().to_string_lossy().to_string(),
            ..BuildGateConfig::default()
        });
        let declared = Tuning::shipped().build_peak_rss_bytes;
        let (before, measured) = gate.tuning_in_force();
        assert_eq!(measured, None);
        assert_eq!(before.build_peak_rss_bytes, declared);

        let heavier = declared * 2;
        for _ in 0..MEASURED_BUILD_COST_SAMPLES {
            gate.observe_build_peak_rss(heavier);
        }
        let (tuning, measured) = gate.tuning_in_force();
        assert_eq!(measured, Some(heavier));
        assert_eq!(tuning.build_peak_rss_bytes, heavier);

        let origin = Origin {
            dir: "d",
            role: BUILD_GATE_ROLE_BUILDER,
        };
        let series = tuning_readings(&tuning, measured, origin, None);
        let peak = series
            .iter()
            .find(|m| {
                m.labels.get(crate::LABEL_INPUT).map(String::as_str) == Some("build_peak_rss_mib")
            })
            .expect("build_peak_rss_mib 没有出现在这一族里");
        assert_eq!(
            peak.labels.get(crate::LABEL_SOURCE).map(String::as_str),
            Some(SOURCE_DERIVED),
            "量出来的除数必须自己说它是量出来的"
        );
    }

    /// 同一个界用更小的除数算出更多的构建：这一步要证明的是「量出来的数真的
    /// 进了界」，而不只是它进了标签。
    #[test]
    fn a_measured_divisor_changes_the_ceiling_it_is_used_for() {
        // 一个内存刚好紧张、其余都闲的宿主：这样位子上限由内存那一维决定，
        // 换除数就一定会换界，而不是被 cpu 或 io 那两维的钳位吃掉。
        let host = |peak: u64| {
            let mut load = host_with(Tuning {
                build_peak_rss_bytes: peak,
                ..Tuning::shipped()
            });
            // 默认地板是 24 GiB，所以可用的那一格要在地板之上才量得出差：
            // 地板之下两根除数都塌到 1，测的就不是除数了。
            load.pressure.mem_available_bytes = 32 << 30;
            load
        };
        let declared = 4u64 << 30;
        let lighter = 2u64 << 30;
        let declared_ceiling = host(declared).ceiling();
        let measured_ceiling = host(lighter).ceiling();
        assert_eq!(declared_ceiling.1, "memory");
        assert!(
            measured_ceiling.0 > declared_ceiling.0,
            "一个更便宜的构建必须让位子上限更高：{} 对 {}",
            measured_ceiling.0,
            declared_ceiling.0
        );
    }

    /// 一台「什么都不忙、内存充足、没有容器内存上限」的宿主，用给定的那份
    /// 声明读出来。两个用例拿同一个宿主、只换声明，读数的差就只可能来自
    /// 声明本身。
    fn host_with(tuning: Tuning) -> HostLoad {
        HostLoad {
            pressure: Pressure {
                cpu_avg10: 0.0,
                cpu_avg60: 0.0,
                io_avg10: 0.0,
                io_avg60: 0.1,
                mem_avg10: 0.0,
                mem_avg60: 0.0,
                mem_available_bytes: 64 << 30,
                builds_in_flight: 0,
            },
            busy_cores: 0.0,
            sustained_busy_cores: None,
            sustained_cgroup_memory: None,
            cores: 24,
            budget: None,
            disk_free_bytes: None,
            tuning,
            per_build_io: None,
            occupancy_avg60: 0.0,
        }
    }

    /// 一个构建花宿主多少内存，是这套部署声明的，不是写死在推导里的。
    ///
    /// 同一台宿主，只把「一个构建的峰值」翻倍，内存维度就得减半。改动前这
    /// 个数是 `build_gate` 里的一个 `const`，这条断言无从写起：无论谁来调，
    /// 读到的都是同一个答案。
    #[test]
    fn what_one_build_costs_is_the_deployments_to_declare() {
        let memory_dimension = |peak_mib: u64| {
            let cfg = BuildGateConfig {
                build_peak_rss_mib: peak_mib,
                ..BuildGateConfig::default()
            };
            host_with(Tuning::from_config(&cfg))
                .dimensions()
                .into_iter()
                .find(|(name, _)| *name == DIM_MEMORY)
                .map(|(_, value)| value)
                .expect("the memory dimension is always published")
        };
        let shipped_peak_mib = shipped().build_peak_rss_bytes >> 20;
        let base = memory_dimension(shipped_peak_mib);
        let heavier = memory_dimension(shipped_peak_mib * 2);
        assert!(
            (heavier - base / 2.0).abs() < 1e-9,
            "a build that costs twice the memory leaves room for half as many: {base} -> {heavier}"
        );
    }

    /// 声明里的零读作出厂值，而不是把闸门关掉。
    ///
    /// 这十个位置上的零各自会把推导弄坏：除以零的维度、永远算「安静」的宿主、
    /// 一写就过期的预留。配置里一个 0 悄悄关掉闸门，正是配置文件应该让它不可
    /// 能发生的那类失效。
    #[test]
    fn a_zero_declaration_reads_as_the_shipped_reading() {
        let zeroed = BuildGateConfig {
            build_demand_cores: 0.0,
            build_peak_rss_mib: 0,
            mem_floor_mib: 0,
            io_stall_budget_pct: 0.0,
            cpu_calm_pct: 0.0,
            io_calm_pct: 0.0,
            mem_calm_pct: 0.0,
            bound_window_secs: 0,
            cpu_sample_gap_ms: 0,
            reserve_fresh_secs: 0,
            ..BuildGateConfig::default()
        };
        let t = Tuning::from_config(&zeroed);
        let d = shipped();
        assert_eq!(t.build_demand_cores, d.build_demand_cores);
        assert_eq!(t.build_peak_rss_bytes, d.build_peak_rss_bytes);
        assert_eq!(t.mem_floor_bytes, d.mem_floor_bytes);
        assert_eq!(t.io_stall_budget_pct, d.io_stall_budget_pct);
        assert_eq!(t.cpu_calm_pct, d.cpu_calm_pct);
        assert_eq!(t.io_calm_pct, d.io_calm_pct);
        assert_eq!(t.mem_calm_pct, d.mem_calm_pct);
        assert_eq!(t.bound_window, d.bound_window);
        assert_eq!(t.cpu_sample_gap, d.cpu_sample_gap);
        assert_eq!(t.reserve_fresh, d.reserve_fresh);
    }
    use super::*;
    use std::fs;

    fn gate(dir: &Path, slots: usize, wait_secs: u64) -> Arc<BuildGate> {
        Arc::new(BuildGate::new(&BuildGateConfig {
            enabled: true,
            max_concurrent: slots,
            wait_secs,
            lock_dir: dir.to_string_lossy().into_owned(),
            ..BuildGateConfig::default()
        }))
    }

    #[test]
    fn the_site_build_per_job_memory_budget_follows_the_calibrated_build_cost() {
        let base = job_peak_mib_for(4481, 4.1);
        assert_eq!(base, 1093);
        assert!(job_peak_mib_for(8962, 4.1) > base);
        assert!(job_peak_mib_for(4481, 8.2) < base);
        assert_eq!(job_peak_mib_for(0, 4.1), 0);
        assert_eq!(job_peak_mib_for(4481, 0.0), 0);
    }

    // proves: changeVerification.cargoBuildJobs
    /// 编译宽度是宿主核数与单构建需求的函数：同样的机器上需求变大，宽度变小；
    /// 机器变小，宽度也变小；宽度不会超过核数，也不会小于一；量不到时不出数，
    /// 由调用方落回声明——不猜一个宽度。
    #[test]
    fn cargo_jobs_follow_the_measured_cores_and_build_demand() {
        assert_eq!(cargo_jobs_for(24.0, 4.1), Some(5));
        assert_eq!(cargo_jobs_for(24.0, 8.0), Some(3));
        assert_eq!(cargo_jobs_for(8.0, 8.0), Some(1));
        assert_eq!(cargo_jobs_for(8.0, 0.5), Some(8), "宽度不超过核数");
        assert_eq!(cargo_jobs_for(1.0, 4.1), Some(1), "一个构建至少一个 job");
        for (cores, demand) in [
            (0.0, 4.1),
            (f64::NAN, 4.1),
            (24.0, 0.0),
            (24.0, -1.0),
            (24.0, f64::INFINITY),
        ] {
            assert_eq!(cargo_jobs_for(cores, demand), None, "{cores}/{demand}");
        }
    }

    /// 每个窗口重算一次宽度并让求值计数往上走：宽度可以几天不变，但「这个回路
    /// 还在算」只能由计数回答。读数面同时带着宽度与计数。
    #[tokio::test]
    async fn the_cargo_width_is_recomputed_every_window_and_published() {
        let dir = tempfile::tempdir().unwrap();
        let mut gate = BuildGate::new(&BuildGateConfig {
            enabled: true,
            lock_dir: dir.path().to_string_lossy().into_owned(),
            ..BuildGateConfig::default()
        });
        gate.tuning.build_demand_cores = 4.0;
        gate.derive_cargo_jobs(24.0);
        assert_eq!(gate.job_width.load(Ordering::Relaxed), 6);
        gate.derive_cargo_jobs(16.0);
        assert_eq!(gate.job_width.load(Ordering::Relaxed), 4);
        assert_eq!(gate.job_width_evaluations.load(Ordering::Relaxed), 2);

        let identity = String::new();
        let series = readings(
            0,
            0,
            0,
            DIM_NONE,
            Counters::default(),
            Origin {
                dir: &identity,
                role: BUILD_GATE_ROLE_BUILDER,
            },
            0,
            gate.job_width.load(Ordering::Relaxed),
            gate.job_width_evaluations.load(Ordering::Relaxed),
        );
        // 这条序列带的就是闸门那一族固定的 `role` 标签（builder / control-plane），
        // 宽度按进程角色分开读，不另起一套标签。
        assert_eq!(crate::LABEL_ROLE, "role");
        let width = series
            .iter()
            .find(|m| m.name == BUILD_GATE_CARGO_JOBS)
            .expect("width series");
        assert_eq!(width.value, 4.0);
        let evaluations = series
            .iter()
            .find(|m| m.name == BUILD_GATE_CARGO_JOBS_EVALUATIONS_TOTAL)
            .expect("evaluation series");
        assert_eq!(evaluations.value, 2.0);
    }

    /// The outside-io reading counts one situation and nothing near it.
    ///
    /// Four of the five cases below are the near misses, and each of them is a
    /// way the reading could look right while saying something else: a build
    /// running makes the pressure the gate's own (it is the answer to "why is
    /// the disk busy", not "why is the disk busy with nothing of mine on it"),
    /// a quiet disk is an idle host, and a kernel with no `full` line is a host
    /// nobody can ask. Only the first case is the defect this series exists to
    /// make visible. The last case is the cap: one sample is one minute of
    /// kernel average however long the gap before it was.
    #[test]
    fn the_outside_io_reading_counts_only_windows_with_nothing_building() {
        let window = Duration::from_secs(90);
        let calm = 1.0;

        assert_eq!(
            io_outside_credit(0, window, calm, Some(46.5)),
            Some(IO_SAMPLE_HORIZON),
            "盘堵着、一个构建都没有：记满，但一次采样最多只管它自己那一分钟"
        );
        assert_eq!(
            io_outside_credit(0, Duration::from_secs(15), calm, Some(46.5)),
            Some(Duration::from_secs(15)),
            "两次看之间只有十五秒，就只记十五秒"
        );
        assert_eq!(
            io_outside_credit(1, window, calm, Some(46.5)),
            None,
            "有一台构建在跑就不算「门外」，哪怕它不是本进程放的"
        );
        assert_eq!(
            io_outside_credit(0, window, calm, Some(0.4)),
            None,
            "盘不堵的时候，没有构建在跑只是一台闲着的机器"
        );
        assert_eq!(
            io_outside_credit(0, window, calm, None),
            None,
            "内核没有 full 行是量不了，不许记成堵、也不许记成不堵"
        );
    }

    /// A build has to be runnable from a spawned task, or the call sites cannot
    /// hold their slot across an await point.
    #[test]
    fn a_permit_can_be_held_across_an_await() {
        fn assert_send<T: Send>() {}
        assert_send::<BuildPermit>();
        assert_send::<Arc<BuildGate>>();
    }

    /// The gate bounds every builder on the host, not only the one that made the
    /// directory: a second builder that cannot create a lock file cannot ask for
    /// a slot at all.
    #[test]
    fn the_gate_directory_is_opened_to_every_builder() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gate");

        // The case that matters is the one on a host that has already run a
        // build: the directory exists, owned by whoever ran first, and the mode
        // is whatever the umask gave. Installing the gate has to leave it usable
        // by the next builder, whatever user that is.
        fs::create_dir_all(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();

        let _ = gate(&path, 1, 0);

        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o7777;
        assert_eq!(
            mode, GATE_DIR_MODE,
            "a directory that predates the gate keeps its old mode, and only the builder that created it can take a slot"
        );
    }

    /// The holder's name and the claim on the next build are written by whoever
    /// holds the file, which is not always whoever created it.
    #[test]
    fn a_gate_file_is_writable_by_the_builder_that_opens_it() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CLAIM_FILE);

        let held = open_gate_file(&path, true).unwrap();

        let mode = held.metadata().unwrap().permissions().mode() & 0o7777;
        assert_eq!(
            mode, GATE_FILE_MODE,
            "the file a build holds is one only its creator can write, so the next builder on the host cannot record that it is holding it"
        );
    }

    /// The other writer of these files is the one that writes by *path* -- the
    /// bound, and the claim on the next build -- and it goes through a temporary
    /// file and a rename. That path has to land the same mode, and it did not:
    /// the file was made under the process's umask, so the cluster's copy was
    /// readable by the host and not writable by it, and a host build could read
    /// the gate and never claim a turn on it.
    #[test]
    fn a_gate_file_written_by_path_lands_the_shared_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(RESERVE_FILE);

        write_gate_file(&path, "host build\t1791783276\n").unwrap();

        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o7777;
        assert_eq!(
            mode, GATE_FILE_MODE,
            "the claim on the next build is rewritten by every later asker, so a mode from the umask leaves all but the first unable to ask"
        );
        // The temporary file must not survive the rename: one left beside the
        // gate's files is neither a slot nor a claim, and the reader that walks
        // the directory would find a name it has no meaning for.
        let leftovers: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with('.'))
            .collect();
        assert!(
            leftovers.is_empty(),
            "temporary files left behind: {leftovers:?}"
        );
    }

    /// The reading the bound's claim is checked against counts every builder,
    /// and it is read from the locks rather than from what the builders report.
    #[tokio::test]
    async fn the_occupied_count_sees_a_lock_this_process_did_not_take() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 0);

        assert_eq!(occupied(&gate).await, 0, "nothing is running yet");

        // A slot held by anyone at all, taken the way another builder on the
        // host would take it: by locking the file, without this process knowing.
        let slot = file_lock(&dir.path().join("slot-0.lock"), libc::LOCK_EX).unwrap();
        assert_eq!(
            occupied(&gate).await,
            1,
            "a build this process never admitted is a build the host is carrying"
        );

        drop(slot);
        assert_eq!(occupied(&gate).await, 0);
    }

    async fn occupied(gate: &Arc<BuildGate>) -> usize {
        gate.collect_metrics("D5")
            .await
            .unwrap()
            .iter()
            .find(|m| m.name == BUILD_GATE_OCCUPIED)
            .map(|m| m.value as usize)
            .expect("the gate publishes the occupied count on every scrape")
    }

    #[tokio::test]
    async fn a_gate_admits_only_as_many_builds_as_it_has_slots() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 0);

        let first = gate.try_acquire("first").await.unwrap();
        assert!(first.held());
        assert!(
            gate.try_acquire("second").await.is_err(),
            "a second build must not start while the only slot is taken"
        );

        drop(first);
        let third = gate.try_acquire("third").await.unwrap();
        assert!(third.held(), "dropping a permit frees its slot");
    }

    /// The self-replacement path has no next round to come back on: it stages a
    /// binary and then execs the process image away. A refusal there leaves the
    /// staged binary unswitched until some unrelated change asks again, so it
    /// waits instead -- and it has to claim the next build while it waits, or a
    /// build arriving in the gap the running one leaves takes the field first
    /// and this wait never ends.
    #[tokio::test]
    async fn an_exclusive_wait_takes_the_field_once_the_build_leaves() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 0);
        let running = gate.try_acquire("a change verification").await.unwrap();

        let waiter = {
            let gate = Arc::clone(&gate);
            tokio::spawn(async move {
                gate.await_exclusive("self-exec switch", Duration::from_secs(30))
                    .await
            })
        };
        tokio::time::sleep(POLL_INTERVAL * 2).await;
        assert!(
            !waiter.is_finished(),
            "a build holds the field, so the switch cannot have taken it"
        );
        assert_eq!(
            gate.reservation().map(|(what, _)| what).as_deref(),
            Some("self-exec switch"),
            "a wait that cannot take the field claims the next build"
        );
        assert!(
            gate.try_acquire("an arrival").await.is_err(),
            "an arrival must not take the build a waiting switch claimed"
        );

        drop(running);
        let field = waiter
            .await
            .unwrap()
            .expect("the wait ends when the build it was waiting for leaves");
        assert!(field.held(), "the switch holds the field after the wait");
        assert!(
            gate.try_acquire("an arrival").await.is_err(),
            "builds stay out for as long as the switch holds the field"
        );

        drop(field);
        assert!(
            gate.try_acquire("an arrival").await.is_ok(),
            "releasing the switch releases the field"
        );
    }

    /// A claim is kept fresh by being rewritten, so a holder that builds and
    /// then claims again is fresh forever. On 2026-10-20 the host's clippy
    /// producer did exactly that every twenty seconds while the mainline
    /// deployer stood down on fourteen rounds in a row and never got the slot.
    /// A holder that has been served since another work first stood down is
    /// holding the turn for itself, and the turn moves.
    #[tokio::test]
    async fn a_claim_held_by_a_work_that_was_served_since_does_not_outlast_the_work_that_waits() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 0);
        assert!(gate.reserve_build_field("host build"));

        assert!(
            !gate.reserve_build_field("mainline advance"),
            "the first stand-down is the work that asked first taking its turn"
        );

        // The holder is served: it takes the slot, builds, and lets go.
        let permit = gate.acquire("host build").await.expect("the slot is free");
        drop(permit);
        assert!(
            gate.reserve_build_field("host build"),
            "the holder renews its claim after its build"
        );

        assert!(
            gate.reserve_build_field("mainline advance"),
            "a holder served after this work first stood down has had its turn, so the \
             turn is the waiting work's"
        );
        assert_eq!(
            gate.reservation().map(|(holder, _)| holder),
            Some("mainline advance".to_string()),
            "the claim has to name the work that now owns the turn"
        );
    }

    /// The other half: without a service to point at, standing down is not a
    /// grievance and the claim is honoured. A rule that took over on elapsed
    /// time alone would make a claim meaningless -- whoever asked last would
    /// own the next build.
    #[tokio::test]
    async fn a_claim_is_honoured_while_its_holder_has_not_been_served_since() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 0);
        assert!(gate.reserve_build_field("host build"));

        for round in 0..5 {
            assert!(
                !gate.reserve_build_field("mainline advance"),
                "round {round}: the holder has not been served since, so the turn is not this \
                 work's to take"
            );
        }
        assert_eq!(
            gate.reservation().map(|(holder, _)| holder),
            Some("host build".to_string()),
            "the claim still names the work that asked first"
        );
    }

    /// A renewal keeps the claim's age, so the freshness window is dated from
    /// the ask that went unanswered rather than from the last rewrite.
    ///
    /// The window is the only thing that lets a build past a claim nobody takes
    /// -- everything else honours it, and a holder that rewrites the line while
    /// being refused keeps it fresh forever. On 2026-11-05 the build-cache
    /// sweep did exactly that: eleven walks in a row found a build running,
    /// each wrote its claim again 260s after the last, and the mainline stood
    /// down on every round from 10:24 while the host rolled nothing.
    #[tokio::test]
    async fn a_renewed_claim_keeps_the_age_of_the_ask_it_answers() {
        let dir = tempfile::tempdir().unwrap();
        let gate = Arc::new(BuildGate::new(&BuildGateConfig {
            enabled: true,
            max_concurrent: 1,
            wait_secs: 0,
            reserve_fresh_secs: 60,
            lock_dir: dir.path().to_string_lossy().into_owned(),
            ..BuildGateConfig::default()
        }));
        // A claim that has stood for most of its window, written by the work
        // that now renews it. Half the window leaves room for the renewal to
        // still be honoured while making the date it carries unmistakable.
        let aged = unix_now() - 30;
        std::fs::write(
            dir.path().join(RESERVE_FILE),
            format!("build-cache-reclaim\t{aged}\n"),
        )
        .unwrap();

        assert!(
            gate.reserve_build_field("build-cache-reclaim"),
            "a holder renewing its own claim keeps its place in the queue"
        );
        assert_eq!(
            gate.reservation().map(|(_, since)| since),
            Some(aged),
            "the renewal restarted the window, so a work that never gets in can hold the \
             field off for as long as it keeps asking"
        );

        // The other half, on the same reading: a claim that has stood past the
        // window is no claim at all, which is what the date above is for.
        std::fs::write(
            dir.path().join(RESERVE_FILE),
            format!("build-cache-reclaim\t{}\n", unix_now() - 61),
        )
        .unwrap();
        assert_eq!(
            gate.reservation(),
            None,
            "a claim past the freshness window still held the next build"
        );
    }

    /// The budget belongs to the caller: only it knows how long its work can
    /// wait. Running out is a refusal, not a silent permit -- a switch that
    /// believed it was alone and was not is the failure this guards.
    #[tokio::test]
    async fn an_exclusive_wait_gives_up_when_its_budget_runs_out() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 0);
        let running = gate.try_acquire("a change verification").await.unwrap();

        let refused = gate
            .await_exclusive("self-exec switch", Duration::ZERO)
            .await
            .expect_err("the field is held, and the budget has no room to wait");
        let text = refused.to_string();
        assert!(
            text.contains("self-exec switch") && text.contains("\"a change verification\""),
            "a refusal has to name the switch that asked and the build that held it, got: {text}"
        );
        drop(running);
    }

    /// An exclusion is not a build, so it never read the claim on the next
    /// build -- and on 2026-10-19 it took the field the mainline had claimed
    /// and held it for minutes while that work waited. It stands down now, but
    /// only for a bounded run of turns: a walk that always yields never takes
    /// the reading it exists for.
    #[tokio::test]
    async fn an_exclusion_stands_down_for_a_claim_on_the_next_build_but_only_for_its_turns() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 0);
        gate.reserve_build_field("mainline advance");

        for turn in 1..=WALK_YIELD_LIMIT {
            let refused = gate
                .try_acquire_exclusive("a change verification")
                .await
                .expect_err("the next build belongs to another work");
            let text = refused.to_string();
            assert!(
                text.contains("mainline advance") && text.contains("a change verification"),
                "a stand-down has to name who asked and who it stood down for, got: {text}"
            );
            assert_eq!(gate.walk_yields(), u64::from(turn));
        }
        assert_eq!(
            gate.walk_over_reservation(),
            0,
            "the claim is honoured for as many turns as the bound allows"
        );

        let field = gate
            .try_acquire_exclusive("a change verification")
            .await
            .expect("a walk that has stood down for its turns takes the field");
        assert!(field.held());
        assert_eq!(gate.walk_over_reservation(), 1);

        let events = gate.drain_events();
        let yields: Vec<_> = events
            .iter()
            .filter(|e| e.subject == "build_gate.walk")
            .collect();
        assert_eq!(
            yields.len(),
            WALK_YIELD_LIMIT as usize + 1,
            "every turn has to leave a row in the account: {events:?}"
        );
        assert_eq!(yields[0].outcome, ResourceEventOutcome::Deferred);
        assert_eq!(
            yields.last().unwrap().outcome,
            ResourceEventOutcome::Applied,
            "the last row says the field was taken, not that the walk waited again"
        );
        assert_eq!(yields[0].detail["reserved_by"], "mainline advance");
        assert_eq!(
            yields.last().unwrap().detail["took_the_field"],
            true,
            "who the reservation named has to survive into the account: {:?}",
            yields.last().unwrap().detail
        );
    }

    /// The bound counts one unbroken run of stand-downs. A walk that has taken
    /// the field starts over, and a claim the walk made for itself is not
    /// something it stands down for -- otherwise a lifetime total would let
    /// every walk through however recently it had yielded.
    #[tokio::test]
    async fn a_walks_run_of_stand_downs_starts_over_once_it_has_taken_the_field() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 0);
        gate.reserve_build_field("mainline advance");

        for _ in 0..WALK_YIELD_LIMIT {
            assert!(gate
                .try_acquire_exclusive("a change verification")
                .await
                .is_err());
        }
        let field = gate
            .try_acquire_exclusive("a change verification")
            .await
            .unwrap();
        drop(field);

        assert!(
            gate.try_acquire_exclusive("a change verification")
                .await
                .is_err(),
            "the run of yields starts over, so the walk stands down again"
        );
        assert_eq!(gate.walk_yields(), u64::from(WALK_YIELD_LIMIT) + 1);
        assert_eq!(gate.walk_over_reservation(), 1);
    }

    /// The two endings of a walk are a reading of their own, against the work
    /// that did it and not against the work that held the claim.
    ///
    /// The account already told them apart one event at a time; what was
    /// missing was the population -- how often a claim protected the work that
    /// asked, and how often it was overruled after its turns -- and that is
    /// what a log that rotates cannot answer.
    #[tokio::test]
    async fn the_two_endings_of_a_walk_are_published_per_asker_and_outcome() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 0);
        gate.reserve_build_field("mainline advance");

        for _ in 0..WALK_YIELD_LIMIT {
            assert!(
                gate.try_acquire_exclusive("change verification")
                    .await
                    .is_err(),
                "the next build belongs to another work"
            );
        }
        let field = gate
            .try_acquire_exclusive("change verification")
            .await
            .expect("a walk that has stood down for its turns takes the field");
        drop(field);

        let published = gate.collect_metrics("D5").await.unwrap();
        let row = |asker: &str, outcome: &str| -> Option<f64> {
            published
                .iter()
                .find(|m| {
                    m.name == BUILD_GATE_WALK_YIELD_TOTAL
                        && m.labels.get(crate::LABEL_ASKER).map(String::as_str) == Some(asker)
                        && m.labels.get(crate::LABEL_OUTCOME).map(String::as_str) == Some(outcome)
                })
                .map(|m| m.value)
        };
        assert_eq!(
            row("change_verification", "yielded"),
            Some(f64::from(WALK_YIELD_LIMIT)),
            "every turn the walk stood down is one count under the work that did it"
        );
        assert_eq!(
            row("change_verification", "took_over"),
            Some(1.0),
            "the field taken after the turns is the other ending, not more of the first"
        );
        assert_eq!(
            row("mainline_advance", "yielded"),
            Some(0.0),
            "the row belongs to the walk, not to the work whose claim it met"
        );
        assert_eq!(
            row("mainline_advance", "took_over"),
            Some(0.0),
            "a work that never took the field over a claim has no takeover to report"
        );
    }

    /// Every site in this crate that replaces the process image first takes
    /// the build field.
    ///
    /// The hazard is an *order*, not a function: the switcher lives in a lower
    /// crate that cannot reach this gate, so the order can only be enforced
    /// where the switch is called. A third call site that forgets the wait
    /// reintroduces the truncation in a place no other test looks, and it will
    /// look correct until the one round where a build is in flight.
    #[test]
    fn every_switch_in_this_crate_waits_for_the_build_field() {
        // Built in two pieces so this scan does not find its own needle.
        let needle = concat!("switch_and_", "restart()");
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut sites = 0;
        for path in rust_files(&root) {
            let text = fs::read_to_string(&path).unwrap();
            for (at, _) in text.match_indices(needle) {
                // A comment quoting the needle is not a call -- this scan's own
                // explanation does. Counting it made the check below depend on
                // how close the nearest real wait happened to be, so it passed
                // on borrowed proximity until an unrelated test moved it away.
                let line_start = text[..at].rfind('\n').map_or(0, |i| i + 1);
                if text[line_start..at].trim_start().starts_with("//") {
                    continue;
                }
                // Only a call: `foo.switch_and_restart()` ends with a dot or a
                // receiver, a declaration has none and the needle would not
                // contain `()` there anyway.
                let before = &text[..at];
                let window: Vec<&str> = before.lines().rev().take(80).collect();
                assert!(
                    window.iter().any(|line| line.contains("await_exclusive")),
                    "{}: this switch does not wait for the build field -- an exec \
                     here kills whatever build is in flight and leaves its lock behind",
                    path.display()
                );
                sites += 1;
            }
        }
        assert!(
            sites >= 2,
            "the scan found {sites} switch sites in this crate; it is meant to see \
             the auto-deploy and the admin paths, so it is looking in the wrong place"
        );
    }

    fn rust_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()) {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    out.push(path);
                }
            }
        }
        out
    }

    /// A refusal used to name only the caller that was turned away, which says
    /// nothing about why: the permission carries no identity, so answering "who
    /// has it" meant a `ps` inside the container. The holder writes its own name
    /// into the slot it locked, and the refusal reads it back.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_refusal_names_the_work_holding_the_slot() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 0);

        let held = gate.try_acquire("change verification").await.unwrap();
        let refused = gate
            .try_acquire("mainline advance")
            .await
            .expect_err("the only slot is taken");
        let text = refused.to_string();
        assert!(
            text.contains("mainline advance") && text.contains("\"change verification\""),
            "a refusal has to name the requester and the holder, got: {text}"
        );

        drop(held);
    }

    /// The hold as a value, not only as a sentence inside a refusal: a refusal
    /// exists only for an ask that was made while the hold was in force, and the
    /// starved case is the one where the waiter stopped asking. Published at
    /// scrape time so it can be read long after the last refusal.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_held_slot_publishes_its_holder_and_its_tenure() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 0);

        let held = gate.try_acquire("change verification").await.unwrap();
        let metrics = gate.collect_metrics("D5").await.unwrap();
        let row = metrics
            .iter()
            .find(|m| m.name == BUILD_GATE_HOLDER_SECONDS)
            .expect("a taken slot is a hold, and a hold names its holder");
        assert_eq!(
            row.labels.get(crate::LABEL_WHAT).map(String::as_str),
            Some("change verification"),
            "the holder's own words, not a label from a closed set"
        );
        assert_eq!(
            row.labels.get(crate::LABEL_SLOT).map(String::as_str),
            Some("0"),
            "which slot the hold is on"
        );
        assert!(row.value >= 0.0, "tenure is seconds since the claim");

        drop(held);
        let after = gate.collect_metrics("D5").await.unwrap();
        assert!(
            !after.iter().any(|m| m.name == BUILD_GATE_HOLDER_SECONDS),
            "a free slot has no holder to publish"
        );
    }

    /// The record outlives the holder: a process that dies leaves the line it
    /// wrote while the kernel releases the lock. Reporting that line would make
    /// every later refusal blame work that finished long ago, so the lock is
    /// asked whether the record still has a subject.
    #[cfg(unix)]
    #[test]
    fn a_record_left_by_a_departed_holder_is_not_named() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("slot-0.lock"),
            b"4242\t1700000000\tchange verification\n",
        )
        .unwrap();

        let report = holder_report(dir.path(), 1);
        assert!(
            !report.contains("change verification"),
            "a lock nobody holds has no holder to name, got: {report}"
        );
        assert!(report.contains("none of them named"), "got: {report}");
    }

    /// An exclusion has to exclude *builds*, and one slot does not do that: the
    /// gate admits as many builds as it has slots, so a holder of one keeps the
    /// others out only while that count happens to be one. This is the promise
    /// the two callers that take the gate to keep builds away were relying on
    /// without saying so, and it is why it takes every slot.
    #[tokio::test]
    async fn an_exclusion_keeps_every_build_out_even_where_several_may_run() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 3, 0);

        let excluding = gate
            .try_acquire_exclusive("sweeping the build cache")
            .await
            .unwrap();
        assert!(excluding.held(), "an exclusion holds its slots");
        for name in ["a build that starts now", "and another"] {
            assert!(
                gate.try_acquire(name).await.is_err(),
                "{name} must not start while builds are excluded"
            );
        }
        assert_eq!(
            reading(&gate, BUILD_GATE_EXCLUDED).await,
            1.0,
            "the exclusion is readable while it lasts"
        );

        drop(excluding);
        assert_eq!(
            reading(&gate, BUILD_GATE_EXCLUDED).await,
            0.0,
            "it stops being an exclusion when it is released"
        );
        assert!(
            gate.try_acquire("after the sweep").await.is_ok(),
            "every slot comes back"
        );
    }

    /// An exclusion is not a build, so it must not be counted as one. The
    /// in-flight gauge and the held readings answer "how busy is this host
    /// building", and a sweep or a registry restart folded into them would read
    /// as a build that occupied the host for as long as it ran — which is the
    /// reading the bound itself is sized from.
    #[tokio::test]
    async fn an_exclusion_is_not_counted_as_a_build_that_ran() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 2, 0);

        let excluding = gate
            .try_acquire_exclusive("restarting the registry")
            .await
            .unwrap();
        assert_eq!(
            reading(&gate, BUILD_GATE_IN_FLIGHT).await,
            0.0,
            "no build is running while a sweep holds every slot"
        );
        drop(excluding);
        assert_eq!(
            reading(&gate, BUILD_GATE_ACQUIRED_TOTAL).await,
            0.0,
            "the exclusion did not take a slot as a build"
        );
        assert_eq!(
            reading(&gate, BUILD_GATE_HELD_MS_TOTAL).await,
            0.0,
            "and it did not hold the host the way a build does"
        );
    }

    /// A refusal has to take nothing. The exclusion asks for one file and either
    /// has it or does not, so there is no partial hold to leave behind — and the
    /// slot a build is holding is not what decides it, because the exclusion is
    /// not asking for slots.
    #[tokio::test]
    async fn an_exclusion_that_cannot_take_the_field_takes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 3, 0);
        // A build running: it holds the field, and its slot is not the point.
        let running = gate.try_acquire("a build that is running").await.unwrap();
        assert!(running.held());

        let refused = gate.try_acquire_exclusive("sweeping the build cache").await;
        assert!(
            refused.is_err(),
            "a build holds the field, so builds cannot be excluded"
        );
        assert_eq!(
            reading(&gate, BUILD_GATE_EXCLUDED).await,
            0.0,
            "an exclusion that was refused is not an exclusion that is in force"
        );
        assert_eq!(
            refused_reading(&gate).await,
            0.0,
            "no build was refused a slot here: an exclusion that could not be taken is not a build turned away"
        );
        drop(running);
        assert!(
            gate.try_acquire_exclusive("sweeping the build cache")
                .await
                .is_ok(),
            "once the build is out, the field is the sweep's"
        );
    }

    /// A cache sweep that cannot take the field claims no turn on the next one.
    ///
    /// A sweep's work is deferrable: a cache a while over its cap loses no
    /// build. The work it would stand in front of produces the artifact. 实测
    /// 2026-11-07 on this host: the sweep claimed the next build on every walk
    /// for eighty minutes, the mainline advance stood down on eight rounds (six
    /// `waited_out`, two `queue_ahead`) with mainline CI green, and nothing
    /// rolled -- while 本机实测 2026-11-07：the sweep had already reclaimed 26 GB. The
    /// other half is the same reading: a build-side asker refused while a build
    /// runs does claim that turn, because the claim is what keeps back-to-back
    /// builds from starving it -- and `WALK_YIELD_LIMIT` still lets the sweep
    /// take the field over such a claim after two yields.
    #[tokio::test]
    async fn a_refused_sweep_claims_no_turn_on_the_next_build() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 0);
        let running = gate.try_acquire("a build that is running").await.unwrap();

        let refused = gate.try_acquire_exclusive(BUILD_CACHE_RECLAIM_ASKER).await;
        assert!(refused.is_err(), "a build holds the field");
        assert_eq!(
            gate.reservation().map(|(holder, _)| holder),
            None,
            "a refused sweep claimed the next build; the work it stands in front of is the \
             one that produces the artifact, and the sweep comes back on its own walk"
        );
        drop(running);

        // The build-side half: the same refusal does claim the turn there.
        let running = gate.try_acquire("a build that is running").await.unwrap();
        let refused = gate.try_acquire_exclusive("mainline advance").await;
        assert!(refused.is_err(), "a build holds the field");
        assert_eq!(
            gate.reservation().map(|(holder, _)| holder),
            Some("mainline advance".to_string()),
            "a build-side asker refused while a build runs has to claim the next build, or \
             back-to-back builds starve it"
        );
        drop(running);
    }

    /// The exclusion is a promise about *builds*, and it has to hold at every
    /// bound. As a take of every slot it held only while the bound was one, and
    /// the bound is now something the host decides, so the promise cannot be a
    /// property of how many slots there are.
    #[tokio::test]
    async fn an_exclusion_holds_the_field_whatever_the_bound_is() {
        let dir = tempfile::tempdir().unwrap();
        // A bound the host has no say in, well above one.
        let gate = Arc::new(BuildGate::new(&BuildGateConfig {
            enabled: true,
            max_concurrent: 8,
            wait_secs: 0,
            lock_dir: dir.path().to_string_lossy().into_owned(),
            ..BuildGateConfig::default()
        }));
        let excluding = gate
            .try_acquire_exclusive("restarting the registry")
            .await
            .unwrap();
        for name in ["a build that starts now", "and another"] {
            assert!(
                gate.try_acquire(name).await.is_err(),
                "{name} must not start while builds are excluded"
            );
        }
        assert!(excluding.held());
    }

    /// Every dimension is a count of builds: what is left of it, divided by what
    /// one build demands. The tightest is the answer, and which one it was is
    /// part of the reading — a bound of one on a saturated disk is a different
    /// fact from a bound of one on a full host.
    #[test]
    fn the_ceiling_is_the_tightest_dimension() {
        let load = |cpu: f64, io60: f64, mem_available: u64| HostLoad {
            pressure: Pressure {
                cpu_avg10: 0.0,
                cpu_avg60: cpu,
                io_avg10: 0.0,
                io_avg60: io60,
                mem_avg10: 0.0,
                mem_avg60: 0.0,
                mem_available_bytes: mem_available,
                builds_in_flight: 0,
            },
            busy_cores: 0.0,
            sustained_busy_cores: None,
            sustained_cgroup_memory: None,
            cores: 24,
            budget: None,
            disk_free_bytes: None,
            tuning: shipped(),
            per_build_io: None,
            occupancy_avg60: 0.0,
        };
        let plenty = 64 * 1024 * 1024 * 1024;
        // Derived rather than written out: this is the cpu dimension's own
        // arithmetic, and a second copy of the answer here would only be a place
        // for it to go stale the next time the per-build demand is re-measured.
        let cpu_bound = (24.0 / shipped().build_demand_cores).floor() as usize;

        assert_eq!(
            load(0.0, 0.1, plenty).ceiling(),
            (cpu_bound, DIM_CPU),
            "a quiet host is bounded by what its cores can run: 24 cores over {} each",
            shipped().build_demand_cores
        );
        assert_eq!(
            load(0.0, shipped().io_stall_budget_pct, plenty).ceiling(),
            (1, DIM_IO),
            "a device showing the whole stall budget absorbs one build"
        );
        assert_eq!(
            load(0.0, 0.1, shipped().mem_floor_bytes).ceiling(),
            (1, DIM_MEMORY),
            "memory down to the floor leaves room for one build, not zero"
        );
        assert_eq!(
            load(
                0.0,
                shipped().io_stall_budget_pct * 3.0,
                shipped().mem_floor_bytes
            )
            .ceiling(),
            (1, DIM_MEMORY),
            "the floor is a report about memory, not about the disk: whichever is tighter is named"
        );
        assert_eq!(
            load(0.0, shipped().io_stall_budget_pct / 2.0, plenty).ceiling(),
            (2, DIM_IO),
            "half the stall budget spent means the device is absorbing two builds"
        );
    }

    /// 读数骑在整数上时，界不动。
    ///
    /// 这一条钉的是那 2,682 次翻转的成因：io 这个维度按「预算除以当前的停顿」
    /// 回答，而停顿是那台机器上正在跑的构建自己造成的——一次构建在跑时 `io some
    /// avg60` 是 30-58%，没人在跑时不到 1%。于是同一个窗口里，刚放出去两条构建
    /// 的下一个窗口读到的就是「只够一条」，两条跑完的下一个窗口又读到「够五条」。
    /// 界的窗口是一分钟，构建是几十分钟，所以界跟着每一次读数走就是一条方波。
    ///
    /// 下降要走出死区（一个构建的 15%）才认：1.9 落在 2 下面，但离得不够远，
    /// 界留在 2；掉到 1.5 才真的回到 1。上升不动——量到几就是几，这样一台真有余量
    /// 的机器第一个窗口就长上去，读数钉在整数上也压不住它。
    #[test]
    fn a_reading_that_straddles_an_integer_does_not_move_the_bound() {
        let load = |io_factor: f64| HostLoad {
            pressure: Pressure {
                cpu_avg10: 0.0,
                cpu_avg60: 0.0,
                io_avg10: 0.0,
                io_avg60: shipped().io_stall_budget_pct / io_factor,
                mem_avg10: 0.0,
                mem_avg60: 0.0,
                mem_available_bytes: 64 * 1024 * 1024 * 1024,
                builds_in_flight: 0,
            },
            busy_cores: 0.0,
            sustained_busy_cores: None,
            sustained_cgroup_memory: None,
            cores: 24,
            budget: None,
            disk_free_bytes: Some(1 << 40),
            tuning: shipped(),
            per_build_io: None,
            occupancy_avg60: 0.0,
        };
        // 没有上一拍可依：量到几就是几。
        assert_eq!(load(1.9).ceiling_held_since(0).0, 1);
        // 上升到 2：不设死区，第一个窗口就认。
        assert_eq!(load(2.1).ceiling_held_since(1).0, 2);
        // 骑在整数上：1.9 离 2 不到 0.15，界留在 2 —— 这一行就是那 2,682 次翻转里的
        // 每一次，加进死区之后一次都不再发生。
        assert_eq!(
            load(1.9).ceiling_held_since(2).0,
            2,
            "a reading inside the dead band is the same host as the one that was just measured"
        );
        // 真的掉下去了才回：1.5 离 2 有半个构建，够远。
        assert_eq!(
            load(1.5).ceiling_held_since(2).0,
            1,
            "the band delays a fall, it does not cancel one"
        );
        // 一条方波：两个窗口来回骑，界不跟着摆。
        for _ in 0..4 {
            assert_eq!(load(2.1).ceiling_held_since(1).0, 2);
            assert_eq!(load(1.9).ceiling_held_since(2).0, 2);
        }
    }

    /// 宿主没变、闸门自己放出去的构建多了几条，界的答案必须一样。
    ///
    /// 这是收敛的判据本身，不是某一种修法：每条构建的代价都如实记进读数里
    /// （忙核 = 需求核数、可用内存 = 扣掉峰值、io 停顿 = 它自己那份），变的只有
    /// 在飞的条数 n。
    ///
    /// 没有这一条时：cpu / 内存 / cgroup 把「还剩多少」当成「一共有多少」回答，
    /// 每放出一条构建，界就少一条；界再落回它，闸门当天把刚发出去的槽又收回来。
    /// 十天的实测是每天 231–409 次移动、间隔中位数 148 秒，而窗口是 60 秒。
    #[test]
    fn the_ceiling_does_not_fall_because_the_gate_admitted_a_build() {
        let gib = 1024 * 1024 * 1024;
        let host = |n: usize, io_cost: Option<f64>| {
            let tuning = shipped();
            let peak = tuning.build_peak_rss_bytes;
            HostLoad {
                pressure: Pressure {
                    cpu_avg10: 0.0,
                    cpu_avg60: 0.0,
                    io_avg10: 0.0,
                    // 我们自己的构建加上设备上别人那半成写回。
                    io_avg60: 0.5 + io_cost.unwrap_or(0.0) * n as f64,
                    mem_avg10: 0.0,
                    mem_avg60: 0.0,
                    mem_available_bytes: 64 * gib - n as u64 * peak,
                    builds_in_flight: n,
                },
                busy_cores: n as f64 * tuning.build_demand_cores,
                sustained_busy_cores: None,
                sustained_cgroup_memory: None,
                cores: 24,
                budget: None,
                disk_free_bytes: Some(1 << 40),
                tuning,
                per_build_io: io_cost,
                occupancy_avg60: n as f64,
            }
        };

        // 一条吃盘的构建：盘只够一条，它在跑的时候也还是只够一条。
        let idle = host(0, Some(40.0)).ceiling();
        assert_eq!(idle.0, 1, "一条构建吃掉大半 io 预算，盘只够一条");
        for n in 1..=3 {
            assert_eq!(
                host(n, Some(40.0)).ceiling(),
                idle,
                "{n} 条构建在飞时，同样的宿主读出来的是同一个容量"
            );
        }

        // 一条几乎不碰盘的构建：墙是核数，同样不随在飞的条数变。
        let idle = host(0, Some(2.0)).ceiling();
        assert_eq!(
            idle,
            (
                (24.0 / shipped().build_demand_cores).floor() as usize,
                DIM_CPU
            )
        );
        for n in 1..=3 {
            assert_eq!(
                host(n, Some(2.0)).ceiling(),
                idle,
                "{n} 条轻 io 的构建在飞时，核数这一面答案不变"
            );
        }
    }

    /// 一个构建周期走下来，界不动。
    ///
    /// 交替的窗口：没有构建、一条构建在跑、构建结束、下一条起来。io 读数每个
    /// 窗口都在变（构成它的是构建自己），ceiling 只在第一条构建教会这个进程
    /// 「一条构建要多少 io」时变一次，之后整段周期一次都不再动——界跟着它动的
    /// 那几个窗口，就是十天里 404 次移动的来源。
    #[test]
    fn a_build_cycle_does_not_keep_moving_the_ceiling() {
        let gib = 1024 * 1024 * 1024;
        let host = |n: usize, learned: Option<f64>| {
            let tuning = shipped();
            let peak = tuning.build_peak_rss_bytes;
            HostLoad {
                pressure: Pressure {
                    cpu_avg10: 0.0,
                    cpu_avg60: 0.0,
                    io_avg10: 0.0,
                    io_avg60: if n > 0 { 40.0 } else { 0.5 },
                    mem_avg10: 0.0,
                    mem_avg60: 0.0,
                    mem_available_bytes: 64 * gib - n as u64 * peak,
                    builds_in_flight: n,
                },
                busy_cores: n as f64 * tuning.build_demand_cores,
                sustained_busy_cores: None,
                sustained_cgroup_memory: None,
                cores: 24,
                budget: None,
                disk_free_bytes: Some(1 << 40),
                tuning,
                per_build_io: learned,
                occupancy_avg60: n as f64,
            }
        };
        // 两条构建、每条三个窗口、中间各两个窗口的间隙。
        let cycle = [0usize, 1, 1, 1, 0, 0, 1, 1, 1, 0, 0, 1];
        let mut learned: Option<f64> = None;
        let mut held = 0usize;
        let mut bound = 1usize;
        let mut settled: Vec<(usize, usize)> = Vec::new();
        for (window, n) in cycle.into_iter().enumerate() {
            let load = host(n, learned);
            let (ceiling, _) = load.ceiling_held_since(held);
            held = ceiling;
            // 构建在飞时宿主不 calm，间隙里也不许它一步跳满：这一条只看稳稳的
            // 那一侧，界爬升的那一格不算摆动。
            let next = next_bound(bound, ceiling, false);
            bound = next;
            let sample = (n > 0).then(|| load.pressure.io_avg60 / n as f64);
            learned = next_per_build_io(learned, sample);
            if window >= 1 {
                settled.push((ceiling, bound));
            }
        }
        assert!(
            settled.windows(2).all(|w| w[0] == w[1]),
            "第一条构建之后，界每一拍都是同一个数：{settled:?}"
        );
        assert_eq!(
            settled.last().map(|(_, bound)| *bound),
            Some(1),
            "盘只够一条构建，界就停在一条"
        );
    }

    /// 重启不是一次自由落体。
    ///
    /// 这一格复的是 2026-11-09 16:01:10 那一行账：界 2 → 1，`dimension: io`，
    /// `calm: false`，`per_build_io: null`，`io_avg60: 35.76`。新的进程刚起来，
    /// 还没有任何一条构建跑完过，于是 io 这一维拿设备原读数去算：70 ÷ 35.76 ≈
    /// 1.96，取整下取是 1。这是**测量**该说的话；错的是把它当成最后一句话——
    /// 进程手里没有上一拍（`held_ceiling` 初值 0），死区就不生效，而下降是立即的
    /// 那一侧，于是整个落差落在同一个窗口里。
    ///
    /// 判据是两半：文件里有界时，同一份测量被按在 2 上；文件里没有界时（这台机器
    /// 还没人发布过界），第一拍就按测量本身来——那一半是「没有可依的数」，不是
    /// 「按 0 阻尼」。
    #[test]
    fn a_fresh_process_damps_its_first_window_against_the_bound_in_force() {
        let gib = 1024 * 1024 * 1024;
        let tuning = shipped();
        let incident = HostLoad {
            pressure: Pressure {
                cpu_avg10: 5.03,
                cpu_avg60: 5.03,
                io_avg10: 35.76,
                io_avg60: 35.76,
                mem_avg10: 0.09,
                mem_avg60: 0.09,
                mem_available_bytes: 64 * gib,
                builds_in_flight: 1,
            },
            busy_cores: 9.063291139240507,
            sustained_busy_cores: Some(9.063291139240507),
            sustained_cgroup_memory: None,
            cores: 24,
            budget: None,
            disk_free_bytes: Some(1 << 40),
            tuning,
            // 这一刻没有任何一条构建跑完过，所以没有学到的单价。
            per_build_io: None,
            occupancy_avg60: 0.6321205588285577,
        };
        let (measured, dimension) = incident.ceiling();
        assert_eq!(
            (measured, dimension),
            (1, DIM_IO),
            "这一拍的量法就是界 1，而它是 io 说的——复现读数，不是判据"
        );

        assert_eq!(
            incident.ceiling_held_since(previous_ceiling(0, Some(2))),
            (2, DIM_IO),
            "文件里写着 2，重启的第一拍不许把它砍到 1：1.96 条落在 2 − 死区以内"
        );
        assert_eq!(
            incident.ceiling_held_since(previous_ceiling(0, None)),
            (1, DIM_IO),
            "机器上从来没有发布过界时，第一拍就是测量本身"
        );
        assert_eq!(
            previous_ceiling(3, Some(2)),
            3,
            "跑过的进程看自己上一拍，不看文件——文件可能是别的进程写的，可能更旧"
        );
    }

    /// 一条构建要多少 io 是学出来的，并且跨间隙留得住。
    ///
    /// 同一块盘上，编译在读写、链接几乎不碰盘，窗口一分钟而构建几十分钟：一拍
    /// 的样本读到的既是代价也是它此刻在做什么。所以平滑——否则一个安静的分钟
    /// 会把记住的代价砍半，界跟着翻倍；而没有构建的窗口什么也学不到，不许把它
    /// 读成「构建变便宜了」。
    #[test]
    fn the_io_cost_of_a_build_is_learned_and_held_across_the_gaps() {
        assert_eq!(
            next_per_build_io(None, Some(40.0)),
            Some(40.0),
            "第一拍没有可依的估计，量到几就是几"
        );
        assert_eq!(
            next_per_build_io(Some(40.0), None),
            Some(40.0),
            "没有构建在跑的窗口什么也教不了"
        );
        let after_one_quiet_minute = next_per_build_io(Some(40.0), Some(5.0)).unwrap();
        assert!(
            after_one_quiet_minute > 25.0,
            "构建里一个安静的分钟不许把代价砍半：{after_one_quiet_minute}"
        );
        let mut cost = Some(40.0);
        for _ in 0..12 {
            cost = next_per_build_io(cost, Some(5.0));
        }
        assert!(
            cost.unwrap() < 6.0,
            "工作区真的变便宜了，代价要跟得上：{cost:?}"
        );
    }

    /// 记住了一条构建的代价，不等于这块盘不用管了。
    ///
    /// 学会的只是「我们自己一条构建要多少」。宿主上没有我们的构建在跑、而设备
    /// 已经忙到整个预算，那些停顿是别人的写回，它和一个构建一样占地方：答案仍然
    /// 是一条，不是「记住的那条构建很便宜，所以能跑十几条」。
    #[test]
    fn somebody_elses_writeback_is_still_charged_to_the_disk() {
        let host = |io60: f64, n: usize| HostLoad {
            pressure: Pressure {
                cpu_avg10: 0.0,
                cpu_avg60: 0.0,
                io_avg10: 0.0,
                io_avg60: io60,
                mem_avg10: 0.0,
                mem_avg60: 0.0,
                mem_available_bytes: 64 * 1024 * 1024 * 1024,
                builds_in_flight: n,
            },
            busy_cores: 0.0,
            sustained_busy_cores: None,
            sustained_cgroup_memory: None,
            cores: 24,
            budget: None,
            disk_free_bytes: Some(1 << 40),
            tuning: shipped(),
            per_build_io: Some(5.0),
            occupancy_avg60: n as f64,
        };
        // 一条便宜的构建（5 个点）本可容下十几条；设备已经吃到整个预算而我们的
        // 构建一条也没跑，那部分是别人的。
        assert_eq!(
            host(shipped().io_stall_budget_pct, 0).ceiling(),
            (1, DIM_IO),
            "别人的写回按它自己占的地方收费"
        );
        // 盘安静时，记住的代价才是那面墙。
        assert_eq!(
            host(0.1, 0).ceiling(),
            (
                (24.0 / shipped().build_demand_cores).floor() as usize,
                DIM_CPU
            ),
            "盘不忙时，答案是核数，不是那条构建"
        );
    }

    /// 同一块盘、同一个 `io some avg60`、窗口里同样多的占用，只有「这一刻在飞
    /// 几条」不同：io 维必须给同一个答案。
    ///
    /// 这是上面那条不变式在 io 这一维上的形状。读数是一分钟的平均，而在飞条数
    /// 是这一瞬取的计数；拿后者去解释前者，构建刚结束的那一拍就会把还压在同一
    /// 分钟窗口里的那次写盘算成别人的背景 io，界塌一档、下一拍再涨回来——一条
    /// 构建两笔改写，账上的速率正是这么来的。
    ///
    /// 没有这一条时：同一个读数 46.77、同一条学到的代价 25，在飞 0 条答 0.97、
    /// 在飞 1 条答 1.50，差的那一档全部来自计数。
    #[test]
    fn the_io_answer_does_not_depend_on_how_many_builds_are_running() {
        let host = |n: usize| HostLoad {
            pressure: Pressure {
                cpu_avg10: 0.0,
                cpu_avg60: 0.0,
                io_avg10: 0.0,
                io_avg60: 46.77,
                mem_avg10: 0.0,
                mem_avg60: 0.0,
                mem_available_bytes: 64 * 1024 * 1024 * 1024,
                builds_in_flight: n,
            },
            busy_cores: 0.0,
            sustained_busy_cores: None,
            sustained_cgroup_memory: None,
            cores: 24,
            budget: None,
            disk_free_bytes: Some(1 << 40),
            tuning: shipped(),
            per_build_io: Some(25.0),
            occupancy_avg60: 1.0,
        };
        assert_eq!(
            host(0).dimensions()[2],
            host(1).dimensions()[2],
            "io 维读的是窗口里的占用，不是这一刻在飞的条数"
        );
        assert_eq!(host(0).dimensions()[2], host(2).dimensions()[2]);
        // 这一维仍然在答：占用一条、读数 46.77、代价 25，答案不止一条。
        assert!(
            host(0).dimensions()[2].1 > 1.0,
            "换掉计数不是把 io 维变成常数：{}",
            host(0).dimensions()[2].1
        );
    }

    /// 一条构建结束、io 的六十秒平均还在回落的那几拍，界不动。
    ///
    /// 读数与占用按同一条衰减走，于是「读数减去我们自己的构建那一份」在两边
    /// 都是同一个别人的份额：构建起来时加上去的、它结束后褪下去的，是同一个
    /// kernel，不存在一拍里读数还在而计数已经走了。
    #[test]
    fn a_build_ending_does_not_take_back_the_slot_it_held() {
        // 代价 30：没有这次改动时，构建在跑答 2（70/30.5）、结束后那几拍答 1
        // （70 / (30.5 + 11.0)），界正好跨过整数——这一格就是那两笔改写。
        let cost = 30.0;
        let ambient = 0.5;
        let mut occupancy = 0.0f64;
        let mut io = ambient;
        let mut answers: Vec<(usize, &'static str)> = Vec::new();
        for n in [0usize, 1, 1, 1, 0, 0, 0, 0, 1, 1, 1, 0, 0, 0] {
            let elapsed = Duration::from_secs(60);
            occupancy = next_occupancy_avg(occupancy, n, elapsed);
            // 内核的 avg60：同一个衰减，构建按自己的代价加进去。
            let decay = (-elapsed.as_secs_f64() / PSI_AVG60_WINDOW_SECONDS).exp();
            io = ambient + (io - ambient) * decay + cost * n as f64 * (1.0 - decay);
            let load = HostLoad {
                pressure: Pressure {
                    cpu_avg10: 0.0,
                    cpu_avg60: 0.0,
                    io_avg10: 0.0,
                    io_avg60: io,
                    mem_avg10: 0.0,
                    mem_avg60: 0.0,
                    mem_available_bytes: 64 * 1024 * 1024 * 1024,
                    builds_in_flight: n,
                },
                busy_cores: 0.0,
                sustained_busy_cores: None,
                sustained_cgroup_memory: None,
                cores: 24,
                budget: None,
                disk_free_bytes: Some(1 << 40),
                tuning: shipped(),
                per_build_io: Some(cost),
                occupancy_avg60: occupancy,
            };
            answers.push(load.ceiling());
        }
        for (window, answer) in answers.iter().enumerate() {
            assert_eq!(
                *answer,
                answers[0],
                "第 {window} 拍（在飞 {} 条）答的和第一拍不是同一台机器",
                [0usize, 1, 1, 1, 0, 0, 0, 0, 1, 1, 1, 0, 0, 0][window]
            );
        }
    }

    /// The ceiling and the per-dimension readings are one sample: whatever the
    /// ceiling took, the dimension it took it from answers the same number, and
    /// no dimension answers below the ceiling.
    ///
    /// This is the property that makes the published set worth reading. A
    /// ceiling published beside dimensions computed a second time could show a
    /// bound that none of its own inputs explains, and a reader would have no
    /// way to tell that from a host whose walls are all close.
    #[test]
    fn the_ceiling_is_one_of_the_dimensions_it_publishes() {
        let load = |busy: f64, io60: f64, mem_available: u64| HostLoad {
            pressure: Pressure {
                cpu_avg10: 0.0,
                cpu_avg60: 0.0,
                io_avg10: 0.0,
                io_avg60: io60,
                mem_avg10: 0.0,
                mem_avg60: 0.0,
                mem_available_bytes: mem_available,
                builds_in_flight: 0,
            },
            busy_cores: busy,
            sustained_busy_cores: None,
            sustained_cgroup_memory: None,
            cores: 24,
            budget: None,
            disk_free_bytes: Some(1 << 40),
            tuning: shipped(),
            per_build_io: None,
            occupancy_avg60: 0.0,
        };
        let plenty = 64 * 1024 * 1024 * 1024;
        for (busy, io, mem) in [
            (0.0, 0.1, plenty),
            (0.0, shipped().io_stall_budget_pct, plenty),
            (0.0, 0.1, shipped().mem_floor_bytes),
            (
                0.0,
                shipped().io_stall_budget_pct * 3.0,
                shipped().mem_floor_bytes,
            ),
            (0.0, shipped().io_stall_budget_pct / 2.0, plenty),
            (23.0, 0.1, plenty),
            (
                12.0,
                shipped().io_stall_budget_pct / 3.0,
                shipped().mem_floor_bytes * 2,
            ),
        ] {
            let host = load(busy, io, mem);
            let (ceiling, dimension) = host.ceiling();
            let dimensions = host.dimensions();
            let named = dimensions
                .iter()
                .find(|(name, _)| *name == dimension)
                .unwrap_or_else(|| panic!("{dimension} is one of the published dimensions"));
            assert_eq!(
                ceiling as f64,
                named.1.floor().max(1.0),
                "the ceiling {ceiling} is the answer {dimension} gives ({})",
                named.1
            );
            assert!(
                dimensions
                    .iter()
                    .all(|(_, f)| f.floor().max(1.0) >= ceiling as f64),
                "no dimension answers below the ceiling that took the smallest of them"
            );
        }
    }

    /// 2026-11-03 的现场：一天的 209 次下调里 171 次由 cpu 那一维给出，界线在
    /// 1 与 3 之间来回——按 2026-11-03 的 24 小时读数，这一维本身在 1 与 7 之间
    /// 走过，因为它是唯一按「两个 /proc/stat 相隔 200 毫秒」取的一维，而界是
    /// 关于接下来几十分钟（一次构建的时长）的决定。
    ///
    /// 判据落在「一次窗口的尖峰不许把刚发出去的槽收回来」：历史里 30 个窗口
    /// 都是 8 个忙核，只夹一个 24 个忙核的窗口，界必须仍然按历史那一维出答案。
    #[test]
    fn one_saturated_window_does_not_take_back_the_slot_it_just_handed_out() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 1);
        let steady = 8.0;
        for _ in 0..READING_HORIZON_WINDOWS {
            let sustained = gate.sustained_busy_cores(steady);
            assert_eq!(sustained, steady);
        }
        let sustained = gate.sustained_busy_cores(24.0);
        assert_eq!(
            sustained, steady,
            "一个饱和窗口在 {} 个窗口的历史里不改变中位数；改了它就等于把界交给\n\
             这一瞬间的读数，而界管的是接下来几十分钟",
            READING_HORIZON_WINDOWS
        );
    }

    /// 同一个样本，两种取法：按瞬间取 cpu 那一维答 1，按历史的取法答 3。界与
    /// 已发布的那一维必须是后者，否则读的人会看见一条比自己所有输入都低的界。
    #[test]
    fn the_cpu_dimension_is_sized_from_the_sustained_reading() {
        let load = |sustained: Option<f64>| HostLoad {
            pressure: Pressure {
                cpu_avg10: 0.0,
                cpu_avg60: 0.0,
                io_avg10: 0.0,
                io_avg60: 0.0,
                mem_avg10: 0.0,
                mem_avg60: 0.0,
                mem_available_bytes: 64 * 1024 * 1024 * 1024,
                builds_in_flight: 0,
            },
            busy_cores: 24.0,
            sustained_busy_cores: sustained,
            sustained_cgroup_memory: None,
            cores: 24,
            budget: None,
            disk_free_bytes: Some(1 << 40),
            tuning: shipped(),
            per_build_io: None,
            occupancy_avg60: 0.0,
        };
        let cpu = |l: &HostLoad| {
            l.dimensions()
                .iter()
                .find(|(name, _)| *name == DIM_CPU)
                .expect("the cpu dimension is published")
                .1
        };
        assert_eq!(
            cpu(&load(None)),
            1.0,
            "没有历史的样本只能读这一瞬间：24 个核全忙就是没有余地"
        );
        assert_eq!(
            cpu(&load(Some(8.0))),
            (24.0 - 8.0) / shipped().build_demand_cores,
            "有历史时这一维按中位数出答案，与这一瞬间的 24 个忙核无关"
        );
    }

    /// 2026-11-03 的第二现场：cpu 那一维压平之后，界仍在每小时动 19 次，动的全是
    /// cgroup 那一维——按三十秒采样它在 3 与 4 之间以六分钟为周期摆，而同一台机器
    /// 上另外三维答的是 4 及以上。抬动它的是这次构建刚填满的页缓存，不是箱子真的
    /// 多了一个构建的位置。
    ///
    /// 判据与 cpu 那条一样落在「一个窗口不许把刚发出去的槽收回来」：历史里 30 个
    /// 窗口都答 4，只夹一个答 3 的窗口，这一维必须仍答 4。
    #[test]
    fn one_charged_window_does_not_take_back_the_slot_it_just_handed_out() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 1);
        let steady = 4.0;
        for _ in 0..READING_HORIZON_WINDOWS {
            assert_eq!(gate.sustained_cgroup_memory(steady), steady);
        }
        assert_eq!(
            gate.sustained_cgroup_memory(3.0),
            steady,
            "一个窗口的页缓存把整个构建的位置吃掉又还回来，不该动这一维；动了就是\n\
             把界交给这次构建自己写下的缓存"
        );
    }

    /// 同一个样本，两种取法：按瞬间取 cgroup 那一维答 2，按历史的取法答 3。界与
    /// 已发布的那一维必须是后者。
    #[test]
    fn the_cgroup_dimension_is_sized_from_the_sustained_answer() {
        let peak = shipped().build_peak_rss_bytes;
        let mem_max = 16 * 1024 * 1024 * 1024u64;
        let load = |sustained: Option<f64>| HostLoad {
            pressure: Pressure {
                cpu_avg10: 0.0,
                cpu_avg60: 0.0,
                io_avg10: 0.0,
                io_avg60: 0.0,
                mem_avg10: 0.0,
                mem_avg60: 0.0,
                mem_available_bytes: 64 * 1024 * 1024 * 1024,
                builds_in_flight: 0,
            },
            busy_cores: 1.0,
            sustained_busy_cores: Some(1.0),
            sustained_cgroup_memory: sustained,
            cores: 24,
            // 两个构建的位置是空的：这一瞬间的答案是 2。
            budget: Some(BuildBudget {
                mem_max,
                mem_current: mem_max - 2 * peak,
                mem_reclaimable: 0,
            }),
            disk_free_bytes: Some(1 << 40),
            tuning: shipped(),
            per_build_io: None,
            occupancy_avg60: 0.0,
        };
        let cgroup = |l: &HostLoad| {
            l.dimensions()
                .iter()
                .find(|(name, _)| *name == DIM_CGROUP_MEMORY)
                .expect("the cgroup dimension is published")
                .1
        };
        assert_eq!(
            load(None).cgroup_memory(),
            Some(2.0),
            "没有历史的样本只能读这一瞬间"
        );
        assert_eq!(cgroup(&load(None)), 2.0, "没有历史时这一维读这一瞬间");
        assert_eq!(
            cgroup(&load(Some(3.0))),
            3.0,
            "有历史时这一维按中位数出答案，与这一瞬间被缓存吃掉的那一份无关"
        );
    }

    /// The host readings carry the numbers the bound was derived from, one row
    /// per quantity, and a process that has measured nothing publishes none of
    /// them rather than publishing zeroes.
    #[test]
    fn the_host_readings_are_the_sample_the_bound_came_from() {
        let reading = HostReading {
            busy_cores: 6.5,
            cores: 24,
            cpu_avg60: 2.0,
            io_avg60: 17.5,
            mem_avg60: 0.5,
            mem_available_bytes: 40 * 1024 * 1024 * 1024,
            disk_free_bytes: Some(300 * 1024 * 1024 * 1024),
            dimensions: [
                (DIM_CPU, 4.2),
                (DIM_MEMORY, 3.9),
                (DIM_IO, 4.0),
                (DIM_CGROUP_MEMORY, 24.0),
            ],
        };
        let origin = Origin {
            dir: "64512:1",
            role: BUILD_GATE_ROLE_BUILDER,
        };
        let published = host_metrics(Some(reading), origin);
        let value = |name: &str, labels: &[(&str, &str)]| -> Option<f64> {
            published
                .iter()
                .find(|m| {
                    m.name == name
                        && labels
                            .iter()
                            .all(|(k, v)| m.labels.get(*k).map(String::as_str) == Some(*v))
                })
                .map(|m| m.value)
        };
        assert_eq!(value(HOST_CPU_BUSY_CORES, &[]), Some(6.5));
        assert_eq!(value(HOST_CPU_CORES, &[]), Some(24.0));
        assert_eq!(
            value(HOST_MEMORY_AVAILABLE_BYTES, &[]),
            Some((40u64 * 1024 * 1024 * 1024) as f64)
        );
        // All three resources, including the ones that are quiet: a resource
        // that only appears when it is tight makes "quiet" and "not measured"
        // the same absent series.
        for (resource, expected) in [("cpu", 2.0), ("io", 17.5), ("memory", 0.5)] {
            assert_eq!(
                value(HOST_PRESSURE_AVG60, &[("resource", resource)]),
                Some(expected),
                "the {resource} stall is published"
            );
        }
        assert_eq!(
            value(HOST_DISK_FREE_BYTES, &[]),
            Some((300u64 * 1024 * 1024 * 1024) as f64)
        );
        // Every dimension, and the same answers the ceiling was taken from.
        for (dimension, expected) in reading.dimensions {
            assert_eq!(
                value(BUILD_GATE_DIMENSION_CEILING, &[("dimension", dimension)]),
                Some(expected.floor().max(1.0)),
                "{dimension} publishes its own answer"
            );
        }
        assert!(published
            .iter()
            .all(|m| m.labels.get("dir").map(String::as_str) == Some("64512:1")));

        // Never measured: no readings, not zeroes.
        assert!(
            host_metrics(None, origin).is_empty(),
            "a gate that has not measured the host publishes no host readings"
        );

        // A volume that could not be read contributes no bytes rather than a
        // zero, and the rest of the sample is still published.
        let no_disk = host_metrics(
            Some(HostReading {
                disk_free_bytes: None,
                ..reading
            }),
            origin,
        );
        assert!(!no_disk.iter().any(|m| m.name == HOST_DISK_FREE_BYTES));
        assert!(no_disk.iter().any(|m| m.name == HOST_CPU_CORES));
    }

    /// The disk reading is taken from the directory the gate was given, and it
    /// is a real reading: a total above zero, free no larger than it.
    #[test]
    fn the_disk_reading_is_taken_from_the_gate_directory() {
        let dir = tempfile::tempdir().unwrap();
        let free = disk_bytes(dir.path()).expect("a temporary directory is on a readable volume");
        assert!(
            free > 0,
            "the volume holding the gate reports its free space"
        );
        // A path that is not there has no volume to report, and that is a
        // missing reading rather than a zero.
        assert_eq!(disk_bytes(&dir.path().join("not-here")), None);
    }

    /// The cgroup the builds run in is a dimension of its own, and it is the one
    /// whose ceiling is a wall: a build over it is killed, so it is read whatever
    /// the host has free, and it is named apart from the host's own memory.
    #[test]
    fn the_containers_memory_limit_caps_the_ceiling() {
        let gib = 1024 * 1024 * 1024;
        let load = |mem_max: u64, mem_current: u64, mem_reclaimable: u64| HostLoad {
            pressure: Pressure {
                cpu_avg10: 0.0,
                cpu_avg60: 0.0,
                io_avg10: 0.0,
                io_avg60: 0.1,
                mem_avg10: 0.0,
                mem_avg60: 0.0,
                mem_available_bytes: 64 * gib,
                builds_in_flight: 0,
            },
            busy_cores: 0.0,
            sustained_busy_cores: None,
            sustained_cgroup_memory: None,
            cores: 24,
            budget: Some(BuildBudget {
                mem_max,
                mem_current,
                mem_reclaimable,
            }),
            disk_free_bytes: None,
            tuning: shipped(),
            per_build_io: None,
            occupancy_avg60: 0.0,
        };
        // One build per core the host could run, and then some: a limit this
        // roomy is above the cpu dimension's own answer, so the container is not
        // what is deciding and the reading has to say `cpu`.
        let cpu_bound = (24.0 / shipped().build_demand_cores).floor() as usize;
        let roomy = (cpu_bound as u64 + 1) * shipped().build_peak_rss_bytes;

        assert_eq!(
            load(roomy, 0, 0).ceiling(),
            (cpu_bound, DIM_CPU),
            "a limit with room for one build per core and then some leaves the host deciding"
        );
        assert_eq!(
            load(8 * gib, 4 * gib, 0).ceiling(),
            (1, DIM_CGROUP_MEMORY),
            "8 GiB with half of it charged and none of it cache leaves room for one build of {} bytes, not two",
            shipped().build_peak_rss_bytes
        );
        assert_eq!(
            load(20 * gib, 8 * gib, 0).ceiling(),
            (2, DIM_CGROUP_MEMORY),
            "and the count rises with the limit, which is what makes it a reading rather than a setting"
        );
        assert_eq!(
            load(gib, gib, 0).ceiling(),
            (1, DIM_CGROUP_MEMORY),
            "a cgroup with nothing left is still one build: a bound of zero refuses every build forever"
        );
        // The shape a cgroup that has built before is in: charged close to its
        // limit, and most of the charge the pages of the build's own reads. The
        // two answers below are the same cgroup, told apart only by whether the
        // cache in it is counted as spent.
        assert_eq!(
            load(16 * gib, 14 * gib, 0).ceiling(),
            (1, DIM_CGROUP_MEMORY),
            "counting the page cache as spent pins this dimension at one, which is what it did"
        );
        assert_eq!(
            load(16 * gib, 14 * gib, 12 * gib).ceiling(),
            (3, DIM_CGROUP_MEMORY),
            "12 of those 14 GiB are cache the kernel gives back, so the limit has room for three builds"
        );
        // The same pair read off this deployment on 2026-10-13, where the
        // cgroup held 14.0 GiB of file pages and only 3.5 GiB of them inactive:
        // the inactive line is the reading that said one, and the file page
        // line -- the memory the kernel demotes and reclaims either way -- says
        // three.
        assert_eq!(
            load(16 * gib, 16_595_374_080, 3_779_870_720).ceiling(),
            (1, DIM_CGROUP_MEMORY),
            "the inactive part alone leaves under one build and floors this dimension at one"
        );
        assert_eq!(
            load(16 * gib, 16_595_374_080, 15_053_443_072).ceiling(),
            (3, DIM_CGROUP_MEMORY),
            "the file pages are room for three, on a cgroup that never reached its limit"
        );
    }

    /// What the cgroup is charged is not what a build can spend, and the part
    /// that is taken back has to be read out of the cgroup's own accounting: a
    /// number read off the wrong line would give back memory that is not there.
    #[test]
    fn the_reclaimable_part_is_the_file_pages_and_all_of_them() {
        // The shape read off this deployment's evolution cgroup on 2026-10-13:
        // 14.0 GiB of file pages against a 16 GiB limit, 3.5 GiB of them
        // inactive and 10.5 GiB active.
        let stat = "\
anon 854978560
file 15053443072
kernel 686620672
inactive_file 3779870720
active_file 11273572352
unevictable 28532736
";
        assert_eq!(
            reclaimable_file_bytes(stat),
            15053443072,
            "the file pages are what the kernel gives back, active list or not"
        );
        assert!(
            reclaimable_file_bytes(stat) > 3779870720,
            "reading only the inactive ones is what pinned this dimension at one: \
             the other 10.5 GiB is cache the kernel demotes and reclaims like any other"
        );
        assert_eq!(
            reclaimable_file_bytes("anon 4096\n"),
            0,
            "a cgroup that names no file pages gets nothing given back, not everything"
        );
        assert_eq!(
            reclaimable_file_bytes("file_mapped 4096\nfile_dirty 2048\n"),
            0,
            "`file` followed by a letter is a different line and not this one"
        );
        assert_eq!(
            reclaimable_file_bytes(""),
            0,
            "and neither does a cgroup whose accounting cannot be parsed at all"
        );
    }

    /// 同一个夹具，把 `memory.max` 抬上去之后再读一次，ceiling 必须跟着抬。
    ///
    /// 这是这个模块被欠下的那笔账：容量是**每次读现算**的，不是开机记住的——容器
    /// 中生命期被抬高内存限额（改 manifest、换一台机器）之后，它不该继续被启动那一刻
    /// 的数箍着。**射程说清**：这里钉的是「读这件事本身」每次重新从文件推，它钉不住
    /// 「以后有人在它上面加一层一次性缓存」——两者在读数上同形，隔一层只能靠读代码。
    /// 另外，`step()` 那条路上真值每 `bound_window_secs` 才动一次，所以中生命期的调整是
    /// **一个窗口之内**被看见、不是立刻；那个窗口是有意留的，不在这里判。
    #[test]
    fn a_raised_limit_is_seen_by_the_next_read() {
        let dir = tempfile::tempdir().unwrap();
        let cg = dir.path().join("kubepods.slice/cogneva");
        fs::create_dir_all(&cg).unwrap();
        fs::write(cg.join("memory.current"), "1000000000").unwrap();
        fs::write(cg.join("memory.stat"), "anon 1000000000\nfile 0\n").unwrap();
        fs::write(cg.join("memory.max"), "4000000000").unwrap();

        let before = BuildBudget::read_at(dir.path(), "/kubepods.slice/cogneva")
            .unwrap()
            .ceiling(shipped().build_peak_rss_bytes);

        // 只改限额，别的一个字节不动。
        fs::write(cg.join("memory.max"), "16000000000").unwrap();
        let after = BuildBudget::read_at(dir.path(), "/kubepods.slice/cogneva")
            .unwrap()
            .ceiling(shipped().build_peak_rss_bytes);

        assert!(
            after > before,
            "限额从 4 GB 抬到 16 GB，ceiling 却从 {before} 变成 {after}：读到的是记住的那个数"
        );
        // 抬上来的应当是**整个差**，不是在某个被挑中的数附近晃：高处那 12 GB 全进 ceiling。
        assert!(
            (after - before - 12_000_000_000f64 / shipped().build_peak_rss_bytes as f64).abs()
                < 1e-9,
            "抬高的 12 GB 没有整个进 ceiling：{before} -> {after}"
        );
    }

    /// The bound comes down at once and climbs one step per window. Both
    /// directions matter: coming down late is the host degrading, and a rise
    /// that needs a quiet host is no rise at all on a host something else keeps
    /// busy.
    #[test]
    fn the_bound_falls_at_once_and_climbs_one_step_per_window() {
        assert_eq!(
            next_bound(4, 1, false),
            1,
            "a bound above what the host is showing comes down to it"
        );
        assert_eq!(
            next_bound(1, 4, false),
            2,
            "a bound below the ceiling climbs one step while the host is busy"
        );
        assert_eq!(
            next_bound(3, 2, false),
            2,
            "the climb stops at the ceiling even before the host is calm"
        );
        assert_eq!(
            next_bound(1, 4, true),
            4,
            "a quiet host gets the whole ceiling back"
        );
        assert_eq!(
            next_bound(0, 0, false),
            1,
            "there is no bound of zero: a host with no room runs one build"
        );
    }

    /// A host that never reads as calm still reaches its ceiling, in a number of
    /// windows the ceiling bounds. The failure this pins was measured: the bound
    /// sat at one for hours on a shared host because the queue that made the gate
    /// matter was the same thing that kept `is_calm()` false, and writing a
    /// larger bound by hand was undone within a window.
    #[test]
    fn a_host_that_is_never_calm_still_reaches_its_ceiling() {
        let ceiling = 4;
        let mut bound = 1;
        for _ in 0..ceiling {
            bound = next_bound(bound, ceiling, false);
        }
        assert_eq!(bound, ceiling);
    }

    /// A process that lost the election asks again, because the winner exiting
    /// is not visible to it any other way.
    ///
    /// What a non-controller enforces is the smaller of its own derivation and
    /// the file, so a file nobody writes any more pins the gate at the departed
    /// controller's last number. The same process keeps publishing a ceiling
    /// with room in it, and no refusal is counted against a bound that is
    /// simply flat: every reading on the family looks healthy while fewer
    /// builds run than the host would take. The answer used to be memoized for
    /// the life of the process, so the survivor never asked a second time.
    #[tokio::test]
    async fn a_survivor_takes_the_field_back_when_the_controller_leaves() {
        use std::os::unix::io::AsRawFd;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gate");
        fs::create_dir_all(&path).unwrap();

        // Stand in for another process that won the election: an open file
        // description holding LOCK_EX is the same fact, and dropping it is that
        // process exiting.
        let winner = open_gate_file(&path.join(CONTROLLER_FILE), true).expect("lock file");
        let rc = unsafe { libc::flock(winner.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        assert_eq!(rc, 0, "the stand-in controller takes the field");

        let survivor = gate(&path, 1, 0);
        assert!(
            !survivor.is_controller(),
            "a second process does not take the field from a live controller"
        );

        drop(winner);

        // The retry is damped to a window so a scrape does not become a lock
        // attempt per request; the test moves the clock instead of waiting.
        //
        // Dropping the descriptor is not the same instant as the lock being
        // gone in *this* process: the lock belongs to the open file
        // description, and a builder spawned on another thread forks while
        // this one is open, so the forked child carries a duplicate until it
        // execs. Production has two processes here and no such window; a test
        // binary runs the whole suite in one, so the retry is bounded rather
        // than a single attempt. A memoized answer still fails it: that one
        // never asks again, and the loop times out.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let taken = loop {
            *survivor
                .controller_retry
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = None;
            if survivor.is_controller() {
                break true;
            }
            if std::time::Instant::now() >= deadline {
                break false;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        };
        assert!(
            taken,
            "the survivor takes the field once the controller has left"
        );
    }

    /// A host that cannot be read is not a host to size a bound for: the
    /// dimension that failed to read would take the place of one that is idle.
    #[test]
    fn a_host_that_is_quiet_on_every_dimension_is_calm() {
        let quiet = HostLoad {
            pressure: Pressure {
                cpu_avg10: 0.0,
                cpu_avg60: shipped().cpu_calm_pct - 0.1,
                io_avg10: 0.0,
                io_avg60: shipped().io_calm_pct - 0.1,
                mem_avg10: 0.0,
                mem_avg60: shipped().mem_calm_pct - 0.1,
                mem_available_bytes: 64 * 1024 * 1024 * 1024,
                builds_in_flight: 0,
            },
            busy_cores: 1.0,
            sustained_busy_cores: None,
            sustained_cgroup_memory: None,
            cores: 24,
            budget: None,
            disk_free_bytes: None,
            tuning: shipped(),
            per_build_io: None,
            occupancy_avg60: 0.0,
        };
        assert!(quiet.is_calm(), "a quiet host is calm");

        let busy_disk = HostLoad {
            pressure: Pressure {
                io_avg60: shipped().io_calm_pct + 0.1,
                ..quiet.pressure
            },
            ..quiet
        };
        assert!(
            !busy_disk.is_calm(),
            "one dimension over its line is enough: the disk is what a bound of one is usually about"
        );
    }

    /// The bound is a fact about the host that every process on it shares, so it
    /// is persisted rather than derived per process: a builder that has just
    /// started enforces what the host was measured at, not a guess of its own.
    #[tokio::test]
    async fn a_derived_bound_is_read_back_from_the_directory() {
        let dir = tempfile::tempdir().unwrap();
        let gate = derived_gate(dir.path(), 0);

        assert_eq!(
            gate.bound(),
            1,
            "nothing measured and nothing persisted is one build, not none"
        );

        std::fs::write(dir.path().join(BOUND_FILE), b"3\n").unwrap();
        assert_eq!(
            gate.bound(),
            3,
            "the number on disk is the bound a process enforces"
        );

        std::fs::write(dir.path().join(BOUND_FILE), b"not a number\n").unwrap();
        assert_eq!(
            gate.bound(),
            1,
            "a bound that cannot be read is not a bound to raise the host to"
        );
    }

    /// Deriving moves the fenced number: the reading is taken again when the
    /// bound is asked for and when it is published, and what it derived lands in
    /// the directory for the other processes on the host.
    #[tokio::test]
    async fn a_deriving_gate_measures_the_host_and_persists_what_it_enforced() {
        let dir = tempfile::tempdir().unwrap();
        let gate = derived_gate(dir.path(), 0);

        let _permit = gate
            .try_acquire("a build on a machine that can be read")
            .await;
        let metrics = gate.collect_metrics("D5").await.unwrap();
        let value = |name: &str| {
            metrics
                .iter()
                .find(|m| m.name == name)
                .unwrap_or_else(|| panic!("{name} is published"))
        };
        let slots = value(BUILD_GATE_SLOTS).value as usize;
        let ceiling = value(BUILD_GATE_CEILING).value as usize;
        let dimension = value(BUILD_GATE_CEILING)
            .labels
            .get(crate::LABEL_DIMENSION)
            .cloned()
            .unwrap_or_default();

        assert!(
            matches!(dimension.as_str(), DIM_CPU | DIM_MEMORY | DIM_IO),
            "the ceiling has to name the dimension it came from, got {dimension}"
        );
        assert!(
            slots >= 1 && slots <= ceiling.max(1),
            "the bound is between one and the ceiling it was derived from, got {slots} of {ceiling}"
        );
        let persisted: usize = std::fs::read_to_string(dir.path().join(BOUND_FILE))
            .expect("a deriving gate persists its bound")
            .trim()
            .parse()
            .unwrap();
        assert_eq!(
            persisted, slots,
            "what is enforced is what is written down for the rest of the host"
        );
    }

    /// The directory is writable by every builder, and not all of them are the
    /// same user, so a name in it is something the other side can plant. A link
    /// at the name the bound is written to would have the privileged writer put
    /// the bound wherever the link pointed; the write replaces the name instead
    /// of following it.
    #[cfg(unix)]
    #[test]
    fn a_link_at_the_bounds_name_is_replaced_not_written_through() {
        let dir = tempfile::tempdir().unwrap();
        let victim = dir.path().join("victim");
        std::fs::write(&victim, b"untouched\n").unwrap();
        let bound_path = dir.path().join(BOUND_FILE);
        std::os::unix::fs::symlink(&victim, &bound_path).unwrap();

        write_gate_file(&bound_path, "3\n").unwrap();

        assert_eq!(
            std::fs::read_to_string(&victim).unwrap(),
            "untouched\n",
            "the file the link pointed at is not where the bound goes"
        );
        assert_eq!(
            read_gate_file(&bound_path).as_deref(),
            Some("3\n"),
            "the bound is at its own name after the write"
        );
        assert!(
            !std::fs::symlink_metadata(&bound_path)
                .unwrap()
                .file_type()
                .is_symlink(),
            "the name holds the bound itself, not a link to it"
        );
    }

    /// A link is not followed on the way in either: read as its target, a link
    /// would let the unprivileged side choose the bound the privileged side
    /// enforces — a file it can write is a file it can point the bound at.
    #[cfg(unix)]
    #[test]
    fn a_link_where_the_bound_is_read_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let victim = dir.path().join("victim");
        std::fs::write(&victim, b"99\n").unwrap();
        std::os::unix::fs::symlink(&victim, dir.path().join(BOUND_FILE)).unwrap();

        assert!(
            read_gate_file(&dir.path().join(BOUND_FILE)).is_none(),
            "a link is not a bound"
        );
        let gate = derived_gate(dir.path(), 0);
        assert_eq!(
            gate.bound(),
            1,
            "a link at the bound's name leaves the host unmeasured, not bounded at the target's number"
        );
    }

    /// The bound says what the gate admits and the directory says what exists.
    /// A bound that fell leaves the difference on disk, where anyone counting
    /// files reads a gate that hands out more room than it does.
    #[cfg(unix)]
    #[test]
    fn a_bound_that_fell_takes_its_slot_files_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 2, 0);
        let stale = dir.path().join("slot-1.lock");
        std::fs::write(&stale, b"").unwrap();

        gate.persist_bound(1);

        assert!(
            !stale.exists(),
            "the slot the bound no longer admits is not left on the host"
        );
        assert!(
            dir.path().join("slot-0.lock").exists(),
            "the slot the bound does admit is there for a builder that cannot make it"
        );
    }

    /// A slot file's meaning is its lock, so the one file a bound must not take
    /// with it is the one a build is in: removing the name would let the next
    /// arrival create a second file under it and two builds would sit in one slot.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_slot_a_build_is_in_survives_a_bound_that_fell() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 2, 0);
        let first = gate.try_acquire("a build in the first slot").await.unwrap();
        let second = gate
            .try_acquire("a build in the second slot")
            .await
            .unwrap();
        let in_use = dir.path().join("slot-1.lock");
        assert!(in_use.exists(), "the second build is in the second slot");

        gate.persist_bound(1);

        assert!(
            in_use.exists(),
            "a slot a build is in is not removed from under it"
        );
        drop(second);
        drop(first);
    }

    /// The slot a bound could not take while a build was in it is taken back on
    /// a later round, once that build is gone.
    ///
    /// What a bound falls past is not always free when it falls: the name it
    /// leaves is the one a build is in, and the pass that moves the bound skips
    /// it. Nothing at that moment records an obligation to come back, so if only
    /// a moving bound laid the directory out the name would stay for as long as
    /// the directory does, read by anyone counting files as room the host does
    /// not have. This drives the same reconcile a round with no bound movement
    /// runs, so the name comes back on the round after the build leaves.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_round_that_moves_no_bound_takes_back_the_room_above_it() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 2, 0);
        let first = gate.try_acquire("a build in the first slot").await.unwrap();
        let second = gate
            .try_acquire("a build in the second slot")
            .await
            .unwrap();
        gate.persist_bound(1);
        let stale = dir.path().join("slot-1.lock");
        assert!(stale.exists(), "the held slot survives the bound that fell");

        drop(second);
        drop(first);
        gate.reconcile_slots(1);

        assert!(
            !stale.exists(),
            "a bound that stood still still takes back the room above it once it is free"
        );
        assert!(dir.path().join("slot-0.lock").exists());
    }

    /// A work that keeps being turned away claims the next build, and a build
    /// that arrives before it stands down: the ask that lost the race every time
    /// is the one that has been waiting longest, and without this it loses it
    /// again.
    #[tokio::test]
    async fn a_claim_on_the_next_build_holds_the_arrivals_out() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 0);
        let running = gate.try_acquire("a build that is running").await.unwrap();

        // The work that keeps coming back is refused, so it claims the next one.
        assert!(gate.try_acquire("mainline advance").await.is_err());
        gate.reserve_build_field("mainline advance");

        drop(running);
        let arrived = gate.try_acquire("a change verification");
        assert!(
            arrived.await.is_err(),
            "an arrival must not take the build the waiting work claimed"
        );

        let waiting = gate.try_acquire("mainline advance").await.unwrap();
        assert!(waiting.held(), "the claim is answered by its own work");
        assert!(
            gate.reservation().is_none(),
            "and it is released once the ask is answered"
        );
        drop(waiting);
        assert!(
            gate.try_acquire("a change verification").await.is_ok(),
            "the field is open to arrivals again"
        );
    }

    /// A claim that expires before anyone uses it is charged to the work that
    /// made it, once per claim: the file stays on disk afterwards, so every
    /// arrival reads the same lapse and none of them may count it again.
    #[tokio::test]
    async fn a_claim_that_lapses_unused_is_counted_once_per_claim() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 0);
        let path = dir.path().join(RESERVE_FILE);
        let lapsed = |gate: &BuildGate| gate.counters().lapsed[asker_index("mainline advance")];

        let stale = unix_now().saturating_sub(shipped().reserve_fresh.as_secs() + 60);
        write_gate_file(&path, &format!("mainline advance\t{stale}\n")).unwrap();
        assert!(
            gate.reservation().is_none(),
            "a claim nobody refreshed is not honoured"
        );
        assert_eq!(lapsed(&gate), 1, "the lapse is a reading of its own");

        assert!(gate.reservation().is_none());
        assert_eq!(
            lapsed(&gate),
            1,
            "reading the same stale claim again is the same lapse, not a second one"
        );

        // The same work losing a *newer* claim is a second lapse: the timestamp
        // written with the claim is what tells two of them apart.
        let stale_again = stale.saturating_sub(1);
        write_gate_file(&path, &format!("mainline advance\t{stale_again}\n")).unwrap();
        assert!(gate.reservation().is_none());
        assert_eq!(lapsed(&gate), 2);

        // A fresh claim is answered, not lapsed.
        write_gate_file(&path, &format!("mainline advance\t{}\n", unix_now())).unwrap();
        assert!(gate.reservation().is_some());
        assert_eq!(
            lapsed(&gate),
            2,
            "a claim still inside its window has not lapsed"
        );

        // The window is a strict bound, and an arrival must not read a claim
        // that is still inside it as a turn already lost: a claim written with a
        // second to spare is honoured and charges nothing, even though a tick of
        // the clock may land between the write and the read.
        let inside = unix_now().saturating_sub(shipped().reserve_fresh.as_secs() - 1);
        write_gate_file(&path, &format!("mainline advance\t{inside}\n")).unwrap();
        assert_eq!(
            gate.reservation().map(|(holder, _)| holder),
            Some("mainline advance".to_string()),
            "a claim one second inside its window is still this work's turn"
        );
        assert_eq!(
            lapsed(&gate),
            2,
            "and it charges no lapse to the work that made it"
        );
    }

    /// The renewal interval is a reading of its own: a work that rewrites the
    /// claim it already holds reports the seconds between the claim it wrote and
    /// the one it wrote over. At zero lapses that interval is the only sign that
    /// a renewal cadence is running close to the line, so it has to be measured
    /// where the renewal happens rather than inferred later.
    #[test]
    fn a_renewed_claim_reports_the_seconds_since_the_claim_it_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 0);
        let path = dir.path().join(RESERVE_FILE);
        let gap =
            |gate: &BuildGate| gate.counters().renew_gap_seconds[asker_index("mainline advance")];

        let earlier = unix_now().saturating_sub(300);
        write_gate_file(&path, &format!("mainline advance\t{earlier}\n")).unwrap();
        assert!(gate.reserve_build_field("mainline advance"));
        let got = gap(&gate);
        assert!(
            (299..=302).contains(&got),
            "the renewal reports the 300 seconds since the claim it replaced, got {got}"
        );

        // The interval belongs to the work that renewed, not to the field: a
        // work that has not rewritten a claim it held reads as zero.
        assert_eq!(
            gate.counters().renew_gap_seconds[asker_index("change verification")],
            0,
            "a work that never renewed has no interval to report"
        );
    }

    /// A claim taken over from another work is not a renewal of this one. The
    /// seconds between the two field writes belong to the work that held the
    /// claim, and publishing them under the asker that overtook it would credit
    /// a slow cadence to the work with the fast one -- or the reverse.
    #[test]
    fn a_taken_over_claim_does_not_report_the_other_works_interval() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 0);
        let path = dir.path().join(RESERVE_FILE);
        let gap = |gate: &BuildGate| {
            gate.counters().renew_gap_seconds[asker_index("change verification")]
        };

        // The other work claimed 400 seconds ago and this one is told to leave
        // the turn to it; that first stand-down is what starts the clock.
        let earlier = unix_now().saturating_sub(400);
        write_gate_file(&path, &format!("mainline advance\t{earlier}\n")).unwrap();
        assert!(
            !gate.reserve_build_field("change verification"),
            "the first stand-down leaves the turn to the work that asked first"
        );
        // Being served is what makes the turn movable: that work has had its
        // turn, so a stand-down that outlives the service is being passed over.
        gate.note_served("mainline advance");
        assert!(
            gate.reserve_build_field("change verification"),
            "the work that was served has had its turn, so this one takes the claim"
        );
        assert_eq!(
            gap(&gate),
            0,
            "the interval after a take-over belongs to the work that was overtaken"
        );
    }

    /// A service performed by another process is what makes the turn movable.
    ///
    /// The host's shell client takes a slot by `flock`ing it and writes the one
    /// line in [`SERVED_FILE`]; nothing about that reaches this process's
    /// memory. When the served fact lived in an array here, a claim held by
    /// such a work read as unanswered on every round, so the work waiting on it
    /// stood down forever -- the mainline advance for three hours on 2026-11-10.
    /// Two gate values over one directory are the two processes.
    #[test]
    fn a_service_from_the_other_half_of_the_gate_gives_the_turn_back() {
        let dir = tempfile::tempdir().unwrap();
        let serving = gate(dir.path(), 1, 0);
        let waiting = gate(dir.path(), 1, 0);
        let claimant = "gate: 名字契约（告警规则契约）";
        write_gate_file(
            &dir.path().join(RESERVE_FILE),
            &format!("{claimant}\t{}\n", unix_now().saturating_sub(60)),
        )
        .unwrap();

        assert!(
            !waiting.reserve_build_field("mainline advance"),
            "the first stand-down leaves the turn to the work that asked first"
        );
        serving.note_served(claimant);
        assert!(
            waiting.reserve_build_field("mainline advance"),
            "the work that was served has had its turn, so this one takes the claim"
        );
        assert_eq!(
            waiting.reservation().map(|(who, _)| who).as_deref(),
            Some("mainline advance")
        );
    }

    /// A service older than the stand-down is not a turn this work lost. The
    /// record is per name and the comparison is against the instant the
    /// stand-down began, so a work served before this one started waiting is
    /// still waiting its turn rather than already served.
    #[test]
    fn a_service_older_than_the_stand_down_leaves_the_turn_where_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 0);
        let claimant = "gate: 名字契约（告警规则契约）";
        write_gate_file(
            &dir.path().join(RESERVE_FILE),
            &format!("{claimant}\t{}\n", unix_now().saturating_sub(60)),
        )
        .unwrap();
        write_gate_file(
            &dir.path().join(SERVED_FILE),
            &format!("{}\t{claimant}\n", unix_now().saturating_sub(30)),
        )
        .unwrap();

        assert!(!gate.reserve_build_field("mainline advance"));
        assert!(
            !gate.reserve_build_field("mainline advance"),
            "a service that predates the stand-down says nothing about this turn"
        );
    }

    /// An exclusion that is turned away by a *build* claims the next one without
    /// its caller having to say so: the sweep's cycle is long and the builds it
    /// is losing to arrive back to back, so the walk after a refusal would find
    /// the next build already started. This is the wiring, not the claim itself
    /// — a caller that never asks for the claim is the whole failure mode.
    #[tokio::test]
    async fn an_exclusion_refused_by_a_build_claims_the_next_one() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 0);
        let running = gate.try_acquire("a build that is running").await.unwrap();

        assert!(
            gate.try_acquire_exclusive("a build-cache sweep")
                .await
                .is_err(),
            "a build is holding the field, so nothing can be excluded from it"
        );
        assert_eq!(
            gate.reservation().map(|(what, _)| what).as_deref(),
            Some("a build-cache sweep"),
            "the refused exclusion must have claimed the next build on its own"
        );

        drop(running);
        assert!(
            gate.try_acquire("a change verification").await.is_err(),
            "the claimed build must not go to an arrival"
        );
        let sweep = gate.try_acquire_exclusive("a build-cache sweep").await;
        assert!(
            sweep.is_ok(),
            "the claim is answered by the work that made it"
        );
        assert!(
            gate.reservation().is_none(),
            "and the exclusion taking the field releases it"
        );
    }

    /// An exclusion takes the field whenever it is free, and taking it is not the
    /// same as answering the work that claimed the next build: that work's ask is
    /// still outstanding, so its claim has to outlive the pass. Released here it
    /// is gone before its holder asks again, which for a work on a longer cycle
    /// than the field's traffic is every turn.
    #[tokio::test]
    async fn an_exclusion_leaves_another_works_claim_standing() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 0);
        let running = gate.try_acquire("a build that is running").await.unwrap();
        assert!(gate.try_acquire("mainline advance").await.is_err());
        gate.reserve_build_field("mainline advance");

        drop(running);
        // The sweep stands down for the advance's claim for its turns before it
        // takes the field; what this test is about begins once it does.
        for _ in 0..WALK_YIELD_LIMIT {
            assert!(
                gate.try_acquire_exclusive("a build-cache sweep")
                    .await
                    .is_err(),
                "the advance claimed the next build, and the sweep has turns left"
            );
        }
        let sweep = gate
            .try_acquire_exclusive("a build-cache sweep")
            .await
            .unwrap();
        assert_eq!(
            gate.reservation().map(|(what, _)| what).as_deref(),
            Some("mainline advance"),
            "the sweep's pass does not answer the advance's ask"
        );
        drop(sweep);
        assert!(
            gate.try_acquire("a change verification").await.is_err(),
            "and arrivals are still held out until that ask is answered"
        );
        let waiting = gate.try_acquire("mainline advance").await.unwrap();
        drop(waiting);
        assert!(
            gate.reservation().is_none(),
            "answered by its own work, and released then"
        );
    }

    /// A caller that records "I claimed the next build" has to record whether
    /// the write happened. On 2026-10-19 the mainline recorded a claim on its
    /// third refusal while the file named `host build`, so the reading said a
    /// waiting work had a turn it never had.
    #[test]
    fn a_claim_left_to_another_work_is_not_reported_as_this_works() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 0);

        assert!(
            gate.reserve_build_field("mainline advance"),
            "the first asker writes the claim and is told so"
        );
        assert!(
            !gate.reserve_build_field("change verification"),
            "another work's fresh claim stays with it, so nothing was written for this ask"
        );
        assert_eq!(
            gate.reservation().map(|(what, _)| what).as_deref(),
            Some("mainline advance")
        );
        assert!(
            gate.reserve_build_field("mainline advance"),
            "refreshing one's own claim is still a write, and still reported"
        );
    }

    /// A refusal is not a licence to take the turn another work is holding —
    /// arrivals stand down on the claim itself, whichever work left it. A second
    /// claim adds nothing to that and costs the work that asked first its place,
    /// so the first claim stands until its holder is answered or it lapses.
    #[tokio::test]
    async fn a_claim_already_held_is_left_to_its_holder() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 0);
        let running = gate.try_acquire("a build that is running").await.unwrap();
        gate.reserve_build_field("a build-cache sweep");
        gate.reserve_build_field("mainline advance");
        assert_eq!(
            gate.reservation().map(|(what, _)| what).as_deref(),
            Some("a build-cache sweep"),
            "the work that asked first keeps the turn it claimed"
        );

        drop(running);
        assert!(
            gate.try_acquire("a change verification").await.is_err(),
            "arrivals stand down on that claim just the same"
        );
        let sweep = gate.try_acquire_exclusive("a build-cache sweep").await;
        assert!(sweep.is_ok(), "and it is answered by its own work");
        drop(sweep);
        assert!(gate.reservation().is_none());
    }

    /// The other half of that wiring: while a peer exclusion holds the field,
    /// builds are kept out already, so a second exclusion must not claim the
    /// next one — it would hold them out again after the field is free, with
    /// nothing left that it was claimed for. A shared lock is what tells the
    /// two obstacles apart, and this is where it has to.
    #[tokio::test]
    async fn an_exclusion_refused_by_a_peer_exclusion_claims_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 0);
        let sweep = gate
            .try_acquire_exclusive("a build-cache sweep")
            .await
            .unwrap();

        assert!(
            gate.try_acquire_exclusive("a registry restart")
                .await
                .is_err(),
            "one exclusion at a time"
        );
        assert!(
            gate.reservation().is_none(),
            "a peer exclusion is not a build to be claimed past"
        );

        drop(sweep);
        assert!(
            gate.try_acquire("a change verification").await.is_ok(),
            "builds were never held out by the second exclusion"
        );
    }

    /// A claim that nobody refreshes is a work that stopped asking, and honoring
    /// it would hold builds out for a waiter that is gone. The window is the
    /// whole liveness rule, so it is the thing to test.
    #[tokio::test]
    async fn a_stale_claim_is_not_honored() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 0);
        let stale = unix_now() - shipped().reserve_fresh.as_secs() - 60;
        std::fs::write(
            dir.path().join(RESERVE_FILE),
            format!("mainline advance\t{stale}\n"),
        )
        .unwrap();

        assert!(
            gate.reservation().is_none(),
            "a claim past its window is not a claim"
        );
        assert!(
            gate.try_acquire("a change verification").await.is_ok(),
            "builds are not held out by a waiter that stopped asking"
        );
    }

    /// A fixed bound is the one bound that is not a reading: nothing about the
    /// machine can move it, and the reading has to say so rather than name a
    /// dimension it never looked at.
    #[tokio::test]
    async fn a_configured_bound_is_not_derived_and_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 2, 0);
        assert_eq!(gate.bound(), 2);
        assert_eq!(gate.ceiling(), (2, DIM_OVERRIDE));
        assert!(
            !dir.path().join(BOUND_FILE).exists(),
            "a gate that derives nothing has nothing to write down for the host"
        );
    }

    fn derived_gate(dir: &Path, wait_secs: u64) -> Arc<BuildGate> {
        Arc::new(BuildGate::new(&BuildGateConfig {
            enabled: true,
            max_concurrent: 0,
            wait_secs,
            lock_dir: dir.to_string_lossy().into_owned(),
            ..BuildGateConfig::default()
        }))
    }

    /// The bound is a property of the directory, not of the gate instance: two
    /// builders in different processes share nothing but the slot files, so if
    /// the bound were per instance every process would enforce its own and the
    /// host would see the sum.
    #[tokio::test]
    async fn two_gates_on_one_directory_bound_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let one = gate(dir.path(), 1, 0);
        let other = gate(dir.path(), 1, 0);

        let held = one.try_acquire("in this gate").await.unwrap();
        assert!(
            other.try_acquire("in the other gate").await.is_err(),
            "the other builder sees the slot as taken"
        );

        drop(held);
        assert!(
            other.try_acquire("now free").await.is_ok(),
            "the slot is free for the other builder once it is released"
        );
    }

    /// A slot comes back with the permit that took it, not with the last copy of
    /// its open file description.
    ///
    /// `flock` is owned by the open file description, and this process is not the
    /// only holder of that description: a child forked while the slot is held
    /// carries a copy until it reaches `exec`, and a `dup` leaves a second
    /// reference for as long as its owner keeps it. Letting the slot come back
    /// only when the last copy closes meant a caller arriving inside that window
    /// -- microseconds after the holder dropped its permit -- was told the slot
    /// was still taken, and on a host with one slot a stray child could pin it
    /// long after the work that took it had finished. The permit releases the
    /// lock on the description before its handles close, so the copy cannot
    /// outlive the permit's decision.
    ///
    /// The copy below is a `dup` rather than a forked child, because a fork copies
    /// the whole fd table: forked before it narrows that table, the child also holds
    /// what every other test in this binary has open, and each of those is a
    /// reference on somebody else's lock. The `dup` shares the description exactly
    /// as a forked child does, so it keeps the slot taken for as long as a child
    /// would have.
    ///
    /// Both files a permit holds are checked, because they are held for different
    /// readers: the slot is what the next build waits for, and the claim is what a
    /// cache sweep waits for.
    #[tokio::test]
    async fn a_slot_comes_back_with_the_permit_though_a_copy_of_the_lock_file_survives() {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

        fn duplicate(file: &std::fs::File) -> OwnedFd {
            // SAFETY: `file` is open for as long as the caller keeps it, so its
            // descriptor is valid, and the returned descriptor is this test's to
            // close exactly once.
            let fd = unsafe { libc::dup(file.as_raw_fd()) };
            assert!(fd >= 0, "dup failed");
            // `dup` copies the description but not the close-on-exec flag, and the
            // file it came from was opened with that flag set. Left clear, the copy
            // would ride into any child another test in this binary spawns during
            // the window and keep the lock held past the exec -- a reference this
            // test cannot see and does not drop. Setting the flag back keeps the
            // only references the ones this test holds.
            // SAFETY: `fd` is open and this thread owns it.
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
            assert!(flags >= 0, "fcntl F_GETFD failed");
            // SAFETY: as above; `F_SETFD` with a value built from the flags just read.
            let set = unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) };
            assert!(set >= 0, "fcntl F_SETFD failed");
            // SAFETY: `fd` is a fresh descriptor owned by nobody else.
            unsafe { OwnedFd::from_raw_fd(fd) }
        }

        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 0);

        let permit = gate.try_acquire("the holding build").await.unwrap();
        // A build holds its claim and then its slot, in that order.
        let claim_copy = duplicate(&permit.held[0]);
        let slot_copy = duplicate(&permit.held[1]);

        drop(permit);
        assert!(
            gate.try_acquire_exclusive("sweeping the build cache")
                .await
                .is_ok(),
            "the field comes back with the permit, not with a copy of its claim"
        );
        let next = gate
            .try_acquire("the next build")
            .await
            .expect("the slot comes back with the permit, not with a copy of its descriptor");
        assert!(next.held());

        drop(next);
        drop(claim_copy);
        drop(slot_copy);
    }

    // proves: evolution.buildGate.waitSecs
    /// The wait budget is the tail of the waits that actually happened.
    ///
    /// The declared budget is 2s. A wait of 1.5s is recorded the way `acquire`
    /// records one (the moment a slot is taken), and the next caller is then
    /// admitted after waiting 2.something seconds -- longer than the declaration,
    /// which is the half of the loop a pure-function test cannot show: the next
    /// acquisition is running against the derived budget, not the pinned one.
    /// The second wait moves the budget again, and the evaluation count says the
    /// loop is computing rather than the number having been written once.
    #[tokio::test]
    async fn the_wait_budget_follows_the_waits_that_actually_happened() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 2);
        assert_eq!(
            gate.effective_wait(),
            Duration::from_secs(2),
            "with nothing measured, the declaration is the budget"
        );
        assert_eq!(gate.wait_budget.evaluations(), 0);

        // The same call `acquire_within` makes when it takes a slot.
        gate.slot_taken(Duration::from_millis(1500));
        assert_eq!(
            gate.wait_budget.evaluations(),
            1,
            "one measured wait is one turn of the loop"
        );
        assert!(
            gate.effective_wait() >= Duration::from_secs(3),
            "a 1.5s wait has to set the next budget at twice that, got {:?}",
            gate.effective_wait()
        );
        assert_eq!(
            gate.wait_budget_ms(),
            gate.effective_wait().as_millis() as u64,
            "the published budget is the one in force"
        );

        // A wait longer than the declared 2s: only the derived budget admits it.
        let held = gate.try_acquire("holder").await.unwrap();
        let waiter = {
            let gate = Arc::clone(&gate);
            tokio::spawn(async move { gate.acquire("queued build").await })
        };
        tokio::time::sleep(Duration::from_millis(2000)).await;
        drop(held);
        let permit = tokio::time::timeout(Duration::from_secs(5), waiter)
            .await
            .expect("the caller is admitted by the derived budget, not the 2s declaration")
            .unwrap()
            .unwrap();
        assert!(permit.held());
        assert_eq!(
            gate.wait_budget.evaluations(),
            2,
            "the caller's own wait is a second sample"
        );
        assert!(
            gate.effective_wait() >= Duration::from_secs(4),
            "the second wait was at least 2s, so the budget follows it, got {:?}",
            gate.effective_wait()
        );

        // And the loop is on the published pacing series, not only in a field.
        let metrics = gate.collect_metrics("").await.unwrap();
        assert!(
            metrics
                .iter()
                .any(|m| m.name == cog_core::pacing::TARGET_METRIC),
            "the wait budget's target must be published under the shared pacing series"
        );
    }

    /// A waiting build is a reading of its own: a gate at its bound with nothing
    /// queued and a gate whose queue is stuck look the same from the outside
    /// unless the waiters are counted.
    #[tokio::test]
    async fn a_waiting_build_is_visible_while_it_waits() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 30);

        let held = gate.try_acquire("holder").await.unwrap();
        let waiter = {
            let gate = Arc::clone(&gate);
            tokio::spawn(async move { gate.acquire("waiter").await })
        };
        // Let the waiter reach the poll loop.
        for _ in 0..50 {
            if gate.waiting.load(Ordering::Relaxed) == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            gate.waiting.load(Ordering::Relaxed),
            1,
            "the queued build is counted while it waits"
        );
        assert!(!waiter.is_finished(), "it is still waiting for the slot");

        drop(held);
        let permit = tokio::time::timeout(Duration::from_secs(5), waiter)
            .await
            .expect("the waiter takes the freed slot")
            .unwrap()
            .unwrap();
        assert!(permit.held());
        assert_eq!(gate.waiting.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn a_gate_at_its_bound_refuses_when_the_wait_budget_runs_out() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 1);

        let _held = gate.try_acquire("holder").await.unwrap();
        let started = Instant::now();
        let refused = gate.acquire("one-shot build").await;
        assert!(refused.is_err(), "a full gate must not hand out a slot");
        assert!(
            started.elapsed() >= Duration::from_secs(1),
            "it waited the configured budget before refusing"
        );
        // Classified as environmental: the same build succeeds when the host
        // frees up, so a caller that reads this as the work failing would
        // retire a change because the machine was busy.
        assert!(matches!(
            refused.unwrap_err(),
            SFError::ResourceExhausted(_)
        ));
        assert!(refused_is_environmental());
        assert_eq!(refused_total(&gate), 1);
        assert_eq!(
            refused_on(&gate, RefusedBy::WaitedOut),
            1,
            "the wall it hit was the wait budget, not a sweep or a reservation"
        );
    }

    fn refused_is_environmental() -> bool {
        SFError::ResourceExhausted("busy".into()).is_environment_failure()
    }

    /// Refusals this gate counted on one wall, whoever asked.
    fn refused_on(gate: &BuildGate, wall: RefusedBy) -> u64 {
        gate.refused
            .iter()
            .map(|asks| asks[wall.index()].load(Ordering::Relaxed))
            .sum()
    }

    /// Refusals this gate counted for one asker, on whatever wall.
    fn refused_by_asker(gate: &BuildGate, what: &str) -> u64 {
        let asker = asker_index(what);
        gate.refused[asker]
            .iter()
            .map(|counter| counter.load(Ordering::Relaxed))
            .sum()
    }

    /// Refusals this gate counted over every wall and every asker.
    fn refused_total(gate: &BuildGate) -> u64 {
        gate.refused
            .iter()
            .flatten()
            .map(|counter| counter.load(Ordering::Relaxed))
            .sum()
    }

    /// A build turned away because the field is being swept is not a host that is
    /// simply busy, and the counter has to say which: one is maintenance standing
    /// the builds down on purpose, the other is capacity. Counted together they
    /// read as the same alert and send an operator to the wrong place.
    #[tokio::test]
    async fn a_build_refused_by_a_sweep_lands_on_its_own_wall() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 2, 0);
        let sweep = gate
            .try_acquire_exclusive("sweeping the build cache")
            .await
            .unwrap();
        assert!(sweep.held(), "the exclusion holds the field");
        let refused = gate.acquire("a one-shot build").await;
        assert!(refused.is_err(), "an exclusion admits no build at all");
        assert_eq!(
            refused_on(&gate, RefusedBy::Excluded),
            1,
            "the sweep is the wall this build hit"
        );
        assert_eq!(
            refused_on(&gate, RefusedBy::Busy),
            0,
            "and it is not the capacity reading, which would send the reader to the bound"
        );
        drop(sweep);
    }

    /// How long the bound costs is the reason to look at it at all: a gate at
    /// its bound with a build queued behind it reads the same as a gate nobody
    /// is waiting on unless the queue time is measured, and the wait alone says
    /// nothing about whether the slot comes back — a build holding a slot for
    /// longer than anyone waits starves everyone else.
    #[tokio::test]
    async fn a_build_that_waited_reports_how_long_it_queued_and_how_long_it_held() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 30);

        let holder = gate.try_acquire("holder").await.unwrap();
        let waiter = {
            let gate = Arc::clone(&gate);
            tokio::spawn(async move { gate.acquire("waiter").await })
        };
        tokio::time::sleep(Duration::from_millis(600)).await;
        drop(holder);
        let permit = tokio::time::timeout(Duration::from_secs(5), waiter)
            .await
            .expect("the waiter takes the freed slot")
            .unwrap()
            .unwrap();

        let worst_wait = reading(&gate, BUILD_GATE_WAIT_MS_MAX).await;
        assert!(
            worst_wait >= 400.0,
            "the wait in the queue is measured, got {worst_wait}ms"
        );
        assert!(
            reading(&gate, BUILD_GATE_WAIT_MS_TOTAL).await >= worst_wait,
            "the wait is summed over the builds that took a slot as well"
        );

        // The holder is still holding when the waiter is let in, so by the time
        // both are released the gate has seen two holds: the totals cannot come
        // out below the worst of them.
        tokio::time::sleep(Duration::from_millis(600)).await;
        drop(permit);
        let worst_hold = reading(&gate, BUILD_GATE_HELD_MS_MAX).await;
        assert!(
            worst_hold >= 400.0,
            "the hold on the slot is measured, got {worst_hold}ms"
        );
        let held_total = reading(&gate, BUILD_GATE_HELD_MS_TOTAL).await;
        assert_eq!(
            reading(&gate, BUILD_GATE_ACQUIRED_TOTAL).await,
            2.0,
            "both builds took a slot, so the denominator of the means is 2"
        );
        assert!(
            held_total >= 800.0 && held_total > worst_hold,
            "both holds are summed, got {held_total}ms against a worst of {worst_hold}ms"
        );
    }

    /// A gate that refuses a build is not a gate that made it queue: the wait
    /// that ended in a refusal is either the whole budget or, for a caller that
    /// comes back later, no wait at all, so its length is already said by which
    /// of the two it was. Summing it into the queue delay would let a polling
    /// caller that is turned away every tick drag the mean towards zero — the
    /// one number a reader would size the bound with.
    #[tokio::test]
    async fn a_wait_that_ended_in_a_refusal_is_not_a_queue_delay() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 1);

        let _held = gate.try_acquire("holder").await.unwrap();
        let waited_before = reading(&gate, BUILD_GATE_WAIT_MS_TOTAL).await;
        let worst_before = reading(&gate, BUILD_GATE_WAIT_MS_MAX).await;

        let started = Instant::now();
        assert!(
            gate.acquire("one-shot build").await.is_err(),
            "the gate is full"
        );
        assert!(
            started.elapsed() >= Duration::from_secs(1),
            "the refused caller really did wait out the budget"
        );

        assert_eq!(
            reading(&gate, BUILD_GATE_WAIT_MS_TOTAL).await,
            waited_before,
            "the refused wait was added to the queue delay"
        );
        assert_eq!(
            reading(&gate, BUILD_GATE_WAIT_MS_MAX).await,
            worst_before,
            "the refused wait was counted as the worst wait of a build that ran"
        );
    }

    /// Whether a wait of 25s is short or long depends on the budget it was
    /// allowed to use, and that number is configuration: a reader comparing a
    /// wait against a value they had to go and look up elsewhere is not reading
    /// a panel.
    #[tokio::test]
    async fn the_wait_budget_is_published_as_the_wall_a_wait_is_refused_at() {
        let dir = tempfile::tempdir().unwrap();
        let budgeted = gate(dir.path(), 1, 30);
        assert_eq!(
            reading(&budgeted, BUILD_GATE_WAIT_BUDGET_MS).await,
            30_000.0
        );

        let off = Arc::new(BuildGate::new(&BuildGateConfig {
            enabled: false,
            max_concurrent: 4,
            wait_secs: 30,
            lock_dir: dir.path().to_string_lossy().into_owned(),
            ..BuildGateConfig::default()
        }));
        assert_eq!(
            reading(&off, BUILD_GATE_WAIT_BUDGET_MS).await,
            0.0,
            "no gate in force means no wall, not a budget nobody enforces"
        );
    }

    /// A gate that is not in force must not silently look like one that is: the
    /// slot reading is 0, and the permit says it holds nothing.
    #[tokio::test]
    async fn a_gate_out_of_force_hands_back_an_empty_permit() {
        let dir = tempfile::tempdir().unwrap();
        let disabled = Arc::new(BuildGate::new(&BuildGateConfig {
            enabled: false,
            max_concurrent: 4,
            wait_secs: 0,
            lock_dir: dir.path().to_string_lossy().into_owned(),
            ..BuildGateConfig::default()
        }));
        assert!(!disabled.in_force());

        let permit = disabled.try_acquire("ungated build").await.unwrap();
        assert!(!permit.held());
        drop(permit);
        assert_eq!(disabled.in_flight.load(Ordering::Relaxed), 0);
        assert_eq!(refused_total(&disabled), 0);
        assert_eq!(
            reading(&disabled, BUILD_GATE_HELD_MS_TOTAL).await,
            0.0,
            "a build that was never gated never held a slot to report"
        );
        let slots = reading(&disabled, BUILD_GATE_SLOTS).await;
        assert_eq!(slots, 0.0, "an out-of-force gate publishes no slots");
    }

    /// A pinned bound is the number this gate admits, so it is also the number
    /// the directory has to say to everyone else: the host's own client reads
    /// the bound from a file and takes only the slot files it finds, so a pin
    /// that never wrote either leaves that builder holding itself to the last
    /// derived number while the gate hands out the operator's. Measured on a
    /// deployment pinned to two slots over a directory whose file still said
    /// one: the pod took a second slot and the host-side script kept taking one.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_pinned_bound_is_written_where_the_other_builders_read_it() {
        let dir = tempfile::tempdir().unwrap();
        let pinned = gate(dir.path(), 3, 30);
        // What a derived round left behind: one slot on disk, one in the file.
        pinned.persist_bound(1);
        assert_eq!(pinned.persisted_bound(), Some(1));
        assert!(!dir.path().join("slot-1.lock").exists());

        let slots = reading(&pinned, BUILD_GATE_SLOTS).await;

        assert_eq!(slots, 3.0, "the pin is the bound the gate admits");
        assert_eq!(
            pinned.persisted_bound(),
            Some(3),
            "the bound other builders read is the bound this gate enforces"
        );
        assert!(
            dir.path().join("slot-2.lock").exists(),
            "the slots the pin admits are laid out for a builder that cannot make them"
        );
    }

    /// A directory that cannot be created leaves the gate out of force rather
    /// than binding it to something no other builder will ever lock.
    #[tokio::test]
    async fn a_gate_that_cannot_create_its_directory_is_not_in_force() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("not-a-dir");
        std::fs::write(&file, b"x").unwrap();
        let g = gate(&file, 1, 0);
        assert!(!g.in_force());
        assert!(!g.try_acquire("x").await.unwrap().held());
    }

    /// Whether two builders exclude each other is decided by the directory they
    /// point at, and nothing else in any reading says so. Publishing the
    /// directory's `dev:ino` is what makes "both are gating, separately" a
    /// readable state instead of an invisible one.
    #[tokio::test]
    async fn the_slot_directory_identity_is_published() {
        let dir = tempfile::tempdir().unwrap();
        let g = gate(dir.path(), 2, 0);
        let metrics = g.collect_metrics("D5").await.unwrap();
        let slots = metrics
            .iter()
            .find(|m| m.name == BUILD_GATE_SLOTS)
            .expect("the slots reading is published");
        assert_eq!(slots.value, 2.0);
        assert_eq!(
            slots.labels.get("dir").map(String::as_str),
            Some(g.identity().as_str())
        );
        assert_ne!(
            g.identity(),
            "absent",
            "the directory the gate created can be identified"
        );
        let elsewhere = tempfile::tempdir().unwrap();
        assert_ne!(
            g.identity(),
            gate(elsewhere.path(), 1, 0).identity(),
            "two directories are told apart"
        );
    }

    async fn reading(gate: &Arc<BuildGate>, name: &str) -> f64 {
        gate.collect_metrics("D5")
            .await
            .unwrap()
            .into_iter()
            .find(|m| m.name == name)
            .unwrap_or_else(|| panic!("{name} is published"))
            .value
    }

    /// The refusal counter summed over every wall, from the published rows: the
    /// one number the counter carried before it was split.
    async fn refused_reading(gate: &Arc<BuildGate>) -> f64 {
        gate.collect_metrics("D5")
            .await
            .unwrap()
            .into_iter()
            .filter(|m| m.name == BUILD_GATE_REFUSED_TOTAL)
            .map(|m| m.value)
            .sum()
    }

    fn inactive(dir: &Path) -> Arc<dyn Observable> {
        install_for(
            &BuildGateConfig {
                enabled: true,
                max_concurrent: 4,
                wait_secs: 0,
                lock_dir: dir.to_string_lossy().into_owned(),
                ..BuildGateConfig::default()
            },
            false,
        )
    }

    /// A process that runs no builds still has to be readable as such: the series
    /// is published at zero rather than left out, because "this deployment never
    /// reported" and "this deployment bounds nothing" are the two states an
    /// operator has to tell apart, and an absent series says neither.
    #[tokio::test]
    async fn a_process_that_runs_no_builds_publishes_the_series_at_zero() {
        let dir = tempfile::tempdir().unwrap();
        let published = inactive(dir.path()).collect_metrics("D5").await.unwrap();
        let names: Vec<&str> = published.iter().map(|m| m.name.as_str()).collect();
        let mut expected = vec![
            BUILD_GATE_SLOTS,
            BUILD_GATE_CEILING,
            BUILD_GATE_OCCUPIED,
            BUILD_GATE_IN_FLIGHT,
            BUILD_GATE_EXCLUDED,
            BUILD_GATE_WAITING,
            BUILD_GATE_ACQUIRED_TOTAL,
            BUILD_GATE_IO_OUTSIDE_SECONDS,
        ];
        expected.extend(std::iter::repeat_n(
            BUILD_GATE_REFUSED_TOTAL,
            ASKER_CELLS * RefusedBy::ALL.len(),
        ));
        expected.extend(std::iter::repeat_n(
            BUILD_GATE_RESERVATION_LAPSED_TOTAL,
            ASKER_CELLS,
        ));
        expected.extend(std::iter::repeat_n(
            BUILD_GATE_RESERVATION_RENEW_GAP_SECONDS,
            ASKER_CELLS,
        ));
        expected.extend(std::iter::repeat_n(
            BUILD_GATE_WALK_YIELD_TOTAL,
            ASKER_CELLS * WalkOutcome::ALL.len(),
        ));
        expected.extend([
            BUILD_GATE_WAIT_MS_TOTAL,
            BUILD_GATE_WAIT_MS_MAX,
            BUILD_GATE_HELD_MS_TOTAL,
            BUILD_GATE_HELD_MS_MAX,
            BUILD_GATE_WAIT_BUDGET_MS,
            // Zero means no window has derived a width yet, not "cargo gets
            // no jobs"; the counter beside it is what separates a stable
            // width from a stopped derivation. Both are part of the set a
            // process with no builds publishes.
            BUILD_GATE_CARGO_JOBS,
            BUILD_GATE_CARGO_JOBS_EVALUATIONS_TOTAL,
        ]);
        assert_eq!(
            names, expected,
            "the series set does not depend on whether this process builds"
        );
        for metric in &published {
            assert_eq!(
                metric.value, 0.0,
                "{} must read zero where no build can be admitted",
                metric.name
            );
        }
        // One row per wall and per ask, all of them, even where none has been
        // hit: a reader summing the counter over either label has to get the
        // whole number, not the walls this process happens to have reached nor
        // the works it happens to have refused.
        let grid: Vec<(&str, &str)> = published
            .iter()
            .filter(|m| m.name == BUILD_GATE_REFUSED_TOTAL)
            .filter_map(|m| {
                let reason = m.labels.get(crate::LABEL_REASON)?.as_str();
                let asker = m.labels.get(crate::LABEL_ASKER)?.as_str();
                Some((reason, asker))
            })
            .collect();
        let mut expected_grid: Vec<(&str, &str)> = Vec::new();
        for wall in RefusedBy::ALL {
            for asker in 0..ASKER_CELLS {
                expected_grid.push((wall.as_str(), asker_label(asker)));
            }
        }
        assert_eq!(
            grid, expected_grid,
            "every wall and every ask is published, so a refusal can be attributed to both"
        );
        assert_eq!(
            expected_grid
                .iter()
                .filter(|(_, asker)| *asker == BUILD_GATE_ASKER_UNNAMED)
                .count(),
            RefusedBy::ALL.len(),
            "the unnamed ask is a cell of its own, once per wall"
        );
    }

    /// A refusal has to say which work paid for it and not only which wall
    /// stopped it, because the wall is where the reading is and the work is
    /// where the remedy is: a host with one slot refuses whichever work comes
    /// back, and the work starved every round is the one nobody can see.
    ///
    /// The words the works ask under are a closed set, so an ask that is not on
    /// it is counted rather than lost: the total over the asks is still the
    /// total the counter published before this label existed.
    #[tokio::test]
    async fn a_refusal_says_which_work_paid_for_it() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 0);
        let _held = gate.try_acquire("change verification").await.unwrap();

        for _ in 0..2 {
            assert!(
                gate.try_acquire("mainline advance").await.is_err(),
                "the one slot is held, so the rollout is refused"
            );
        }
        assert!(
            gate.try_acquire("a build in the first slot").await.is_err(),
            "an ask the table does not name is refused like any other"
        );

        assert_eq!(refused_by_asker(&gate, "mainline advance"), 2);
        assert_eq!(refused_by_asker(&gate, "change verification"), 0);
        assert_eq!(
            refused_by_asker(&gate, "a build in the first slot"),
            1,
            "an ask under words the gate does not list is counted, not dropped"
        );
        assert_eq!(refused_total(&gate), 3);

        let published = gate.collect_metrics("D5").await.unwrap();
        let row = |asker: &str| -> Option<f64> {
            published
                .iter()
                .find(|m| {
                    m.name == BUILD_GATE_REFUSED_TOTAL
                        && m.labels.get(crate::LABEL_ASKER).map(String::as_str) == Some(asker)
                })
                .map(|m| m.value)
        };
        assert_eq!(row("mainline_advance"), Some(2.0));
        assert_eq!(row("change_verification"), Some(0.0));
        assert_eq!(row(BUILD_GATE_ASKER_UNNAMED), Some(1.0));
        assert_eq!(
            published
                .iter()
                .filter(|m| m.name == BUILD_GATE_REFUSED_TOTAL)
                .map(|m| m.value)
                .sum::<f64>(),
            3.0,
            "summed over the asks the counter is the number it carried before the label"
        );
    }

    /// The host's own clients are one work, whatever step they are running.
    ///
    /// Their names carry the step (`gate: 名字契约（告警规则契约）`) or the
    /// worktree (`host build (wt-emp2)`), so a vocabulary of exact words matches
    /// none of them and every one of their refusals landed in the unnamed cell.
    /// On 2026-11-10 that cell is where the work that held the mainline advance
    /// off for three hours would have been counted -- the reading could not name
    /// it. Anything else still lands in the unnamed cell, which is what that
    /// cell is for.
    #[test]
    fn the_hosts_step_names_are_counted_under_the_hosts_cell() {
        let host = BUILD_GATE_ASKERS
            .iter()
            .position(|(words, _)| *words == BUILD_GATE_HOST_ASKER)
            .expect("the host has a cell");
        assert_eq!(asker_index("gate: 名字契约（告警规则契约）"), host);
        assert_eq!(asker_index("gate: clippy --workspace"), host);
        assert_eq!(asker_index("host build (wt-emp2)"), host);
        assert_eq!(asker_index(BUILD_GATE_HOST_ASKER), host);
        assert_ne!(asker_index("mainline advance"), host);
        assert_eq!(
            asker_index("a build in the first slot"),
            BUILD_GATE_ASKERS.len(),
            "a name that is neither listed nor host-shaped is still unnamed"
        );
    }

    /// The count a rule reads is per-host, and a host has one builder process
    /// plus processes that run none. Both carry the directory they are talking
    /// about, so the zero rows are attributable instead of anonymous.
    #[tokio::test]
    async fn every_reading_says_which_directory_it_is_about() {
        let dir = tempfile::tempdir().unwrap();
        let builder = gate(dir.path(), 1, 0);
        for metric in builder.collect_metrics("D5").await.unwrap() {
            assert_eq!(
                metric.labels.get("dir").map(String::as_str),
                Some(builder.identity().as_str()),
                "{} is not attributed to a directory",
                metric.name
            );
            assert_eq!(
                metric.labels.get(crate::LABEL_ROLE).map(String::as_str),
                Some(BUILD_GATE_ROLE_BUILDER),
                "{} is not attributed to the role that published it",
                metric.name
            );
        }
        let no_builder = inactive(dir.path());
        for metric in no_builder.collect_metrics("D5").await.unwrap() {
            assert!(
                metric.labels.contains_key("dir"),
                "{} carries no directory",
                metric.name
            );
            assert_eq!(
                metric.labels.get(crate::LABEL_ROLE).map(String::as_str),
                Some(BUILD_GATE_ROLE_CONTROL_PLANE),
                "{} must not read as a builder's row",
                metric.name
            );
        }
    }

    /// The two rules, each asserted against the series this module publishes:
    /// renaming either side leaves both ends self-consistent and the signal gone.
    #[test]
    fn deployed_rules_query_the_metrics_this_module_publishes() {
        let rules = chart_rules();
        let find = |name: &str| -> String {
            rules
                .iter()
                .find(|(rule, _)| rule == name)
                .map(|(_, promql)| promql.clone())
                .unwrap_or_else(|| panic!("rule {name} missing"))
        };

        let refused = find(BUILD_GATE_RULE);
        assert!(
            refused.contains(BUILD_GATE_REFUSED_TOTAL),
            "rule {BUILD_GATE_RULE} must query {BUILD_GATE_REFUSED_TOTAL}, got: {refused}"
        );

        // The reading for the window the gate cannot see: nothing admitted, the
        // disk still stalled. Named here so a rename on either side fails,
        // because the series is worthless without the rule and the rule fires on
        // nothing without the series.
        let outside_io = find(BUILD_GATE_IO_OUTSIDE_RULE);
        assert!(
            outside_io.contains(BUILD_GATE_IO_OUTSIDE_SECONDS),
            "rule {BUILD_GATE_IO_OUTSIDE_RULE} must query {BUILD_GATE_IO_OUTSIDE_SECONDS}, got: {outside_io}"
        );
        assert!(
            outside_io.contains(&format!("\"{BUILD_GATE_ROLE_BUILDER}\"")),
            "rule {BUILD_GATE_IO_OUTSIDE_RULE} must select builders by role, got: {outside_io}"
        );

        // A builder whose gate is not in force is the state the refusal counter
        // cannot show: nothing is being refused, because nothing is being
        // bounded. The rule has to select builders by role, or the zero rows the
        // control plane publishes would keep it firing everywhere.
        let not_in_force = find(BUILD_GATE_IN_FORCE_RULE);
        assert!(
            not_in_force.contains(BUILD_GATE_SLOTS),
            "rule {BUILD_GATE_IN_FORCE_RULE} must query {BUILD_GATE_SLOTS}, got: {not_in_force}"
        );
        assert!(
            not_in_force.contains(&format!("\"{BUILD_GATE_ROLE_BUILDER}\"")),
            "rule {BUILD_GATE_IN_FORCE_RULE} must select builders by role, got: {not_in_force}"
        );

        // The bound settling is a reading about the bound in force, and only
        // about it: the ceiling is a measurement and is allowed to move without
        // anything being wrong, so a rule counting its changes would fire on a
        // host that is behaving. What it counts is changes and not a level --
        // a bound that sat at one all day and a bound crossing one and two four
        // hundred times a day read the same in any snapshot, and the second one
        // is the defect.
        let converging = find(BUILD_GATE_BOUND_RULE);
        assert!(
            converging.contains("changes("),
            "rule {BUILD_GATE_BOUND_RULE} must count changes, got: {converging}"
        );
        assert!(
            converging.contains(BUILD_GATE_SLOTS),
            "rule {BUILD_GATE_BOUND_RULE} must count the bound in force ({BUILD_GATE_SLOTS}), got: {converging}"
        );
    }

    /// The rules written on the host readings read the names this module
    /// publishes, and the one that has to tell a blind gate from a quiet host
    /// keeps reading both sides of that pair.
    ///
    /// The names are asserted here rather than in the alert-rule census because
    /// the census checks that a producer exists somewhere in the tree; this is
    /// the same question one step closer — that the producer is this module and
    /// the rule reads what it emits, which is what a rename breaks.
    #[test]
    fn the_host_rules_read_the_host_readings_this_module_publishes() {
        let rules = chart_rules();
        let find = |name: &str| -> String {
            rules
                .iter()
                .find(|(rule, _)| rule == name)
                .map(|(_, promql)| promql.clone())
                .unwrap_or_else(|| panic!("rule {name} missing"))
        };
        for (rule, series) in [
            ("host_build_volume_free_low", HOST_DISK_FREE_BYTES),
            ("host_memory_available_low", HOST_MEMORY_AVAILABLE_BYTES),
            ("host_pressure_cpu_high", HOST_PRESSURE_AVG60),
            ("host_pressure_io_high", HOST_PRESSURE_AVG60),
            ("host_pressure_memory_high", HOST_PRESSURE_AVG60),
            ("build_gate_host_readings_unpublished", HOST_CPU_CORES),
        ] {
            let promql = find(rule);
            assert!(
                promql.contains(series),
                "rule {rule} must query {series}, got: {promql}"
            );
        }
        // The pressure rules have to name which resource they are asking about;
        // without the label each would fire on the other's stall.
        for (rule, resource) in [
            ("host_pressure_cpu_high", "cpu"),
            ("host_pressure_io_high", "io"),
            ("host_pressure_memory_high", "memory"),
        ] {
            assert!(
                find(rule).contains(&format!("\"{resource}\"")),
                "rule {rule} selects resource=\"{resource}\""
            );
        }
        // The pair rule has to exclude the operator's own bound: that gate
        // derives nothing, so it is not blind when it publishes no host
        // readings.
        let pair = find("build_gate_host_readings_unpublished");
        assert!(
            pair.contains("override"),
            "the pair rule leaves a pinned bound out, got: {pair}"
        );
        assert!(
            pair.contains(BUILD_GATE_CEILING),
            "the pair rule reads the gate's own readings as the side that is present"
        );
    }

    /// Every host reading this module publishes is consumed by one of exactly
    /// two things: the bound divides by it, or a shipped rule reads it.
    ///
    /// This is the closed-set half of the test above, and it is written in cells
    /// rather than in names on purpose. A name-level set is satisfied by one
    /// rule reading one cell of a labelled series: `cogneva_host_pressure_avg60`
    /// read once, by the io rule, used to certify all three stalls, and the cpu
    /// and memory cells were published for two days with nothing on the other
    /// end. What a cell is, here, is a name plus every label whose value differs
    /// between this module's own rows (the `cpu`/`io`/`memory` of the pressure
    /// series, not `dir` or `role`, which every rule aggregates away).
    ///
    /// Which readings the bound divides by is not asserted from a table: each
    /// field is moved on its own and the answer is compared, so the list is read
    /// off the derivation rather than restated beside it. A field the derivation
    /// does not divide by has to be somebody's measurement, and the only
    /// somebody in this deployment is a rule; the disk is that case and says so
    /// in [`HostLoad::disk_free_bytes`].
    ///
    /// The per-dimension ceiling is exempt because its consumer is the bound
    /// itself: it is the row this module reads to decide what to enforce, and
    /// what the ledger entry for a move names.
    #[test]
    fn every_host_reading_is_either_what_the_bound_divides_or_what_a_rule_reads() {
        let baseline = || HostLoad {
            pressure: Pressure {
                cpu_avg10: 0.0,
                cpu_avg60: 1.0,
                io_avg10: 0.0,
                io_avg60: 0.5,
                mem_avg10: 0.0,
                mem_avg60: 0.0,
                mem_available_bytes: shipped().mem_floor_bytes * 2,
                builds_in_flight: 0,
            },
            busy_cores: 1.0,
            sustained_busy_cores: None,
            sustained_cgroup_memory: None,
            cores: 24,
            budget: None,
            disk_free_bytes: Some(1 << 40),
            tuning: shipped(),
            per_build_io: None,
            occupancy_avg60: 0.0,
        };
        let base = baseline();
        let base_ceiling = base.ceiling();
        assert!(
            base_ceiling.0 > 1,
            "the baseline has to leave room in every dimension, or a field that \
             does not move the answer would look like one that cannot: {base_ceiling:?}"
        );

        // Field, the cell it is published as (labels only where the name alone
        // does not identify it), and whether the derivation divides by it. The
        // two columns are not redundant: a field is in the published set by
        // being in the sample, and an input by moving the answer.
        type Mutation = fn(&mut HostLoad);
        // One row of the census: the reading, the labels that tell its cells
        // apart, the mutation that moves it, and whether the bound divides by
        // it. Named rather than spelled inline so the array stays readable.
        type Field = (
            &'static str,
            Option<(&'static str, &'static str)>,
            Mutation,
            bool,
        );
        let fields: [Field; 7] = [
            (
                HOST_CPU_BUSY_CORES,
                None,
                // Both, because the dimension is sized from the median of the
                // history when the caller filled one in and from the instant
                // only when it did not. Moving one and not the other would test
                // the fallback path while claiming to test the host reading.
                |l| {
                    l.busy_cores = 23.0;
                    l.sustained_busy_cores = Some(23.0);
                },
                true,
            ),
            (HOST_CPU_CORES, None, |l| l.cores = 10, true),
            (
                HOST_MEMORY_AVAILABLE_BYTES,
                None,
                |l| {
                    l.pressure.mem_available_bytes =
                        shipped().mem_floor_bytes + shipped().build_peak_rss_bytes * 2
                },
                true,
            ),
            (
                HOST_PRESSURE_AVG60,
                Some(("resource", "io")),
                |l| l.pressure.io_avg60 = shipped().io_stall_budget_pct,
                true,
            ),
            (
                HOST_PRESSURE_AVG60,
                Some(("resource", "cpu")),
                |l| l.pressure.cpu_avg60 = 99.0,
                false,
            ),
            (
                HOST_PRESSURE_AVG60,
                Some(("resource", "memory")),
                |l| l.pressure.mem_avg60 = 99.0,
                false,
            ),
            (
                HOST_DISK_FREE_BYTES,
                None,
                |l| l.disk_free_bytes = Some(1),
                false,
            ),
        ];
        // The divided set is keyed by cell, not by name: the pressure series
        // divides by its io cell and by neither of the other two, and a set that
        // said "the derivation reads cogneva_host_pressure_avg60" would excuse
        // both unused cells -- which is the hole this test was written for.
        let mut divided: Vec<String> = Vec::new();
        for (name, label, mutate, is_input) in fields {
            let mut moved = baseline();
            mutate(&mut moved);
            let ceiling = moved.ceiling();
            let cell = match label {
                Some((label, value)) => format!("{name}{{{label}=\"{value}\"}}"),
                None => name.to_string(),
            };
            if is_input {
                assert_ne!(
                    ceiling, base_ceiling,
                    "{cell} is published as an input of the bound, and moving it to its \
                     extreme left the answer at {base_ceiling:?} -- the derivation stopped \
                     reading it"
                );
                divided.push(cell);
            } else {
                assert_eq!(
                    ceiling, base_ceiling,
                    "{cell} is published as a reading somebody else consumes, but the \
                     derivation divides by it: the comment saying otherwise is wrong"
                );
            }
        }

        let sample = HostReading {
            busy_cores: base.busy_cores,
            cores: base.cores,
            cpu_avg60: base.pressure.cpu_avg60,
            io_avg60: base.pressure.io_avg60,
            mem_avg60: base.pressure.mem_avg60,
            mem_available_bytes: base.pressure.mem_available_bytes,
            disk_free_bytes: base.disk_free_bytes,
            dimensions: base.dimensions(),
        };
        let published = host_metrics(
            Some(sample),
            Origin {
                dir: "x",
                role: BUILD_GATE_ROLE_BUILDER,
            },
        );

        // A label is discriminating when this module's own rows disagree on its
        // value, which is what makes it part of the cell's identity.
        let mut values: std::collections::BTreeMap<
            (String, String),
            std::collections::BTreeSet<String>,
        > = std::collections::BTreeMap::new();
        for metric in &published {
            for (label, value) in &metric.labels {
                values
                    .entry((metric.name.clone(), label.clone()))
                    .or_default()
                    .insert(value.clone());
            }
        }
        let rules = chart_rules();
        let read_by_a_rule = |metric: &RawMetric| {
            rules.iter().any(|(_, promql)| {
                promql.contains(&metric.name)
                    && metric.labels.iter().all(|(label, value)| {
                        let differs = values
                            .get(&(metric.name.clone(), label.clone()))
                            .is_some_and(|set| set.len() > 1);
                        !differs || promql.contains(&format!("{label}=\"{value}\""))
                    })
            })
        };

        let cell_of = |metric: &RawMetric| -> String {
            let mut labels: Vec<String> = metric
                .labels
                .iter()
                .filter(|(label, _)| values[&(metric.name.clone(), (*label).clone())].len() > 1)
                .map(|(label, value)| format!("{label}=\"{value}\""))
                .collect();
            labels.sort();
            if labels.is_empty() {
                metric.name.clone()
            } else {
                format!("{}{{{}}}", metric.name, labels.join(","))
            }
        };

        let mut unread = Vec::new();
        for metric in &published {
            if metric.name == BUILD_GATE_DIMENSION_CEILING {
                continue;
            }
            let cell = cell_of(metric);
            if divided.contains(&cell) || read_by_a_rule(metric) {
                continue;
            }
            if !unread.contains(&cell) {
                unread.push(cell);
            }
        }
        assert!(
            unread.is_empty(),
            "这些宿主读数既没有被界用到、也没有任何已发货的规则在读（发布了却没人接手，{unread:?}）"
        );
    }

    fn chart_rules() -> Vec<(String, String)> {
        let chart = repo_root().join("config/cogneva.json");
        let text = fs::read_to_string(&chart)
            .unwrap_or_else(|e| panic!("{} unreadable: {e}", chart.display()));
        let root: serde_json::Value = serde_json::from_str(&text).expect("chart config is JSON");
        root.pointer("/observability/infra_watch/rules")
            .and_then(|v| v.as_array())
            .expect("infra_watch.rules present")
            .iter()
            .map(|r| {
                (
                    r["name"].as_str().expect("rule has a name").to_string(),
                    r["promql"].as_str().expect("rule has a promql").to_string(),
                )
            })
            .collect()
    }

    /// A refusal has to reach the account with the four things a counter cannot
    /// carry: when it happened, which wall, which bound was in force, and which
    /// work paid for it. The counter beside it survives only as long as the
    /// process does.
    #[tokio::test]
    async fn a_refusal_is_also_an_event_with_its_wall_and_the_bound() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 1);

        let _held = gate.try_acquire("holder").await.unwrap();
        assert!(gate.acquire("one-shot build").await.is_err());

        let events = gate.drain_events();
        assert_eq!(events.len(), 1, "one refusal, one event: {events:?}");
        let event = &events[0];
        assert_eq!(event.kind, ResourceEventKind::AdmissionRefusal);
        assert_eq!(event.outcome, ResourceEventOutcome::Refused);
        assert!(
            event.subject.starts_with("one-shot build:"),
            "the subject names the work that was turned away: {}",
            event.subject
        );
        assert!(
            event.subject.ends_with(RefusedBy::WaitedOut.as_str()),
            "and the wall that turned it away: {}",
            event.subject
        );
        assert_eq!(event.reading, BUILD_GATE_SLOTS);
        assert_eq!(
            event.reading_value,
            Some(1.0),
            "the bound in force at the refusal is part of the row"
        );
        assert_eq!(event.count, 1);
        assert!(
            gate.drain_events().is_empty(),
            "draining hands the events over once; a second consumer must not see the same refusal"
        );
    }

    /// 第二类生产者走同一条环：拒绝这次滚动 Job 的是集群的配额准入，不是构建槽
    /// 的控制律，但账上的消费者只有一个。环属于**进程**，不属于界——两本账会让
    /// 「有一条消费没在跑」这类读数分叉。
    #[tokio::test]
    async fn an_event_from_another_producer_reaches_the_same_consumer() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 1);
        let registered = RegisteredGate(Arc::clone(&gate));
        let event = ResourceEvent {
            kind: ResourceEventKind::AdmissionRefusal,
            occurred_at: chrono::Utc::now(),
            subject: "mainline advance:quota".to_string(),
            actor: "cogneva-evolution-abc".to_string(),
            reading: "kubectl:job-failed-condition".to_string(),
            reading_value: None,
            from_value: None,
            to_value: None,
            outcome: ResourceEventOutcome::Refused,
            detail: serde_json::json!({"wall": "quota"}),
            count: 1,
        };
        ProcessGate::record_event(&registered, event.clone());
        assert_eq!(
            gate.drain_events(),
            vec![event],
            "an event handed in through the process-facing gate is the one the consumer takes"
        );
        assert!(gate.drain_events().is_empty());
    }

    /// A bound that moved carries both ends and the reading it moved on; a bound
    /// that did not move is not an event at all, or every quiet window would add
    /// a row saying nothing happened.
    ///
    /// And it carries enough of the window to answer *why* later. Two windows can
    /// answer the same ceiling for opposite reasons -- one while a build of ours
    /// is writing, one while somebody else is -- and the ledger is the only place
    /// that distinction survives the log rotating away. A row with just the
    /// ceiling and the dimension makes the two identical, which is exactly the
    /// question asked when the bound is seen to move every few minutes.
    #[test]
    fn a_bound_that_moved_is_an_event_with_both_ends() {
        let dir = Path::new("/tmp/gate-dir");
        let ours = BoundInputs {
            cores: 24,
            busy_cores: 20.0,
            sustained_busy_cores: Some(14.5),
            io_avg60: 46.50,
            builds_in_flight: 1,
            per_build_io: Some(46.0),
            occupancy_avg60: 1.0,
            ..BoundInputs::default()
        };
        let theirs = BoundInputs {
            builds_in_flight: 0,
            io_avg60: 46.77,
            occupancy_avg60: 0.0,
            ..ours
        };
        let moved = bound_move_event(1, 3, 3, DIM_IO, true, dir, &ours)
            .expect("a move from 1 to 3 is an event");
        assert_eq!(moved.kind, ResourceEventKind::BoundChange);
        assert_eq!(moved.outcome, ResourceEventOutcome::Applied);
        assert_eq!(moved.subject, "build_gate.bound");
        assert_eq!(moved.reading, BUILD_GATE_CEILING);
        assert_eq!(moved.reading_value, Some(3.0));
        assert_eq!(moved.from_value, Some(1));
        assert_eq!(moved.to_value, Some(3));
        assert_eq!(moved.detail["dimension"], DIM_IO);
        assert_eq!(moved.detail["calm"], true);
        assert_eq!(
            moved.detail["sustained_busy_cores"], 14.5,
            "the row carries the reading the cpu dimension was sized from, not only the instant"
        );

        // The same ceiling, one window later, with the only difference being
        // whose writes the device reading contains. A reader has to be able to
        // tell these apart without the log.
        let later = bound_move_event(3, 1, 1, DIM_IO, false, dir, &theirs)
            .expect("a move from 3 to 1 is an event");
        for key in [
            "io_avg60",
            "builds_in_flight",
            "per_build_io",
            "occupancy_avg60",
        ] {
            assert!(
                !moved.detail[key].is_null() && !later.detail[key].is_null(),
                "row carries no {key}：两窗只差在飞构建数，缺了它就分不出是谁的写在读数里"
            );
        }
        // `per_build_io` is what the device has taught across windows, so it is
        // the same in both; the other three are what changed, and they are the
        // difference the row has to preserve.
        for key in ["io_avg60", "builds_in_flight", "occupancy_avg60"] {
            assert_ne!(
                moved.detail[key], later.detail[key],
                "{key} 在两窗之间本该不同（我们自己的构建 vs 别人的写回），行里却一样"
            );
        }
        assert!(
            bound_move_event(2, 2, 2, DIM_IO, false, dir, &ours).is_none(),
            "a bound that stayed where it was is not a move"
        );
    }

    /// The ring is bounded, and what it pushes out is counted: a consumer that
    /// is not running must not make the account look like a world in which
    /// nothing happened.
    #[tokio::test]
    async fn a_full_ring_drops_the_oldest_and_counts_it() {
        let dir = tempfile::tempdir().unwrap();
        let gate = gate(dir.path(), 1, 1);
        let event = |n: i64| ResourceEvent {
            kind: ResourceEventKind::AdmissionRefusal,
            occurred_at: chrono::Utc::now(),
            subject: format!("asker-{n}"),
            actor: "test".to_string(),
            reading: BUILD_GATE_SLOTS.to_string(),
            reading_value: Some(1.0),
            from_value: None,
            to_value: None,
            outcome: ResourceEventOutcome::Refused,
            detail: serde_json::json!({}),
            count: 1,
        };
        for n in 0..(EVENT_RING_CAPACITY as i64 + 10) {
            gate.record_event(event(n));
        }
        assert_eq!(gate.events_dropped(), 10);
        let drained = gate.drain_events();
        assert_eq!(drained.len(), EVENT_RING_CAPACITY);
        assert_eq!(
            drained[0].subject, "asker-10",
            "the oldest are the ones pushed out, and the newest are what a consumer gets"
        );
    }
}
