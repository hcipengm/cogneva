//! principle: feedback_a_cell_named_for_a_contradiction_counts_the_normal_lifecycle
//! principle: feedback_an_expected_reading_counts_the_set_the_reader_walks_not_the_source_population
//! principle: feedback_a_rows_root_must_be_where_its_gate_is_declared_not_a_fixed_root
//! principle: feedback_a_marker_introduced_today_reads_yesterdays_corpus_as_absent
//! principle: feedback_a_principle_debt_row_asks_the_public_tree_for_a_gate_most_carriers_keep_elsewhere
//! The resident maintenance loop for the change ledger.
//!
//! The ledger's authoritative copy is the platform's own `change_ledger` table,
//! which nobody edits by hand: one row per change, identity `kind:scope:literal`,
//! and a state only a measurement may move. What maintains it is this resident
//! interval loop -- registered in the main process's plugin and elected through
//! the owner lease, so the table has exactly one writer at any moment.
//!
//! As with the memory-decay loop, a process that is not qualified for the seat
//! is excluded by *not starting this loop* rather than by the lease refusing it:
//! a process whose storage holds no shared database never reaches this point, so
//! it never becomes a candidate.
//!
//! Four things happen here, and the measuring is the only one that moves a row.
//! The loop folds the intake into the account -- declarations queued by other
//! parties become readings, through the same reading path a direct write would
//! use -- it reads what the platform's own principle account says about the rules
//! it holds the same way, it reads the outstanding set back out, saying plainly
//! when a read failed, and it measures that set against the tree, through the one
//! call that may move a state. Every intake is mechanical: it carries what a
//! document or another account asked for and adds nothing of its own, so this
//! loop cannot make a change look done by reading anything into it.
//!
//! The third thing is what makes the ledger a driver rather than a record: the
//! rows a measurement found `pending` are handed to the goal path, one task each,
//! so "the ledger says this is still owed" is where a change gets worked on
//! from. Handing over is not finishing. A dispatched change keeps its state
//! and only a later measurement -- of the tree, after someone has changed it --
//! can move the row, so a task that reported success changes nothing by itself.
//!
//! A row whose check could not be run keeps the state a document gave it and is
//! named in the pass's own line, so "nothing has looked at this" and "something
//! looked and could not tell" stay apart -- and the count of the second is a
//! reading rather than a silence. Whether the row is asked again turns on
//! whether a re-run could answer differently: a look that failed, or a path this
//! revision happens not to have, is a property of a tree that moves and is asked
//! again after [`UNMEASURABLE_RETRY`]; a reason that is a property of the row
//! itself -- no evaluator for its kind, a predicate no line can hold, a path the
//! tree structurally cannot hold -- is retracted to `undecided` instead of being
//! re-asked forever, because re-asking measures the same nothing every time.
//!
//! What used to be the second reading source -- files in the tree listing
//! dependencies owed removal, core modules owed a move, and `.rs` files no `mod`
//! declaration reaches -- is not one any more, and this note is here so the next
//! reader does not go looking for it. The registries left with the tree, the debt
//! they carried is declared in the platform's own account under the same
//! identities, and the driving leg is this one: those rows enter this account and
//! `dispatch_pass` hands them out from here. A frozen plan that had the same debt
//! driven from the principle ledger's own side, and a separate `principle_debt`
//! reading family minted for it, are void with the registries: a debt row is a row
//! of this account, counted by the pass's own line, and a name nothing publishes
//! from is what the closed metric-name set refuses.
//!
//! What survives of them is the rule they were held to, which is the rule for
//! anything read out of the tree: a reading and not a second account, entering
//! through the same call a declaration does, and retired when the tree stops
//! carrying what it asked for rather than when a file stops listing it -- because
//! a file nobody edited would otherwise be able to close an account by deleting
//! its own line, which is the self-reported completion this whole loop is built
//! to refuse.
//!
//! The second is the platform's own principle account, and that it is an account
//! rather than a file is the whole of the difference. What is wrong with a rule
//! is read there, and there are two things it knows: the rules nothing has found
//! a gate for, and the rules a gate has had to refuse work for. They are one
//! intake and not two, because the subject is one -- a gate is the organ that
//! enforces a rule, not the rule -- and a principle that is in both faces has one
//! piece of work, which two intakes would write twice under one identity with the
//! second overwriting the first one's words on every tick.
//!
//! The tier a memory declares says which lane a missing check belongs in, and it
//! is reported rather than required: a principle whose tier nobody has declared
//! has no lane to name, and the goal says that instead of naming one this loop
//! would have had to invent. Leaving such a rule out is the one place this intake
//! could lose a rule that only ever existed as a memory, which is the largest
//! part of that account. A principle a person holds is left out, for the reason
//! that account's own look refuses to call it a debt -- no machine gate is meant
//! to exist for it, so a task would be work nothing could ever close -- and it is
//! counted, because how many rules no machine may ever check is a reading in its
//! own right. What closes one of these rows is the tree carrying a header
//! declaring the gate, which is the same declaration the principle account's own
//! look reads, so both accounts close a row on one fact.
//!
//! The refusal reading rides on the row rather than being an intake of its own: a
//! rule screened only at the moment of the act is one whose state the platform
//! cannot see, so a rule that keeps being broken there wants exactly what an
//! ungated rule wants, and the ask is the same. What a refusal adds is the reason
//! the row exists rather than a different row. Closing it therefore says the rule
//! became judgeable and says nothing about the refusals; what would settle "they
//! stopped" is a fact about the account and not about the tree, and a row that
//! claimed it without naming such a fact would be the permanent debt this loop
//! refuses to mint.
//!
//! And the last reading is the second face of "is it done". The tree answers
//! whether the project's own line carries a change, and nothing in the tree
//! answers whether the workloads are running that revision -- they are apart for
//! the whole of every rollout, and no reading of the tree can see across the
//! gap. That second answer comes from a source published by whoever can read the
//! cluster, and this loop compares the account's landed rows against it, naming
//! the ones the running revision does not carry and saying so differently when
//! the comparison cannot be taken at all. It moves no row: being out of effect
//! is a fact about a face this account does not own, and the tree's own answer
//! stands.
//!
//! principle: feedback_a_version_bit_on_a_dispatch_id_must_keep_generation_zero_identical
//! principle: feedback_a_typed_field_that_exists_may_never_have_been_filled
//! principle: feedback_a_reader_that_knows_one_path_answers_no_product_about_a_product_that_was_produced
//! principle: feedback_a_stronger_claim_may_not_be_checked_less_often_than_a_weaker_one
//! principle: feedback_two_renderings_of_one_quantity_may_differ_by_a_declared_window

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use tracing::{debug, info, warn};

use cog_core::{
    metric_names, BlockCensus, BlockingSurface, ChangeBlock, ChangeIdentity, ChangeLedgerRow,
    ChangeLedgerStore, ChangeMeasurement, ChangePriority, ChangeReading, ChangeReopen,
    ChangeSource, ChangeState, DemandClosure, DispatchDecision, DispatchState, LiveRevision,
    LiveRevisionSource, LlmPoolStatus, LlmWindowPace, MetricsBackend, OrchestratorControl,
    OwnerLeaseBroker, PoolReading, PoolWait, PrincipleCheckKind, PrincipleLedgerStore,
    PrincipleRow, RemeasureBacklog, RetireReason, RoundEvents, RoundOpened, SFResult,
    ShutdownSignal, StateBackend, Task, TaskStatus, TaskType, WriteWindow,
};

use cog_core::contract::llm::UpstreamFailure;
use cog_core::contract::outcome::FailureCause;
use cog_core::contract::outcome::{declares, TERMINAL_ENV_FAILURE_PREFIX};

use crate::change_measure::{CheckOutcome, CheckTree, Reach, Snapshot, UnsettledReason, GREP_KIND};
use crate::principle_measure::HOST_REGISTRY_READ_NO_GATE;

/// This loop's name in the process liveness registry, and the value of
/// `cogneva_loop_tick_age_seconds{loop=...}`.
pub const CHANGE_LEDGER_LOOP: &str = "change_ledger";

/// This loop's role name on the owner lease: who maintains the ledger.
///
/// The same value as the loop name, but the two read different surfaces: the
/// loop name labels the liveness and ownership readings (`{loop=...}`), the role
/// name is the row in `cogneva_owner_leases.role`. They agree now; changing one
/// is not changing the other.
pub const CHANGE_LEDGER_ROLE: &str = "change_ledger";

/// How long one round waits for the next.
///
/// The ledger moves on two events only: a document being read into it, or a
/// change being measured again. Both are human-driven and measured in hours, so
/// this period is not "how fast do changes arrive" but "how long before someone
/// notices it stopped being maintained". Minutes rather than seconds keeps the
/// steady state out of the log. The deployed liveness alert derives its
/// threshold from this period (`6 * period`), so changing it changes that
/// threshold.
// cap: fixed — 与 CHANGE_LEDGER_PASS_INTERVAL 的维护节拍、属主租约同一条约定：一轮要装得下它
// keep: 删掉这个界：存活告警的门槛由它推出（6 × 周期）；改周期就是改告警的墙
pub const CHANGE_LEDGER_PASS_INTERVAL: Duration = Duration::from_secs(300);

/// What a reader of a blocked row is told ends the wait.
///
/// Written into `change_ledger.unblock_condition`, so it has to be readable
/// without a meeting and phrased as a condition rather than as a status: the
/// column exists so a later pass -- not the person who declared the block -- can
/// decide the wait is over. The database refuses anything shorter than eight
/// characters, which is the migration saying the same thing.
const POOL_BLOCK_CONDITION: &str = "\
网关至少有一个上游能被池读到：之后任何一拍 change_dispatch_state.decision 为 proceed，\
这一批行就自己解开，不需要有人逐条来清";

/// How many firing alerts one pass reads when it counts the ones no face owns.
///
/// A bound is needed because the read returns the rows themselves; it is set
/// far above any real firing set so that a pass which fills it knows its own
/// count is not a census and says so rather than comparing a truncated pile.
// cap: fixed — 与 CHANGE_LEDGER_PASS_INTERVAL 的维护节拍、属主租约同一条约定：一轮要装得下它
// keep: 删掉这个界：读回的就是行本身，所以要有界；设在远高于任何真实告警集的位置，填满即说明这次不是普查
pub const ALERT_CENSUS_LIMIT: i64 = 5000;

/// How many outstanding rows one round reads.
///
/// The round exists for one thing: to make "the ledger is readable, and this is
/// how much is outstanding" a line in the log with a reading behind it. It is
/// not a work list, so the bound is a fixed small number; a round that does hand
/// work over will pick its own batch size from its own throttle rather than
/// reusing this one.
// cap: fixed — 与 CHANGE_LEDGER_PASS_INTERVAL 的维护节拍、属主租约同一条约定：一轮要装得下它
// keep: 删掉这个界：只给日志一行看的 peek，不是工作清单；真正的批量由做活那一轮按自己的节流取
const OUTSTANDING_PEEK: usize = 50;

/// How many queued declarations one pass folds into the account.
///
/// A pass is a maintenance tick, not a queue drain, so it takes a bounded slice
/// and the next tick takes the rest: an intake that grew large must not make a
/// single tick unbounded, and a tick that ran long would hold the owner lease
/// past the cadence it is renewed on. The queue is written by a person or a
/// script, in batches of tens, so this bound is generous for how it is used --
/// reaching it means the fold is behind, which the backlog reading says anyway.
// cap: fixed — 与 CHANGE_LEDGER_PASS_INTERVAL 的维护节拍、属主租约同一条约定：一轮要装得下它
// keep: 删掉这个界：队列由人或脚本按几十条一批写入；到这个数说明折叠落后了，而后备读数本就会说这件事
const DECLARATIONS_PER_PASS: usize = 200;

/// How many queued retirements one pass folds into the account.
///
/// The same shape as the declaration fold's bound and for the same reason: a
/// pass takes a bounded slice and the next takes the rest, so an intake that grew
/// large cannot make a single tick unbounded or hold the owner lease past its
/// cadence. Retirements are written by a classifier in batches of tens, so this
/// bound is generous for how it is used -- reaching it means the fold is behind,
/// which the backlog reading says anyway.
// cap: fixed — 与 CHANGE_LEDGER_PASS_INTERVAL 的维护节拍、属主租约同一条约定：一轮要装得下它
// keep: 删掉这个界：退役由分类器按几十条一批写入；到这个数说明折叠落后了，而后备读数本就会说这件事
const RETIREMENTS_PER_PASS: usize = 200;

/// How many retirements that say "another account answered this" one pass
/// re-asks.
///
/// Deliberately larger than the fold's bound: those batches are written by a
/// classifier in tens, while this set is every row a repair touched at once, and
/// a bound under it would leave part of the set re-asked only on the pass after
/// -- the rows it did not reach read as retirements nothing will ever revisit.
/// It is still a bound, because the pass holds the owner lease and each row costs
/// a read of the other account.
// cap: fixed — 与 CHANGE_LEDGER_PASS_INTERVAL 的维护节拍、属主租约同一条约定：一轮要装得下它
// keep: 删掉这个界：但仍是界：这一轮持有属主租约，每行都要读另一本账，未扫到的行读作永远没人再看的退役
const RESTORED_ANSWERED_PER_PASS: usize = 1024;

/// How many rows one pass measures against the tree.
///
/// The ledger holds rows in the thousands and a pass that walked all of them
/// would spend the whole interval asking git questions while holding the owner
/// lease. Rows are taken stalest-first, so this bound costs latency rather than
/// coverage: everything outstanding is still reached, in as many passes as it
/// takes.
// cap: fixed — 与 CHANGE_LEDGER_PASS_INTERVAL 的维护节拍、属主租约同一条约定：一轮要装得下它
// keep: 删掉这个界：行的代价是延迟而不是覆盖面：剩余最旧的行下一轮接着取，条数只是把一轮摊开
const MEASUREMENTS_PER_PASS: usize = 200;

/// How many landed rows one pass re-asks because a path their check reads moved.
///
/// The window in [`REOPEN_BOUND`] says how long a wrong `landed` may stand; this
/// says how much of the correction one pass takes. A revision that touched most
/// of the tree must not make one tick unbounded, so the batch is bounded the same
/// way the measurement batch is. What the bound leaves behind is not lost: the
/// window still reaches it, so a wide change costs latency on the rows that did
/// not fit rather than their freshness.
const TOUCHED_PER_PASS: usize = MEASUREMENTS_PER_PASS;

/// How many existing landings one pass fills a parent reading for.
///
/// A repair, not a reading: the column arrived after the rows did, and this is
/// what empties the set of rows that predate it. Every row it takes costs two
/// git calls at a revision from the history, so it is bounded like the batches
/// above; unlike them it does not rotate forever -- a row it writes leaves the
/// set, so the bound is the length of a one-off sweep.
// cap: fixed — 与 CHANGE_LEDGER_PASS_INTERVAL 的维护节拍、属主租约同一条约定：一轮要装得下它
// keep: 删掉这个界：每行要按版本读一次 git 历史；与上面的批量同源，区别是写过的行离开集合，所以这个界就是一次扫完的长度
const PARENT_BACKFILL_PER_PASS: usize = 50;

/// How many retired rows one pass asks whether their surface came back.
///
/// This bound is of a different kind from the batches above, and the difference
/// is stated rather than blurred. Those batches rotate: the write a row's answer
/// produces moves it to the back, so a bound is a delay. Here a row whose scope
/// is still absent writes nothing -- deliberately, because writing a "still
/// gone" marker every pass would touch every retired row forever and make the set
/// never quiet -- so the same rows sit at the head of the order every pass, and a
/// retirement set larger than this bound would ask its oldest rows forever and
/// never reach the rest.
///
/// So this bound is a coverage bound and it has to be larger than the set, not a
/// slice of it. It is set well above the set measured when this was written (58
/// rows) so that ordinary growth stays inside it, and the pass warns when it
/// reads a full batch, which is the only signal that the assumption has been
/// outgrown. What that warning asks for is a rotation key in the read (a cursor
/// persisted with the row), not a larger number here.
// cap: fixed — 与 CHANGE_LEDGER_PASS_INTERVAL 的维护节拍、属主租约同一条约定：一轮要装得下它
// keep: 删掉这个界：读满整批是「这个假设被撑破」的唯一信号，那时的答案是给读加游标，不是把这里的数调大
const RETIRED_RECHECK_PER_PASS: usize = 500;

/// How many queued re-measurements one pass takes.
///
/// Small, and deliberately not sized like the retirement bound beside it: that
/// one has to cover a set the account itself grows, while this queue only holds
/// what a producer asked for because a rule it owns was corrected. A producer
/// that queued the whole account would be using this as a sweep, which is what
/// the outstanding pass already is; the bound keeps one pass from becoming a
/// full pass over the tree on a producer's word. A full batch warns rather than
/// growing, because the answer to a queue that outgrew it is to ask why.
// cap: fixed — 与 CHANGE_LEDGER_PASS_INTERVAL 的维护节拍、属主租约同一条约定：一轮要装得下它
// keep: 删掉这个界：存在的活那一轮本身就是界；这个数只防「凭生产者一句话就把一轮变成整棵树」
const REMEASURE_PER_PASS: usize = 64;

/// How many owed rows one pass hands over.
///
/// The same bound, of the same shape, as the three folds above: a pass is a
/// maintenance tick, not a queue drain, so it hands over a bounded slice and the
/// next tick takes the rest -- an owed set that grew large must not make a
/// single tick unbounded, and unlike a fold a hand-over is not a write this
/// process finishes: it is work the goal path then pays for, so handing over a
/// whole backlog at once spends the pool on one tick's worth of rows.
///
/// This number is a **value with a stated source, and the source is not a
/// measurement**: it is the tolerance this same tick already applies to every
/// other set it touches, and those three were themselves chosen, for a reason
/// that does not transfer here (their queues are written by a person or a script,
/// in batches of tens). What would make it derived is a reading this tree does
/// not have -- **what one hand-over costs**, in pool time and in run time. With
/// that, the batch could be solved from "one tick's hand-overs must be paid for
/// inside one tick" rather than borrowed. Until it exists this is a number a
/// person may have to re-tune, and it says so instead of dressing the borrowing
/// up as a derivation.
///
/// This is the **ceiling**, not the batch: a pass whose pool snapshot measured a
/// quota window hands over the smaller of this and what the window's remaining
/// allowance pays for ([`handovers_for_this_pass`]). The bound below therefore
/// describes the largest batch a pass can make, which is the case the sweep
/// promise has to hold for.
///
/// What the bound buys is checked rather than asserted in prose: an owed set of
/// up to `HANDOVERS_PER_PASS * UNMEASURABLE_RETRY / CHANGE_LEDGER_PASS_INTERVAL`
/// rows is swept inside `UNMEASURABLE_RETRY`, and the assertion below fails to
/// compile if the three numbers drift apart.
// cap: fixed — 与 CHANGE_LEDGER_PASS_INTERVAL 的维护节拍、属主租约同一条约定：一轮要装得下它
// keep: 删掉这个界：与 UNMEASURABLE_RETRY、PASS_INTERVAL 一起决定一次清扫的覆盖速度，下面的断言在三个数走散时编不过
const HANDOVERS_PER_PASS: usize = 200;

const _: () = assert!(
    CHANGE_LEDGER_PASS_INTERVAL.as_secs() <= UNMEASURABLE_RETRY.as_secs()
        && (HANDOVERS_PER_PASS as u64) * CHANGE_LEDGER_PASS_INTERVAL.as_secs()
            >= UNMEASURABLE_RETRY.as_secs(),
    "an owed row is handed over within UNMEASURABLE_RETRY, and that is a relation \
     between three numbers rather than a property of any one of them: a pass \
     interval longer than the window cannot meet it for any batch, and a batch \
     smaller than the number of passes the window holds sweeps a one-batch set \
     more slowly than the window promises. Which way the account is allowed to be \
     late is not decided by editing one constant."
);

/// How long a check that could not be settled is left before it is asked again.
///
/// Held alone it would be permanent, and a permanent answer to a question about
/// a moving tree is the wrong shape: the check could not be settled because of
/// what the tree holds right now, and a tree that gains the path makes it
/// answerable. An hour is long enough that re-asking costs nothing (the pass
/// runs every few minutes and the unanswered set is a few hundred rows) and
/// short enough that a tree that changed is noticed within the same working
/// session.
// cap: fixed — 与 CHANGE_LEDGER_PASS_INTERVAL 的维护节拍、属主租约同一条约定：一轮要装得下它
// keep: 删掉这个界：长到一次几小时的扫描不会把它重刷一遍，又短到改过的树在同一个工作时段内被注意到
const UNMEASURABLE_RETRY: Duration = Duration::from_secs(3600);

/// How long a row the account calls done may go before its check is asked again.
///
/// `landed` is the account's strongest claim -- that a check came out satisfied
/// -- and it was the one claim nothing re-read: the outstanding set excludes the
/// state by definition, so a landed row kept whatever it was first given while
/// the tree moved under it. Measured before this bound existed: the oldest of
/// 1369 landed rows had been measured a day and fifteen hours earlier, and eight
/// rows whose checks had stopped holding were still being reported as done.
///
/// The number is not chosen here, it is taken from the bound the platform
/// already gives a weaker claim. A row nothing could settle is re-asked within
/// [`UNMEASURABLE_RETRY`], and "I could not answer this" is a smaller claim than
/// "this is done"; a stronger claim answered less often than a weaker one would
/// be the account trusting the statement it makes most. So a landed row is
/// re-asked within the same window, and the compile-time assertion below is what
/// keeps that true: raising this past it, or lowering that one below it, is a
/// decision about which claim the account trusts more, and it does not get to be
/// made by editing one constant.
const REOPEN_BOUND: Duration = UNMEASURABLE_RETRY;

const _: () = assert!(
    REOPEN_BOUND.as_secs() <= UNMEASURABLE_RETRY.as_secs(),
    "a landed row may not be re-asked less often than a row nothing could settle: \
     that would make the account's strongest claim its least checked one"
);

/// How many landed rows one pass re-asks, given how many there are.
///
/// Derived rather than picked, because the number that matters is the window,
/// not the batch: a quota of `K` rows per pass over `N` landed rows at a pass
/// interval of `T` sweeps the state in `N * T / K`, and what a reader wants to be
/// true is that this is no longer than [`REOPEN_BOUND`]. Solving for the batch
/// gives the ceiling below, so the constant a person would otherwise have to
/// re-tune every time the ledger grows does not exist.
///
/// Rounded up: a quota that rounds down sweeps a little later than the bound
/// promises, and the promise is the point. Zero when there are no landed rows,
/// which keeps a caller from asking for a batch of nothing.
fn reopen_quota(landed: u64, pass: Duration, bound: Duration) -> usize {
    if landed == 0 || bound.is_zero() {
        return 0;
    }
    // In seconds, floored at one on both sides: a sub-second pass or bound would
    // otherwise divide by zero, and neither is a period this loop can run at.
    let swept = (landed as u128).saturating_mul(pass.as_secs().max(1) as u128);
    let window = bound.as_secs().max(1) as u128;
    // Rounded up: a partially swept window buys one re-ask, so the quota is the
    // number of windows the sweep lands in, not the number it fits inside.
    swept.div_ceil(window).min(usize::MAX as u128) as usize
}

/// A check this process could not settle, and when it last tried.
///
/// The reason is kept so a repeat is not said twice, and the time so that the
/// silence is a window rather than a decision. Both are this process's memory of
/// what it already said, not facts about the account, so a restarting process
/// re-learns them by asking again -- the honest way to recover, since what makes
/// a check unsettleable is a property of the tree and can change.
#[derive(Debug)]
struct UnsettledCheck {
    why: String,
    since: Instant,
}

/// The prefix a dispatched task's id carries, so a task sitting in the graph
/// says which loop put it there.
///
/// The same prefix is read by the funnel that counts these hand-overs' rounds,
/// so it is declared in the contract rather than here.
const DISPATCH_TASK_PREFIX: &str = cog_core::contract::change_ledger::CHANGE_LEDGER_TASK_PREFIX;

/// The queue rank this loop declares for work whose documents stated no band:
/// one below the default every other task lands on.
///
/// Declared by the submitter, not derived from what kind of task it is — the
/// scheduler reads a number and a source field that never reaches admission.
/// The rank matters because admission takes highest-priority first, and this
/// loop is the graph's largest producer: over a thousand of its rows sat
/// pending while a submitted goal was one row among them at the same rank, and
/// equal rank does not mean an even share when one side is a thousand rows
/// deep. One below the default keeps a dispatched change from taking the slot a
/// submitted goal could have used, without making it ineligible: it still runs
/// whenever the graph has room this pass did not claim.
// cap: fixed — 与 CHANGE_LEDGER_PASS_INTERVAL 的维护节拍、属主租约同一条约定：一轮要装得下它
// keep: 删掉这个界：比默认低一档：派发的变更不去抢提交目标本可以用的槽，但仍够格在还有空位时跑
const DISPATCH_TASK_PRIORITY: i32 = 0;

/// The task kind a dispatched change is submitted under.
///
/// A name of the platform's own flows rather than a kind of hand: the change is
/// not handed to a generic worker, it is handed to the change-generation path,
/// and the kind is what that path is looked up by.
const DISPATCH_TASK_KIND: &str = "change_ledger";

/// What a dispatched change's project id starts with.
///
/// The project listing calls every non-empty id a goal, so this prefix is what
/// lets a reader tell a project the account opened from a goal somebody
/// submitted. Kept next to [`DISPATCH_TASK_KIND`] because both name the same
/// loop in the graph.
const DISPATCH_PROJECT_PREFIX: &str = "change-ledger:";

/// The face a dispatched change's project belongs to.
///
/// Named by the loop that hands the rows over, not by what a change is about:
/// the ledger dispatches work for every area of the tree and has nothing that
/// says which area a given file belongs to, so a subject-level face here would
/// be a guess dressed as a fact. What it can state is whose work it is that the
/// row exists at all — and that is the answer the ownership reading needs when
/// such a goal fails to decompose: 2026-11-03, one of the two firing
/// `decomposition_wbs` rows came from a dispatched change, and with no face
/// anywhere on the goal every downstream verdict could only read `no_face`.
///
/// It is written on the project's **anchor only**. The anchor is the goal's
/// identity row, and that is what the planner reads the goal's face from; the
/// leaves stay faceless on purpose. A face on a dispatched change would make it
/// face-bound work, and the staffing pass binds every unbound row of a face to
/// that face's unit — which would take the several thousand rows this loop
/// keeps in the shared queue and hand them to one unit. Their rank is already
/// the loop's own statement about how they compete for the queue; ownership of
/// the project is a different claim.
const DISPATCH_FACE: &str = "变更管理";

/// The task kind of the row that anchors a dispatched change's project.
///
/// Not [`DISPATCH_TASK_KIND`]: a reader that counts dispatched work must not
/// count the anchor, and a row the change-generation path is looked up by is
/// the wrong row to hand anybody. The anchor is never executable, which is what
/// keeps the queue off it whatever its kind says.
const DISPATCH_PROJECT_ROOT_KIND: &str = "change_ledger_project";

/// What a project anchor's id starts with.
///
/// Derived from the project key, so the same project always names the same
/// anchor: the batch that carries it is idempotent, and a second pass finds the
/// row it already wrote instead of opening a second root.
///
/// Built from the declared task prefix rather than spelled again: an anchor is
/// a task id in the same namespace, so a rename of that prefix has to move the
/// anchors with it. A second literal agrees only until it does not, and the
/// disagreement reads as "no anchor exists" for every project at once -- which
/// is the shape a pass sees when nothing is wrong with the queue.
fn dispatch_project_root_prefix() -> String {
    format!("{}project:", DISPATCH_TASK_PREFIX)
}

/// What "done" means for one dispatched change.
///
/// A row that says nothing about what done means is a work package nobody can
/// close: the project views draw it and never finish it, and its earned-value
/// row is open for as long as the graph remembers it. Every one of the account's
/// dispatched rows carried none when this was written.
///
/// The answer is the account's own strongest claim, in the account's two
/// terminal states rather than a sentence about quality: the row for this
/// identity is no longer outstanding, which is to say a measurement found the
/// artifact as the change asks for it (`landed`) or found the identity is one
/// the account should not be holding (`retired`). Both are written only through
/// `apply_measurement`, against a revision of the tree the change does not get
/// to choose -- so the reader that closes this task is the same account that
/// filed it, and the two cannot drift into different opinions of "done".
const DISPATCH_ACCEPTANCE: &str =
    "这条变更在变更账上不再是 outstanding：同一身份的账行落到 landed，判据取账上那一行的状态";

/// The name a pass writes into `sources_unread` when the principle ledger could
/// not be read.
///
/// Stable across releases: a reader counts passes carrying the same word, so
/// renaming it resets the streak it was measuring and reads as "the outage
/// ended". The tree's own registries were a second intake under a second name;
/// they left with the registries themselves -- the debt they carried is in the
/// platform's ledger now, declared under the same identities, so the tree no
/// longer has an intake whose failure could go unwitnessed.
const INTAKE_PRINCIPLES: &str = "principles";

/// Where a principle's gate is looked for, as a path of the repository.
///
/// The platform's own sources, which is where the principle ledger reads its own
/// registry from: a contract test states in its header which principle it
/// enforces, and a running deployment has no checkout of its own source, so both
/// readings take it out of the same tree. A narrower scope would report a
/// principle as ungated while the ledger's look, over the whole of the sources,
/// finds the very gate that row was measured by -- two accounts disagreeing about
/// one fact, in the direction that mints work nobody owes.
const PRINCIPLE_GATE_SCOPE: &str = "crates";

/// The words a gate for a principle is declared with, up to its slug.
///
/// Spelled without the comment marker the header itself carries, and that is not
/// a shorthand. The judge anchors a literal whose ends are both word characters
/// on word boundaries, and the marker's last character is not one: a literal
/// beginning with it would land this change on a longer slug that merely begins
/// with this one, which is a closed row with no gate behind it. Measured on the
/// tree at `38167225`, with the pair the fixtures use -- `feedback_x` searched
/// against a file holding only `feedback_xy` -- the anchored search misses, the
/// plain fixed-string search hits, and the exact slug hits either way.
const PRINCIPLE_DECLARATION_PREFIX: &str = "principle: ";

/// The shape a gate's declaration is written in, as an extended expression.
///
/// A header, not a mention: the three comment markers the tree's carriers use for
/// the line that announces a gate. Matching the prefix anywhere instead would
/// close a row on a document that quoted the declaration -- the rule stated and
/// the rule enforced would read the same, which is the one difference this whole
/// account exists to state.
const PRINCIPLE_DECLARATION_LINE: &str = r"^(//!|///|#) principle: ";

/// What the source column of a principle reading says.
///
/// The account the rows were read out of, where the other two intakes name a file
/// in the tree: this reading's origin is another ledger, and the column is what a
/// reader follows back to it.
///
/// One name for one subject, and the subject is the principle. A gate is the
/// organ that enforces a rule, not the thing the change account is about, so a
/// rule nothing enforces and a rule a gate has had to refuse work for cite this
/// same account: naming the face each was read off would put two names on one
/// row's subject, and reading an account's two faces as two sources is the
/// mistake this one name exists to not make.
const PRINCIPLE_LEDGER_SOURCE: &str = "principle_ledger";

/// The id prefix every handover of one change carries.
///
/// Derived from the identity, because that is the whole mechanism: this loop
/// re-reads the same outstanding set every few minutes, and an id that moved
/// between passes would file the same work again on every one of them.
///
/// Hashed rather than rendered from the parts. A literal is source code and
/// routinely contains the separator a flattened identity is made of, so two
/// different changes can render the same string -- and a shared id is not a
/// duplicate cost, it is a change that is never dispatched at all, because the
/// second one finds the first one's row in the graph and takes it for its own.
/// Each part is terminated as it is fed in, so no split of the same characters
/// hashes the same either.
///
/// This is also the edge a reader uses to get back to a change's product. The
/// graph's task table is pruned and cleared per workspace, so a row there is not
/// something to join against, but a ledger row is kept, and its identity fixes
/// the id of every handover the change ever made. The account's own row is
/// therefore enough: recompute the id from the identity it already holds, and the
/// product is found again without anything having been stored to connect the two.
/// A stored copy of a derivable hash is a second original of an edge that cannot
/// disagree with the identity while being read as though it could.
pub fn handover_task_prefix(identity: &ChangeIdentity) -> String {
    let mut hasher = blake3::Hasher::new();
    for part in [&identity.kind, &identity.scope, &identity.literal] {
        hasher.update(part.as_bytes());
        hasher.update(&[0]);
    }
    let hex = hasher.finalize().to_hex();
    format!("{DISPATCH_TASK_PREFIX}{}", &hex[..16])
}

/// The task id a change is dispatched under, at a given handover generation.
///
/// The generation is the one part that is not the identity. A handover whose
/// task died to the environment leaves the change exactly as owed, so handing it
/// over again needs an id the graph does not already hold. Generation 0 is the
/// identity alone -- the id every handover carried before generations existed --
/// so a change dispatched earlier is still found under its own id and taken to
/// be in flight, not filed a second time. Only a re-arm moves the generation, and
/// only on the arm of [`classify_handover`] that says the environment, not the
/// change, is why the last attempt did not happen.
///
/// The generations are a closed set ([`dispatch_rearm_limit`]), which is what a
/// reader enumerates: the ids are exact and few, so a reader gets from the
/// identity to a change's product without a pattern query and without anything
/// from the storage contract beyond the read every backend already has.
fn dispatch_task_id(identity: &ChangeIdentity, generation: u32) -> String {
    let prefix = handover_task_prefix(identity);
    if generation == 0 {
        prefix
    } else {
        format!("{prefix}-r{generation}")
    }
}

/// Every task id a change has been, or could have been, worked under.
///
/// The whole closed set, not the ones the event stream shows somebody used:
/// what a change cost is the sum over its handovers, and a handover whose events
/// were pruned or never read is still a handover that spent tokens. Enumerating
/// the set the dispatcher can produce therefore costs one id per generation that
/// cannot exist, and it is what keeps the reading exact -- a pattern query would
/// also match a change whose hash shares the prefix's first sixteen hex digits
/// only by the accident of a shared prefix being a string prefix.
///
/// Public because the reading side is a different crate: the ledger owns the edge
/// from identity to id, and a caller that recomputed it would be a second copy of
/// the rule that can drift from this one.
pub fn dispatch_task_ids(identity: &ChangeIdentity) -> Vec<String> {
    (0..=dispatch_rearm_limit())
        .map(|generation| dispatch_task_id(identity, generation))
        .collect()
}

/// How far back one pass reads the commit log for delivery trailers.
///
/// A count rather than a revision range: a delivery that arrived while this
/// process was down is still a delivery, and a range anchored at the last pass
/// would forget it. The landing machine writes at most a few commits a day, and
/// this bound is what keeps a repository with years of history from turning one
/// pass into a walk of it.
// cap: fixed — 与 CHANGE_LEDGER_PASS_INTERVAL 的维护节拍、属主租约同一条约定：一轮要装得下它
// keep: 删掉这个界：落地机一天写几笔提交；这个界挡的是「一个多年历史仓把一轮变成走一遍历史」
const LANDING_LOG_COMMITS: usize = 2_000;

/// The part of the tree whose commits are expected to answer to the account.
///
/// Narrow on purpose: docs, deploy manifests and the operator scripts have no
/// change to owe, and counting them would make "how much work reached the tree
/// without a change" a number nobody can act on. A commit that touches this
/// path changed what the product does.
const PRODUCT_CODE_PATH: &str = "crates/";

/// The changes a commit log says it landed, keyed by the id each commit names.
///
/// Read off the tree rather than written by the landing machine, because the
/// writer and the reader are in different processes: a write-back would have to
/// survive the landing process dying between the commit and the record, and then
/// the record would be missing for a change that is plainly on the line.
///
/// Two forms of trailer name the same fact. The current one is
/// [`cog_core::LANDING_TRAILER`]; the producer generation that landed every
/// change before it wrote the id only in a `Change-Id:` trailer (with a
/// `chore(<scope>): land change <id>` subject, which this also covers through
/// the trailer). Reading only the current form would report the whole existing
/// history as undelivered -- which is the inversion the trailer exists to make
/// impossible -- so both are accepted. Neither can name a row by accident: the
/// id is matched against ledger ids, whose hash prefix no other commit knows.
const CHANGE_ID_TRAILER: &str = "Change-Id";

/// The change id a line names, if the line is a landing trailer.
fn trailer_named_change(line: &str) -> Option<&str> {
    let line = line.trim();
    let named = line.strip_prefix(cog_core::LANDING_TRAILER).or_else(|| {
        line.strip_prefix(CHANGE_ID_TRAILER)?
            .strip_prefix(':')
            .map(str::trim_start)
    })?;
    let id = named.split_whitespace().next()?;
    (!id.is_empty()).then_some(id)
}

/// The trailer carries the id of the task the change was handed over under, and
/// one commit may name more than one change. First sighting wins as the log is
/// read newest first, so a change that was landed twice is attributed to the
/// later commit.
/// The revisions in the log that name a change, whichever change they name.
///
/// A different question from [`landing_trailers`], and read by a different
/// reader: this one asks whether a commit answered to the account at all, not
/// which row it answered for. Paraphrased to "did this commit name anything",
/// so a commit whose change the ledger does not hold still counts as having
/// answered -- that it named a change the account never read is a different
/// reading (the delivery one), and folding the two would let a missing row
/// report itself as work nobody accounted for.
fn trailered_revisions(log: &str) -> HashSet<String> {
    let mut named = HashSet::new();
    for record in log.split('\u{1e}') {
        let mut fields = record.splitn(2, '\u{1f}');
        let (Some(rev), Some(body)) = (fields.next(), fields.next()) else {
            continue;
        };
        let rev = rev.trim();
        if rev.is_empty() {
            continue;
        }
        if body
            .lines()
            .any(|line| trailer_named_change(line).is_some())
        {
            named.insert(rev.to_string());
        }
    }
    named
}

/// How many commits touched product code, how many of them named a change, and
/// how many of them the account carries a row for.
///
/// The three are read together because each one alone is a number a reader would
/// finish into the wrong sentence. A window count has no denominator; a
/// trailered count says nothing about the commits that named no change but were
/// declared anyway; and the accounted count is the only one that answers "did
/// the ledger hear about this work", which is a different question from "did the
/// commit say what it was". A commit can be accounted for without a trailer (a
/// document names it) and trailered without a row (the landing did not write
/// back yet), so the three counts are not nested and cannot be folded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct CommitWindow {
    touching: usize,
    trailered: usize,
    claimed: usize,
}

/// The revision the account compares on: twelve characters, because that is how
/// long an image tag and a `git:` document may spell it, and a revision shorter
/// than that is its own prefix.
fn revision_prefix(rev: &str) -> &str {
    match rev.char_indices().nth(12) {
        Some((at, _)) => &rev[..at],
        None => rev,
    }
}

/// Drops the announce marks of commits that have scrolled out of the window.
///
/// A revision can leave the window and never come back, and one old enough to
/// have left is already refused by the freshness bound, so the set only has to
/// remember the window's own commits -- left alone it would grow for the life of
/// the process, which on this host is measured in weeks.
///
/// Pruned only once it outgrows the window, because rebuilding the window's set
/// on every pass would cost more than the growth it prevents: the set gains at
/// most [`DECLARATION_MAX_PER_PASS`] entries per pass and the window does not
/// grow at all.
fn prune_announced(announced: &mut HashSet<String>, window: &[(String, i64)]) {
    if announced.len() <= window.len() {
        return;
    }
    let in_window: HashSet<&str> = window.iter().map(|(rev, _)| rev.as_str()).collect();
    announced.retain(|rev| in_window.contains(rev.as_str()));
}

/// Which of the window's revisions the account already carries, or `None` when
/// the account could not answer.
///
/// The question is asked with the window's own prefixes, not with every revision
/// the account ever recorded: the account grows without bound and the window does
/// not, so an unfiltered read would pay for the whole history to answer about
/// two thousand commits.
///
/// A failed read is not an empty set. The three window cells are published
/// together or not at all, and a claim count of zero in a pass that never asked
/// would say the account missed every commit in the window -- the one reading
/// that would make a store answering nothing look like a tree nobody accounts
/// for.
async fn claimed_in_window(
    store: &dyn ChangeLedgerStore,
    window: &[(String, i64)],
) -> Option<HashSet<String>> {
    let mut prefixes: Vec<String> = window
        .iter()
        .map(|(rev, _)| revision_prefix(rev).to_string())
        .collect();
    prefixes.sort();
    prefixes.dedup();
    match store.claimed_revisions(&prefixes).await {
        Ok(claimed) => Some(claimed),
        Err(why) => {
            warn!(
                why = %why,
                "change ledger: the account could not say which of the window's commits it \
                 carries, so this pass publishes no commit cell"
            );
            None
        }
    }
}

fn product_commits(
    window: &[(String, i64)],
    trailered: &HashSet<String>,
    claimed: &HashSet<String>,
) -> CommitWindow {
    let named = window
        .iter()
        .filter(|(rev, _)| trailered.contains(rev))
        .count();
    let accounted = window
        .iter()
        .filter(|(rev, _)| claimed.contains(revision_prefix(rev)))
        .count();
    CommitWindow {
        touching: window.len(),
        trailered: named,
        claimed: accounted,
    }
}

/// The literal a commit's line has to be at least, in bytes, before it can name
/// the commit's change.
///
/// Shorter than this and the line is a shape the tree is full of (`return true;`),
/// and every candidate costs a tree-wide read -- so the longest ones are tried
/// first and only a bounded number of them, which picks the most specific line
/// the commit wrote rather than the first one in diff order.
// cap: fixed — 与 CHANGE_LEDGER_PASS_INTERVAL 的维护节拍、属主租约同一条约定：一轮要装得下它
// keep: 删掉这个界：a floor chosen to put the tree's stock lines (`return true;`, `let x = 1;`) below it, not
// a measurement: below this the candidate is a shape many files share, and above it nothing is lost
// because the longest lines are tried first.
const DECLARATION_MIN_LINE_LENGTH: usize = 12;

/// How many of the commit's lines are tried as an identity, longest first.
// cap: fixed — 与 CHANGE_LEDGER_PASS_INTERVAL 的维护节拍、属主租约同一条约定：一轮要装得下它
// keep: 删掉这个界：every candidate costs a tree-wide read; twelve keeps one commit's declaration a fixed
// cost rather than one that grows with the size of the diff, and the longest lines are the ones worth
// spending those reads on.
const DECLARATION_MAX_LINE_CANDIDATES: usize = 12;

/// How many files may hold a literal before it stops identifying anything.
///
/// A name most of the tree spells identifies none of it: a row filed under it
/// would read as settled for as long as any unrelated file still said it, and
/// the account would call a deleted change landed.
// cap: fixed — 与 CHANGE_LEDGER_PASS_INTERVAL 的维护节拍、属主租约同一条约定：一轮要装得下它
// keep: 删掉这个界：three is where a literal stops naming one place and starts naming a phrase the tree
// repeats; the read it gates is a tree-wide search, so a larger number buys ambiguity, not evidence.
const DECLARATION_MAX_MATCH_FILES: usize = 3;

/// How many declarations one pass may queue.
///
/// Each one costs a diff read plus a tree-wide read per candidate, and a pass
/// that spent an unbounded amount of that would hold the loop's beat for the
/// sake of history. Commits that arrive while the loop is running are the ones
/// this closes, and those are a handful; a backlog is caught up by running the
/// same question over more of the window, not by making every pass expensive.
// cap: fixed — 与 CHANGE_LEDGER_PASS_INTERVAL 的维护节拍、属主租约同一条约定：一轮要装得下它
// keep: 删掉这个界：what one beat can afford, not a measurement: each declaration is a diff read plus one
// tree-wide read per candidate, and the queue drains over further passes rather than in one long one.
const DECLARATION_MAX_PER_PASS: usize = 4;

/// The widths the intake columns hold. A row wider than its column is refused
/// here rather than truncated by the writer: a shortened identity is a
/// different change sharing a row.
// cap: fixed — the declared `VARCHAR` widths of the columns these values are written to, taken from the
// keep: 删掉这个界：the declared `VARCHAR` widths of the columns these values are written to, taken from the
// store's own DDL; a value here that the column cannot hold is the truncation this refuses.
const DECLARATION_WIDTH_SCOPE: usize = 191;
// cap: fixed — the `literal` column's declared width, same source as the scope width above.
// keep: 删掉这个界：the `literal` column's declared width, same source as the scope width above.
const DECLARATION_WIDTH_LITERAL: usize = 512;
// cap: fixed — the `doc` column's declared width, same source as the scope width above.
// keep: 删掉这个界：the `doc` column's declared width, same source as the scope width above.
const DECLARATION_WIDTH_DOC: usize = 512;

/// What one out-of-band commit left behind that a check can settle.
///
/// Only three kinds: the account's judge has a predicate for exactly these, and
/// a row filed under anything else could never leave `undecided` -- it would add
/// noise to the backlog and never settle. A commit that leaves none of them is
/// refused and named, not declared.
#[derive(Debug, Clone, PartialEq, Eq)]
enum DeclarationForm {
    /// A path the commit added and the tree still has.
    Exists(String),
    /// A path the commit removed and the tree no longer has.
    Gone(String),
    /// A literal the commit wrote that is still at the path it wrote it to.
    Grep { scope: String, literal: String },
}

impl DeclarationForm {
    fn identity(&self) -> ChangeIdentity {
        match self {
            DeclarationForm::Exists(path) => ChangeIdentity::new("exists", path.as_str(), ""),
            DeclarationForm::Gone(path) => ChangeIdentity::new("gone", path.as_str(), ""),
            DeclarationForm::Grep { scope, literal } => {
                ChangeIdentity::new(GREP_KIND, scope.as_str(), literal.as_str())
            }
        }
    }
}

/// Why a commit earns no declaration.
const NO_JUDGEABLE_FORM: &str = "no_judgeable_form";
/// The commit's candidate identity is no longer at the path it was written to.
const ARTIFACT_MOVED_SINCE: &str = "artifact_moved_since";

/// The declarations one commit adds, in the order the diff shows them.
///
/// Read off the `+` lines of a zero-context diff, so every line here is one the
/// commit wrote. The keywords are kept in the literal so `fn x` cannot be
/// satisfied by a struct field or by a word in a comment, and the modifiers are
/// stripped so `pub async fn x` and `fn x` name the same thing -- two spellings
/// of one declaration must not read as two.
fn definitions_in_diff(diff: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for (path, line) in diff_additions(diff) {
        if let Some(literal) = rust_definition(&line) {
            found.push((path, literal));
        }
    }
    found
}

/// The lines one commit wrote, longest first within each group.
///
/// Code before comments: a comment is the first thing a later edit rewrites and
/// the longest line in a diff is usually a comment. Length is the cheapest proxy
/// for specificity, so within a group the longest candidate is tried first.
fn written_lines_in_diff(diff: &str) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = diff_additions(diff)
        .into_iter()
        .filter(|(_, line)| line.len() >= DECLARATION_MIN_LINE_LENGTH)
        .collect();
    found.sort_by(|a, b| {
        let comment = |literal: &str| {
            literal.starts_with("//")
                || literal.starts_with("/*")
                || literal.starts_with('*')
                || literal.starts_with('#')
                || literal.starts_with("--")
                || literal.starts_with("<!--")
        };
        comment(&a.1)
            .cmp(&comment(&b.1))
            .then_with(|| b.1.len().cmp(&a.1.len()))
    });
    found
}

/// Every line the diff added, as `(path, trimmed text)`.
///
/// A `+++ b/<path>` line names the file the additions after it belong to; the
/// `b/` prefix is git's side of the comparison, not part of the path. Leading
/// and trailing whitespace is dropped because the check looks for the literal
/// inside a line: an indentation a later edit changes must not break the only
/// thing the row has to go on.
fn diff_additions(diff: &str) -> Vec<(String, String)> {
    let mut path = String::new();
    let mut found = Vec::new();
    for line in diff.lines() {
        if let Some(target) = line.strip_prefix("+++ ") {
            let target = target.trim();
            path = match target.strip_prefix("b/") {
                Some(rest) => rest.to_owned(),
                None => target.to_owned(),
            };
            continue;
        }
        if path.is_empty() || !line.starts_with('+') {
            continue;
        }
        found.push((path.clone(), line[1..].trim().to_owned()));
    }
    found
}

/// `fn name`, `struct name`, ... when the line defines one, with the modifiers
/// (`pub`, `pub(...)`, `async`, `unsafe`, `extern "C"`) stripped first.
fn rust_definition(line: &str) -> Option<String> {
    const KEYWORDS: [&str; 8] = [
        "fn", "struct", "enum", "trait", "const", "static", "type", "mod",
    ];
    let mut rest = line.trim_start();
    loop {
        if let Some(after) = rest.strip_prefix("pub(") {
            rest = after.get(after.find(')')? + 1..)?.trim_start();
            continue;
        }
        if let Some(after) = rest.strip_prefix("pub") {
            if after.is_empty() || after.starts_with(char::is_whitespace) {
                rest = after.trim_start();
                continue;
            }
        }
        let mut stripped = false;
        for modifier in ["async", "unsafe"] {
            if let Some(after) = rest.strip_prefix(modifier) {
                if after.starts_with(char::is_whitespace) {
                    rest = after.trim_start();
                    stripped = true;
                    break;
                }
            }
        }
        if stripped {
            continue;
        }
        if let Some(after) = rest.strip_prefix("extern") {
            if after.starts_with(char::is_whitespace) {
                let after = after.trim_start();
                rest = match after.strip_prefix('"') {
                    Some(quoted) => quoted.get(quoted.find('"')? + 1..)?.trim_start(),
                    None => after,
                };
                continue;
            }
        }
        break;
    }
    let mut tokens = rest.split_whitespace();
    let keyword = tokens.next()?;
    if !KEYWORDS.contains(&keyword) {
        return None;
    }
    let name = tokens.next()?;
    let ident: String = name
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    if ident.is_empty() || !ident.starts_with(|c: char| c.is_alphabetic() || c == '_') {
        return None;
    }
    Some(format!("{keyword} {ident}"))
}

/// The declaration one commit earns, or the reason it earns none.
///
/// Every candidate is checked against the tree at `at` before it is handed back.
/// That is not a test of whether the change landed -- a declaration must be
/// allowed to point at something that is not there, or it could only describe
/// work already done. It is a test of whether this identity still names this
/// place: the same `fn` is often added to two files and then dropped from one,
/// and the first occurrence the diff shows is then the one that went away, which
/// is a row that can never settle.
///
/// A candidate that is merely common is passed over rather than refused: nothing
/// moved, the string simply cannot identify a change, and the next candidate
/// gets a turn.
async fn declaration_form(
    tree: &CheckTree,
    at: &str,
    rev: &str,
) -> Result<Result<DeclarationForm, &'static str>, String> {
    let (added, gone) = tree.commit_paths(rev).await?;
    let mut moved = false;
    for path in &added {
        if tree.path_present(at, path).await? {
            return Ok(Ok(DeclarationForm::Exists(path.clone())));
        }
        moved = true;
    }
    for path in &gone {
        // A removal asks for an absence, which the judge reads directly. Without
        // this arm every "delete the dead path" commit would be refused, and
        // that is a whole category of real work.
        if !tree.path_present(at, path).await? {
            return Ok(Ok(DeclarationForm::Gone(path.clone())));
        }
    }
    let diff = tree.commit_diff(rev).await?;
    let mut candidates = definitions_in_diff(&diff);
    candidates.extend(
        written_lines_in_diff(&diff)
            .into_iter()
            .take(DECLARATION_MAX_LINE_CANDIDATES)
            .filter(|(_, literal)| literal.len() <= DECLARATION_WIDTH_LITERAL),
    );
    for (scope, literal) in candidates {
        if !tree.holds(at, &scope, &literal).await? {
            moved = true;
            continue;
        }
        if tree.files_holding(at, &literal).await? <= DECLARATION_MAX_MATCH_FILES {
            return Ok(Ok(DeclarationForm::Grep { scope, literal }));
        }
    }
    Ok(Err(if moved {
        ARTIFACT_MOVED_SINCE
    } else {
        NO_JUDGEABLE_FORM
    }))
}

/// Queue a declaration for every fresh commit that touched product code and
/// named no change, so the account hears about work that reached the tree
/// around it.
///
/// This is the producer the intake never had inside the process: the pipeline's
/// own commits name their change and get a row by themselves, and a commit made
/// on the host reaches `main` with nothing queued for it. A reader of "每一件
/// 交付变更" then takes an account that reads as if that work never happened.
///
/// Only fresh commits. The window holds years of history, and a row filed for a
/// commit from a year ago would enter the account as an owed change and cost a
/// measurement on every pass from then on; the newest ones are the only ones
/// that arrived while the account was running. A commit that leaves nothing a
/// check can settle is refused and named rather than filed: an empty check is
/// not a smaller check, it is a row nobody can ever close.
///
/// One line per commit, and only the first time this process sees it: the
/// warning is not what says the practice is wrong, it says what the account did
/// with the commit, and repeating it every pass is the way that sentence stops
/// being read.
async fn declare_unclaimed_commits(
    store: &dyn ChangeLedgerStore,
    tree: &CheckTree,
    at: &str,
    window: &[(String, i64)],
    named: &HashSet<String>,
    announced: &mut HashSet<String>,
) {
    let now = Utc::now().timestamp();
    let horizon = (CHANGE_LEDGER_PASS_INTERVAL.as_secs() * 2) as i64;
    let mut handled = 0usize;
    for (rev, commit_at) in window {
        if handled >= DECLARATION_MAX_PER_PASS {
            break;
        }
        if named.contains(rev) || announced.contains(rev) {
            continue;
        }
        let age = now - commit_at;
        if !(0..=horizon).contains(&age) {
            continue;
        }
        let form = match declaration_form(tree, at, rev).await {
            Ok(Ok(form)) => {
                announced.insert(rev.clone());
                handled += 1;
                form
            }
            Ok(Err(why)) => {
                announced.insert(rev.clone());
                handled += 1;
                warn!(
                    rev = %rev,
                    age_seconds = age,
                    why,
                    "change ledger: a commit that touched product code named no change, and \
                     what it left is not something a check can settle -- refused rather than \
                     filed as a row nobody could close"
                );
                continue;
            }
            Err(why) => {
                // Neither answered nor charged against the cap: a tree that
                // could not be read this pass says nothing about the commit, and
                // the commit is fresh for only a couple of passes -- giving up
                // on it here would leave the work unaccounted for the one reason
                // that might not be true.
                warn!(
                    rev = %rev,
                    age_seconds = age,
                    why = %why,
                    "change ledger: a commit that touched product code named no change, and \
                     its diff cannot be read, so no declaration can be queued for it this pass"
                );
                continue;
            }
        };
        let identity = form.identity();
        let doc = format!("git:{rev}");
        if identity.scope.chars().count() > DECLARATION_WIDTH_SCOPE
            || identity.literal.chars().count() > DECLARATION_WIDTH_LITERAL
            || doc.len() > DECLARATION_WIDTH_DOC
        {
            warn!(
                rev = %rev,
                age_seconds = age,
                why = "over_wide",
                "change ledger: a commit that touched product code named no change, and the \
                 declaration it earns is wider than the intake's columns -- refused rather \
                 than truncated, because a shortened identity names a different change"
            );
            continue;
        }
        let reading = ChangeReading {
            identity,
            title: tree.commit_subject(rev).await.ok(),
            assertion: None,
            source: ChangeSource {
                doc,
                verdict: None,
                priority: ChangePriority::Unstated,
                block: ChangeBlock::NONE,
            },
        };
        match store.declare(std::slice::from_ref(&reading)).await {
            Ok(queued) => info!(
                rev = %rev,
                age_seconds = age,
                queued,
                "change ledger: a commit that touched product code named no change, so the \
                 account was told about it -- the declaration is folded on a later pass"
            ),
            Err(why) => warn!(
                rev = %rev,
                age_seconds = age,
                why = %why,
                "change ledger: a commit that touched product code named no change, and the \
                 site that found it could not queue it -- this commit is work done around \
                 the account"
            ),
        }
    }
}

fn landing_trailers(log: &str) -> HashMap<String, String> {
    let mut landed = HashMap::new();
    for record in log.split('\u{1e}') {
        let mut fields = record.splitn(2, '\u{1f}');
        let (Some(rev), Some(body)) = (fields.next(), fields.next()) else {
            continue;
        };
        let rev = rev.trim();
        if rev.is_empty() {
            continue;
        }
        for line in body.lines() {
            let Some(id) = trailer_named_change(line) else {
                continue;
            };
            landed
                .entry(id.to_string())
                .or_insert_with(|| rev.to_string());
        }
    }
    landed
}

/// The revision that delivered this row, if one names it.
///
/// Matched by task-id prefix rather than by equality: a re-armed handover
/// appends its generation to the id (`-r1`), and a change landed under any
/// generation was delivered. The prefix is the identity's hash, so no other
/// change's id begins with it.
///
/// That edge only exists for a hand-over of one. A batch is a single task for
/// up to [`rows_per_handover`] rows and its id is derived from the *first* row,
/// so for every other row in it the id it was carried under is not its own
/// identity's hash and no prefix search will find it. The commit names one id,
/// because the landing process writes the task it worked under -- so without
/// [`carried_handovers`] an entire batch would report one delivered change and
/// the rest as never delivered, which is a reading that understates shipping by
/// exactly the batch factor.
///
/// Both edges are asked and the highest id wins, so the answer does not depend
/// on which of them a given hand-over happens to have.
fn delivered_revision<'a>(
    identity: &ChangeIdentity,
    deliveries: &'a HashMap<String, String>,
    carried: &HashMap<ChangeIdentity, Vec<String>>,
) -> Option<&'a str> {
    delivered_under_its_own_id(identity, deliveries)
        .into_iter()
        .chain(delivered_under_a_batch(identity, deliveries, carried))
        .max_by(|a, b| a.0.cmp(b.0))
        .map(|(_, rev)| rev)
}

/// The delivery a commit names under this change's own id, if one does.
fn delivered_under_its_own_id<'a>(
    identity: &ChangeIdentity,
    deliveries: &'a HashMap<String, String>,
) -> Option<(&'a str, &'a str)> {
    let prefix = handover_task_prefix(identity);
    deliveries
        .iter()
        .filter(|(id, _)| id.starts_with(&prefix))
        .map(|(id, rev)| (id.as_str(), rev.as_str()))
        .max_by(|a, b| a.0.cmp(b.0))
}

/// The delivery a commit names under an id a batch carried this change in.
fn delivered_under_a_batch<'a>(
    identity: &ChangeIdentity,
    deliveries: &'a HashMap<String, String>,
    carried: &HashMap<ChangeIdentity, Vec<String>>,
) -> Option<(&'a str, &'a str)> {
    carried
        .get(identity)
        .into_iter()
        .flatten()
        .filter_map(|id| deliveries.get_key_value(id))
        .map(|(id, rev)| (id.as_str(), rev.as_str()))
        .max_by(|a, b| a.0.cmp(b.0))
}

/// Which hand-over carried each change, for the changes carried by a batch.
///
/// Read off the graph because the edge is not derivable: a batch's id is the
/// first row's, and the rows behind it have no id of their own anywhere -- the
/// commit names the task, and the task names the rows. A hand-over of one is
/// left out on purpose: its id is its identity's hash, which
/// [`delivered_revision`] reaches without this map, and putting every
/// dispatched row in here would make the map as large as the graph to say what
/// the identity already says.
fn carried_handovers(tasks: &[Task]) -> HashMap<ChangeIdentity, Vec<String>> {
    let mut carried: HashMap<ChangeIdentity, Vec<String>> = HashMap::new();
    for task in tasks {
        let identities = dispatched_identities(task);
        if identities.len() < 2 {
            continue;
        }
        for identity in identities {
            let ids = carried.entry(identity).or_default();
            if !ids.contains(&task.id) {
                ids.push(task.id.clone());
            }
        }
    }
    carried
}

/// The batch map the delivery stamp needs, with "could not read it" kept
/// apart from "there is nothing to carry".
///
/// The stamp asks two different questions of this map: whether a change was
/// delivered under its own id, and whether a batch delivered it. The second
/// question is only answerable when the graph was read. Folded, a failed read
/// answers "no batch carried it", which is the same answer a change nothing
/// dispatched would get -- so every row a batch carried keeps reading as never
/// delivered, stays owed, and is handed over a second time. `None` is that
/// unread graph; the stamp then answers the question it can and says how many
/// rows it could not answer for.
///
/// A deployment with no goal path is `Some` of the empty map and not `None`:
/// with nothing to hand anything over, no batch exists, and that is a reading
/// rather than a failure to read.
async fn carried_batches(
    orchestrator: Option<&Arc<dyn OrchestratorControl>>,
) -> Option<HashMap<ChangeIdentity, Vec<String>>> {
    let Some(orchestrator) = orchestrator else {
        return Some(HashMap::new());
    };
    match orchestrator.get_all_tasks_checked().await {
        Ok(tasks) => Some(carried_handovers(&tasks)),
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the task graph could not be read, so which batch carried a \
                 change is unmeasured this pass; deliveries under a change's own id are still \
                 stamped"
            );
            None
        }
    }
}

/// The name a run's deliverable carries.
///
/// Named rather than matched as a kind of artifact: the acceptance this reading
/// answers is stated at the field layer under *this* name, so a reader that took
/// any artifact of a change-like type would count runs its own criterion does
/// not, and the reading and the criterion would be two definitions of one fact.
const HANDOVER_ARTIFACT: &str = "changes.diff";

/// Where the plan-generation segment of a run records its deliverable: one
/// artifact, at the top of the snapshot's generation.
const HANDOVER_GENERATION_ARTIFACTS: &str = "/snapshot/generation/artifacts";

/// Where the roundtable segment of a run records its deliverable: one per round,
/// under the round's own generation.
///
/// Both segments are read because both are measured in the stream: the
/// plan-generation path writes the first shape and the roundtable path the
/// second, and a reader that knew one of them would answer "no product" about a
/// run that produced one -- which is the one answer this reading exists to keep
/// separate from "produced nothing". The roundtable's own final generation is
/// not read as well: every measured round about which it is set also has its
/// artifact in the history, so history is the wider of the two and the final
/// entry is not a second fact.
const HANDOVER_ROUNDTABLE_HISTORY: &str = "/snapshot/roundtable/history";

/// How many events of one handover are read per page.
///
/// Measured, not chosen: the longest task in the live stream holds 146 events
/// (p99 is 48, the mean 4.9), and one of the deliverable-carrying events sits at
/// position 146, so a single page would have to be longer than the longest run
/// there has ever been. Paging at a bound under that keeps the read correct for
/// a stream longer than any of them rather than correct for the ones observed.
// cap: fixed — 与 CHANGE_LEDGER_PASS_INTERVAL 的维护节拍、属主租约同一条约定：一轮要装得下它
// keep: 删掉这个界：小于历史上最长的那一串；按它分页，比按「观察过的最长一串」正确，长过它的流也照样读对
const HANDOVER_EVENTS_PER_PAGE: usize = 100;

/// The deliverable one handover left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoverProduct {
    /// The generation the handover that produced it went out under.
    pub generation: u32,
    /// The field path inside the run's own payload the artifact was recorded at,
    /// so a reader can tell which of the run's segments produced it.
    pub recorded_at: &'static str,
    /// The diff itself, verbatim, as the run wrote it.
    pub diff: String,
}

/// What one change's handovers left in the event stream.
///
/// Two answers rather than one, because the question has two that a single
/// number cannot tell apart: a generation whose events are gone is a change
/// nothing was ever handed to, and a generation with events and no artifact is a
/// run that ran and recorded nothing. Read as one number, a segment that never
/// ran becomes a product that was lost.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HandoverReadback {
    /// The generations whose events are still in the stream, oldest first.
    pub generations: Vec<u32>,
    /// The newest handover that left a deliverable. Newest rather than first,
    /// for the same reason the newest generation is the one a handover goes out
    /// under: a later handover is the change's current attempt at itself.
    pub product: Option<HandoverProduct>,
}

/// The deliverable inside one `artifacts` array, if the array holds one.
fn change_artifact_in(artifacts: Option<&serde_json::Value>) -> Option<&str> {
    artifacts?
        .as_array()?
        .iter()
        .find(|artifact| {
            artifact.get("name").and_then(|name| name.as_str()) == Some(HANDOVER_ARTIFACT)
        })
        .and_then(|artifact| artifact.get("content"))
        .and_then(|content| content.as_str())
}

/// The deliverable one run's own payload carries, and the field path it was
/// recorded at.
///
/// Read from the event's payload rather than from the text of the event: a
/// serialized run quotes the deliverable's name in the plan and in the
/// evaluation's feedback as well, so a reader matching the serialized event as a
/// string counts the request echoed back to it as the product itself. Measured on
/// the live stream: 97 events carry the artifact at the plan-generation path, 82
/// at the roundtable one, and 179 match the diff's own header as text -- the
/// third number is the first two added together, which is what makes the text
/// layer an upper bound and not an answer.
fn change_artifact(payload: &serde_json::Value) -> Option<(&'static str, &str)> {
    if let Some(diff) = change_artifact_in(payload.pointer(HANDOVER_GENERATION_ARTIFACTS)) {
        return Some((HANDOVER_GENERATION_ARTIFACTS, diff));
    }
    payload
        .pointer(HANDOVER_ROUNDTABLE_HISTORY)?
        .as_array()?
        .iter()
        .rev()
        .find_map(|round| {
            change_artifact_in(round.pointer("/generation/artifacts"))
                .map(|diff| (HANDOVER_ROUNDTABLE_HISTORY, diff))
        })
}

/// Read back what a change's handovers left in the event stream.
///
/// The edge is the identity and nothing else. Every handover of a change is
/// filed under an id the identity fixes ([`handover_task_prefix`]), so the
/// product is found again with nothing stored to connect the two -- no mapping
/// table, and no join onto the graph, whose task rows are cleared per workspace
/// while the account's rows are kept. That is why this is a function of the
/// identity: storing the edge would be keeping a second copy of something
/// already derivable, and the copy is the one that goes stale.
///
/// The generations are enumerated over the closed set the dispatcher can produce
/// rather than matched as a pattern. Enumeration is what keeps the reader off the
/// storage contract: exact ids and the read every backend already has, so there
/// is no new method to implement three times and no pattern query to get wrong,
/// and the same code path runs wherever the loop does -- which is also what lets
/// its own tests exercise it without a database.
///
/// What this does not answer: whether the change was worked on. That is the
/// graph's answer, read by [`owed_row`], and the two are deliberately not one
/// call -- this one has to keep answering after the graph's row is gone.
pub async fn read_handover_products(
    backend: &dyn StateBackend,
    identity: &ChangeIdentity,
) -> SFResult<HandoverReadback> {
    let mut readback = HandoverReadback::default();
    for generation in 0..=dispatch_rearm_limit() {
        let task_id = dispatch_task_id(identity, generation);
        let mut from = 0u64;
        let mut any = false;
        loop {
            let page = backend
                .get_events(&task_id, from, HANDOVER_EVENTS_PER_PAGE)
                .await?;
            let Some(last) = page.last() else { break };
            any = true;
            for event in &page {
                if let Some((recorded_at, diff)) = change_artifact(&event.payload) {
                    readback.product = Some(HandoverProduct {
                        generation,
                        recorded_at,
                        diff: diff.to_string(),
                    });
                }
            }
            if page.len() < HANDOVER_EVENTS_PER_PAGE {
                break;
            }
            // Where the next page starts, from the backend's own answer about
            // the page it just returned. The two answers are not the same one:
            // Postgres reads the argument as a row's position, and hands back
            // the position each row holds, while the in-memory and Redis
            // backends read it as an index into the run's events and hand back
            // the offset the appender passed, which is zero. The larger of the
            // two is the one that is further along under both readings, and
            // taking the maximum is also what makes this loop able to finish:
            // the count always advances, so a backend whose events all carry the
            // same offset cannot hold it at one page for ever.
            from = last.offset.saturating_add(1).max(from + page.len() as u64);
        }
        if any {
            readback.generations.push(generation);
        }
    }
    Ok(readback)
}

/// What the graph's row for a change says about that change.
///
/// Reading the row rather than its mere presence. `is_some` was the whole test
/// until now, and it cannot tell a change being worked from one whose task died
/// to the environment: both leave a row under the id. The two are opposite. An
/// environment refusal is not the change being unworkable, it is the work not
/// having happened -- the change is still owed, and its row is not the handover
/// it looks like. A failure for a reason that is the change's own is the
/// opposite: the graph is the one retry authority, so a task that died on what
/// the change asked for is a row this loop must not file again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Handover {
    /// A task is queued, scheduled or running: the change is being worked now.
    InFlight,
    /// The task finished. The tree is about to show it and the next measurement
    /// is what moves the row, so this loop files nothing.
    Completed,
    /// The task died for a reason that is the work's. This is an answer about
    /// the change, and handing it over again would be a second attempt at a
    /// question the graph has already answered.
    DeadWork,
    /// The task died to the environment -- a refusal that says "not this time",
    /// not "not this change". The change is still owed.
    DeadEnvironment,
}

/// Whether a failure named the environment rather than the work.
///
/// Read from the two channels the fail path writes, because the typed one is not
/// always there: the transport fills `error_cause` only when it saw a status
/// code, and a refusal discovered a crate deeper travels as text alone. A reason
/// that declares `terminal_env_failure` is an environment refusal even when its
/// typed cause was lost, and a reason that names a typed environment failure is
/// one even when the text never wrote the word.
fn is_environment_failure(
    reason: Option<&str>,
    cause: Option<UpstreamFailure>,
    payer: Option<FailureCause>,
) -> bool {
    if payer.is_some_and(FailureCause::is_environment_failure)
        || cause.is_some_and(UpstreamFailure::is_environment_failure)
    {
        return true;
    }
    let Some(reason) = reason else {
        return false;
    };
    declares(reason, TERMINAL_ENV_FAILURE_PREFIX)
        || declares(reason, cog_core::contract::outcome::LLM_POOL_PAUSED_PREFIX)
        || declares(
            reason,
            cog_core::contract::outcome::PROCESS_SHUTTING_DOWN_PREFIX,
        )
        || UpstreamFailure::named_in(reason).is_some_and(UpstreamFailure::is_environment_failure)
}

/// What a dispatched change's graph row says about it. See [`Handover`].
fn classify_handover(task: &Task) -> Handover {
    match task.status {
        TaskStatus::Pending | TaskStatus::Scheduled | TaskStatus::Running => Handover::InFlight,
        TaskStatus::Completed => Handover::Completed,
        TaskStatus::Failed | TaskStatus::Cancelled => {
            if is_environment_failure(task.error.as_deref(), task.error_cause, task.failure_payer) {
                Handover::DeadEnvironment
            } else {
                Handover::DeadWork
            }
        }
    }
}

/// How many generations a change may be handed over under before this loop
/// leaves it to the graph.
///
/// A choice this module makes, sourced rather than invented: the executor
/// declares a retry budget per task kind, and a handover is re-made up to that
/// many times ([`crate::dag_executor::RetryMatrix::defaults`]). The executor's
/// own answer for the failures this re-arms is *none* -- it judges them
/// terminal, so the budget it applies is zero -- and that difference is the
/// point: what the graph will not retry, the ledger hands over again.
///
/// The number is read from the same defaults the executor builds its own matrix
/// from, so it is written in one place; a matrix override would move the
/// executor's budget without moving this bound, and nothing overrides one
/// today. The cap only binds the pathological case -- an upstream reporting
/// itself available and then refusing every handover -- and reaching it leaves
/// the change owed and named in the pass line rather than re-filed forever.
fn dispatch_rearm_limit() -> u32 {
    crate::dag_executor::RetryMatrix::defaults()
        .max_retries(&TaskType::Custom(DISPATCH_TASK_KIND.to_string()))
}

/// What a dispatched change is worked on as.
///
/// The change's own words, in one line: the title a reading restated it with,
/// or failing that what the change asserts. An identity is the last resort
/// rather than the first, because a goal that is only `grep:path:literal` tells
/// the generator where to look and not what is wanted there.
/// The task this loop hands one owed change over as.
///
/// Separate from the pass so the row it produces can be read on its own: the id,
/// the kind the change-generation path is looked up by, and the rank the
/// submitter declares are all decided here, and a test can state them without
/// running a whole ledger pass.
/// The rank a handover is submitted at: the floor, lifted by the band its
/// documents stated.
///
/// The band already decides the order this loop hands rows over in, and until
/// this function existed it stopped deciding anything at the boundary that
/// actually settles what runs next. Every handover was filed at one flat rank,
/// so the P0 row the pass had just taken first went into the graph indistinguishable
/// from the two thousand rows nobody prioritised behind it and waited the same
/// turn -- the ordering was undone one step after it was computed.
///
/// Lifting by the band's own rank leaves the floor's rule intact where it was
/// measured: a row whose documents stated no band still lands one below the
/// default. A stated band overtakes that floor because it is a claim somebody
/// made about urgency rather than this loop's own guess -- the same reason the
/// account keeps the band from the documents instead of deriving one. How much
/// of the owed set carries a band is a reading in its own right
/// (`owed_p0` .. `owed_unstated`), so a band large enough to hold the graph is
/// visible there before it can be mistaken for the graph simply being busy.
fn dispatch_priority(row: &ChangeLedgerRow) -> i32 {
    // The blocking term is the account's own answer to "what holds the line",
    // and it outranks every declared band: the pass hands such a row over
    // first, and handing it over at a lower rank would undo that one step
    // later. It is the same rank a P0 carries, not a sixth number, because a
    // consumer reading priorities should not have to learn a scale the
    // documents do not state.
    let blocking = if row.holds_the_line() {
        ChangePriority::P0.rank()
    } else {
        0
    };
    DISPATCH_TASK_PRIORITY.saturating_add(i32::from(row.priority().rank().max(blocking)))
}

/// The knob a deployment pins the batch with, or `0` to let the graph's
/// batches set it.
pub const ROWS_PER_HANDOVER_ENV: &str = "COGNEVA_CHANGE_LEDGER_ROWS_PER_HANDOVER";

/// The fewest rows that are a batch at all.
///
/// Not the landing cap, and not the pass's slice: the slice
/// ([`HANDOVERS_PER_PASS`]) is how many rows a pass may *start*, and this is
/// where the bound on rows per hand-over starts. The two differ because the
/// price of a hand-over is mostly its fixed part -- a plan, a run's context, a
/// sandbox round that validates the whole tree -- and that part is paid once
/// per task whatever the task carries.
///
/// The start is the smallest batch the measurement can read, not a size someone
/// copied into a constant: a hand-over of one row is the chat turn's "hand this
/// row over" shape, so [`measured_batch_sizes`] cannot read it, and a bound
/// below it would hand out one row for ever, climbing nothing. Every landing
/// then buys one row more (see [`rows_per_handover_bound`]), which is the only
/// rate the evidence supports; a number like the old seed of five was one
/// generation's observation frozen into the tree, and the graph that was
/// supposed to measure it already answers that question live.
// cap: fixed — 与 CHANGE_LEDGER_PASS_INTERVAL 的维护节拍、属主租约同一条约定：一轮要装得下它
// keep: 删掉这个界：「一批」的最小行数，由单行交接的形状钉住：一行的那一种交接是聊天回合「把这一行交出去」，不是批次，测量读不到它
const MIN_ROWS_PER_BATCH: usize = 2;

/// How long a refused batch speaks about what one generation in front of us can
/// write.
///
/// A refusal is evidence about the generator that was handed the batch, and a
/// generator is replaced (a new model, a raised output budget) without any
/// event this loop can subscribe to. Without a window the first refusal would
/// pin the bound below its failing size for ever; with one, a refusal ages out
/// and the next attempt at that size is a new measurement rather than a
/// contradiction. Thirty days is longer than a deployment's model changes and
/// shorter than "for ever".
// cap: fixed — 与 CHANGE_LEDGER_PASS_INTERVAL 的维护节拍、属主租约同一条约定：一轮要装得下它
// keep: 删掉这个界：退回的证据只对交出去的那个生成器有效；换模型没有事件可订阅，按这个窗口让旧证据过期
const BATCH_REFUSAL_WINDOW_SECS: i64 = 30 * 24 * 3600;

/// The batch size the deployment pinned, or `None` to derive it.
///
/// `0`, an empty string and an unset variable all mean "derive": the pass has a
/// reading of its own (the graph's completed and refused batches), and a
/// deployment that says nothing is asking it to use that reading. A positive
/// number is a floor the deployment insists on, reported as `override` so the
/// reading face says which of the two is in force. A value that cannot be read
/// falls back to deriving and says so, by name -- an operator whose number was
/// silently replaced would read the same pass line either way and conclude the
/// knob does nothing.
fn pinned_rows_per_handover() -> Option<usize> {
    match std::env::var(ROWS_PER_HANDOVER_ENV) {
        Err(_) => None,
        Ok(raw) => match parse_rows_per_handover(&raw) {
            Ok(pinned) => pinned,
            Err(problem) => {
                warn!(
                    variable = ROWS_PER_HANDOVER_ENV,
                    problem = %problem,
                    "change ledger: the pinned batch size could not be read; deriving it from \
                     the graph's batches instead"
                );
                None
            }
        },
    }
}

/// The batch size a value names, or what is wrong with it.
///
/// `Ok(None)` is the derive spelling (`0`, or empty), not a refusal: zero used
/// to be refused because it would have meant "gather for ever", and it now
/// means "let the measurement decide", which is the same freedom to gather and
/// hand nothing over only if the measurement says so. Pure so the decision can
/// be stated without the process environment: a test that had to write the
/// variable would race every other test in the binary.
pub fn parse_rows_per_handover(raw: &str) -> Result<Option<usize>, String> {
    match raw.trim() {
        "" => Ok(None),
        other => match other.parse::<usize>() {
            Ok(0) => Ok(None),
            Ok(n) => Ok(Some(n)),
            Err(_) => Err(format!("`{other}` is not a count of rows")),
        },
    }
}

/// How many rows a batch may carry, from what the graph's own batches measured.
///
/// One law, read from two numbers the graph already holds:
///
/// - the largest batch a hand-over carried to completion is the largest size
///   one generation has proven it can write whole; the bound is one above it, so
///   a bigger one is tried and, if it lands, becomes the new proof;
/// - the smallest batch a generation refused (for the work's own reason, inside
///   [`BATCH_REFUSAL_WINDOW_SECS`]) caps the bound one below that size, so a
///   size that came back truncated is not handed the same shape again until the
///   evidence ages out.
///
/// A refusal below what has already landed says nothing about size -- the
/// proven size still works -- so only refusals above the landed proof cap the
/// bound. With no proof at all the bound stands at [`MIN_ROWS_PER_BATCH`], and
/// with no refusal it climbs one size per landing, which is the only rate the
/// measurement supports.
pub fn rows_per_handover_bound(landed_max: Option<usize>, refused_min: Option<usize>) -> usize {
    let grown = landed_max.map_or(MIN_ROWS_PER_BATCH, |landed| {
        landed.saturating_add(1).max(MIN_ROWS_PER_BATCH)
    });
    let proven = landed_max.unwrap_or(0);
    let capped = refused_min
        .filter(|refused| *refused > proven)
        .map(|refused| refused.saturating_sub(1));
    capped
        .map_or(grown, |cap| grown.min(cap))
        .max(MIN_ROWS_PER_BATCH)
}

/// The batch sizes the graph answers for: the largest a hand-over carried to
/// completion, and the smallest one a generation refused.
///
/// Read off the task table the pass already holds. A hand-over of one row is
/// not a batch and says nothing about size, so it is left out; a cancelled
/// task is a fold or a shutdown rather than a refusal, so it is left out too.
/// A refusal that paid to the environment is the pool's answer, not the
/// change's -- the same split `classify_handover` makes for every other reader
/// of this table, reused here so the bound does not shrink because an upstream
/// was down.
fn measured_batch_sizes(tasks: &[Task], now_unix: i64) -> (Option<usize>, Option<usize>) {
    let mut landed_max: Option<usize> = None;
    let mut refused_min: Option<usize> = None;
    for task in tasks {
        if !matches!(&task.task_type, TaskType::Custom(kind) if kind == DISPATCH_TASK_KIND) {
            continue;
        }
        let carried = dispatched_identities(task).len();
        if carried < MIN_ROWS_PER_BATCH {
            continue;
        }
        if task.status == TaskStatus::Completed {
            landed_max = Some(landed_max.map_or(carried, |seen| seen.max(carried)));
            continue;
        }
        if task.status != TaskStatus::Failed || classify_handover(task) != Handover::DeadWork {
            continue;
        }
        let age_secs = now_unix.saturating_sub(task.updated_at.timestamp());
        if age_secs > BATCH_REFUSAL_WINDOW_SECS {
            continue;
        }
        refused_min = Some(refused_min.map_or(carried, |seen| seen.min(carried)));
    }
    (landed_max, refused_min)
}

/// The batch this pass carries, and which input set chose it.
///
/// A pinned number short-circuits the measurement: the deployment asked for
/// that size and the graph's batches are not consulted, which is also why the
/// evaluation counter does not move in that mode -- there is no law being
/// evaluated. Derived mode recomputes every pass, publishes the answer even
/// when it equals the last one, and counts the evaluation, because a bound that
/// only publishes when it changes cannot be told apart from one whose loop
/// stopped.
fn batch_size_for_this_pass(tasks: &[Task], now_unix: i64) -> (usize, &'static str) {
    match pinned_rows_per_handover() {
        Some(pinned) => (pinned, crate::observable::SOURCE_OVERRIDE),
        None => {
            let (landed_max, refused_min) = measured_batch_sizes(tasks, now_unix);
            let bound = rows_per_handover_bound(landed_max, refused_min);
            crate::observable::rows_per_handover_observable().record_evaluation();
            (bound, crate::observable::SOURCE_DERIVED)
        }
    }
}

/// The graph rows one change is handed over as, for a caller outside the loop.
///
/// The chat turn's "hand this row over" and the pass here submit the same shape:
/// the id derived from the identity, the project anchor the row hangs under, and
/// the acceptance that names the account. A second builder in the caller would
/// be a copy of three decisions that only look independent -- and the first one
/// to change would leave a row that reads as handed over in one path and not the
/// other, which is the one difference no reader can afford.
///
/// The generation is the caller's because a hand-over filed under an id the
/// graph already holds is an idempotent no-op, and the caller would report
/// "submitted" for work nothing took. Only the graph knows which of the closed
/// set in [`dispatch_task_ids`] it already holds, and only the dispatch loop
/// knows when a failed attempt was the environment's fault rather than the
/// change's -- a caller that has not read either asks for generation 0, the id
/// every hand-over carried before generations existed.
///
/// One row, not a batch: batching is the pass's economy, and a request names one
/// change.
pub fn handover_on_request(
    row: &ChangeLedgerRow,
    generation: u32,
) -> (String, Vec<cog_core::Task>) {
    let goal = dispatch_goal_for(std::slice::from_ref(row));
    let task = dispatch_task(std::slice::from_ref(row), generation);
    let root = dispatch_project_root_for(&dispatch_project_key(row));
    (goal, vec![root, task])
}

/// The task this loop hands owed changes over as.
///
/// One task, up to [`ROWS_PER_HANDOVER`] rows. The id is derived from the
/// batch's first row -- the pass's own priority order puts the most urgent
/// there -- so the id scheme, and with it every reader that recomputes a
/// change's task id from its identity, is exactly what it was for a handover of
/// one. The rest of the batch is carried in the payload, which is what a reader
/// that has to settle them reads: a task that named only its first row would
/// leave the others looking un-handed-over and they would be filed again.
///
/// The goal names every row: the generator is asked to settle them in one
/// change, and a goal that described only the first would produce a change that
/// settles only the first -- the batch would cost five rows' worth of plan and
/// land one.
///
/// Separate from the pass so the row it produces can be read on its own: the id,
/// the kind the change-generation path is looked up by, and the rank the
/// submitter declares are all decided here, and a test can state them without
/// running a whole ledger pass.
fn dispatch_task(rows: &[ChangeLedgerRow], generation: u32) -> Task {
    let anchor = &rows[0];
    let identities: Vec<serde_json::Value> = rows
        .iter()
        .map(|row| {
            serde_json::json!({
                "kind": row.identity.kind,
                "scope": row.identity.scope,
                "literal": row.identity.literal,
            })
        })
        .collect();
    let mut task = Task::new(
        dispatch_task_id(&anchor.identity, generation),
        TaskType::Custom(DISPATCH_TASK_KIND.into()),
        serde_json::json!({
            "goal": dispatch_goal_for(rows),
            (cog_core::INPUT_EVOLUTION_MODE): cog_core::EVOLUTION_MODE_GENERATE_CHANGE,
            (cog_core::INPUT_TASK_KIND): DISPATCH_TASK_KIND,
            (cog_core::INPUT_CHANGE_IDENTITY): identities[0].clone(),
            (cog_core::INPUT_CHANGE_IDENTITIES): identities,
            "change_sources": rows
                .iter()
                .flat_map(|row| row.sources.iter().map(|source| source.doc.as_str()))
                .collect::<Vec<_>>(),
        }),
    );
    task.priority = rows
        .iter()
        .map(dispatch_priority)
        .max()
        .unwrap_or(DISPATCH_TASK_PRIORITY);
    // Hand the row over inside a project rather than on its own. The goal path
    // mints one fresh id per submission when the task carries none, and this
    // loop submits one task per call -- so without this line every dispatched
    // change became a project of exactly one task. Measured on 2026-10-27:
    // 2419 change-ledger rows, 2419 distinct goal ids, and a project listing
    // where the largest entry was one row. Everything built on the grouping --
    // the board's column limits, the rollup, earned value, the WBS the project
    // face reports -- reads a tree with no parents and no sums.
    task.goal_id = Some(dispatch_project_key(anchor));
    // Hang the change under the project's anchor rather than leaving it a root
    // of its own. A project is the group of rows under one `goal_id` whose root
    // is the row with no parent, and that root is what replanning hangs new
    // work on; a group with two roots is refused outright, because picking one
    // of them is a guess. Measured on 2026-10-29: 223 dispatched rows across 35
    // projects, every one of them a root, six projects already holding two or
    // more.
    task.parent_task_id = Some(dispatch_project_root_id(&dispatch_project_key(anchor)));
    // What closes this row: see [`DISPATCH_ACCEPTANCE`]. Hung under the anchor
    // it is a leaf, which is exactly the shape that has to say so.
    //
    // A batch says "every one of them": the single-change sentence would tell a
    // reader that the first change settling is the whole job, which is the one
    // thing a batch must not be read as -- the sweep closes the task only when
    // all of them have settled, and the acceptance is where that is written for
    // whoever reads the task rather than the account.
    task.add_how_it_ends(if rows.len() > 1 {
        format!(
            "这批承载的 {} 条变更每一条在变更账上都不再 outstanding：各自同一身份的账行落到 \
             landed 或 retired，判据取账上那一行",
            rows.len()
        )
    } else {
        DISPATCH_ACCEPTANCE.to_string()
    });
    task
}

/// The row that anchors one dispatched change's project.
///
/// Submitted with every handover, not once: the graph skips an id it already
/// holds, so the row costs a write on the first change of a project and nothing
/// after that, and a pass never has to read the project back to learn whether
/// its anchor exists.
///
/// A batch submits the anchor of the project it belongs to, through
/// [`dispatch_project_root_for`], so there is no per-row wrapper: two call sites
/// that both had to remember to derive the project first is one more place for
/// the anchor and the change to disagree about which project they are in.
#[cfg(test)]
fn dispatch_project_root(row: &ChangeLedgerRow) -> Task {
    dispatch_project_root_for(&dispatch_project_key(row))
}

fn dispatch_project_root_for(project: &str) -> Task {
    let mut root = Task::new(
        dispatch_project_root_id(project),
        TaskType::Custom(DISPATCH_PROJECT_ROOT_KIND.into()),
        serde_json::json!({
            "goal": format!("dispatched changes under {project}"),
            (cog_core::INPUT_TASK_KIND): DISPATCH_PROJECT_ROOT_KIND,
        }),
    );
    root.goal_id = Some(project.to_string());
    root.parent_task_id = None;
    root.face_id = Some(DISPATCH_FACE.to_string());
    // The anchor is where work hangs, not work: nothing reads it as a change,
    // and the queue must not start it.
    root.is_executable = false;
    root
}

fn dispatch_project_root_id(project: &str) -> String {
    let scope = project
        .strip_prefix(DISPATCH_PROJECT_PREFIX)
        .unwrap_or(project);
    format!("{}{scope}", dispatch_project_root_prefix())
}

/// How many hand-over rows one pass is allowed to close.
///
/// Closing a row is a graph write that reads the whole workspace's task table
/// in one transaction, so this bounds the burst and not the work: a row this
/// pass did not reach is reached by the next one, and waiting costs nothing --
/// it is work nothing is going to do, which is the whole reason the sweep
/// exists.
// cap: fixed — 与 CHANGE_LEDGER_PASS_INTERVAL 的维护节拍、属主租约同一条约定：一轮要装得下它
// keep: 删掉这个界：关一行要把整个工作区的任务表读进一个事务，界的是突发；没轮到的下一拍接着关
// not-a-bound: 每拍处理的条数：没处理完的下拍接着做，不结束任何一件活
const CLOSE_SETTLED_PER_PASS: usize = 200;

/// Written into a hand-over's reason when the loop let it go so that a batch
/// could carry its row instead. See [`foldable_handovers`].
///
/// It has to be declared on the row rather than left as an ordinary
/// cancellation: the row is still owed, and a cancellation nobody can read back
/// as "this was not an attempt" would stop the row from ever being handed over
/// again -- which is the exact opposite of what the fold is for.
const FOLDED_HANDOVER_PREFIX: &str = "folded_into_batch";

/// The change a hand-over row was submitted for.
///
/// Read back from the row's own payload rather than recomputed from its id: the
/// id carries a hash of the identity, and a reader that rebuilt the identity
/// through the hash would need the hash's input to already be the identity.
/// `None` for a row that carries no identity at all -- the rows the goal path
/// decomposed under a hand-over, and every other kind of task in the graph.
fn dispatched_identity(task: &Task) -> Option<ChangeIdentity> {
    let identity = task.input.get(cog_core::INPUT_CHANGE_IDENTITY)?;
    Some(ChangeIdentity::new(
        identity.get("kind")?.as_str()?,
        identity.get("scope")?.as_str()?,
        identity.get("literal")?.as_str()?,
    ))
}

/// Every change a hand-over carries.
///
/// Read from the batch list, and falling back to the single identity for the
/// rows written before batches existed -- those tasks are on the graph for as
/// long as it remembers them, and a reader that only knew the new key would take
/// every one of them for a row that owes nothing. The single word is kept on
/// every hand-over this loop writes, so the fallback is only ever about history.
///
/// The list, not the first entry: what settles a hand-over is *every* change it
/// carried, and a reader that took the first would close the task while the
/// rest of the batch was still owed.
fn dispatched_identities(task: &Task) -> Vec<ChangeIdentity> {
    let read = |value: &serde_json::Value| -> Option<ChangeIdentity> {
        Some(ChangeIdentity::new(
            value.get("kind")?.as_str()?,
            value.get("scope")?.as_str()?,
            value.get("literal")?.as_str()?,
        ))
    };
    let mut identities: Vec<ChangeIdentity> = task
        .input
        .get(cog_core::INPUT_CHANGE_IDENTITIES)
        .and_then(|list| list.as_array())
        .map(|list| list.iter().filter_map(read).collect())
        .unwrap_or_default();
    if identities.is_empty() {
        if let Some(identity) = task
            .input
            .get(cog_core::INPUT_CHANGE_IDENTITY)
            .and_then(read)
        {
            identities.push(identity);
        }
    }
    identities
}

/// Whether this hand-over was let go so its change could be carried by a batch.
fn folded_for_batching(task: &Task) -> bool {
    task.status == TaskStatus::Cancelled
        && task
            .error
            .as_deref()
            .is_some_and(|reason| declares(reason, FOLDED_HANDOVER_PREFIX))
}

/// The hand-overs this pass may let go so that a batch can carry their rows,
/// keyed by the change each of them is holding.
///
/// One row, one task is the shape the queue is in whenever batching is new: a
/// hand-over filed before the pass could carry more than one change is still a
/// whole task, and a task is a planning round, a context and a sandbox -- the
/// same fixed price whether it carries one row or five. Measured on 2026-11-07:
/// 1954 owed rows held by 1911 never-started one-row hand-overs, 1714 of them in
/// one project, and the pass handed over nothing (`submitted: 0`) because every
/// row it could have batched was already spoken for by a task that had never
/// moved. The queue was not short of work; it was full of one-row tasks the
/// pass was too polite to take the rows back from.
///
/// Waiting for those tasks is the wrong answer -- one that has not started has
/// nothing to lose: letting it go costs one cancellation, and its row goes out
/// again in the batch this pass is already building. What must not be let go is
/// a task that has run: it has an attempt on record and its own retry account,
/// and cancelling it throws away work rather than a queue slot. Nor a task that
/// already carries several rows: that one *is* the batch this rule exists to
/// produce.
fn foldable_handovers(tasks: &[Task]) -> HashMap<ChangeIdentity, String> {
    let mut foldable = HashMap::new();
    for task in tasks {
        if task.status != TaskStatus::Pending || task.started_at.is_some() {
            continue;
        }
        if !matches!(&task.task_type, TaskType::Custom(kind) if kind == DISPATCH_TASK_KIND) {
            continue;
        }
        let identities = dispatched_identities(task);
        if identities.len() != 1 {
            continue;
        }
        for identity in identities {
            foldable.insert(identity, task.id.clone());
        }
    }
    foldable
}

/// How many rows a batch could still take in each project this pass, which is
/// what decides whether letting a hand-over go buys anything.
///
/// A fold pays for itself only if the row it releases has neighbours to be
/// batched with: releasing the only row of a project just re-files it as
/// another one-row task, at one more write. So the count includes the rows no
/// task holds and the rows the foldable hand-overs hold, and nothing else --
/// a row a live or finished task holds is not this pass's, and a row whose
/// hand-over died is counted here even though the walk below may read it as
/// already answered. That over-count can cost a fold that buys nothing; it can
/// never cost a row.
fn rows_a_batch_could_take(
    pending: &[ChangeLedgerRow],
    handovers: &HandoverIndex,
    foldable: &HashMap<ChangeIdentity, String>,
) -> HashMap<String, usize> {
    let mut available: HashMap<String, usize> = HashMap::new();
    for row in pending {
        let spoken_for = match handovers.held(&row.identity) {
            Some(Handover::InFlight) => !foldable.contains_key(&row.identity),
            Some(Handover::Completed) => true,
            _ => false,
        };
        if spoken_for {
            continue;
        }
        *available.entry(dispatch_project_key(row)).or_default() += 1;
    }
    available
}

/// Let one never-started hand-over go, so its row can be batched.
///
/// The row is read once more before it is cancelled, because the snapshot this
/// pass decided on is older than the write: a task that started in between has
/// work on record, and the whole point of the fold is that only untouched ones
/// are safe to take the row back from. The store would cancel a running task
/// without complaint; this is the check that keeps it from being asked.
async fn fold_handover(
    orchestrator: &Arc<dyn OrchestratorControl>,
    task_id: &str,
    identity: &ChangeIdentity,
) -> bool {
    match orchestrator.get_task_checked(task_id).await {
        Ok(Some(task)) if task.status == TaskStatus::Pending && task.started_at.is_none() => {}
        Ok(_) => return false,
        Err(e) => {
            // Not "gone": a read that failed cannot say the row is untouched,
            // and taking the row back from a task that may have started is the
            // one thing this check exists to prevent. The row is left alone
            // this pass and the next pass asks again.
            warn!(
                change = %identity,
                task = task_id,
                error = %e,
                "change ledger: a hand-over could not be read, so it is left holding its row \
                 this pass"
            );
            return false;
        }
    }
    let reason = format!(
        "{FOLDED_HANDOVER_PREFIX}: 这条交接从没开始过、只占着 {identity} 一行，\
         放回去让它跟同一项目的欠账一起成批走"
    );
    match orchestrator.cancel_task_with_reason(task_id, reason).await {
        Ok(_) => true,
        Err(e) => {
            warn!(
                change = %identity,
                task = task_id,
                error = %e,
                "change ledger: an untouched hand-over could not be let go, so its row \
                 stays where it is"
            );
            false
        }
    }
}

/// Set to `true` on a row that has work to do and owes no change, by the code
/// that minted it.
///
/// Absent is not the same answer. A row with neither this nor an identity has
/// not answered the question, and the two are indistinguishable on the row --
/// both simply have no `change_identity` -- while they call for opposite
/// handling: a row that owes nothing is finished as far as the account is
/// concerned, and a row that lost its binding needs that step repaired before
/// anything it writes can be attributed. Whoever mints a row answers once, here.
pub(crate) const INPUT_ACCOUNT_FREE: &str = "account_free";

/// What a row says when asked which change it owes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum OwedChange {
    /// It is the hand-over the account dispatched for this change.
    HandedOver(ChangeIdentity),
    /// It has work to do and belongs to no change, and it says so.
    DeclaredFree,
    /// It did not answer. Not the same as owing nothing.
    Unanswered,
}

fn owed_change(task: &Task) -> OwedChange {
    if let Some(identity) = dispatched_identity(task) {
        return OwedChange::HandedOver(identity);
    }
    match task.input.get(INPUT_ACCOUNT_FREE) {
        Some(value) if value.as_bool() == Some(true) => OwedChange::DeclaredFree,
        _ => OwedChange::Unanswered,
    }
}

/// Whether this row is work filed under a hand-over project that owes an
/// answer and did not give one.
///
/// The project's anchor is the one row under a hand-over project that
/// legitimately has none: it is where work hangs, not work, and it is not
/// executable.
fn unanswered_under_handover_project(task: &Task) -> bool {
    task.goal_id
        .as_deref()
        .is_some_and(|project| project.starts_with(DISPATCH_PROJECT_PREFIX))
        && !matches!(&task.task_type, TaskType::Custom(kind) if kind == DISPATCH_PROJECT_ROOT_KIND)
        && matches!(owed_change(task), OwedChange::Unanswered)
}

/// One pass's sweep of hand-over rows the account has already settled.
///
/// The hand-over row lives as long as the graph remembers it, and the account
/// settles underneath it: a change another hand-over landed, a fixture the
/// classifier retired. The row is then work nothing will ever do, and left open
/// it is indistinguishable from work still queued -- same kind, same status,
/// same place in every unread reading -- while the executor keeps picking it up
/// and failing it on a change the account already closed. Measured on
/// 2026-11-04: 2150 open `change_ledger` rows in the default workspace, 456 of
/// them for identities the account already held as `landed` (84) or `retired`
/// (372).
///
/// What closes a row here is the row's own criterion, [`DISPATCH_ACCEPTANCE`]:
/// the account's row for the same identity is `landed` or `retired`. That is a
/// fact about the account, read from it this pass, and not a claim the sweep
/// makes. A row nothing is holding is left exactly as it is -- an identity the
/// account does not hold at all is counted rather than guessed about, because
/// "the account has no such row" says nothing about whether the change is owed.
///
/// Rows that are running are left alone too. The account settling a change
/// while somebody works on it is not a reason to yank the run: the diff being
/// written may be what lands next, and a cancelled run that had already written
/// its change would report nothing of what it wrote.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct SettledClosures {
    landed: usize,
    /// Rows hanging under a closed one, which the graph cancelled with it.
    cascaded: usize,
    /// Rows hanging under a closed one that the sweep cancelled itself.
    ///
    /// A planner's decomposition hangs its children under `parent_task_id` and
    /// not under `blocked_by`, so the graph's own cascade does not reach them:
    /// they keep retrying the same settled change one level down, which is the
    /// defect this sweep exists to remove.
    descendants: usize,
    /// Open rows whose identity the account does not hold at all. Left in
    /// place: not being on the account is not the account saying it is done.
    unaccounted: usize,
    /// Rows this pass could not read the account for, or could not close.
    failed: usize,
    /// Settled rows still open after this pass, for the next one to take.
    remaining: usize,
    /// Rows under a hand-over project that neither name a change nor say they
    /// belong to none.
    ///
    /// The project id says which group a row is in, never which change it owes,
    /// so the answer has to be written by whatever minted it. A decomposition
    /// path that forgets leaves rows that read exactly like rows which owe
    /// nothing -- and the two need opposite handling, one is a break in the
    /// binding and the other is fine as it is. Counted every pass rather than
    /// left for somebody to notice by comparing two tables.
    unanswered: usize,
}

impl SettledClosures {
    fn moved_anything(&self) -> bool {
        self.landed > 0 || self.cascaded > 0 || self.descendants > 0 || self.failed > 0
    }

    fn line(&self) -> String {
        format!(
            "closed hand-over rows the account had settled: landed={} cascaded={} \
             descendants={} unaccounted={} failed={} remaining={} unanswered={}",
            self.landed,
            self.cascaded,
            self.descendants,
            self.unaccounted,
            self.failed,
            self.remaining,
            self.unanswered
        )
    }
}

/// The sentence written on a row the sweep closes.
///
/// The reason is the only trace a cancelled row keeps -- it never ran, so there
/// is no result and no failure to explain it -- and a reader of the graph has to
/// be able to tell this from a row somebody cancelled by hand.
fn settled_row_reason(row: &ChangeLedgerRow) -> String {
    format!(
        "{SETTLED_HANDOVER_PREFIX}: 变更账上 {identity} 已经是 {state}，这条执行行不会再被做：\
         判据取账上那一行的状态，而那一条已经结了",
        identity = row.identity,
        state = row.state.as_str()
    )
}

/// What a row this sweep closed says about itself, in the form
/// [`owed_row`] reads back.
///
/// The reason is the only trace a cancelled row keeps, so it is also the only
/// place the fact "closed because the account had settled it" can live. Written
/// and read through one constant rather than a phrase both sides spell out: an
/// environment failure is recognised the same way ([`declares`] on
/// [`TERMINAL_ENV_FAILURE_PREFIX`]), and a second spelling of the same fact is
/// a writer and a reader that agree today and are free to disagree later.
const SETTLED_HANDOVER_PREFIX: &str = "account_settled";

/// The sentence the sweep wrote before it declared itself, kept only so the rows
/// closed in the minutes that version ran can still reopen.
///
/// It was on the line for one revision and nothing else writes it: the first
/// half is the sweep's own opening, the second half a clause no other producer
/// spells. Read-only acceptance -- nothing writes this form any more -- and it
/// goes away with the rows it covers.
const SETTLED_HANDOVER_UNNAMED: &str = "这条执行行不会再被做";

/// Whether this row was closed by the settlement sweep rather than by the work.
fn closed_as_settled(task: &Task) -> bool {
    if task.status != TaskStatus::Cancelled {
        return false;
    }
    let Some(reason) = task.error.as_deref() else {
        return false;
    };
    declares(reason, SETTLED_HANDOVER_PREFIX)
        || (reason.starts_with("变更账上") && reason.contains(SETTLED_HANDOVER_UNNAMED))
}

/// Close the open rows hanging under a row this sweep just closed.
///
/// The graph's own cancellation follows `blocked_by`, and a planner's
/// decomposition hangs its children under `parent_task_id` instead -- so the
/// children of a closed hand-over stay open and keep being scheduled for a
/// change the account has already settled. They are closed here by the same
/// criterion, one level down at a time, and only the ones nothing is running:
/// the `children` map was built from the same filter the candidates were.
///
/// The reason travels down so a reader of a grandchild reads the account's
/// answer as well; it is not rewritten into "the parent was cancelled", which
/// would lose the fact that settled it.
async fn close_descendants(
    orchestrator: &Arc<dyn OrchestratorControl>,
    children: &HashMap<String, Vec<String>>,
    root: &str,
    reason: &str,
) -> usize {
    let mut closed = 0usize;
    let mut seen: HashSet<String> = HashSet::from([root.to_string()]);
    let mut stack = vec![root.to_string()];
    while let Some(parent) = stack.pop() {
        let Some(ids) = children.get(&parent) else {
            continue;
        };
        for id in ids {
            if !seen.insert(id.clone()) {
                continue;
            }
            match orchestrator
                .cancel_task_with_reason(id, reason.to_string())
                .await
            {
                Ok(_) => {
                    closed += 1;
                    stack.push(id.clone());
                }
                Err(e) => warn!(
                    task = %id,
                    parent = %parent,
                    error = %e,
                    "change ledger: a row hanging under a closed hand-over could not be \
                     closed, so it stays queued for a change the account has already settled"
                ),
            }
        }
    }
    closed
}

/// Close the hand-over rows whose change the account has already settled.
///
/// `owed` is the identity set the account still holds as outstanding -- what
/// this pass read, so the two readings are one instant. An open row whose
/// identity is in it is neither read nor moved: the account still owes that
/// change, and the pass below is where it is handed over.
async fn close_settled_dispatch_rows(
    orchestrator: &Arc<dyn OrchestratorControl>,
    tasks: &[Task],
    store: &dyn ChangeLedgerStore,
    owed: &HashSet<ChangeIdentity>,
) -> SettledClosures {
    let mut closed = SettledClosures::default();
    let mut candidates: Vec<(String, ChangeIdentity)> = Vec::new();
    // Every open row by the row it hangs under, so a closed hand-over takes its
    // own decomposition with it in the same pass.
    let mut children: HashMap<String, Vec<String>> = HashMap::new();
    for task in tasks {
        // Only rows that nothing is running. A settled account is not a reason
        // to interrupt a run: see [`SettledClosures`].
        if !matches!(task.status, TaskStatus::Pending | TaskStatus::Scheduled) {
            continue;
        }
        if let Some(parent) = task.parent_task_id.as_deref() {
            children
                .entry(parent.to_string())
                .or_default()
                .push(task.id.clone());
        }
        if unanswered_under_handover_project(task) {
            closed.unanswered += 1;
        }
        if !matches!(&task.task_type, TaskType::Custom(kind) if kind == DISPATCH_TASK_KIND) {
            continue;
        }
        let identities = dispatched_identities(task);
        let Some(anchor) = identities.first() else {
            continue;
        };
        // A batch closes when **every** change it carried is settled. One row
        // left outstanding means the change that landed did not do that part of
        // what the task was handed, and the task's own answer -- the account's
        // row for it -- is still "owed".
        if identities.iter().any(|identity| owed.contains(identity)) {
            continue;
        }
        candidates.push((task.id.clone(), anchor.clone()));
    }
    closed.remaining = candidates.len();

    for (id, identity) in candidates.iter().take(CLOSE_SETTLED_PER_PASS) {
        match store.get(identity).await {
            // The account does not hold this identity at all. Not a settling:
            // a row the account has no opinion about is left for a reader.
            Ok(None) => closed.unaccounted += 1,
            // Still outstanding by a state that is not handed over (`undecided`
            // and the two states nobody can act on). The account still owns the
            // question, so the row is not this sweep's to close.
            Ok(Some(row)) if row.state.is_outstanding() => {}
            Ok(Some(row)) => {
                let reason = settled_row_reason(&row);
                match orchestrator
                    .cancel_task_with_reason(id, reason.clone())
                    .await
                {
                    Ok(cascaded) => {
                        // `is_outstanding` let only `landed` through: a row the
                        // census judged out of the account is still pending, so
                        // it still owes its task.
                        if row.state == ChangeState::Landed {
                            closed.landed += 1;
                        }
                        closed.cascaded += cascaded.len();
                        closed.descendants +=
                            close_descendants(orchestrator, &children, id, &reason).await;
                        closed.remaining -= 1;
                    }
                    Err(e) => {
                        closed.failed += 1;
                        warn!(
                            task = %id,
                            change = %identity,
                            error = %e,
                            "change ledger: a row for a change the account has settled could \
                             not be closed, so it stays in the queue as work that will never \
                             be done"
                        );
                    }
                }
            }
            Err(e) => {
                closed.failed += 1;
                warn!(
                    task = %id,
                    change = %identity,
                    error = %e,
                    "change ledger: the account could not be read for a row whose change may \
                     have settled, so this pass closes none of its kind"
                );
            }
        }
    }
    closed
}

/// How many rows one settle is allowed to rewrite.
///
/// The first settle after a hand-over starts writing a criterion has thousands
/// of rows to reach, and this loop shares its process with the measurement
/// passes. A batch bounds the burst, not the work: the loop asks again on its
/// next beat until `remaining` is zero.
// cap: fixed — 与 CHANGE_LEDGER_PASS_INTERVAL 的维护节拍、属主租约同一条约定：一轮要装得下它
// keep: 删掉这个界：界的是突发不是工作量：这一拍没处理完，下一拍接着问到 remaining 归零
const SETTLE_BATCH: usize = 400;

/// What one settle of the dispatched projects did, cell by cell.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct SettledProjects {
    anchored: usize,
    reparented: usize,
    criteria: usize,
    failed: usize,
    /// Rows still out of shape after this settle. Zero means the next beat has
    /// nothing left to do and the pass can stop asking.
    remaining: usize,
}

impl SettledProjects {
    fn moved_anything(&self) -> bool {
        self.anchored > 0 || self.reparented > 0 || self.criteria > 0 || self.failed > 0
    }

    fn line(&self) -> String {
        format!(
            "settled dispatched projects: anchored={} reparented={} criteria={} failed={} \
             remaining={}",
            self.anchored, self.reparented, self.criteria, self.failed, self.remaining
        )
    }
}

/// Put the projects written before the anchor existed back into the shape the
/// hand-over now writes.
///
/// The hand-over only fixes the group it touches, and a project whose changes
/// have all finished is never touched again -- so rows written before the
/// anchor existed would keep two roots for the life of the graph, and
/// replanning refuses a group with two roots rather than guessing which one to
/// hang work on. Measured on 2026-10-29, the first run of this pass had six
/// such projects to fix.
///
/// A project holding one root is in shape whichever row that root is: the
/// single change it holds, or the anchor. Only a second root is a refusal, so
/// only a project with a second root is rewritten -- the rows that are already
/// whole cost no write.
///
/// Called until it stops finding anything to fill, not on every beat forever:
/// every row written after this is in shape by construction, so a full graph
/// read on every beat would be a cost paid forever for a defect that can no
/// longer recur. The stop is the settle's own `remaining` count rather than a
/// fixed number of passes, because how many beats the back-fill takes depends on
/// how many rows the graph holds.
///
/// `None` is a beat that could not read the graph: it settled nothing, and it
/// is not a beat that found nothing to settle. The caller leaves its
/// `parents_settled` flag down on it, because a folded read here would come
/// back with an empty graph, report `remaining == 0`, and stop the back-fill
/// for the life of the process on the strength of a read that never happened.
async fn settle_dispatch_parents(
    orchestrator: &Arc<dyn OrchestratorControl>,
) -> Option<SettledProjects> {
    let mut settled = SettledProjects::default();
    let tasks = match orchestrator.get_all_tasks_checked().await {
        Ok(tasks) => tasks,
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the graph could not be read, so this beat settles nothing and \
                 asks again on the next one"
            );
            return None;
        }
    };
    let mut projects: HashMap<&str, Vec<&Task>> = HashMap::new();
    for task in &tasks {
        if let Some(project) = task
            .goal_id
            .as_deref()
            .filter(|project| project.starts_with(DISPATCH_PROJECT_PREFIX))
        {
            projects.entry(project).or_default().push(task);
        }
    }
    for (project, rows) in projects {
        let anchor_id = dispatch_project_root_id(project);
        let anchored = rows.iter().any(|row| row.id == anchor_id);
        let strays: Vec<&Task> = rows
            .iter()
            .copied()
            .filter(|row| row.parent_task_id.is_none() && row.id != anchor_id)
            .collect();
        if strays.is_empty() || (!anchored && strays.len() < 2) {
            continue;
        }
        if !anchored {
            match orchestrator
                .add_task(dispatch_project_root_for(project))
                .await
            {
                Ok(()) => settled.anchored += 1,
                Err(e) => {
                    settled.failed += 1;
                    warn!(
                        project,
                        error = %e,
                        "change ledger: a dispatched project's anchor could not be written, so \
                         the group keeps the roots it was written with"
                    );
                    continue;
                }
            }
        }
        for row in strays {
            let mut hung = row.clone();
            hung.parent_task_id = Some(anchor_id.clone());
            match orchestrator.replace_task(hung).await {
                Ok(()) => settled.reparented += 1,
                Err(e) => {
                    settled.failed += 1;
                    warn!(
                        project,
                        task = %row.id,
                        error = %e,
                        "change ledger: a dispatched change could not be hung under its \
                         project's anchor, so the group still holds it as a root"
                    );
                }
            }
        }
    }
    fill_dispatch_criteria(orchestrator, &tasks, &mut settled).await;
    Some(settled)
}

/// Give every dispatched change row the criterion the hand-over now writes.
///
/// The hand-over only fixes the row it submits, and a change that has stopped
/// being owed is never submitted again -- so rows written before the criterion
/// existed would keep an empty one for the life of the graph. Measured on
/// 2026-10-30: 2328 dispatched rows, none of them carrying a criterion, which
/// is the single largest block of work the project views draw with no answer to
/// "is it finished".
///
/// The criterion is a constant rather than a reading of the row, because what
/// closes this work is the same for every row: a measurement of the account
/// finds the artifact as the change asks for it, or finds the identity one the
/// account should not be holding. Nothing here has to be derived from the row's
/// payload, so a rewritten row is identical to one filed today.
async fn fill_dispatch_criteria(
    orchestrator: &Arc<dyn OrchestratorControl>,
    tasks: &[Task],
    settled: &mut SettledProjects,
) {
    let missing: Vec<&Task> = tasks
        .iter()
        .filter(|task| task.task_type.kind_key() == DISPATCH_TASK_KIND)
        .filter(|task| !task.states_how_it_ends())
        .collect();
    settled.remaining = missing.len().saturating_sub(SETTLE_BATCH);
    for row in missing.into_iter().take(SETTLE_BATCH) {
        // The graph was read once, before this loop, and a worker can move a
        // row between then and now. Written back from that snapshot the row
        // would lose the status it just reached -- and the parent the settle
        // above just gave it. So the row is read again here, and one that is
        // running this moment is left to the next pass rather than written
        // over. `replace_task` writes the whole row, so there is no narrower
        // write to fall back on.
        let mut filled = match orchestrator.get_task_checked(&row.id).await {
            Ok(Some(filled)) => filled,
            // The row is gone: there is nothing left to fill.
            Ok(None) => continue,
            Err(e) => {
                // Not "gone": a read that failed cannot say that, and dropping
                // the row here would leave it out of shape for good -- while
                // `remaining` would report the back-fill finished.
                settled.remaining += 1;
                warn!(
                    task = %row.id,
                    error = %e,
                    "change ledger: a dispatched change could not be read, so it keeps its \
                     empty criterion this beat"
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
        filled.add_how_it_ends(DISPATCH_ACCEPTANCE);
        match orchestrator.replace_task(filled).await {
            Ok(()) => settled.criteria += 1,
            Err(e) => {
                settled.failed += 1;
                settled.remaining += 1;
                warn!(
                    task = %row.id,
                    error = %e,
                    "change ledger: a dispatched change could not be given its criterion, so it \
                     stays a work package nobody can close"
                );
            }
        }
    }
}

/// The project a dispatched change belongs to: the part of the tree its check
/// reads.
///
/// The scope is the account's own answer to "where does this change live", and
/// it is the only grouping key a row carries that is a property of the work
/// rather than of the pass that picked it up -- the band is urgency, the kind is
/// the shape of the check, and neither says what the change is about. Grouping
/// by scope is what makes the listing answer "how much of the crates tree is
/// still owed" instead of "here are two thousand four hundred projects".
///
/// A trailing slash is stripped because `crates` and `crates/` are the same
/// directory and a reader that treats them as two projects splits one project's
/// sum in half without ever saying so. Only the trailing slash: collapsing
/// `./` or resolving `..` would make two rows that the checks themselves treat
/// as different scopes land in one project, and the account keys rows by the
/// scope byte for byte.
///
/// The prefix keeps a scope-shaped project apart from a submitted goal that
/// happens to be named the same way, and makes the listing say where a project
/// with no submission behind it came from.
fn dispatch_project_key(row: &ChangeLedgerRow) -> String {
    let scope = row.identity.scope.trim_end_matches('/');
    if scope.is_empty() {
        // A scope that was only slashes -- the repository root. It still needs a
        // name of its own: folding it into a submission or into the ungrouped
        // bucket would file the work where nobody goes looking for it.
        format!("{DISPATCH_PROJECT_PREFIX}.")
    } else {
        format!("{DISPATCH_PROJECT_PREFIX}{scope}")
    }
}

fn dispatch_goal(row: &ChangeLedgerRow) -> String {
    let text = row
        .title
        .as_deref()
        .or(row.assertion.as_deref())
        .unwrap_or("");
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        row.identity.as_key()
    } else {
        text
    }
}

/// What a hand-over carrying one or more rows asks for, in the words the
/// generator will read.
///
/// One row is its own sentence, exactly as before batching existed -- a batch of
/// one must produce the same goal a hand-over of one always did, or every
/// measurement of what a goal is worth would have moved for a reason that has
/// nothing to do with the goal. More than one is numbered, says how many, and
/// says that one change is expected to settle all of them: a list without that
/// sentence reads as a menu, and a menu produces a change that settles the one
/// item the model liked.
fn dispatch_goal_for(rows: &[ChangeLedgerRow]) -> String {
    if let [only] = rows {
        return dispatch_goal(only);
    }
    let mut goal = format!(
        "一笔改完下面 {} 项，每一行都是变更账上单独欠着的一条，落地时要全部成立：\n",
        rows.len()
    );
    for (index, row) in rows.iter().enumerate() {
        goal.push_str(&format!("{}. {}\n", index + 1, dispatch_goal(row)));
    }
    goal
}

/// Start the loop. Not started when there is no ledger store (see the module
/// header).
///
/// `orchestrator` is the goal path the pending set is handed to. It is optional
/// for the same reason the lease role is: a process that cannot submit a goal
/// still keeps an account, and refusing to run the loop at all would trade a
/// missing driver for a missing ledger. Where it is absent the pass says so
/// once, by name, rather than skipping the handover silently.
///
/// `principles` is the account the third intake reads. Also optional, and for
/// the same reason: a deployment that publishes no principle ledger has no
/// unpaid principles to read, which is different from having some and not
/// looking.
///
/// `live_revision` is the second face of "is it done": a source that can read
/// which revision the workloads are running, published by the component whose
/// client and grants reach the cluster. Optional like the others, and the loop
/// says which it is at start-up rather than measuring landed rows against
/// nothing and reporting that as nothing being out of effect.
///
/// One parameter per collaborator the process may or may not publish, so the
/// list grows with the number of source accounts rather than with anything this
/// loop decides; grouping them into a struct would only move the same list to a
/// type that exists to hold it.
#[allow(clippy::too_many_arguments)]
pub fn spawn_change_ledger_loop(
    store: Arc<dyn ChangeLedgerStore>,
    role: Option<Arc<dyn OwnerLeaseBroker>>,
    orchestrator: Option<Arc<dyn OrchestratorControl>>,
    pool: Option<Arc<dyn cog_core::LlmPoolStatusSource>>,
    metrics: Option<Arc<dyn MetricsBackend>>,
    shutdown: ShutdownSignal,
    tree: CheckTree,
    principles: Option<Arc<dyn PrincipleLedgerStore>>,
    live_revision: Option<Arc<dyn LiveRevisionSource>>,
    events: Option<Arc<dyn StateBackend>>,
    // The firing alerts, read so that a face nobody's name is on is a finding
    // about work and not only about the account's own rows. Optional like the
    // loop's other collaborators: a process that holds no alert surface has
    // none to read, and a loop that refused to keep the account over that would
    // trade a missing intake for a missing ledger.
    alert_source: Option<Arc<dyn cog_core::ActiveAlertSource>>,
    // 定批的写入器：这一轮的批次钉进事件流，下一拍按它下发。可选，与其余协作者同一
    // 个道理——没有事件流的部署没有可钉住的东西，而「没报出来」在启动那一行里说得清。
    rounds: Option<Arc<dyn RoundEvents>>,
    // 三格快照的那一格：这一趟读得到现网 revision，而那条读数只有这里有。接上之后
    // 变更账读面就有一份「哪一行填了哪几格」的最新读数；不接就是 `None`，读面印
    // 「量不到」，而不是一份全空的快照。
    cells: Option<Arc<tokio::sync::RwLock<Option<cog_core::ChangeCellsSnapshot>>>>,
) {
    info!(
        interval_secs = CHANGE_LEDGER_PASS_INTERVAL.as_secs(),
        arbitrated = role.is_some(),
        dispatching = orchestrator.is_some(),
        pool_gated = pool.is_some(),
        readable = metrics.is_some(),
        live_revision_read = live_revision.is_some(),
        "Change ledger loop enabled"
    );
    if principles.is_none() {
        // Said once at start-up rather than once per pass: a deployment with no
        // principle ledger has none to read, and a pass that repeated this every
        // five minutes would be a wall of lines saying what the start-up line
        // already said.
        info!(
            "change ledger: no principle ledger is published, so this loop reads the tree's own \
             registries and not the principles that ledger would call unpaid"
        );
    }
    if orchestrator.is_none() {
        warn!(
            "change ledger: no goal path is available, so a change found still owed will be \
             recorded and not handed to anyone"
        );
    }
    if pool.is_none() {
        warn!(
            "change ledger: no pool snapshot source is published, so this loop hands work over \
             without knowing whether any upstream can serve it -- seen, and recorded as absent"
        );
    }
    if live_revision.is_none() {
        // Said at start-up, once, rather than by a pass that measures nothing
        // against nothing: the tree's answer is then the account's only answer,
        // and a reader of the account has to know that the second face is not
        // being read rather than read as empty.
        warn!(
            "change ledger: nothing publishes the running revision, so this loop cannot say \
             whether the changes it has landed are in effect -- the tree's answer stands alone"
        );
    }
    if events.is_none() {
        // The events are where a handover's product lands, and this is the one
        // reader that gets back to them from the account's own rows. Said at
        // start-up for the reason the others are: without it the readback cells
        // are zero on every pass, which is the same number a pass that read
        // nothing writes.
        warn!(
            "change ledger: no event store is published, so this loop cannot read back what \
             the changes it handed over produced -- the handover counts are not read at all"
        );
    }

    drop(cog_core::loop_health::spawn(
        CHANGE_LEDGER_LOOP,
        cog_core::loop_health::Cadence::Periodic(CHANGE_LEDGER_PASS_INTERVAL),
        shutdown.clone(),
        // Rebuilt per attempt, so everything the body consumes is cloned here.
        move |beat| {
            let store = store.clone();
            let role = role.clone();
            let orchestrator = orchestrator.clone();
            let pool = pool.clone();
            let metrics = metrics.clone();
            let shutdown = shutdown.clone();
            let tree = tree.clone();
            let principles = principles.clone();
            let live_revision = live_revision.clone();
            let events = events.clone();
            let alert_source = alert_source.clone();
            let rounds = rounds.clone();
            let cells = cells.clone();
            async move {
                // The role is renewed on the lease contract's own cadence rather
                // than once per pass: a pass can be long, and a term that ran out
                // mid-pass would hand the seat to a second process working the
                // same table. The loop still asks once per pass, because a role
                // lost has to stop the work in the pass it was lost.
                let hold =
                    cog_core::RoleHold::start(role, CHANGE_LEDGER_ROLE, beat.clone(), &shutdown);

                // Checks a look could not settle, by identity, with the reason
                // it could not and when it was last tried.
                let mut unsettled: HashMap<ChangeIdentity, UnsettledCheck> = HashMap::new();

                // The pool posture the last pass that read the pool put dispatch
                // in. Kept across ticks and nowhere else: the only pass that
                // needs it is one whose source answered nothing, and the
                // posture a rollout interrupted is always the one from just
                // before it. A restart loses this, and losing it lands back on
                // the cold-start answer -- a state fact worth knowing, and one
                // the row keeps: a carried pause records `absent` as its
                // reading, so "blind since when" is readable from the series.
                let mut pool_posture: Option<PoolVerdict> = None;

                // The landed rows the running revision does not carry, by
                // identity, with the revision each of them was measured at. Held
                // across ticks because what a reader acts on is a row *entering*
                // or *leaving* this set: a set rebuilt from scratch every pass
                // can only say how many are in it, not which way any row moved,
                // and the arrival is the event -- the duration is not news.
                // Nothing here is written to the account; see
                // [`live_revision_pass`] for why the state stays where the tree
                // put it.
                let mut out_of_effect: HashMap<ChangeIdentity, String> = HashMap::new();

                // Seeded at start-up, not per pass: every cell this family can
                // write exists from the first scrape, so a series that has
                // counted nothing yet is a series at zero rather than a hole in
                // the surface that reads the same as never having been wired.
                // Lives here rather than in the pass because a pass that writes
                // zero every tick would add an unchanged row to an append-only
                // table for every cell, every five minutes. An attempt that
                // restarts re-seeds the same zeros: `record_counter` is
                // additive by contract -- a boot-time seed of a closed set is
                // what that clause exists for -- so adding zero neither loses
                // a count nor resets one somebody else is keeping.
                seed_measure_unsettled(metrics.as_ref()).await;

                let mut ticker = tokio::time::interval(CHANGE_LEDGER_PASS_INTERVAL);
                // The first tick is immediately ready; eating it puts the first
                // read one period after the start rather than contending with
                // startup for the same table.
                ticker.tick().await;
                // The revision the previous pass read, so this pass can name the
                // paths that moved since and ask the landed rows they reach
                // again. It is the last pass that finished, not the last that
                // started: a pass that could not take the hold never read a
                // revision, and widening the diff to the last one that did is
                // what keeps that gap from becoming a window of unseen changes.
                let mut previous_rev: Option<String> = None;
                // Whether this process has already put the dispatched projects
                // written before the anchor existed back into shape. Once, not
                // per pass: see `settle_dispatch_parents`.
                let mut parents_settled = false;
                // The commits this process has already answered for -- warned
                // about, declared, or refused with a reason. Kept so the line is
                // one per commit: hand-committed work is the ordinary case
                // today, so the line is not what says the practice is wrong --
                // it says what the account did with the commit, and repeating it
                // every pass is the way that sentence stops being read.
                let mut announced_unclaimed: HashSet<String> = HashSet::new();
                loop {
                    beat.beat();
                    tokio::select! {
                        // select-sleep: pace — 一拍一次：那一支取消的是等待本身（读或 tick，重来即可），不是一段做了一半的活
                        _ = ticker.tick() => {}
                        _ = shutdown.wait() => break,
                    }
                    // One process at a time works this table. The answer is
                    // recorded on the beat (held / held elsewhere / unprovable);
                    // this only obeys it, and obeys it strictly: unprovable also
                    // means do not act, because not knowing that nobody holds the
                    // role is not the same as knowing it.
                    if !hold.may_act().await {
                        continue;
                    }
                    // The revision the pass folds and measures against, resolved
                    // once here so a row's entry revision is the pass's and not a
                    // second resolution's. A tree that cannot be opened leaves it
                    // `None`: the fold still happens -- declarations must enter
                    // the account whether or not the tree can be read -- and a row
                    // that enters then records no revision rather than a guessed
                    // one.
                    let first_seen_rev = tree.rev().await.ok();
                    // The paths that moved since the last pass read this tree,
                    // resolved before the passes that use them. A diff that
                    // cannot be read is not a pass without changes: it is one
                    // reason to fall back on the window, said once, with the
                    // sweep still covering every landed row it would have
                    // reached.
                    let changed = match (&previous_rev, &first_seen_rev) {
                        (Some(prev), Some(now)) if prev != now => {
                            match tree.changed_paths(prev, now).await {
                                Ok(paths) => paths,
                                Err(why) => {
                                    debug!(
                                        why = %why,
                                        "change ledger: the paths between this revision and the \
                                         last one cannot be read, so landed rows are re-asked on \
                                         the window alone this pass"
                                    );
                                    Vec::new()
                                }
                            }
                        }
                        _ => Vec::new(),
                    };
                    read_pass(&*store, first_seen_rev.as_deref()).await;
                    // The intakes this pass could not read, named for the row the
                    // hand-over writes at the end of the pass. Collected here and
                    // not read off the logs: a warning rolls away with the
                    // process, and the account it left empty keeps looking like a
                    // pass that found nothing to hold.
                    let mut sources_unread: Vec<&'static str> = Vec::new();
                    // The intake, from the platform's own principle ledger,
                    // after the fold and before the measurement: a row read this
                    // pass is judged by this pass. Skipped where no ledger was
                    // published, which the start-up line says.
                    if let Some(ref principles) = principles {
                        // Both faces of that account in one read, because they are
                        // two things known about one subject: the rules nothing
                        // enforces and the rules a gate has had to refuse work
                        // for. In beside the rest, for the reason the registries
                        // give -- a row read this pass is judged by this pass --
                        // and read whatever the tree did, because what a refusal
                        // has news of is an act somebody took and not a line in
                        // this revision.
                        if let Some(unread) =
                            principle_pass(&**principles, &tree, first_seen_rev.as_deref(), &*store)
                                .await
                        {
                            sources_unread.push(unread);
                        }
                    }
                    // The classifier's retirements go in after the readings and
                    // before the measurement, for the reason [`retire_pass`]
                    // gives: a fixture retired this pass is not measured and
                    // re-said as unsettled by the same pass.
                    retire_pass(&*store).await;
                    // What the line says it has landed, read from the same
                    // repository the measurement reads, and written **before**
                    // the measurement runs. A change whose diff and whose check
                    // arrive in one revision leaves the owed set the moment it
                    // is measured, and the write below walks that set: stamped
                    // after the measurement it would record only the changes
                    // whose check still failed, so the column would hold the
                    // ones that did not land and stay empty for the ones that
                    // did -- the exact inversion the trailer exists to prevent.
                    // The same log answers one more question: which of the
                    // commits that touched product code named a change at all.
                    // A commit that named nothing leaves no delivery to miss and
                    // no row to settle, so nothing else in the platform reports
                    // it -- this window is the only place it is countable.
                    let mut commits_read = None;
                    let deliveries = match tree.landing_log(LANDING_LOG_COMMITS).await {
                        Ok(log) => {
                            let named = trailered_revisions(&log);
                            match tree
                                .landing_log_touching(LANDING_LOG_COMMITS, PRODUCT_CODE_PATH)
                                .await
                            {
                                Ok(window) => {
                                    commits_read = claimed_in_window(&*store, &window)
                                        .await
                                        .map(|claimed| product_commits(&window, &named, &claimed));
                                    // The reading says how many commits reached the
                                    // tree without naming a change; this walks the
                                    // fresh ones into the account, because a count
                                    // that goes up is not a moment and this is.
                                    //
                                    prune_announced(&mut announced_unclaimed, &window);
                                    if let Some(at) = first_seen_rev.as_deref() {
                                        declare_unclaimed_commits(
                                            &*store,
                                            &tree,
                                            at,
                                            &window,
                                            &named,
                                            &mut announced_unclaimed,
                                        )
                                        .await;
                                    }
                                }
                                Err(why) => warn!(
                                    why = %why,
                                    "change ledger: the commits that touched product code could \
                                     not be read this pass, so whether any of them named a \
                                     change went unmeasured"
                                ),
                            }
                            Some(landing_trailers(&log))
                        }
                        Err(why) => {
                            warn!(
                                why = %why,
                                "change ledger: the commit log could not be read, so this \
                                 pass cannot say which owed changes were delivered"
                            );
                            None
                        }
                    };
                    if let Some(ref deliveries) = deliveries {
                        // A batch's id is its first row's, so the rows behind
                        // it are reachable only through the graph. Read here
                        // rather than inside the stamp because the hand-over
                        // below asks the same question, and because a pass
                        // whose commit log could not be read must not pay for
                        // a graph it has nothing to ask of.
                        //
                        // One more read of the task table per pass than before
                        // batching existed. The alternative was to stamp the
                        // batches' rows after the measurement, which is exactly
                        // the ordering the comment above says records the rows
                        // that did not land and misses the ones that did.
                        // `None` from here is a graph that could not be read,
                        // which the stamp must not hear as "no batch carried
                        // anything": that reading keeps every batched row owed
                        // and hands it over again. A deployment with no goal path
                        // is the empty map -- there, no batch exists.
                        let carried_by_batch = carried_batches(orchestrator.as_ref()).await;
                        stamp_deliveries(&*store, deliveries, carried_by_batch.as_ref()).await;
                    }
                    measure_pass(&*store, &tree, &mut unsettled, &changed, metrics.as_ref()).await;
                    // The second face of "is it done", read after the
                    // measurement so that a row this pass just found landed is
                    // checked in the same pass it landed in -- the gap between
                    // landing and running opens with the landing, and a check
                    // one period behind would report the first period of every
                    // rollout as nothing being out of effect.
                    //
                    // It moves no row, so its position relative to the hand-over
                    // below carries no ordering: what it reads is the landed
                    // set, and the hand-over reads the pending one.
                    if let Some(ref live) = live_revision {
                        let reading = live_revision_pass_with_cells(
                            &*store,
                            &tree,
                            &**live,
                            &mut out_of_effect,
                            cells.clone().as_ref(),
                        )
                        .await;
                        publish_in_effect_reading(metrics.as_ref(), reading).await;
                    }
                    // Handing over comes last, and that order is the point: the
                    // set dispatched is then the set as of this pass, so a change
                    // this pass just found in the tree is never handed to anyone,
                    // and a change this pass just found missing is handed over on
                    // the same pass that found it, rather than one period later.
                    if let Some(ref orchestrator) = orchestrator {
                        if !parents_settled {
                            // A beat that could not read the graph settles
                            // nothing, and `None` must not read as "nothing
                            // left to settle": the flag stays down so the next
                            // beat asks again. A settle that left rows to fill
                            // asks again too; one that reached everything is
                            // done for the life of the process.
                            if let Some(settled) = settle_dispatch_parents(orchestrator).await {
                                if settled.moved_anything() {
                                    info!("change ledger: {}", settled.line());
                                }
                                // not-a-bound: 判定式，不是时间界
                                parents_settled = settled.remaining == 0;
                            }
                        }
                        let pool = pool.as_deref();
                        // Work with nobody's name on it shows up in the rows
                        // of this account filed under no face, and in the
                        // alerts nobody owns -- the persisted rows of the
                        // alert state machine are also this platform's record
                        // of what went wrong, so one read covers both of the
                        // sources there are. The first is the census above;
                        // this is the second, and one comparison decides both.
                        // A read that failed is `None`, not an empty list: a
                        // surface nobody could look at is not a surface with
                        // nothing ringing on it.
                        let firing = match alert_source.as_ref() {
                            Some(source) => {
                                match source.list_active_alerts(ALERT_CENSUS_LIMIT).await {
                                    // A read that filled its bound is not a
                                    // census: the pile may be larger than what
                                    // came back, and a count that stops at the
                                    // bound would compare the wrong number.
                                    Some(alerts) if alerts.len() as i64 >= ALERT_CENSUS_LIMIT => {
                                        warn!(
                                            bound = ALERT_CENSUS_LIMIT,
                                            "change ledger: the firing alerts filled the read's \
                                             bound, so this pass counts none of them"
                                        );
                                        None
                                    }
                                    other => other,
                                }
                            }
                            None => None,
                        };
                        if let Some(read) = dispatch_pass(
                            &*store,
                            orchestrator,
                            &unsettled,
                            pool,
                            pool_posture,
                            metrics.as_ref(),
                            events.as_deref(),
                            &sources_unread,
                            deliveries.as_ref(),
                            commits_read,
                            firing.as_deref(),
                            rounds.as_deref(),
                        )
                        .await
                        {
                            pool_posture = Some(read);
                        }
                    }
                    // Set last, and only here: a pass that returns early never
                    // reached the reads this revision describes, so advancing to
                    // it would hide the paths between the two from the next diff.
                    previous_rev = first_seen_rev;
                }
            }
        },
    ));
}

/// One round: read the ledger's outstanding set, record what was read, and say
/// so plainly when nothing could be.
///
/// A failed read is neither raised nor retried here: in a periodic loop the next
/// round is the retry, and repeated failure is never silent -- every round
/// leaves a warning.
async fn read_pass(store: &dyn ChangeLedgerStore, first_seen_rev: Option<&str>) {
    fold_pass(store, first_seen_rev).await;

    match store.outstanding(OUTSTANDING_PEEK).await {
        Ok(rows) if rows.is_empty() => {
            debug!("change ledger read: nothing outstanding");
        }
        Ok(rows) => {
            info!(summary = %outstanding_summary(&rows), "change ledger read");
        }
        Err(e) => {
            warn!(error = %e, "change ledger read failed; this cycle read nothing");
        }
    }
}

/// Fold what has been queued into the account, then say how much is still
/// queued.
///
/// Folding first is what makes a change appear in the same pass's outstanding
/// reading; the backlog is read either way, because a backlog that stays non-zero
/// across passes is the one reading that says the account has not caught up with
/// what it was told. Neither the fold's failure nor the count's is raised or
/// retried -- the next pass is the retry, and every pass leaves a line.
async fn fold_pass(store: &dyn ChangeLedgerStore, first_seen_rev: Option<&str>) {
    match store
        .fold_declarations(DECLARATIONS_PER_PASS, first_seen_rev)
        .await
    {
        Ok(0) => {}
        Ok(folded) => info!(
            folded,
            "change ledger: declarations folded into the account"
        ),
        Err(e) => warn!(
            error = %e,
            "change ledger: folding the intake failed; nothing entered the account this pass"
        ),
    }
    match store.pending_declarations().await {
        Ok(0) => {}
        Ok(pending) => info!(
            pending,
            "change ledger: declarations queued and not yet folded"
        ),
        Err(e) => warn!(error = %e, "change ledger: could not read the intake backlog"),
    }
}

/// Fold the retirements queued by the classifier, then say how many are still
/// queued.
///
/// A retirement is not a reading and does not ride the declaration intake: it
/// asserts that a row's identity is one the account should not hold, which is a
/// state, and the declaration intake's contract is that it never carries one. So
/// the classifier queues into a second intake and this pass -- the account's one
/// writer -- folds it, the same single-writer shape the declarations use. Folding
/// here, before the measurement, means a fixture the classifier retired this pass
/// is not handed back to the tree to be re-measured and re-said as unsettled in
/// the same pass.
///
/// Neither the fold's failure nor the count's is raised or retried: the next pass
/// is the retry, and every pass that had something to say leaves a line. A
/// non-zero backlog across passes is the reading that says the fold is behind
/// what it was told.
async fn retire_pass(store: &dyn ChangeLedgerStore) {
    match store.fold_retirements(RETIREMENTS_PER_PASS).await {
        Ok(0) => {}
        Ok(folded) => info!(folded, "change ledger: retirements folded into the account"),
        Err(e) => warn!(
            error = %e,
            "change ledger: folding the retirement intake failed; no row was retired this pass"
        ),
    }
    match store.pending_retirements().await {
        Ok(0) => {}
        Ok(pending) => info!(
            pending,
            "change ledger: retirements queued and not yet folded"
        ),
        Err(e) => warn!(error = %e, "change ledger: could not read the retirement backlog"),
    }
}

/// The rows of a registry this intake read and could not turn into a check, by
/// cause.
///
/// Counted rather than dropped, and by cause rather than in one total, because an
/// empty account has two very different explanations: a registry with nothing in
/// it, and a registry whose every row is one this intake cannot aim. Both
/// contribute zero readings, and only one of them is news. The causes are
/// separate for the second reason: the fix for a disposition nobody has taught
/// this intake is not the fix for a file it deliberately refuses to resolve.
#[derive(Debug, Default)]
struct Unaimed {
    /// How many rows each cause accounted for. A `BTreeMap` rather than a
    /// `HashMap` so two passes over one registry print their counts in the same
    /// order and can be compared by eye.
    counts: BTreeMap<&'static str, usize>,
}

impl Unaimed {
    fn note(&mut self, cause: &'static str) {
        *self.counts.entry(cause).or_default() += 1;
    }

    fn is_empty(&self) -> bool {
        self.counts.is_empty()
    }

    /// The counts as one field, causes in a fixed order: `{cause}={n}` pairs
    /// separated by spaces; the empty string when there is nothing to say.
    fn summary(&self) -> String {
        self.counts
            .iter()
            .map(|(cause, n)| format!("{cause}={n}"))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Read the principles the platform's own ledger still calls unpaid into the
/// account.
///
/// The third intake, and the first whose source is an account rather than a file
/// in the tree: what it carries is another account's finding that nothing
/// enforces this rule, which is a reading rather than a second answer -- the row
/// enters through the same call a declaration does, and only a measurement of the
/// tree moves it.
///
/// Run before the measurement: a row read for the first time in a pass is
/// judged in that same pass.
///
/// Nothing here is raised: a pass is a maintenance tick and the next tick is the
/// retry. A ledger that could not be read is not recorded as an empty one -- the
/// account keeps the rows it already holds and the warning says this pass
/// contributed none, so "no principle is owed a gate" and "the ledger could not
/// be read" stay apart.
/// Whether a retirement that says "another account answered this" still holds.
///
/// The gate is that account's word that something enforces the rule. An empty
/// value and the account's own spelling for "nothing" are both "no gate": the
/// column is text, and a writer that meant nothing may have written either.
fn answered_elsewhere_holds(gate: Option<&str>) -> bool {
    gate.is_some_and(|gate| {
        let gate = gate.trim();
        !gate.is_empty() && gate != "-"
    })
}

/// Bring back the rows whose answering account has stopped carrying the gate.
///
/// A retirement is written from a fact, and this fact is not this account's: it
/// is the other account's gate column. Every read that could notice a change in
/// it excludes retired rows by design, so without this pass the retirement would
/// outlive the fact that made it true -- the row would keep saying nobody has to
/// write a check while the account that once carried one no longer does.
///
/// A read that failed is not a fact about the row, and neither is a rule the
/// other account does not hold at all: that account has stopped carrying the
/// rule, which is a different statement from having stopped carrying its gate.
/// Both leave the row retired, and only a positive "the rule is here and has no
/// gate" moves it.
async fn restore_answered_elsewhere(
    principles: &dyn PrincipleLedgerStore,
    store: &dyn ChangeLedgerStore,
) -> usize {
    let rows = match store
        .retired_answered_elsewhere(RESTORED_ANSWERED_PER_PASS)
        .await
    {
        Ok(rows) => rows,
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the retirements this pass could revoke could not be read, so \
                 none was re-asked"
            );
            return 0;
        }
    };
    let mut restored = 0usize;
    for row in rows {
        // The identity is the declaration this account wrote for a principle. A
        // row retired for this reason under any other literal was not written by
        // this path, and there is no gate to ask about.
        let Some(slug) = row
            .identity
            .literal
            .strip_prefix(PRINCIPLE_DECLARATION_PREFIX)
        else {
            continue;
        };
        let still_answered = match principles.get(slug).await {
            Ok(Some(principle)) => answered_elsewhere_holds(principle.host_gate.as_deref()),
            Ok(None) => true,
            Err(e) => {
                warn!(
                    principle = slug,
                    error = %e,
                    "change ledger: the principle ledger could not be read, so this retirement \
                     was left as it is"
                );
                continue;
            }
        };
        if still_answered {
            continue;
        }
        let measurement = ChangeMeasurement::new(row.identity.clone(), ChangeState::Pending);
        match store.apply_measurement(&measurement).await {
            Ok(()) => restored += 1,
            Err(e) => warn!(
                change = %row.identity,
                error = %e,
                "change ledger: a row whose answer had gone could not be reopened"
            ),
        }
    }
    if restored > 0 {
        info!(
            restored,
            "change ledger: reopened rows whose answering account no longer carries the gate"
        );
    }
    restored
}

async fn principle_pass(
    principles: &dyn PrincipleLedgerStore,
    tree: &CheckTree,
    first_seen_rev: Option<&str>,
    store: &dyn ChangeLedgerStore,
) -> Option<&'static str> {
    let (readings, unaimed) = match principle_readings(principles, tree, first_seen_rev).await {
        Ok(read) => read,
        Err(why) => {
            warn!(
                why = %why,
                "change ledger: the platform's principle ledger could not be read, so this pass \
                 contributed no readings from it"
            );
            return Some(INTAKE_PRINCIPLES);
        }
    };
    // Said before the write and whether or not the write lands: the rows this
    // intake cannot aim are a property of that account, and a pass that read them
    // has to report them even on a tick whose write was refused.
    if !unaimed.is_empty() {
        warn!(
            unaimed = %unaimed.summary(),
            "change ledger: the principle ledger holds rows this intake cannot aim"
        );
    }
    match store.record_readings(&readings, first_seen_rev).await {
        Ok(_) => info!(
            readings = readings.len(),
            "change ledger: read the principle account for the rules it says are not enforced"
        ),
        // The account keeps what it has: this pass added nothing, and the next is
        // the retry. Said with the count it was carrying so a reader can tell a
        // rejection from a ledger that named nothing.
        Err(e) => warn!(
            error = %e,
            readings = readings.len(),
            "change ledger: the principles the platform's own ledger calls unpaid could not be \
             written into the account"
        ),
    }
    // The other direction of the same door, and it runs whether or not the
    // readings landed: a retirement whose ground has gone is not made any less
    // false by a write that failed, and the next pass would only ask again.
    restore_answered_elsewhere(principles, store).await;
    // Said only for a read that failed: the ledger answered, and what failed was
    // the write into this account.
    None
}

/// What the platform's own principle account says about each of its rules, as
/// readings.
///
/// Two faces of one account, and the reason they are one intake rather than two
/// is the subject: the account is about principles, and a gate is the organ that
/// enforces one. So "nothing enforces this rule" and "a gate has had to refuse
/// work for this rule" are two things known about one principle, not two
/// principles -- and a rule that is both must enter the change account once, with
/// both readings on it. Read as two intakes they would write the same identity
/// twice, and the second write would overwrite the first one's goal on every
/// tick, making the row's words depend on which pass ran last.
///
/// The two faces are independent, which is why both are read. A rule can be
/// enforced and refused at once: that is a gate working, and the reading it
/// leaves is that the rule keeps being broken at the moment of the act -- work
/// whose end is a check the tree can be judged by, exactly as for a rule nothing
/// enforces. A rule with no gate at all is refused by nothing, so the unpaid set
/// alone would miss every one of them.
///
/// Each batch is sized from the source account's own census rather than from a
/// number chosen here: a constant would be a second answer to a question the
/// account already answers, and one that goes stale as principles are added. The
/// refused face is bounded by the account's whole size and not by its unpaid
/// part, because a refused row can be one the account counts as enforced.
async fn principle_readings(
    principles: &dyn PrincipleLedgerStore,
    tree: &CheckTree,
    rev: Option<&str>,
) -> Result<(Vec<ChangeReading>, Unaimed), String> {
    let census = principles
        .census()
        .await
        .map_err(|e| format!("the principle ledger's census could not be read: {e}"))?;
    // Unmeasured rows are part of the unpaid population, because a row no look
    // has settled is not a row with a gate: the count this is taken against is
    // the one the account's own coverage reading is taken against.
    let owed = census.unenforced.saturating_add(census.unmeasured);
    let unpaid = principles
        .outstanding(usize::try_from(owed).unwrap_or(usize::MAX))
        .await
        .map_err(|e| format!("the principle ledger's unpaid set could not be read: {e}"))?;
    let refused = principles
        .refused(usize::try_from(census.total()).unwrap_or(usize::MAX))
        .await
        .map_err(|e| format!("the principle ledger's refused set could not be read: {e}"))?;
    let scopes = declared_gate_scopes(tree, rev).await;
    Ok(principle_debt_readings(
        &principle_faces(unpaid, refused),
        scopes.as_ref(),
    ))
}

/// Where each rule's gate is declared, for the rules whose declaration is not
/// under [`PRINCIPLE_GATE_SCOPE`].
///
/// `Some` is a reading of this revision, and it is empty when every gate is where
/// the account has always looked for it. `None` is no reading: a tree that could
/// not be searched must not be read as a tree whose declarations all moved, so
/// nothing is relocated on a pass whose reading failed.
///
/// The root is the directory the declaring file sits in, and the directory is the
/// identity: a row whose gate is `deploy/scripts/tests/alert-rule-faces.test.sh` is asked of
/// `deploy/scripts/tests`. A rule declared under the sources keeps the identity
/// it has always had -- the reading that the same rule is now declared in two
/// places must not rewrite the identity of a row that has been closing there for
/// a year.
///
/// Two declarations outside the sources are answered with the lexicographically
/// first directory, so the same tree always yields the same identity; a rule
/// whose carrier moves between two such directories is a move that shows up as a
/// retirement and a fresh row, not as a row that silently changes hands.
///
/// Only source files are read as carriers. Every carrier this account has ever
/// closed a row on is a Rust or shell file, and the alternative -- any file that
/// opens a line with the marker -- would let a document that quotes the
/// declaration close the row of a rule nothing enforces. A carrier written in a
/// third language is therefore not relocated: its row stays outstanding under the
/// sources, which is the direction that keeps a false gate out of the account.
async fn declared_gate_scopes(
    tree: &CheckTree,
    rev: Option<&str>,
) -> Option<HashMap<String, String>> {
    let rev = rev?;
    let lines = match tree
        .matching_lines(rev, "", PRINCIPLE_DECLARATION_LINE)
        .await
    {
        Ok(lines) => lines,
        Err(why) => {
            warn!(
                rev = %rev,
                why = %why,
                "change ledger: the tree's principle declarations could not be read, so every \
                 rule is looked for under the root the account has always used"
            );
            return None;
        }
    };
    let mut found: HashMap<String, Vec<String>> = HashMap::new();
    for (path, line) in lines {
        if !(path.ends_with(".rs") || path.ends_with(".sh")) {
            continue;
        }
        let Some((_, after)) = line.split_once(PRINCIPLE_DECLARATION_PREFIX) else {
            continue;
        };
        let Some(slug) = after.split_whitespace().next() else {
            continue;
        };
        let Some((dir, _file)) = path.rsplit_once('/') else {
            // A declaration at the top of the tree has no directory to name, and
            // a scope of the empty string is the whole tree -- wider than the
            // question, so it is not an identity this derivation may hand out.
            continue;
        };
        found
            .entry(slug.to_string())
            .or_default()
            .push(dir.to_string());
    }
    let mut out = HashMap::new();
    for (slug, mut dirs) in found {
        dirs.sort();
        let in_sources = dirs
            .iter()
            .any(|dir| dir == PRINCIPLE_GATE_SCOPE || dir.starts_with("crates/"));
        if in_sources {
            continue;
        }
        if let Some(dir) = dirs.into_iter().next() {
            out.insert(slug, dir);
        }
    }
    Some(out)
}

/// The account's two faces as one list, one row per principle.
///
/// The unpaid set's order is kept (stalest first) and what only the refused face
/// holds is appended. A rule can be in both at once -- unenforced and refused is
/// an ordinary combination -- and both queries answer with the account's own row
/// from the same table, so the copy kept here carries the refusal count either
/// way and nothing is lost by dropping the second. What must not happen is two
/// copies: the account is written by identity, and two writers of one identity
/// leave the row's words depending on which one ran last, because the write keeps
/// the title it was handed.
///
/// Split out of the reading so this is what a test can stand on: whether one
/// subject becomes one row is not a property of how the read went.
fn principle_faces(unpaid: Vec<PrincipleRow>, refused: Vec<PrincipleRow>) -> Vec<PrincipleRow> {
    let mut seen = HashSet::new();
    let mut rows = Vec::with_capacity(unpaid.len() + refused.len());
    for row in unpaid.into_iter().chain(refused) {
        if seen.insert(row.slug.clone()) {
            rows.push(row);
        }
    }
    rows
}

/// The principles the account says are not enforced, or that a gate has had to
/// refuse work for, as readings.
///
/// A row enters on one condition, and it is the account's own: its tier is not
/// the one a person holds. Everything else in that account is a rule whose state
/// this platform cannot see, and that is the whole of what a change needs to
/// exist about it.
///
/// `judgement` stays out, and it is the class the account itself defines as the
/// rules that cannot be made into a gate: its own look writes no state for such a
/// row at all, so it stays in the unpaid set forever by construction, and reading
/// it as work would mint a task no gate could ever close -- the same permanent
/// debt that account's own verdict refuses to state. It is counted rather than
/// dropped, because "how many of these rules no machine may ever check" is a
/// reading somebody has to be able to take.
///
/// A tier nobody has declared is work and not a gap in the reading: the tier says
/// which lane the missing check belongs in, and its absence is what the goal
/// reports. Leaving it out charged nobody for the rule -- which is the account's
/// largest bucket, and the one where a rule that only ever existed as a memory
/// would go unnoticed.
///
/// The check is the tree carrying a header that declares the gate, which is the
/// declaration the principle ledger's own look reads as the platform-side gate
/// column. Both accounts therefore close this row on one fact, and neither can
/// close it while the other still calls it owed.
fn principle_debt_readings(
    rows: &[PrincipleRow],
    scopes: Option<&HashMap<String, String>>,
) -> (Vec<ChangeReading>, Unaimed) {
    let mut readings = Vec::new();
    let mut unaimed = Unaimed::default();
    for row in rows {
        let lane = match row.check_kind {
            Some(kind) => match check_lane(kind) {
                Some(lane) => Some(lane),
                None => {
                    unaimed.note("a-person-holds-this-by-its-own-declaration");
                    continue;
                }
            },
            None => None,
        };
        // The root the gate is declared under, not a constant: a rule whose only
        // gate is a test outside the sources is gated by this tree all the same,
        // and asking it of the sources would keep it owed forever while the tree
        // carries the very declaration that closes it.
        let scope = scopes
            .and_then(|scopes| scopes.get(&row.slug))
            .map(String::as_str)
            .unwrap_or(PRINCIPLE_GATE_SCOPE);
        readings.push(ChangeReading {
            identity: ChangeIdentity::new(GREP_KIND, scope, principle_literal(&row.slug)),
            title: Some(principle_goal(row, lane)),
            // The violation rides on the row and not only inside the goal: a
            // reader of the account has to be able to see that this rule was
            // refused in practice, which is the difference between "nobody has
            // written the check yet" and "the rule keeps being broken at the
            // moment of the act". A rule the account has never seen refused
            // carries none -- an assertion is not a place to say nothing happened.
            assertion: refusal_sentence(row),
            source: ChangeSource {
                doc: PRINCIPLE_LEDGER_SOURCE.to_string(),
                verdict: None,
                // The band rides on the principle's own row: the memory that
                // states the rule is the document that can say how urgent
                // landing it is, and `unstated` is its word for one that says
                // nothing -- not a band this path could have stood in for.
                priority: row.priority,
                // The face, by contrast, this path does know: a principle's
                // reading is filed under principles and nowhere else.
                block: ChangeBlock::named("principles").expect("a face name"),
            },
        });
    }
    (readings, unaimed)
}

/// The lane a tier's check answers from, or `None` for the tier a person holds.
///
/// One place rather than two, so what this intake reads into the account and what
/// it leaves out cannot disagree about a tier. The match is exhaustive over the
/// closed set, so a tier added later is a compile error here until someone
/// decides which of the two it is -- a tier silently falling out of the intake
/// would be a debt nothing ever asks for.
fn check_lane(kind: PrincipleCheckKind) -> Option<&'static str> {
    match kind {
        PrincipleCheckKind::Shape => {
            Some("the shape of the act it rules out, decided before the act")
        }
        PrincipleCheckKind::Tree => {
            Some("this tree at one revision, the way the platform's own tests answer")
        }
        PrincipleCheckKind::Live => Some("the running deployment's own readings"),
        PrincipleCheckKind::Judgement => None,
    }
}

/// The line a principle's gate is declared on, as the judge looks for it.
///
/// The declaration prefix and the slug, and nothing else: what the judge is asked
/// is whether the tree carries the declaration, and the rest of the header line
/// is the declaring test's own business.
fn principle_literal(slug: &str) -> String {
    format!("{PRINCIPLE_DECLARATION_PREFIX}{slug}")
}

/// How many characters a goal's first line may occupy.
///
/// The first line is the landing header's text, and every scope the landing
/// writes leaves room for this much inside its subject cap. A title written
/// within the budget reaches `git log --oneline` whole; a longer one is
/// shortened there, and a shortened title is a view a reader has to scroll
/// past.
// cap: fixed — 与 CHANGE_LEDGER_PASS_INTERVAL 的维护节拍、属主租约同一条约定：一轮要装得下它
// keep: 删掉这个界：放进预算的那句标题在 git log --oneline 里要整句读得到；更长的在那里被截，截出来的标题是读者得滚过去才看得全的东西
const GOAL_TITLE_CHARS: usize = 50;

/// What a row of the principle ledger asks for, in the words the goal path is
/// handed.
///
/// The goal is a title and then the details, because that is the shape the
/// landing header reads: its first line becomes the commit subject and the
/// rest becomes the body. The title is the rule's name in words, short enough
/// to survive the header intact -- a title derived at the landing layer used
/// to spend most of the header on the template and the shared category prefix,
/// which left sibling rules reading alike.
///
/// The details carry the slug, the lane its declared tier puts the missing
/// check in, the rule's own sentence, and the violation if a gate has had to
/// refuse work for it. The sentence is carried because a goal that names only
/// where to look is a goal a generator cannot act on, and the rule's own words
/// are what the gate has to answer to -- the same reason the registry intake
/// carries the destination and not only the module.
///
/// The lane is optional and its absence is said rather than filled in. A principle
/// whose memory declares no tier has no lane to name, and inventing one here would
/// hand a generator this path's guess about the rule; what the goal can still say
/// is the part that does not depend on the tier: what lands the row is a check the
/// tree can be judged by. The criterion is the same either way, and it is the
/// criterion that has to be worded exactly -- a goal ending in "decide how to
/// check this" would be work whose end nothing could read.
fn principle_goal(row: &PrincipleRow, lane: Option<&str>) -> String {
    let owed = match lane {
        Some(lane) => format!("a check answering from {lane}, declared"),
        None => "a check the tree can be judged by, declared".to_string(),
    };
    let mut details = format!(
        "Give the principle `{}` the gate it is owed: {owed} in the header of the test that carries \
         it.{}",
        row.slug,
        rule_sentence(row)
    );
    if let Some(violation) = refusal_sentence(row) {
        // The rule's own sentence is quoted as the memory wrote it, and a memory
        // is free to write a fragment; the violation is a sentence of its own and
        // must not run into one. Terminated here rather than in the rule's own
        // words, because a goal that added a stop to a quotation would be quoting
        // something the memory does not say.
        if !details.ends_with('.') {
            details.push('.');
        }
        details.push(' ');
        details.push_str(&violation);
    }
    format!("{}\n\n{details}", goal_title(row))
}

/// The short first line of a principle handover: the rule's name in words.
///
/// The slug is the rule's name, and its words are the closest thing to a title
/// the account holds; the category prefix is dropped because it says where the
/// rule is kept, not what it governs, and every peer row carries it. The full
/// slug is in the details, where an exact name belongs.
fn goal_title(row: &PrincipleRow) -> String {
    const ACTION: &str = "Gate: ";
    let budget = GOAL_TITLE_CHARS.saturating_sub(ACTION.chars().count());
    format!(
        "{ACTION}{}",
        clip_at_word_boundary(&slug_phrase(&row.slug), budget)
    )
}

/// A slug as the words of the rule it names.
fn slug_phrase(slug: &str) -> String {
    let name = match slug.split_once('_') {
        Some(("feedback" | "project" | "reference" | "fact", rest)) => rest,
        _ => slug,
    };
    // The memory names a possessive by the character that follows its
    // underscore, and restoring the apostrophe is what keeps a title from
    // reading like a column name. Only shares and negatives are repaired;
    // `_d` and `_re` would turn ordinary word endings into contractions.
    name.replace("_s_", "'s ")
        .replace("_t_", "'t ")
        .replace("_s", "'s")
        .replace("_t", "'t")
        .replace('_', " ")
}

/// A title cut to `limit` characters at the last word boundary inside it,
/// followed by an ellipsis.
///
/// The landing layer applies the same rule to a goal that ignored this one, but
/// a producer that cuts its own title keeps the words it meant to show: the
/// landing header has less room than the goal's first line.
fn clip_at_word_boundary(title: &str, limit: usize) -> String {
    let title = title.trim();
    if title.chars().count() <= limit {
        return title.to_string();
    }
    let budget = limit.saturating_sub(1);
    let mut end = 0;
    for (taken, (offset, ch)) in title.char_indices().enumerate() {
        if taken == budget {
            break;
        }
        end = offset + ch.len_utf8();
    }
    let head = &title[..end];
    let cut = if title[end..].chars().next().is_none_or(is_title_boundary) {
        head.trim_end()
    } else {
        head.rfind(is_title_boundary)
            .map_or(head, |at| &head[..at])
            .trim_end()
    };
    format!("{cut}…")
}

/// Whitespace, and the marks Chinese uses between clauses: a title in Chinese
/// has no spaces to cut at, so a sentence mark is the only boundary a reader
/// would recognise.
fn is_title_boundary(c: char) -> bool {
    c.is_whitespace() || matches!(c, '，' | '。' | '、' | '；' | '：' | '！' | '？')
}

/// The violation as a sentence in its own right, or nothing when the account has
/// never seen the rule refused.
///
/// One function for the two places it is used -- appended to the goal a handover
/// carries and read on the row's own assertion -- because they say the same thing
/// about the same subject, and the subject is the principle: the gates are named
/// as the organ that refused, not as the thing the sentence is about.
///
/// Empty rather than a sentence saying nothing was refused: the account holds a
/// count and not a claim about its absence, and "has not been refused yet" is not
/// something a zero in that column establishes.
fn refusal_sentence(row: &PrincipleRow) -> Option<String> {
    (row.refusals > 0).then(|| {
        format!(
            "This principle has been refused work {}.",
            refusal_evidence(row)
        )
    })
}

/// The rule's own sentence, as a clause to append to a goal, or nothing.
///
/// Carried because a goal that names only where to look is one a generator cannot
/// act on, and the rule's own words are what its gate has to answer to. Absent
/// rather than replaced when the reading carried no sentence: a clause introducing
/// a rule and then naming none reads as a rule that says nothing, which is a worse
/// goal than one that stops where it knows.
fn rule_sentence(row: &PrincipleRow) -> String {
    row.lead
        .as_deref()
        .map(str::trim)
        .filter(|lead| !lead.is_empty())
        .map(|lead| format!(" The rule itself: {lead}"))
        .unwrap_or_default()
}

/// The refusal a row was read for, as the counted part of a sentence.
///
/// Phrased to fit the two places it is used: the goal a handover carries, where it
/// says why the row exists at all, and the row's own assertion, where it is what a
/// reader of the account has to be able to find. A count with no instant drops the
/// instant rather than substituting one -- events counted before the column was
/// kept are not events from long ago.
///
/// The gate column has a sentinel and it is not a gate: `-` is what that column
/// holds when the host's registry was read and the rule was not in it, which is a
/// reading of the registry and not a gate, so it is dropped rather than printed as
/// the name of one. Empty is dropped with it -- the column's own contract is that
/// it always carries something, so a blank here is a value nobody meant to write
/// and naming it as a gate would turn it into one.
fn refusal_evidence(row: &PrincipleRow) -> String {
    let last = match row.last_refused_at {
        Some(at) => format!(", most recently at {}", at.to_rfc3339()),
        None => String::new(),
    };
    let gate = match row.host_gate.as_deref().map(str::trim) {
        Some(HOST_REGISTRY_READ_NO_GATE) | None | Some("") => String::new(),
        Some(gate) => format!(", by the host gate declared as `{gate}`"),
    };
    format!("{}{last}{gate}", times(row.refusals))
}

/// How many times, in words: a bare numeral in a sentence about a count of one
/// reads as a placeholder, and this count is small by construction.
fn times(n: i64) -> String {
    match n {
        1 => "once".to_string(),
        n => format!("{n} times"),
    }
}

/// Measure the outstanding set against the tree, and record what each row came
/// back as.
///
/// The snapshot is resolved once, before any check runs, so every row in the pass
/// answers for one revision: a ref resolved per row would let a push land in the
/// middle and leave half the pass describing one tree and half another, which
/// reads as a burst of disagreements rather than as a tree that moved.
///
/// A row whose check could not be settled is left exactly as it is. Its state is
/// what a document said, and this pass has nothing to put in its place; what it
/// does have is the reason, which is said once per identity and then counted, so
/// the steady state is a number rather than a wall of repeats.
///
/// Leaving a row alone is not the same as giving up on it. When what could not
/// be settled is a property of the tree, the tree moves: a path that is not
/// there this hour can be there the next, so an identity is unanswered for
/// [`UNMEASURABLE_RETRY`] and then asked again. That covers only the reasons a
/// re-run could change -- a failed look, a scope this revision lacks. A reason
/// that is a property of the row itself never resolves on a re-run, so it is not
/// left in this window at all: the evaluator retracts the row to `undecided`
/// (see [`UnsettledReason::is_about_the_row`]), which is what keeps a
/// bad check from being re-asked every hour forever.
///
/// Nothing here is raised: a pass is a maintenance tick, the next tick is the
/// retry, and every tick leaves a line either way.
/// The root a row's rule is declared under, when that is not the root the row
/// was minted under.
///
/// `None` is every other case, and each of them has its own reason: a row that is
/// not a principle declaration has no declaration to follow; a rule the reading
/// did not place outside the sources has not moved; and a row already asked of
/// the root its gate is declared under is the ordinary case, not a move.
fn relocated_scope<'a>(
    identity: &ChangeIdentity,
    declared: &'a HashMap<String, String>,
) -> Option<&'a str> {
    if identity.kind != GREP_KIND {
        return None;
    }
    let slug = identity
        .literal
        .strip_prefix(PRINCIPLE_DECLARATION_PREFIX)?;
    let scope = declared.get(slug)?;
    (scope != &identity.scope).then_some(scope.as_str())
}

async fn measure_pass(
    store: &dyn ChangeLedgerStore,
    tree: &CheckTree,
    unsettled: &mut HashMap<ChangeIdentity, UnsettledCheck>,
    changed: &[String],
    metrics: Option<&Arc<dyn MetricsBackend>>,
) {
    // The batch is read before the tree is opened, so that a revision which
    // cannot be resolved still reports how many rows it left unmeasured. Opening
    // the tree first and returning on failure would leave that pass with a
    // warning and no count, which is the one shape a reader cannot tell from a
    // pass with nothing to do.
    //
    // A row that cannot be settled keeps its `measured_at`, so it holds the head
    // of a staleness-ordered read on every pass. Asking for the known ones on top
    // of the batch is what stops them crowding out the rows a look can answer
    // for: without it, a large enough unanswerable set would mean nothing below
    // it is ever reached.
    let take = MEASUREMENTS_PER_PASS.saturating_add(unsettled.len());
    let rows = match store.outstanding(take).await {
        Ok(rows) => rows,
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the outstanding set could not be read, so nothing was measured this pass"
            );
            return;
        }
    };

    let now = Instant::now();
    let snapshot = match tree.snapshot().await {
        Ok(snapshot) => snapshot,
        Err(why) => {
            // One fault, one reason, every row that this pass would have judged:
            // a revision that cannot be resolved must not read as a pass with
            // nothing outstanding. Not remembered in `unsettled` either, because
            // this is not a fact about any one change -- it is the tree being
            // unreadable, and it is re-asked in full on every pass until it is
            // not.
            warn!(
                why = %why,
                reason = UnsettledReason::RevisionUnreadable.as_str(),
                rows = would_judge(&rows, unsettled, now),
                "change ledger: the tree could not be opened, so nothing was measured this pass"
            );
            return;
        }
    };

    // Read once for the whole pass: where each rule's gate is declared. `None`
    // is no reading, and then no row is relocated -- a tree that could not be
    // searched is not a tree whose declarations all moved.
    //
    // Both halves of the pass ask it, because a twin left behind by a
    // declaration that moved can be in either: the row under the old root is
    // outstanding until something looks at it, and a row that landed there
    // before the move stays landed until the sweep re-asks it. The landed half
    // takes the same reading of the same revision once its own batch is known
    // to be worth a pass.
    let declared = declared_gate_scopes(tree, Some(snapshot.rev())).await;

    let mut landed = 0usize;
    let mut absent = 0usize;
    let mut undecided = 0usize;
    let mut retired = 0usize;
    let mut by_reason: HashMap<UnsettledReason, usize> = HashMap::new();
    // The rows that became unmeasurable in *this* pass, which is what the
    // reading counts: `by_reason` is the size of the known set, re-counted
    // every time each remembered row is asked again.
    let mut entering_by_reason: HashMap<UnsettledReason, usize> = HashMap::new();
    let mut known_unsettled = 0usize;
    let mut considered = 0usize;
    for row in rows {
        if let Some(known) = unsettled.get(&row.identity) {
            if still_unanswered(known, now) {
                known_unsettled += 1;
                continue;
            }
            // Past its window: asked again rather than assumed unchanged.
        }
        // The declaration is the only thing that puts a rule's row under a
        // root. When the same rule is declared under another one, the row here
        // is not a check that failed: it is the same demand under an identity
        // this tree no longer answers, and leaving it outstanding charges the
        // account for a gate it can see. A look cannot settle that -- asking
        // the old root for the literal answers "absent" for as long as the
        // declaration stays where it moved. The successor is written by this
        // pass's own intake from the same reading, so the demand survives the
        // retirement, which is the only thing that makes it a retirement and
        // not a deletion.
        if let Some(scope) = declared
            .as_ref()
            .and_then(|declared| relocated_scope(&row.identity, declared))
        {
            let retirement =
                ChangeMeasurement::retired(row.identity.clone(), RetireReason::Superseded);
            match store.apply_measurement(&retirement).await {
                Ok(()) => {
                    retired += 1;
                    warn!(
                        change = %row.identity,
                        declared_under = %scope,
                        "change ledger: this rule's gate is declared under another root, so the \
                         row under the root that no longer carries it is retired as superseded"
                    );
                }
                Err(e) => warn!(
                    change = %row.identity,
                    declared_under = %scope,
                    error = %e,
                    "change ledger: the row's declaration moved and the row could not be retired, \
                     so it stays outstanding under a root that no longer carries it"
                ),
            }
            continue;
        }
        if considered == MEASUREMENTS_PER_PASS {
            break;
        }
        considered += 1;
        let outcome = tree.judge(&snapshot, &row.identity).await;
        let Some(state) = outcome.state() else {
            let reason = outcome.reason().unwrap_or(UnsettledReason::GitFailed);
            let why = outcome
                .why()
                .unwrap_or("the look settled nothing and gave no reason")
                .to_string();
            // Said when the wording is new, not every time it is re-confirmed:
            // what the re-confirmation is for is the answer changing, and a line
            // per hour per row says nothing the count does not.
            if unsettled.get(&row.identity).map(|k| k.why.as_str()) != Some(why.as_str()) {
                warn!(
                    change = %row.identity,
                    reason = reason.as_str(),
                    why = %why,
                    "change ledger: this change's check cannot be settled against the tree; \
                     its state is left as it was"
                );
            }
            if !unsettled.contains_key(&row.identity) {
                *entering_by_reason.entry(reason).or_default() += 1;
            }
            unsettled.insert(row.identity.clone(), UnsettledCheck { why, since: now });
            *by_reason.entry(reason).or_default() += 1;
            continue;
        };
        // Settled this time, so whatever this identity was unanswered for is
        // over and its reason is dropped: a stale reason left in the map would
        // report a fault the tree no longer has.
        unsettled.remove(&row.identity);
        // A row whose reason is a property of the row rather than of the look --
        // no evaluator for its kind, a predicate that is a finding written out, a
        // path this tree structurally cannot hold -- is counted apart from a row
        // the tree simply does not have yet. Both are `pending`; the difference is
        // the reason written beside them, and it is the whole answer to "why will
        // this never settle by retrying".
        if outcome.is_unmeasurable() {
            undecided += 1;
        } else {
            match state {
                ChangeState::Landed => landed += 1,
                ChangeState::Pending => absent += 1,
            }
        }
        // No observation travels with the write. What this look saw is the check
        // and the revision, and the revision rides in its own column rather than
        // in a rendered note the storage does not keep.
        //
        // An undecided row is retracted for a reason that is a property of the
        // row itself, and that reason is the whole answer to "why will this never
        // settle by retrying". It is written with the state so a reader can ask
        // *which* rows are stuck for *which* reason instead of only how many are
        // stuck: the reason travels as its name, because the vocabulary is this
        // judge's and the storage contract does not depend on this module.
        let measurement = if outcome.is_unmeasurable() {
            ChangeMeasurement::undecided(
                row.identity.clone(),
                outcome
                    .reason()
                    .expect("an unmeasurable outcome is reached only through a reason")
                    .as_str(),
            )
            .at_revision(snapshot.rev())
        } else {
            match state {
                ChangeState::Landed => ChangeMeasurement::new(row.identity.clone(), state)
                    .at_revision(snapshot.rev())
                    .with_parent_observation(
                        tree.parent_observation(&snapshot, &row.identity).await,
                    ),
                ChangeState::Pending => {
                    ChangeMeasurement::new(row.identity.clone(), state).at_revision(snapshot.rev())
                }
            }
        };
        if let Err(e) = store.apply_measurement(&measurement).await {
            // Counted as measured because it was, not because it was stored: the
            // line below is what says the write failed, and a state that did not
            // land must not also be subtracted from the reading.
            warn!(
                change = %row.identity,
                error = %e,
                "change ledger: a measurement could not be written back"
            );
        }
    }

    let reopened_pass = reopen_pass(store, tree, &snapshot, unsettled, changed).await;
    // After the measurement and the landed re-check, because the rows it fills
    // are the ones neither of them writes a parent reading for: they landed
    // before the column existed, and a row that lands this pass arrives with one.
    let parent_backfilled =
        backfill_parent_observations(store, tree, PARENT_BACKFILL_PER_PASS).await;

    // Taken after the fold and before the summary, so the number says what is
    // still waiting when this pass is over rather than what was waiting when it
    // began: a pass that folds its whole queue and reports the queue it found is
    // a reading that can never come down.
    let backlog = record_remeasure_backlog(metrics, store).await;

    info!(
        measured = considered,
        landed,
        absent,
        undecided,
        // Rows whose rule's declaration moved before this row ever landed, so
        // the identity it carries is one this tree no longer answers. Its own
        // number rather than folded into `absent`: the check did not run and
        // find the literal missing, it was never the right question to ask.
        retired_superseded = retired,
        rechecked = reopened_pass.rechecked,
        reopened = reopened_pass.reopened,
        touched = reopened_pass.touched,
        // A row whose scope left the tree is settled here rather than counted as
        // unsettleable forever. It is its own number because it is its own
        // outcome: the row is no longer landed, and reading it as a rechecked
        // row would say the claim still held.
        landed_retired = reopened_pass.retired,
        // The other direction, and the reason a retirement is not a verdict
        // about the account: a surface that came back makes the row answerable
        // again, and this is the count of rows that stopped being retired.
        landed_restored = reopened_pass.restored,
        // The other way a state stops being true without the tree moving: the
        // rule that took the measurement was corrected, and a producer asked for
        // the row to be read again.
        remeasured = reopened_pass.remeasured,
        // The intake's depth and age as the pass leaves them. `None` rather than
        // zeros: a pass that could not count the intake and a pass that found it
        // empty are different facts, and the summary line is where the two would
        // otherwise read the same.
        remeasure_backlog = ?backlog,
        // The landed half of the same two readings the outstanding pass already
        // gives. A row that cannot be settled keeps its old `measured_at`, so
        // without these two numbers the staleness order reads the same whether a
        // landed row was skipped inside its retry window or asked and answered
        // with nothing.
        landed_unsettleable = %reason_summary(&reopened_pass.unsettleable),
        landed_held = reopened_pass.held,
        parent_backfilled,
        changed_paths = changed.len(),
        unsettled = %reason_summary(&by_reason),
        already_unsettled = known_unsettled,
        revision = snapshot.rev(),
        "change ledger: measured the outstanding set against the tree"
    );
    // Both halves are published from here because both were counted by this
    // call: the outstanding sweep above, and the landed sweep it ran itself.
    // The counter is the one place this pass's failure to measure is readable
    // after the process that wrote it is gone -- the log line above goes to
    // whatever is collecting logs, and nothing selects rows by it.
    publish_measure_unsettled(
        metrics,
        &entering_by_reason,
        &reopened_pass.entering_by_reason,
    )
    .await;
}

/// What one pass over the landed set did, including what it could not do.
///
/// The last two fields are the difference between "the sweep finished" and "the
/// sweep spent its batch": a landed row whose check cannot be settled keeps its
/// `measured_at`, so it holds the head of the order and is skipped until its
/// retry window is up. Counted by reason rather than left to the per-row line,
/// because the rows are re-asked on a timer and a line per row per hour says
/// less than the count that is on every pass.
#[derive(Default)]
struct ReopenPass {
    rechecked: usize,
    reopened: usize,
    touched: usize,
    unsettleable: HashMap<UnsettledReason, usize>,
    /// The rows that entered `unsettleable` in this pass, as opposed to the
    /// ones already in it and asked again. Published beside the outstanding
    /// half's own count; see [`publish_measure_unsettled`] for why the reading
    /// is of entries.
    entering_by_reason: HashMap<UnsettledReason, usize>,
    held: usize,
    /// Rows a look settled as `retired` because their scope had left the tree.
    /// Separate from `rechecked`, which counts rows whose check answered: a
    /// retirement is what the history answered, and a pass that retires rows is
    /// not a pass that found their claims still holding.
    retired: usize,
    /// Retired rows whose scope is back in the tree and which were measured
    /// again. The mirror image of `retired`: one count says a surface left, the
    /// other says it came back, and a retirement that nothing could undo would
    /// make the first count a statement about the account rather than about the
    /// tree it was reading when it said so.
    restored: usize,
    /// Rows measured again because a producer said the rule behind their state
    /// had been corrected.
    ///
    /// A count here that no movement in the tree can raise: the tree is the same
    /// tree it was, and what changed is the rule that read it. It is its own
    /// number beside `restored` because the two are the two ways a state stops
    /// being true without the tree moving -- one says a surface came back, the
    /// other says the question was never asked properly.
    remeasured: usize,
}

/// Ask the rows the account calls done whether that is still true.
///
/// The outstanding set is the work, and it excludes `landed` by definition --
/// which left the account's strongest claim as the only one nothing re-read: a
/// landed row kept whatever it was first given while the tree moved under it.
/// Measured before this ran: eight rows whose checks had stopped holding were
/// still being reported as done, and nothing in the account distinguished them
/// from the ones that were.
///
/// A read of its own, with a bound of its own, and the two bounds are not
/// interchangeable: [`OUTSTANDING_PEEK`]'s ordering puts the least-measured rows
/// first, so a batch wide enough to sweep the work would put a day-old landed row
/// at the head of it and starve the work of the pass it shares. The batch here is
/// [`reopen_quota`]'s answer -- whatever sweeps every landed row within
/// [`REOPEN_BOUND`] -- so the ledger growing changes how much one pass spends
/// without changing how long a wrong answer stands.
///
/// A row whose check cannot be settled is left exactly as it is. Its state is the
/// account's last word on it and a look that settled nothing has nothing to put
/// in its place; the answer, not the asking, is what moves a row.
///
/// Returns what the pass did: how many rows were re-asked, how many came back as
/// something other than what they said, and how many of the re-asked rows were
/// reached by a path that moved rather than by the window. The second is the
/// reading this whole pass exists for: a count of moments the account was wrong,
/// and the rows it names are in `change_reopen`, which is where the identity
/// survives the state it loses. The third says which half of the freshness the
/// pass is paying for.
///
/// It also returns the two counts that say the pass did *not* finish: the landed
/// rows the tree could not settle, by reason, and the ones held back because
/// their last failure is still inside [`UNMEASURABLE_RETRY`]. Without them a
/// settled-row count reads the same whether the sweep reached every landed row
/// or spent its batch walking into rows that answer nothing, and a landed row
/// that cannot be settled keeps its `measured_at` -- so it sits at the head of
/// the staleness order forever while every other reading says the set is fresh.
/// Fill the parent reading on landings that predate the column.
///
/// The reading answers "did this landing bring the artifact, or was it here
/// already", and it can only be taken at the landing's own revision: a re-check
/// asks today's parent, and for a row that landed days ago the answer is always
/// "already there". The revision comes from the account's event log, which
/// records the revision of every transition into `landed` -- including the ones
/// a later re-check has moved `measured_rev` past. Rows with no such event
/// landed before the log existed and are left alone; they read `unmeasured`,
/// which is what they are.
///
/// A revision this repository does not carry is written as `unreadable` rather
/// than retried forever: it is the same answer the measurement gives when no
/// parent can be asked, and leaving the row out of the set would make an
/// unreadable history look like a landing nobody has looked at.
///
/// Returns how many rows were written, so the pass reads as progress; a sweep
/// that keeps returning zero while rows remain is the failure this number is
/// for.
async fn backfill_parent_observations(
    store: &dyn ChangeLedgerStore,
    tree: &CheckTree,
    limit: usize,
) -> usize {
    let pending = match store.landed_awaiting_parent_observation(limit).await {
        Ok(pending) => pending,
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the landings that predate the parent reading could not be read, \
                 so none was filled this pass"
            );
            return 0;
        }
    };
    let mut written = 0usize;
    for (identity, rev) in pending {
        let observation = match tree.snapshot_at(&rev).await {
            Ok(landed_at) => tree.parent_observation(&landed_at, &identity).await,
            Err(why) => {
                // Named rather than counted: a shallow clone and a landing whose
                // revision was rewritten look the same from here, and only one
                // of them is a history the repository can still be asked about.
                warn!(
                    change = %identity,
                    revision = %rev,
                    why = %why,
                    "change ledger: this landing's revision is not in the tree, so its parent \
                     reading is recorded as unreadable"
                );
                "unreadable".to_string()
            }
        };
        match store
            .record_parent_observation(&identity, &observation)
            .await
        {
            Ok(true) => written += 1,
            Ok(false) => {}
            Err(e) => warn!(
                change = %identity,
                error = %e,
                "change ledger: the parent reading could not be written for this landing"
            ),
        }
    }
    written
}

async fn reopen_pass(
    store: &dyn ChangeLedgerStore,
    tree: &CheckTree,
    snapshot: &Snapshot,
    unsettled: &mut HashMap<ChangeIdentity, UnsettledCheck>,
    changed: &[String],
) -> ReopenPass {
    // Asked before the landed sweep and independently of it: the quota below is
    // derived from how many rows are landed and is zero when there are none, but
    // a retired row is answerable again regardless of how many rows are left to
    // check. Tying the two would mean an account whose only movement is a surface
    // returning never asking about it.
    let mut pass = restore_retired(store, tree, snapshot).await;
    // Beside the retirement sweep and independent of the quota below: a queued
    // request is a producer saying a rule was corrected, and how many landed rows
    // are left to re-check has nothing to do with whether that correction is
    // worth a look.
    pass.remeasured = remeasure_queued(store, tree, snapshot).await;
    let landed = match store.census().await {
        Ok(census) => census
            .iter()
            .filter(|(state, _)| *state == ChangeState::Landed)
            .map(|(_, count)| *count)
            .sum::<u64>(),
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the census could not be read, so no landed row was re-asked"
            );
            return pass;
        }
    };
    let quota = reopen_quota(landed, CHANGE_LEDGER_PASS_INTERVAL, REOPEN_BOUND);
    if quota == 0 {
        return pass;
    }
    // The batch is widened by the rows already known unsettleable, the same way
    // the outstanding pass widens its own, and for the same reason: a row whose
    // check cannot be settled keeps its `measured_at`, so it holds the head of
    // this order every pass and would spend the whole batch on itself. Without
    // the widening the quota would be a claim the pass makes and quietly stops
    // keeping -- the sweep would lengthen by exactly how many rows the tree
    // cannot answer for, which is the state the bound is supposed to survive.
    //
    // Widened by the whole map rather than by its landed part: the read that
    // would filter it is the one being widened.
    let take = quota.saturating_add(unsettled.len());
    let mut rows = match store.landed_due(take).await {
        Ok(rows) => rows,
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the landed set could not be read, so nothing was re-asked"
            );
            return pass;
        }
    };

    // The event-shaped half of the same question. A check's answer is a property
    // of the bytes under its scope, so a revision that touched one of those bytes
    // owes the row a new answer now -- not when a quota of a sweep happens to
    // reach it. Without this read the window in [`REOPEN_BOUND`] is the only
    // thing keeping `landed` fresh, and the freshness of the account's strongest
    // claim would be however long the sweep takes rather than however long the
    // tree takes to change under it.
    let mut touched = 0usize;
    if !changed.is_empty() {
        match store.landed_touching(changed, TOUCHED_PER_PASS).await {
            Ok(due) => {
                let mut seen: HashSet<ChangeIdentity> =
                    rows.iter().map(|row| row.identity.clone()).collect();
                for row in due {
                    if seen.insert(row.identity.clone()) {
                        rows.push(row);
                        touched += 1;
                    }
                }
            }
            Err(e) => warn!(
                error = %e,
                "change ledger: the landed rows a moved path reaches could not be read, so this \
                 pass re-asked only the ones the window made due"
            ),
        }
    }

    // The same reading the outstanding half took, of the same revision and the
    // same tree, so the two halves cannot disagree about where a rule's gate is
    // declared. `None` is no reading, and then no row is relocated.
    let declared = declared_gate_scopes(tree, Some(snapshot.rev())).await;

    let now = Instant::now();
    for row in rows {
        // The same window the outstanding pass keeps, for the same reason: a row
        // whose check cannot be settled keeps its old `measured_at`, so it would
        // hold the head of the staleness order and spend this pass's batch every
        // pass. Asking again before the window is up would buy nothing -- what
        // makes the check unsettleable is a property of the tree, and the tree is
        // what the window is waiting for.
        //
        // Counted rather than silently skipped: a batch spent on rows that are
        // waiting out their window is a batch that did not reach the rest of the
        // set, and the sweep's length is only the bound while this number is
        // zero.
        if let Some(known) = unsettled.get(&row.identity) {
            if still_unanswered(known, now) {
                pass.held += 1;
                continue;
            }
        }
        // A principle's identity names the root its gate was declared under, and
        // the declaration is the only thing that can put it there. When the same
        // rule is declared under another root, the row under the old one is not a
        // check that failed: it is the same demand under an identity this tree no
        // longer answers, and leaving it outstanding charges the account for a
        // gate it can see. The successor is written by this pass's own intake,
        // which derives the root from the same reading, so the demand survives
        // the retirement -- which is the only thing that makes it a retirement
        // and not a deletion.
        if let Some(scope) = declared
            .as_ref()
            .and_then(|declared| relocated_scope(&row.identity, declared))
        {
            let retirement =
                ChangeMeasurement::retired(row.identity.clone(), RetireReason::Superseded);
            match store.apply_measurement(&retirement).await {
                Ok(()) => {
                    pass.retired += 1;
                    warn!(
                        change = %row.identity,
                        declared_under = %scope,
                        "change ledger: this rule's gate is declared under another root, so the \
                         row under the root that no longer carries it is retired as superseded"
                    );
                }
                Err(e) => warn!(
                    change = %row.identity,
                    declared_under = %scope,
                    error = %e,
                    "change ledger: the row's declaration moved and the row could not be retired, \
                     so it stays outstanding under a root that no longer carries it"
                ),
            }
            continue;
        }
        let outcome = tree.judge(snapshot, &row.identity).await;
        // A landed row whose scope the tree has lost is not a check that ran and
        // found the literal absent: the surface the claim was measured on is
        // gone. The judge answers an absent scope with `Absent` -- the right
        // reading for a row still owed, where "the path is not here, so the
        // literal is not here" is the whole answer -- but on a landed row it
        // would reopen work that left as work still owed. This pass is the one
        // place that can tell the two absences apart: it asks the tree whether
        // the scope is here, and leaves a present scope's miss alone.
        let outcome = match outcome {
            CheckOutcome::Absent => match tree.scope_present(snapshot, &row.identity).await {
                Ok(true) => CheckOutcome::Absent,
                Ok(false) => CheckOutcome::Unsettled {
                    reason: UnsettledReason::ScopeAbsentInRevision,
                    why: format!(
                        "this revision has no `{}`, so the check cannot be run",
                        row.identity.scope
                    ),
                },
                Err(why) => CheckOutcome::Unsettled {
                    reason: UnsettledReason::GitFailed,
                    why,
                },
            },
            settled => settled,
        };
        let Some(state) = outcome.state() else {
            let reason = outcome.reason().unwrap_or(UnsettledReason::GitFailed);
            let why = outcome
                .why()
                .unwrap_or("the look settled nothing and gave no reason")
                .to_string();
            // A scope absent from this revision is not always a check the tree
            // cannot answer. When the history carries its deletion, the surface
            // was moved out on purpose: the work was real and was measured here,
            // and there is nothing left in this tree for a later look to settle.
            // Leaving the row `landed` says the account still holds something it
            // can no longer see, and `measured_at` never advances, so the age of
            // that timestamp reads as neglect nobody can repair.
            //
            // Asked of the history rather than assumed from the absence: a scope
            // this line never held is a misplaced check, and filing it under the
            // same name as a deliberate move would put "the criterion is wrong"
            // and "the surface left" behind one word.
            //
            // The revision recorded is where the scope exited, not the tree this
            // pass read: the retirement is a fact about the history, and the
            // deletion is the moment it became true. A later reader asking when
            // the row stopped being settleable gets that answer from the row
            // itself.
            if reason == UnsettledReason::ScopeAbsentInRevision {
                match tree.scope_left_at(&row.identity).await {
                    Ok(Some(left_at)) => {
                        let retirement = ChangeMeasurement::retired(
                            row.identity.clone(),
                            RetireReason::SurfaceMoved,
                        )
                        .at_revision(left_at.clone());
                        match store.apply_measurement(&retirement).await {
                            Ok(()) => {
                                unsettled.remove(&row.identity);
                                pass.retired += 1;
                                // The row stopped holding, which is the whole of what the
                                // reopen series records, and the retirement is how it left.
                                // Written here rather than left to the reopen below because
                                // this branch returns: without it the series would be
                                // missing exactly the case its answer column exists to
                                // describe -- a landed row whose surface left -- and a
                                // reader would see only the reopens where the surface was
                                // still there. A failure to record says so and does not
                                // undo the retirement, which is the fact that matters.
                                if let Err(e) = store
                                    .record_reopen(&ChangeReopen {
                                        identity: row.identity.clone(),
                                        was_landed_at: row.landed_at,
                                        measured_rev: snapshot.rev().to_string(),
                                        scope_present: Some(false),
                                    })
                                    .await
                                {
                                    warn!(
                                        change = %row.identity,
                                        error = %e,
                                        "change ledger: the row was retired as surface_moved but \
                                         the reopen could not be recorded, so the account says \
                                         the surface left without saying the row ever held"
                                    );
                                }
                                warn!(
                                    change = %row.identity,
                                    exited_in = %left_at,
                                    read_at = snapshot.rev(),
                                    "change ledger: a landed row's scope has left the tree, so \
                                     the row is retired as surface_moved; the revision it \
                                     carries is where the scope exited, not the tree this pass \
                                     read"
                                );
                            }
                            Err(e) => {
                                warn!(
                                    change = %row.identity,
                                    exited_in = %left_at,
                                    error = %e,
                                    "change ledger: a landed row's scope left the tree, but the \
                                     retirement could not be written, so the row keeps its state"
                                );
                                if !unsettled.contains_key(&row.identity) {
                                    *pass.entering_by_reason.entry(reason).or_default() += 1;
                                }
                                unsettled.insert(
                                    row.identity.clone(),
                                    UnsettledCheck { why, since: now },
                                );
                                *pass.unsettleable.entry(reason).or_default() += 1;
                            }
                        }
                        continue;
                    }
                    Ok(None) => {}
                    Err(e) => warn!(
                        change = %row.identity,
                        error = %e,
                        "change ledger: a landed row's scope is absent and the history that \
                         would say whether it left cannot be read; the row keeps its state"
                    ),
                }
            }
            // Said when the wording is new, as the outstanding pass does: the row
            // is re-asked on a timer, and a line per row per hour would bury the
            // count below rather than add to it. Unlike that pass this one is a
            // warning, because the row is one the account has already called
            // done and the claim is now being made without a look.
            if unsettled.get(&row.identity).map(|k| k.why.as_str()) != Some(why.as_str()) {
                warn!(
                    change = %row.identity,
                    reason = reason.as_str(),
                    why = %why,
                    "change ledger: a landed row's check cannot be settled against the tree; \
                     it keeps its state and its old measured time, so it stays at the head \
                     of the staleness order"
                );
            }
            if !unsettled.contains_key(&row.identity) {
                *pass.entering_by_reason.entry(reason).or_default() += 1;
            }
            unsettled.insert(row.identity.clone(), UnsettledCheck { why, since: now });
            *pass.unsettleable.entry(reason).or_default() += 1;
            continue;
        };
        unsettled.remove(&row.identity);
        pass.rechecked += 1;
        if state != ChangeState::Landed {
            // Written before the measurement, and that order is the point: the
            // measurement clears `landed_at` on the way out of `landed`, so
            // afterwards there is nothing left in the row that says it was ever
            // done. This is the only place that time survives, and it has to be
            // read off the row before the write that takes it away.
            pass.reopened += 1;
            // Asked here rather than reconstructed later, and asked of this
            // snapshot rather than the history: the question a reader of this
            // row has is which of two stories it tells -- a surface that was
            // removed under a claim that held, or a claim that stopped holding
            // where it still lives. Only this pass has the tree the row was
            // just measured against, and the answer stops being recoverable the
            // moment that surface comes back. A failed look leaves it
            // unrecorded instead of guessing: `false` would file a git error as
            // a removal.
            let scope_present = tree.scope_present(snapshot, &row.identity).await.ok();
            let reopen = ChangeReopen {
                identity: row.identity.clone(),
                was_landed_at: row.landed_at,
                measured_rev: snapshot.rev().to_string(),
                scope_present,
            };
            if let Err(e) = store.record_reopen(&reopen).await {
                warn!(
                    change = %row.identity,
                    error = %e,
                    "change ledger: a reopen could not be recorded, so the row loses its \
                     landed time with nothing to say it was there"
                );
            }
            warn!(
                change = %row.identity,
                was_landed_at = ?row.landed_at,
                state = state.as_str(),
                revision = snapshot.rev(),
                "change ledger: a row the account had as done no longer holds"
            );
        }
        // Written back even when it still holds, and that write is not a
        // formality: `measured_at` is what this read orders by, so a pass that
        // re-asked and wrote nothing would re-ask the same head of the set
        // forever and never reach the rest of it.
        let measurement = if outcome.is_unmeasurable() {
            ChangeMeasurement::undecided(
                row.identity.clone(),
                outcome
                    .reason()
                    .expect("an unmeasurable outcome is reached only through a reason")
                    .as_str(),
            )
            .at_revision(snapshot.rev())
        } else if state == ChangeState::Landed && row.state != ChangeState::Landed {
            // Only on the way in, never on a re-check: this pass also re-asks rows
            // that are already landed, and the parent of *this* revision says
            // nothing about the landing that first satisfied them -- it would
            // answer "already there" for every old row, which is the one reading
            // the column exists to tell apart from a real arrival. A row that was
            // already landed keeps whatever reading it first got.
            ChangeMeasurement::new(row.identity.clone(), state)
                .at_revision(snapshot.rev())
                .with_parent_observation(tree.parent_observation(snapshot, &row.identity).await)
        } else {
            ChangeMeasurement::new(row.identity.clone(), state).at_revision(snapshot.rev())
        };
        if let Err(e) = store.apply_measurement(&measurement).await {
            warn!(
                change = %row.identity,
                error = %e,
                "change ledger: a second look could not be written back"
            );
        }
    }
    ReopenPass { touched, ..pass }
}

/// Ask the rows settled as retired because their scope left whether it is back.
///
/// Retirement is a fact about the history, and the history keeps moving. A
/// surface moved out can be moved back, and the row settled at its exit revision
/// becomes answerable again the moment the bytes return. Without this read,
/// retirement would be the one terminal state nothing could falsify: a row would
/// keep saying the surface is gone while the surface sits in the head of the
/// line, and the only way to notice would be for a person to remember the
/// retirement and go looking.
///
/// The question is asked in two steps and only the second one writes. Whether
/// the scope is in the tree is a cheap look and the answer for most rows is
/// still no; writing a "still gone" marker for those would touch every retired
/// row on every pass and leave the set never quiet. Only a row whose scope is
/// back is measured, and the measurement is what takes it out of the retirement
/// set -- by the row's state changing rather than by anything this pass
/// remembers, so a restart loses no cursor.
///
/// A scope that is back but whose check still cannot be settled keeps its
/// retirement. The retirement says the surface left at a named revision and that
/// is still true of that revision; the new question has no answer yet, and the
/// answer, not the asking, is what moves a row.
async fn restore_retired(
    store: &dyn ChangeLedgerStore,
    tree: &CheckTree,
    snapshot: &Snapshot,
) -> ReopenPass {
    let mut pass = ReopenPass::default();
    let rows = match store.retired_surface_moved(RETIRED_RECHECK_PER_PASS).await {
        Ok(rows) => rows,
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the retired set could not be read, so no retirement was                  questioned this pass"
            );
            return pass;
        }
    };
    if rows.len() == RETIRED_RECHECK_PER_PASS {
        warn!(
            bound = RETIRED_RECHECK_PER_PASS,
            "change ledger: the retired set filled the pass's read, so rows beyond it are not              being re-asked at all -- the bound is coverage here, not a slice, and it needs to              grow or the read needs a rotation key before the set does"
        );
    }
    for row in rows {
        match tree.scope_present(snapshot, &row.identity).await {
            Ok(true) => {}
            Ok(false) => continue,
            Err(e) => {
                warn!(
                    change = %row.identity,
                    error = %e,
                    "change ledger: a retired row's scope could not be looked for in the tree,                      so the row keeps its retirement"
                );
                continue;
            }
        }
        let outcome = tree.judge(snapshot, &row.identity).await;
        let Some(state) = outcome.state() else {
            warn!(
                change = %row.identity,
                reason = outcome.reason().map(|r| r.as_str()).unwrap_or("none"),
                why = outcome.why().unwrap_or("the look settled nothing and gave no reason"),
                revision = %snapshot.rev(),
                "change ledger: a retired row's scope is back, but its check still cannot be                  settled; the row keeps its retirement, which is still true of the revision it                  names"
            );
            continue;
        };
        let measurement = if outcome.is_unmeasurable() {
            ChangeMeasurement::undecided(
                row.identity.clone(),
                outcome
                    .reason()
                    .expect("an unmeasurable outcome is reached only through a reason")
                    .as_str(),
            )
            .at_revision(snapshot.rev())
        } else if state == ChangeState::Landed {
            ChangeMeasurement::new(row.identity.clone(), state)
                .at_revision(snapshot.rev())
                .with_parent_observation(tree.parent_observation(snapshot, &row.identity).await)
        } else {
            ChangeMeasurement::new(row.identity.clone(), state).at_revision(snapshot.rev())
        };
        match store.apply_measurement(&measurement).await {
            Ok(()) => {
                pass.restored += 1;
                warn!(
                    change = %row.identity,
                    state = state.as_str(),
                    retired_measured_rev = row.measured_rev.as_deref().unwrap_or("none"),
                    revision = snapshot.rev(),
                    "change ledger: a retired row's scope is back in the tree, so the row is                      measured again; its retirement was true of the revision the surface left                      at, not of the tree now"
                );
            }
            Err(e) => warn!(
                change = %row.identity,
                state = state.as_str(),
                error = %e,
                "change ledger: a retired row's scope is back, but the new measurement could not                  be written, so the row keeps its retirement"
            ),
        }
    }
    pass
}

/// Measure the rows a producer said were settled by a rule that has changed.
///
/// The account's own reads cannot find these rows. `outstanding` holds them out
/// as answered, and the three retirement reads cover only the reasons whose
/// ground is falsifiable from here: a returned surface, a withdrawn answer from
/// another account, a tree mounted for a scope. A `fixture` or a `superseded`
/// retirement is a classification made by a rule that lives outside the account,
/// and correcting that rule leaves every row it settled saying what the rule
/// used to mean -- two accounts disagreeing, with the side that could re-ask
/// never asked.
///
/// So the correction arrives as a request on an intake and this pass folds it
/// the only way a state may be written: by measuring the identity in the tree
/// and applying that measurement. What the row becomes is the tree's answer, not
/// the requester's: a producer can say the old rule was wrong, and cannot say
/// what the right state is.
///
/// A request whose check still cannot be settled stays queued. Dropping it would
/// lose the correction the same way the old rule lost the row; keeping it costs
/// one look per pass, and the look is what has to be redone for the answer to
/// arrive at all.
async fn remeasure_queued(
    store: &dyn ChangeLedgerStore,
    tree: &CheckTree,
    snapshot: &Snapshot,
) -> usize {
    let rows = match store.pending_remeasurements(REMEASURE_PER_PASS).await {
        Ok(rows) => rows,
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the queued re-measurements could not be read, so no corrected                  rule was re-asked this pass"
            );
            return 0;
        }
    };
    if rows.len() == REMEASURE_PER_PASS {
        warn!(
            bound = REMEASURE_PER_PASS,
            "change ledger: the queue filled the pass's read, so requests beyond the bound wait              for the next pass -- a producer queuing faster than this is using the intake as a              sweep, which the outstanding pass already performs"
        );
    }
    let mut remeasured = 0usize;
    for identity in rows {
        let outcome = tree.judge(snapshot, &identity).await;
        let Some(state) = outcome.state() else {
            warn!(
                change = %identity,
                reason = outcome.reason().map(|r| r.as_str()).unwrap_or("none"),
                why = outcome.why().unwrap_or("the look settled nothing and gave no reason"),
                revision = %snapshot.rev(),
                "change ledger: a queued re-measurement settled nothing, so the request stays                  queued; the row's state is still the one the corrected rule left"
            );
            continue;
        };
        let measurement = if outcome.is_unmeasurable() {
            ChangeMeasurement::undecided(
                identity.clone(),
                outcome
                    .reason()
                    .expect("an unmeasurable outcome is reached only through a reason")
                    .as_str(),
            )
            .at_revision(snapshot.rev())
        } else if state == ChangeState::Landed {
            ChangeMeasurement::new(identity.clone(), state)
                .at_revision(snapshot.rev())
                .with_parent_observation(tree.parent_observation(snapshot, &identity).await)
        } else {
            ChangeMeasurement::new(identity.clone(), state).at_revision(snapshot.rev())
        };
        match store.apply_measurement(&measurement).await {
            Ok(()) => {
                remeasured += 1;
                // The request is marked after the state is written, never before:
                // a fold that died in between leaves the request queued and the
                // next pass measures again, which is idempotent, while the other
                // order would drop the correction and nothing would say so.
                if let Err(e) = store.mark_remeasured(&identity).await {
                    warn!(
                        change = %identity,
                        error = %e,
                        "change ledger: the corrected row was measured but its request could not                          be marked folded, so it will be measured again next pass"
                    );
                }
                warn!(
                    change = %identity,
                    state = state.as_str(),
                    revision = %snapshot.rev(),
                    "change ledger: a queued re-measurement was folded; the row's state was the                          answer to a rule that has since been corrected"
                );
            }
            Err(e) => warn!(
                change = %identity,
                state = state.as_str(),
                error = %e,
                "change ledger: a queued re-measurement was taken but could not be written, so the                  request stays queued"
            ),
        }
    }
    remeasured
}

/// What one pass of the in-effect check learned about the rolled-out line.
///
/// A closed set rather than an `Option`, because the two empty answers are not
/// interchangeable at a reader: a published `0` seconds is the account saying
/// the rollout finished, while a pass that could not read the live revision has
/// said nothing about the rollout at all. The three are also what the reading's
/// own family is keyed by, so the type is the label set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InEffectReading {
    /// The running revision does not carry landed rows, and the oldest of them
    /// landed this many seconds ago.
    Waiting(i64),
    /// The reading was taken and the running revision carries every landed row.
    Shipped,
    /// The reading was not taken this pass, so no row was checked either way.
    Unmeasured,
}

impl InEffectReading {
    /// The state this reading is published under, and the label its family is
    /// keyed by.
    fn state(self) -> &'static str {
        match self {
            InEffectReading::Waiting(_) => "waiting",
            InEffectReading::Shipped => "shipped",
            InEffectReading::Unmeasured => "unmeasured",
        }
    }
}

/// Which side of the running revision's line one landing revision falls on.
///
/// The split the pass publishes and the per-row answer a reader asks "which of
/// them" are the same question, so they are asked once, here, rather than once
/// as a count and once as a set. Two answers and not three: a row the account
/// holds no landing revision for has nothing to place, and that is a property of
/// the row -- decided before this is asked -- while both of these are properties
/// of a revision the row does carry.
///
/// The side is read off the ancestor set, not off the order the revisions were
/// written in: a landing revision is on the line exactly when the running
/// revision descends from it, and a revision on another branch, in a history that
/// was rewritten, or in a repository this one was never given is off it -- which
/// is one answer here because it is one fact to the image that either carries the
/// commit or does not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LandedSide {
    /// The running revision descends from the commit the change landed at.
    InLine,
    /// The running revision does not carry the commit the change landed at.
    OffLine,
}

impl LandedSide {
    /// The label this side is named by when a row's placement is written down.
    fn as_str(self) -> &'static str {
        match self {
            LandedSide::InLine => "in-line",
            LandedSide::OffLine => "off-line",
        }
    }
}

/// Which side of `reach`'s line `landed_rev` falls on.
fn landed_side(reach: &Reach, landed_rev: &str) -> LandedSide {
    if reach.contains(landed_rev) {
        LandedSide::InLine
    } else {
        LandedSide::OffLine
    }
}

/// Check the account's landed rows against the revision the workloads are
/// running.
///
/// "Landed" is a claim about the project's own line of development, and
/// [`measure_pass`] reads it out of the tree. Whether that revision is also the
/// one *running* is a question about a second face, and the two are apart for
/// the whole of every rollout -- a build, a CI verdict, an admission decision and
/// a rolling update all sit inside that gap, which is measured in minutes and
/// sometimes hours. No reading of the tree crosses it, so an account that only
/// looks at the tree reports a merged change as done while nothing is running it
/// and goes on saying so until the rollout lands, with nothing anywhere that says
/// the two are apart.
///
/// So this pass takes the second reading and compares the two. It **moves no
/// row**: the account's own answer about the tree is right, and being out of
/// effect is a fact about a face this account does not own. What it produces is
/// the annotation -- one line per row the running revision does not carry, said
/// when the row *enters* that set, beside a line per pass carrying the counts.
///
/// Said on arrival rather than every pass, and that is not a saving. A row out of
/// effect is out of effect for exactly as long as the rollout takes, so a line
/// per row per pass would repeat the arrival until it could not be told from the
/// duration, and the reader who has to act -- somebody is looking at a rollout
/// that is not finishing -- would be reading the one fact this pass exists to
/// report. The count is on every pass, so "how many" is never lost; only the
/// repetition is.
///
/// Three readings, and the third is why this is not a boolean. The workloads may
/// be on one main revision, they may be split across two because a rollout is
/// between them, or the cluster may not answer at all. The last two are different
/// faults with different remedies -- one is a rollout in progress, the other is a
/// grant or an API server -- and neither is "nothing is out of effect". A bare
/// revision plus a default would say exactly that about both, which is why the
/// source answers with a shape that has no default in it.
///
/// Nothing here is raised: this is a maintenance tick, the next tick is the retry,
/// and a pass that could not take the reading leaves a line saying so rather than
/// leaving a count that reads as zero.
///
/// The answer is how long the oldest held row has been landed without running,
/// said as a three-way answer rather than as an optional number. "Nothing is
/// waiting" and "this pass could not look" both have no age and are not the
/// same fact: the first says the rollout has finished, the second says nobody
/// knows whether it has. Collapsed into one `None` they are indistinguishable
/// at every reader, and the reading is published, so that collapse would be
/// served -- a blind pass read as a finished rollout.
///
/// The revision compared against the image is the one the row **landed** at,
/// read out of the account's event log, and that is not a detail. The row's own
/// `measured_rev` is moved by every re-check to the revision the check was asked
/// at, and the tree a re-check reads is always at least one rollout ahead of the
/// image -- so against that column this pass reported every row the window sweep
/// had touched since the image was built as landed-but-not-running. Measured on
/// the live account the first time it ran: 2005 of 3319 landed rows held, with
/// an oldest wait of 37 minutes, and every one of the 639 whose landing the
/// event log records had landed at a commit the running image carried. The
/// reading was a count of re-checks, and it would have rung the alert that this
/// pass exists to feed.
/// 只要读数、不要三格快照的那一侧：生产路径走的是
/// [`live_revision_pass_with_cells`]，这一个只给用例（同一个函数体写两遍会在两边
/// 分开长，所以它只是那个带格版本不带格的结果）。
#[cfg(test)]
async fn live_revision_pass(
    store: &dyn ChangeLedgerStore,
    tree: &CheckTree,
    source: &dyn LiveRevisionSource,
    out_of_effect: &mut HashMap<ChangeIdentity, String>,
) -> InEffectReading {
    live_revision_pass_with_cells(store, tree, source, out_of_effect, None).await
}

/// 同一条读数，顺手把「三格」快照写给读面。
///
/// 三格里的 `live` 只有这一趟读得到（现网 revision 在 `source` 里）；`code` 与
/// `verified` 是这一趟读到的那些行自己的事实。写出去的是**一份读数**：谁再算一遍
/// 都会得到同一份，而它不会被任何写者改。
async fn live_revision_pass_with_cells(
    store: &dyn ChangeLedgerStore,
    tree: &CheckTree,
    source: &dyn LiveRevisionSource,
    out_of_effect: &mut HashMap<ChangeIdentity, String>,
    cells_out: Option<&std::sync::Arc<tokio::sync::RwLock<Option<cog_core::ChangeCellsSnapshot>>>>,
) -> InEffectReading {
    let live = match source.live_revision().await {
        LiveRevision::Known(rev) => rev,
        LiveRevision::Unmeasurable(gap) => {
            warn!(
                gap = gap.as_str(),
                held = out_of_effect.len(),
                "change ledger: the revision the workloads are running could not be read, so no \
                 landed row was checked against it this pass -- which is not the same as a pass \
                 that found nothing out of effect"
            );
            return InEffectReading::Unmeasured;
        }
    };
    // A revision the tree cannot place is the third fault, and it belongs with
    // the two above rather than with the rows: nothing was learned about any row
    // here either. It is also the one fault that can be a row's own property
    // inverted -- the account may hold revisions this repository was never given
    // -- so it is named with the revision rather than counted as an answer.
    let reach = match tree.reach(&live).await {
        Ok(reach) => reach,
        Err(why) => {
            warn!(
                live_rev = %live,
                why = %why,
                held = out_of_effect.len(),
                "change ledger: the revision the workloads are running names no commit in this \
                 tree, so no landed row was checked against it this pass -- a revision this tree \
                 cannot place is not a row that is out of effect"
            );
            return InEffectReading::Unmeasured;
        }
    };
    let landed = match store.census().await {
        Ok(census) => census
            .iter()
            .filter(|(state, _)| *state == ChangeState::Landed)
            .map(|(_, count)| *count)
            .sum::<u64>(),
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the landed count could not be read, so no landed row was checked \
                 against the revision the workloads are running"
            );
            return InEffectReading::Unmeasured;
        }
    };
    // The bound is the population itself rather than a number chosen for it. The
    // question is "is anything the account calls landed not in effect", and an
    // answer over a share of the landed rows would read as an answer over all of
    // them -- a count of the rows that happened to sort first, which is the
    // shape the dispatch bound's own comment calls a claim the pass stops
    // keeping. A constant here would be a guess at how large the account gets,
    // and the account already answered that: its own count is the read.
    let rows = match store.landed_at_revision(landed as usize).await {
        Ok(rows) => rows,
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the landed rows could not be read, so nothing was checked against \
                 the revision the workloads are running"
            );
            return InEffectReading::Unmeasured;
        }
    };

    let mut still_landed: HashSet<ChangeIdentity> = HashSet::with_capacity(rows.len());
    let mut checked = 0usize;
    let mut in_effect = 0usize;
    let mut entered = 0usize;
    let mut recovered = 0usize;
    let mut no_revision = 0usize;
    // 三格的账：这一趟读到的每一行填了哪几格。`code` 与 `verified` 都为真——
    // 这一趟读的就是「已落」的那些行，而 `landed` 这个状态本来就是一次量判出来的。
    let mut cells_by_row: std::collections::BTreeMap<String, cog_core::ChangeCells> =
        std::collections::BTreeMap::new();
    for (identity, landed_rev) in rows {
        // The revision compared is the one the row *landed* at, not the one a
        // re-check last asked at. A landed row is re-checked on a timer, and
        // each re-check stamps today's tree -- which is always at least one
        // rollout ahead of the image -- so asking about that stamp answers
        // "not running" for every row the sweep happened to touch since the
        // image was built. The landing revision is the commit that carries the
        // change, which is the thing the image either has or has not.
        let Some(landed_rev) = landed_rev.as_deref() else {
            // Landed before the account kept an event log, so nothing here says
            // which commit carried it. It cannot be placed on any line, so it is
            // counted apart rather than folded into either side -- the same
            // three-valued discipline the tree reading keeps, one level up.
            no_revision += 1;
            continue;
        };
        still_landed.insert(identity.clone());
        checked += 1;
        // Asked through the classifier rather than with `reach.contains` here,
        // so that the per-row answer this pass acts on and the one it names are
        // one question: two spellings of "is this on the line" is how a count
        // and the names it publishes come to disagree.
        let side = landed_side(&reach, landed_rev);
        cells_by_row.insert(
            identity.as_key(),
            cog_core::ChangeCells {
                code: true,
                live: side == LandedSide::InLine,
                verified: true,
            },
        );
        if side == LandedSide::InLine {
            in_effect += 1;
            if out_of_effect.remove(&identity).is_some() {
                recovered += 1;
                info!(
                    change = %identity,
                    landed_rev = %landed_rev,
                    side = side.as_str(),
                    live_rev = reach.head(),
                    "change ledger: this change is in the revision the workloads are running now"
                );
            }
            continue;
        }
        let arrived = match out_of_effect.get(&identity) {
            Some(known) => known != landed_rev,
            None => true,
        };
        if arrived {
            out_of_effect.insert(identity.clone(), landed_rev.to_string());
            entered += 1;
            // A row entering this set during a rollout is the ordinary state of
            // a line that lands faster than it ships, and one line per row puts
            // hundreds of them between a reader and the pass that can say how
            // far behind the image is. The name is kept, one level down, for the
            // reader who already knows there is a lag and is asking which rows.
            debug!(
                change = %identity,
                landed_rev = %landed_rev,
                side = side.as_str(),
                live_rev = reach.head(),
                "change ledger: the commit that landed this change is not in the live rev -- the \
                 project's own line carries it and the workloads are not running it"
            );
        }
    }
    // A row that is no longer landed at all -- reopened, or retired -- is not out
    // of effect any more, and dropping it here is what keeps the next landing of
    // the same identity an arrival rather than a state it was already in.
    out_of_effect.retain(|identity, _| still_landed.contains(identity));

    // How long the oldest of these has been landed without running is the fact
    // a reader acts on; the names answer "which", which is the follow-up. Taken
    // on the landing commit's own clock rather than on when this pass first saw
    // the row, so a process that started an hour ago reports the lag and not its
    // own uptime. Reading it costs one `git` call per distinct revision, and the
    // set holds a handful of those however many rows are in it.
    let mut seen_revs: HashSet<&str> = HashSet::new();
    let mut landing_times: Vec<i64> = Vec::new();
    for measured in out_of_effect.values() {
        if !seen_revs.insert(measured.as_str()) {
            continue;
        }
        match tree.commit_unix(measured).await {
            Ok(unix) => landing_times.push(unix),
            // A revision this tree cannot place has no age to report. Counting
            // it as zero would say it landed this second, which is the one thing
            // it certainly did not do here.
            Err(why) => debug!(
                measured_rev = %measured,
                why = %why,
                "change ledger: a held revision's landing time cannot be read, so it does not \
                 enter the age of the oldest"
            ),
        }
    }
    let oldest_seconds = oldest_landing_age(chrono::Utc::now().timestamp(), landing_times);

    info!(
        landed_rows = landed,
        checked,
        in_effect,
        out_of_effect = out_of_effect.len(),
        entered,
        back_in_effect = recovered,
        no_revision,
        out_of_effect_oldest_seconds = oldest_seconds,
        live_rev = reach.head(),
        "change ledger: checked the account's landed rows against the revision the workloads are \
         running"
    );
    if let Some(slot) = cells_out {
        let snapshot = cog_core::ChangeCellsSnapshot {
            taken_at: chrono::Utc::now(),
            live: LiveRevision::Known(reach.head().to_string()),
            cells: cells_by_row,
        };
        if let Ok(mut guard) = slot.try_write() {
            *guard = Some(snapshot);
        }
    }
    match oldest_seconds {
        Some(seconds) => InEffectReading::Waiting(seconds),
        None => InEffectReading::Shipped,
    }
}

/// How long the oldest of these landings has been waiting to run.
///
/// `None` when nothing is waiting: an empty set has no oldest, and a zero would
/// read as "a landing arrived this second", which is a different fact from a
/// line that is fully shipped. A landing stamped after `now` -- a clock that
/// disagrees with this host's -- is dropped rather than read as a negative age,
/// which would sort ahead of every real one and become the answer.
fn oldest_landing_age(now_unix: i64, landing_times: impl IntoIterator<Item = i64>) -> Option<i64> {
    landing_times
        .into_iter()
        .filter_map(|unix| now_unix.checked_sub(unix))
        .filter(|age| *age >= 0)
        .max()
}

/// The rows a pass hands over: the ones still owed that this pass has not just
/// found it cannot measure.
///
/// A row the pass left unanswered is dropped here rather than at submission, so
/// that "what is outstanding" and "what is owed to somebody" stay two readable
/// sets. A row may be both -- a bad check keeps its `pending` state -- and
/// splitting them here is what keeps the handover from becoming a claim about
/// the tree.
/// 定批：这一拍要下发的，就是**当前那一轮钉住的那几条**。
///
/// 没有这一层时，每一拍读一次「欠着哪些」再挑一遍——挑哪些、挑几条，都由这一拍临场
/// 决定，而事后没有任何一条读数说得清当时的批次是什么。带外那一侧的病是同一个：清单
/// 不钉住，「做完了没有」就没有固定的主语。
///
/// 三条口径：
///
/// - **开着一轮时，只发那一轮的**。清单里还欠着、却这一拍不可下发的（正在测量、
///   被上游暂停），就是这一拍少发的那几条——不是「没有欠着的」。
/// - **清单里一条都不欠了就关轮**，再按这一刻欠着的开新的一轮。关轮与钉批是同一件
///   事的两半：只钉不关，第一轮会永远开着，循环被钉死在同一批上。
/// - **读不到就这一拍不下发**，而不是退回「没有钉住」——退回等于把这道判据静默关掉，
///   而它关掉的正是「这一轮做了个我挑的子集」这件事唯一的约束。
async fn pinned_batch(
    rounds: &dyn RoundEvents,
    outstanding: &[ChangeLedgerRow],
    pending: Vec<ChangeLedgerRow>,
) -> Result<Vec<ChangeLedgerRow>, String> {
    // 清单上的身份用 `batch_id` 而不是 `Display`：后者把三段用冒号粘起来，字面量里
    // 带冒号的两条变更会粘成同一行，清单就会认错那一条——而这份清单是判「做完了没有」
    // 的主语。
    let owed_now: HashSet<String> = outstanding
        .iter()
        .map(|r| handover_task_prefix(&r.identity))
        .collect();
    let Some(open) = rounds.current().await.map_err(|e| e.to_string())? else {
        return open_next_round(rounds, pending).await;
    };
    let still_owed = open
        .batch
        .iter()
        .filter(|id| owed_now.contains(*id))
        .count();
    if still_owed == 0 {
        rounds
            .close(&open.round, "change-ledger")
            .await
            .map_err(|e| e.to_string())?;
        info!(
            round = %open.round,
            batch = open.batch.len(),
            "change ledger: 这一轮钉住的批次一条都不欠了，关轮"
        );
        return open_next_round(rounds, pending).await;
    }
    let allowed: HashSet<String> = open.batch.iter().cloned().collect();
    let before = pending.len();
    let pinned: Vec<ChangeLedgerRow> = pending
        .into_iter()
        .filter(|row| allowed.contains(&handover_task_prefix(&row.identity)))
        .collect();
    info!(
        round = %open.round,
        batch = open.batch.len(),
        owed = still_owed,
        dispatched = pinned.len(),
        dispatchable = before,
        "change ledger: 按这一轮钉住的批次下发"
    );
    Ok(pinned)
}

/// 开一轮，批次＝这一刻可下发的那些。没有可下发的就不开：空批次的一轮下一拍立刻
/// 「一条都不欠了」，会变成每拍开一轮关一轮的空转。
async fn open_next_round(
    rounds: &dyn RoundEvents,
    pending: Vec<ChangeLedgerRow>,
) -> Result<Vec<ChangeLedgerRow>, String> {
    if pending.is_empty() {
        return Ok(pending);
    }
    let round = RoundOpened {
        round: format!("round-{}", Utc::now().timestamp_millis()),
        // 平台的账在库里，没有 git rev：空串是「这本台账没有版本坐标」，不是「没有台账」。
        ledger_rev: String::new(),
        code_rev: String::new(),
        // 批次里存的是**任务 id 前缀**，不是身份的三段编码：流水线手上拿到的 `artifact_id`
        // 正是这个 id，于是「这一笔属不属于这一批」在那里是一次字符串比较。
        batch: pending
            .iter()
            .map(|r| handover_task_prefix(&r.identity))
            .collect(),
        actor: "change-ledger".into(),
        at: Utc::now(),
    };
    rounds.open(&round).await.map_err(|e| e.to_string())?;
    info!(
        round = %round.round,
        batch = round.batch.len(),
        "change ledger: 开了一轮，批次已钉进事件流"
    );
    Ok(pending)
}

fn dispatchable(
    rows: &[ChangeLedgerRow],
    unsettled: &HashMap<ChangeIdentity, UnsettledCheck>,
) -> Vec<ChangeLedgerRow> {
    rows.iter()
        .filter(|row| row.state == ChangeState::Pending)
        .filter(|row| !unsettled.contains_key(&row.identity))
        .cloned()
        .collect()
}

/// Hand the changes still owed to the goal path, one task each.
///
/// Only `pending` is handed over, and the rest of the outstanding set is named
/// in the line rather than left to be inferred from an absence. The three
/// excluded states are excluded for three different reasons: `undecided` is
/// "nothing can tell yet", which is a check to rewrite rather than work to
/// start; `conflict` is two documents disagreeing about what the artifact should
/// be, which no amount of code generation resolves; and `partial` is a change
/// already under way, whose remaining half this loop cannot name. A state that is
/// not handed over is still a row this pass read.
///
/// A `pending` row this same pass could not settle is left out too, and that one
/// is not a state: it is what the pass learned. Being unsettled moves no state --
/// the row keeps what a document gave it, which for a bad check is `pending` --
/// so the state alone would hand over exactly the rows nothing can measure. The
/// task would then be work no artifact can close, sitting on the goal path for
/// good, and the tree would never show why.
///
/// The task's id is derived from the change's identity, so a change handed over
/// once is not handed over again by accident: this loop re-reads the same
/// outstanding set every period, and the graph's own row is what remembers the
/// handover. The ledger runs no retry authority of its own -- it never re-runs a
/// failed attempt. What it does is read the row the graph holds rather than only
/// whether it holds one, and act on the one answer that is not a retry question
/// at all: an attempt that did not happen -- a handover the environment returned
/// -- is not a change that has been tried, so it is handed over again under the
/// next generation. Which reason is the environment's is [`classify_handover`]'s
/// answer, and each re-made handover spends a generation of the budget the task
/// kind declares ([`dispatch_rearm_limit`]). The executor's own verdict on these
/// failures is terminal, with no budget applied at all, so this is the ledger
/// acting where the graph declined to rather than the graph retrying after all.
///
/// A dispatched change's state is not touched. Handing work over is not doing it,
/// and a row moved because a task was filed would have the ledger reporting a
/// tree that nothing had looked at.
///
/// One parameter per collaborator the process may or may not publish, plus the
/// sources whose readings this pass could not take; grouping them into a struct
/// would only move the same list to a type that exists to hold it, and the list
/// grows with the number of source accounts rather than with anything this pass
/// decides.
/// Stamp the revision that delivered each owed row, ahead of the measurement.
///
/// The hand-over's own delivery write is kept below because it also carries the
/// per-pass count, but it alone is not enough: it runs after `measure_pass`, and
/// the rows it walks are the ones still owed. A change whose diff and whose
/// check arrive in the same revision is marked landed by that measurement and is
/// no longer in the set, so the delivery of exactly the changes that landed
/// would never be written.
///
/// Only rows the log actually names are written to, so the additional pass costs
/// one read of the owed set and no writes at all on a pass whose commits carry no
/// trailer. `record_delivery` is guarded by `delivered_rev IS NULL`, so a row
/// this writes and the hand-over then sees again is not stamped twice.
async fn stamp_deliveries(
    store: &dyn ChangeLedgerStore,
    deliveries: &HashMap<String, String>,
    // `None` when the task graph could not be read. A row with no delivery under
    // its own id may then have been delivered by a batch this pass cannot name,
    // so it is counted as unmeasured rather than left reading as never delivered.
    carried_by_batch: Option<&HashMap<ChangeIdentity, Vec<String>>>,
) -> Stamped {
    let outstanding_total = match store.census().await {
        Ok(census) => census
            .iter()
            .filter(|(state, _)| state.is_outstanding())
            .map(|(_, count)| *count)
            .sum::<u64>(),
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the census could not be read, so no delivery was stamped this pass"
            );
            return Stamped::default();
        }
    };
    let rows = match store.outstanding(outstanding_total as usize).await {
        Ok(rows) => rows,
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the owed set could not be read, so no delivery was stamped this pass"
            );
            return Stamped::default();
        }
    };
    let mut stamped = Stamped::default();
    for row in &rows {
        if row.delivered_rev.is_some() {
            continue;
        }
        let rev = match carried_by_batch {
            Some(carried) => delivered_revision(&row.identity, deliveries, carried),
            None => {
                // Neither edge can be asked here but one: the batch map is the
                // edge the graph would have named. A row with no delivery under
                // its own id is then a row nothing can say anything about, and
                // counting it keeps it out of the "not delivered" tally.
                let own = delivered_under_its_own_id(&row.identity, deliveries);
                if own.is_none() {
                    stamped.unmeasured += 1;
                }
                own.map(|(_, rev)| rev)
            }
        };
        let Some(rev) = rev else {
            continue;
        };
        match store.record_delivery(&row.identity, rev).await {
            Ok(()) => stamped.recorded += 1,
            Err(e) => warn!(
                change = %row.identity,
                error = %e,
                "change ledger: a delivery could not be recorded, so the row will read as \
                 never delivered until a later pass finds it again"
            ),
        }
    }
    if stamped.recorded > 0 {
        info!(
            recorded = stamped.recorded,
            "change ledger: owed changes a commit on the line names as landed"
        );
    }
    if stamped.unmeasured > 0 {
        warn!(
            unmeasured = stamped.unmeasured,
            "change ledger: the task graph could not be read, so whether a batch delivered these \
             owed changes went unmeasured this pass; a later pass that reads the batch list \
             stamps them from the same sliding window"
        );
    }
    stamped
}

/// What one pass of the delivery stamp managed to say.
#[derive(Default, Debug, PartialEq, Eq)]
struct Stamped {
    /// Deliveries a commit on the line names, written to the account.
    recorded: usize,
    /// Owed rows with no delivery under their own id, in a pass that could not
    /// read the batch list: the graph may hold the hand-over that carried them.
    unmeasured: usize,
}

#[allow(clippy::too_many_arguments)]
async fn dispatch_pass(
    store: &dyn ChangeLedgerStore,
    orchestrator: &Arc<dyn OrchestratorControl>,
    unsettled: &HashMap<ChangeIdentity, UnsettledCheck>,
    pool: Option<&dyn cog_core::LlmPoolStatusSource>,
    carried: Option<PoolVerdict>,
    metrics: Option<&Arc<dyn MetricsBackend>>,
    events: Option<&dyn StateBackend>,
    sources_unread: &[&'static str],
    // The changes the commit log says it landed, by task id. `None` when the
    // log could not be read: delivery is then unmeasured, not zero.
    deliveries: Option<&HashMap<String, String>>,
    // The commits in that same window: how many touched product code, how many
    // of them named a change, how many the account already carries. Read by the
    // caller from the same log, so the delivery cells and these describe one
    // window; `None` when the tree, or the account, could not say.
    commits: Option<CommitWindow>,
    // The firing alerts this pass could read. `None` is "nobody could look",
    // which is a different finding from "nothing is ringing", and the face
    // lifecycle reads it as a second intake of work nobody has a name on.
    alerts: Option<&[cog_core::PersistedAlert]>,
    // The round this process pinned its batch in. `None` is a deployment that
    // publishes no event stream: it hands over whatever is dispatchable, which
    // is the behaviour from before the pin existed. Which one it is is said at
    // start-up, not inferred from a pass that dispatched fewer rows.
    rounds: Option<&dyn RoundEvents>,
) -> Option<PoolVerdict> {
    // The read is bounded by the ledger's own census rather than by a number
    // chosen here, and it has to be that wide because of where pending rows sit
    // in it. A state of `pending` *is* a measurement's result, so those rows are
    // the freshest in a staleness-ordered read, behind every row nothing has
    // looked at; measured on the live ledger, the first fifty outstanding rows
    // were all of them `undecided`. A bound the size of the one this pass
    // measures with would therefore hand over nothing for as long as unmeasured
    // rows remain ahead of them. Taking the whole outstanding set -- both
    // terminal states excluded, the same exclusion the read itself applies, so the
    // bound and the set it bounds stay one definition -- is what makes "the
    // pending set" the thing this reads, and it needs no constant to stay true as
    // the ledger grows.
    let outstanding_total = match store.census().await {
        Ok(census) => census
            .iter()
            .filter(|(state, _)| state.is_outstanding())
            .map(|(_, count)| *count)
            .sum::<u64>(),
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the census could not be read, so this pass handed nothing over"
            );
            return None;
        }
    };
    let mut rows = match store.outstanding(outstanding_total as usize).await {
        Ok(rows) => rows,
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the outstanding set could not be read, so this pass handed \
                 nothing over"
            );
            return None;
        }
    };

    // Read before the delivery stamp below rather than beside the sweep: the
    // stamp is the first reader that needs it, and the graph it comes from is
    // the same one the hand-over later takes.
    //
    // A read that failed hands nothing over. Folded, it would be an empty graph:
    // the hand-over index would hold no generation for any change, so every owed
    // row would be filed again under generation 0 -- an id the store may still
    // hold, which the goal path treats as a fault -- and the sweep would find
    // nothing to close. The same answer the census and the outstanding set
    // already give above, for the same reason.
    let graph_tasks = match orchestrator.get_all_tasks_checked().await {
        Ok(tasks) => tasks,
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the graph could not be read, so this pass handed nothing over"
            );
            return None;
        }
    };
    // Taken off that one reading, for the same reason the index is: what a
    // batch carries is on the tasks this pass already holds.
    let carried_by_batch = carried_handovers(&graph_tasks);

    // Delivery is written before anything is counted, so a change a commit
    // landed since the last pass is in this pass's reading rather than the
    // next one's. Only rows that have never been delivered are written: the
    // account keeps the first sighting, and re-writing the same fact on every
    // pass would be a write that says nothing new.
    if let Some(deliveries) = deliveries {
        let mut recorded = 0usize;
        for row in rows.iter_mut() {
            if row.delivered_rev.is_some() {
                continue;
            }
            let Some(rev) = delivered_revision(&row.identity, deliveries, &carried_by_batch) else {
                continue;
            };
            match store.record_delivery(&row.identity, rev).await {
                Ok(()) => {
                    row.delivered_rev = Some(rev.to_string());
                    recorded += 1;
                }
                Err(e) => warn!(
                    change = %row.identity,
                    error = %e,
                    "change ledger: a delivery could not be recorded, so the row will read as \
                     never delivered until the next pass finds it again"
                ),
            }
        }
        if recorded > 0 {
            info!(
                recorded,
                "change ledger: owed changes a commit on the line names as landed"
            );
        }
    }

    // 定批在这里生效：这一拍下发的，就是开着一轮时钉住的那几条。
    let pending = match rounds {
        Some(rounds) => match pinned_batch(rounds, &rows, dispatchable(&rows, unsettled)).await {
            Ok(pinned) => pinned,
            Err(e) => {
                warn!(
                    error = %e,
                    "change ledger: 这一拍的批次读不出来，这一拍不下发——读不到不是「没有欠着的」"
                );
                return None;
            }
        },
        None => dispatchable(&rows, unsettled),
    };

    // Counted apart from the states because these rows are `pending`: the state
    // line cannot show them, and a pass that quietly stopped handing rows over
    // would otherwise read as a pass with fewer changes owed in it.
    let unmeasurable = rows
        .iter()
        .filter(|row| row.state == ChangeState::Pending)
        .filter(|row| unsettled.contains_key(&row.identity))
        .count();

    // Hand-over rows the account settled since they were filed are closed
    // before anything is handed over, so the queue this pass works on is only
    // work somebody could still do. It reads the graph once per pass, which is
    // the same order of cost as the handover readback below, and it is asked on
    // paused passes too: the account settling a change has nothing to do with
    // whether an upstream can serve the ones still owed.
    //
    // Every row the account still holds as outstanding is excluded by identity
    // before anything is looked up, so the per-row reads grow with the number of
    // changes that settled, not with the size of the queue.
    //
    // The graph is read once and both readers below take that reading: the
    // sweep that closes settled rows and the index the hand-over decision
    // consults. They were two full reads of the same table, and the second one
    // is new -- the hand-over used to ask the graph per row and per generation
    // instead, which is one lookup for every slot a change could have been filed
    // under, on every pass, over the whole queue.
    let owed: HashSet<ChangeIdentity> = rows.iter().map(|row| row.identity.clone()).collect();
    let closed = close_settled_dispatch_rows(orchestrator, &graph_tasks, store, &owed).await;
    let mut handovers = HandoverIndex::read(&graph_tasks);
    if closed.moved_anything() {
        info!("change ledger: {}", closed.line());
    }
    // Said on its own because it is the opposite case: a decomposition that lost
    // its binding has nothing to close, so the pass that would otherwise stay
    // quiet is exactly the pass this reading exists for. A count that only
    // reached the log when something else moved would be invisible for as long
    // as the break was the only thing happening.
    if closed.unanswered > 0 {
        warn!(
            unanswered = closed.unanswered,
            "change ledger: work under a hand-over project never said which change it owes -- \
             either a decomposition dropped the binding or whatever minted the row has not \
             declared that it owes none"
        );
    }

    // Three cases, and the middle one is why this is not one call to
    // `pool_verdict`: no source published at all, a snapshot that says the pool
    // is sick or well, and a source that is published and answers nothing this
    // pass. The last one is not a verdict about the pool -- both halves of the
    // signal roll with every deployment, so an unanswered read is an ordinary
    // sight during a rollout -- and taking it as a healthy pool is what hands a
    // whole batch over blind, measured: one such tick handed 133 rows to a pool
    // whose next request came back refused. The posture the last real read put
    // dispatch in is the answer, and the reading column says plainly that this
    // pass read nothing, so "handed over blind" stays distinguishable from
    // "handed over behind a healthy pool". A pass with nothing to carry over is
    // the first pass after a start, and it proceeds as it always did.
    let now = now_unix();
    let snapshot = match pool {
        Some(source) => source.status().await,
        None => None,
    };
    let verdict = match pool {
        None => pool_verdict(None, now, CHANGE_LEDGER_PASS_INTERVAL.as_secs()),
        Some(_) => match snapshot.as_ref() {
            Some(status) => pool_verdict(Some(status), now, CHANGE_LEDGER_PASS_INTERVAL.as_secs()),
            None => match carried.filter(|posture| posture.reading != PoolReading::Absent) {
                Some(posture) => PoolVerdict {
                    reading: PoolReading::Absent,
                    ..posture
                },
                None => pool_verdict(None, now, CHANGE_LEDGER_PASS_INTERVAL.as_secs()),
            },
        },
    };

    // A pass whose tasks could only fail is not a pass: no configured upstream
    // can serve a request, so every task handed over now is work that will come
    // back with the pool's own error and leave the change exactly as owed as it
    // was. The handover stops, and the stop is written down where it survives
    // the process -- a pending set that nothing is acting on reads the same as a
    // pending set nobody has reached yet, which is how a whole day of dispatch
    // could land on a dead pool without the account saying so.
    //
    // The classification below runs either way. What the pause withholds is the
    // handover, and only the handover: whether a task already holds a row, and
    // whether the environment has already killed one, are answers that come from
    // the graph and are not the pool's to give. A pass that wrote zeros for
    // every count but `pending` on exactly the passes it exists to describe
    // would be a reading face that is blind where it is read.
    let pausing = verdict.decision == DispatchDecision::PausedLlmPoolUnavailable;

    // Written on the pass's own verdict rather than inside the row loop: the
    // block is a statement about the queue, and the loop's `continue`s skip rows
    // for reasons that have nothing to do with the pool. Without this write the
    // only record of the pause is the pass table, and nobody reads a pass table
    // to decide whether one change should be chased: a row waiting for an
    // upstream that is down and a row nobody has reached read identically on the
    // account, while the two want different actions. The clear runs on every
    // pass that could hand work over -- the same statement that proves the pool
    // serves is the one that releases the wait.
    match if pausing {
        store.stamp_pool_block(POOL_BLOCK_CONDITION).await
    } else {
        store.clear_pool_block().await
    } {
        Ok(0) => {}
        Ok(rows) if pausing => info!(
            rows,
            "change ledger: the outstanding queue is marked as waiting on the pool"
        ),
        Ok(rows) => info!(
            rows,
            "change ledger: the pool serves again, the wait on it is cleared"
        ),
        Err(e) => warn!(
            error = %e,
            "change ledger: the blocked columns could not be written, so the account \
             reads as though nothing were waiting on the pool"
        ),
    }

    // Read what the writes above left on the rows, and publish it.
    //
    // The stamp outlives the pass that made it -- it is cleared by the next pass
    // that can hand work over -- so the queue can come out of a pause carrying
    // rows nobody is going to release: a pass that died before the clear, or one
    // whose clear failed with nothing left to retry it. Every other reading about
    // the pool is the pool's own, and it goes green the moment the pool serves,
    // which is exactly when a stranded stamp stops being visible anywhere else.
    // The rows are the only witness to it, and this is where they are asked.
    //
    // Asked on every pass, including the paused ones: the question is how long
    // the queue has been stamped, not what this pass decided about it. A store
    // that cannot answer publishes nothing rather than zero -- the previous value
    // stands and the log says why, because a zero here means "the queue is free"
    // and replacing a real wait with that is the one mistake this reading exists
    // to prevent.
    let pool_wait: Option<PoolWait> = match store.pool_wait().await {
        Ok(wait) => Some(wait),
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: what the outstanding queue is still waiting on the pool \
                 for could not be read"
            );
            None
        }
    };
    if let Some(wait) = pool_wait {
        info!(
            rows = wait.rows,
            oldest_seconds = wait.oldest_seconds,
            "change ledger: outstanding rows stamped as waiting on the pool"
        );
        if let Some(metrics) = metrics {
            for (name, value, what) in [
                (
                    metric_names::CHANGE_DISPATCH_POOL_BLOCKED_ROWS,
                    wait.rows as f64,
                    "how many rows are stamped as waiting on the pool",
                ),
                (
                    metric_names::CHANGE_DISPATCH_POOL_BLOCKED_OLDEST_SECONDS,
                    wait.oldest_seconds.unwrap_or(0) as f64,
                    "how long the oldest of them has been waiting",
                ),
            ] {
                if let Err(e) = metrics.record_gauge(name, value, HashMap::new()).await {
                    warn!(error = %e, "change ledger: {what} could not be published");
                }
            }
        }
    }

    // The batch this pass may hand over: the tick's own ceiling, lowered by what
    // the window left when the snapshot measured one. Derived once, from the same
    // verdict the pass writes down, so the row and the batch cannot disagree about
    // which window they were sized against.
    let bound = handovers_for_this_pass(&verdict, HANDOVERS_PER_PASS);
    let handover_budget = bound.budget;
    // The reason is logged because three of these five branches return the
    // ceiling: without it, a pass that could derive no bound at all (a degraded
    // pool, or a ledger too thin to price a job) is indistinguishable from one
    // whose window simply pays for more than a pass carries.
    info!(
        handover_budget,
        bound_reason = bound.reason,
        pending = pending.len(),
        pool_size = verdict.pool_size,
        decision = verdict.decision.as_str(),
        "change ledger: dispatch batch"
    );

    let rearm_limit = dispatch_rearm_limit();
    let mut counts = TickCounts {
        // Owed and delivered: the diff reached the line while the claim the row
        // makes is still not true of the tree. An annotation over the outcomes
        // counted below rather than one of them -- the row is still owed -- and
        // the only reading that separates "nobody finished it" from "it went in
        // and did not do what it said".
        delivered: pending
            .iter()
            .filter(|row| row.delivered_rev.is_some())
            .count(),
        ..TickCounts::default()
    };
    let mut readback = HandoverCensus::default();
    // One task per project, holding the rows this pass would otherwise have
    // filed one at a time. Filled by the loop below, submitted after it.
    let mut batches: Vec<HandoverBatch> = Vec::new();
    // The batch size is recomputed every pass from the graph this pass already
    // holds -- the completed batches and the ones a generation refused -- and
    // the answer is published whether or not it moved. A number that only
    // reached the reading face when it changed would leave a stopped loop and a
    // quiet graph as the same flat line.
    let (rows_per_batch, rows_per_batch_source) = batch_size_for_this_pass(&graph_tasks, now);
    crate::observable::rows_per_handover_observable().record(rows_per_batch, rows_per_batch_source);
    // Hand-overs this pass may take back so their rows can be batched, and how
    // many rows each project could still put in a batch -- both read off the
    // snapshot the pass already took, so neither costs a lookup.
    //
    // How many rows may be taken back is the pass's own hand-over bound: a row
    // released is a row this pass may carry, and one it may not carry is a
    // write that buys nothing until a later pass. The bound follows the pool, so
    // a paused pass takes back nothing and a shrunk one takes back less. Zero
    // budget means zero folds -- there is no batch waiting for a released row.
    let foldable = foldable_handovers(&graph_tasks);
    let rows_free = rows_a_batch_could_take(&pending, &handovers, &foldable);
    let mut folded = 0usize;
    for row in &pending {
        // What the change's handovers left behind, read before anything is
        // decided about the row: this is a reading of the event stream, and it
        // is asked either way -- a pass that decided to hand nothing over still
        // read the same set, and a reading face that went blind on exactly the
        // passes it exists to describe would be the fault this whole loop is
        // written against.
        if let Some(backend) = events {
            match read_handover_products(backend, &row.identity).await {
                Ok(found) => readback.absorb(&found),
                Err(e) => {
                    readback.unreadable += 1;
                    warn!(
                        change = %row.identity,
                        error = %e,
                        "change ledger: a change's handovers could not be read back, so this \
                         pass cannot say what it produced"
                    );
                }
            }
        }
        // The reading the index already holds answers the question for every
        // row something is working on, which is most of the queue most of the
        // time. Only the rows that need the generation walk -- nothing holds
        // them, or what holds them died -- ask the graph again.
        let held = match handovers.held(&row.identity) {
            Some(handover @ (Handover::InFlight | Handover::Completed)) => Some(handover),
            _ => None,
        };
        // A row a task has spoken for is not this pass's to hand over -- unless
        // that task has never started and carries nothing but this row. Taking
        // the row back costs one cancellation and buys a batch; leaving it alone
        // buys nothing and keeps the one-row task the queue is already full of.
        // See [`foldable_handovers`].
        let held = match held {
            Some(Handover::InFlight)
                if !pausing
                    && folded < handover_budget
                    && foldable.contains_key(&row.identity)
                    && rows_free
                        .get(&dispatch_project_key(row))
                        .copied()
                        .unwrap_or(0)
                        > 1 =>
            {
                let task_id = foldable[&row.identity].clone();
                if fold_handover(orchestrator, &task_id, &row.identity).await {
                    handovers.released(&row.identity);
                    folded += 1;
                    None
                } else {
                    Some(Handover::InFlight)
                }
            }
            other => other,
        };
        let owed = match held {
            Some(handover) => Ok(Owed::Held(handover)),
            None => owed_row(orchestrator, row, rearm_limit).await,
        };
        // Owed, no task known to hold it, and this pass does not hand it over:
        // that is the row fact `held_back` states, and the warn is what says
        // this pass's reason was a read rather than a decision. Handing it over
        // blind is the move the generation walk exists to prevent -- under an
        // id the store may still hold, the goal path raises every pass.
        let owed = match owed {
            Ok(owed) => owed,
            Err(e) => {
                counts.held_back += 1;
                warn!(
                    change = %row.identity,
                    error = %e,
                    "change ledger: the graph could not be read for this row, so it is left \
                     owed rather than handed over under an id something may still hold"
                );
                continue;
            }
        };
        match owed {
            Owed::Held(Handover::DeadEnvironment) => counts.dead_environment += 1,
            Owed::Held(_) => counts.already += 1,
            Owed::NoTask { generation } => {
                if pausing {
                    // Owed, held by no task, and not handed over because this
                    // pass decided to hand nothing over. Not `failed`: nothing
                    // was attempted, and a refusal the pool never gave is not
                    // this change's answer.
                    counts.held_back += 1;
                    continue;
                }
                // Gathered, not submitted: the rows of one project go out as one
                // task. The batch is assembled here and flushed after the loop,
                // because the slice's bound is on rows and a batch's size is
                // only known once the rows are in it.
                //
                // Left, not skipped over when the slice is spent: the loop runs
                // to the end so the census of what the handovers left behind
                // stays a reading of the whole set on every pass, which is what
                // it says it is.
                let mut placed = false;
                for batch in batches.iter_mut() {
                    if batch.offer(row, generation, rows_per_batch) {
                        placed = true;
                        break;
                    }
                }
                if !placed {
                    batches.push(HandoverBatch::new(row, generation));
                }
            }
        }
    }

    let mut tasks_submitted = 0usize;
    for batch in batches {
        let rows = batch.rows;
        // The slice is measured in rows, because that is what the pool bound
        // says: how many changes one pass may start. A batch that does not fit
        // what is left of it waits for the next pass rather than being cut --
        // cutting it would hand over a change nobody wrote the goal for.
        if counts.submitted + rows.len() > handover_budget {
            counts.held_back += rows.len();
            continue;
        }
        if batch.generation > 0 {
            counts.rearmed += rows.len();
        }
        let goal = dispatch_goal_for(&rows);
        let task = dispatch_task(&rows, batch.generation);
        let root = dispatch_project_root_for(&batch.project);
        match orchestrator.submit_goal_auto(&goal, vec![root, task]).await {
            Ok(_) => {
                counts.submitted += rows.len();
                tasks_submitted += 1;
            }
            Err(e) => {
                counts.failed += rows.len();
                warn!(
                    changes = rows.len(),
                    project = %batch.project,
                    error = %e,
                    "change ledger: changes still owed could not be handed over"
                );
            }
        }
    }

    if pausing {
        warn!(
            pending = pending.len(),
            unmeasurable,
            held_back = counts.held_back,
            already_handed_over = counts.already,
            already_dead_environment = counts.dead_environment,
            // Owed, delivered by a commit, and still not true of the tree: the
            // gap between the diff going in and the claim it makes holding.
            delivered = counts.delivered,
            handovers_on_record = readback.events,
            handovers_with_product = readback.products,
            handovers_unreadable = readback.unreadable,
            resume_at_unix = verdict.resume_at_unix,
            evidenced_recovery_unix = verdict.evidenced_recovery_unix,
            quota_window_secs = verdict.quota_window_secs,
            upstreams = snapshot
                .as_ref()
                .map(|status| status.unavailable_upstreams.join(","))
                .unwrap_or_default(),
            "change ledger: no configured upstream can serve, so this pass handed nothing over"
        );
    } else {
        info!(
            pending = pending.len(),
            // Rows handed over, and the tasks that carry them: an annotation
            // rather than a second outcome, because the pass's arithmetic is
            // over rows and one task can carry several. A reader that saw only
            // the row count would read a batch as the same price as a batch of
            // one, which is the thing this pass changed.
            submitted = counts.submitted,
            tasks_submitted,
            held_back = counts.held_back,
            rearmed = counts.rearmed,
            // Hand-overs taken back this pass because they had never started and
            // held one row each: the queue's shape, not an outcome. Rows that
            // went out because of it are in `submitted` and `rearmed`.
            folded,
            already_handed_over = counts.already,
            already_dead_environment = counts.dead_environment,
            delivered = counts.delivered,
            failed = counts.failed,
            unmeasurable,
            handovers_on_record = readback.events,
            handovers_with_product = readback.products,
            handovers_unreadable = readback.unreadable,
            pool = verdict.reading.as_str(),
            // The batch size this pass gathered at and which input set chose
            // it, so a reader of this line can tell a pinned number from one
            // the graph's own batches just measured.
            rows_per_handover = rows_per_batch,
            rows_per_handover_source = rows_per_batch_source,
            not_handed_over = %held_back_summary(&rows),
            "change ledger: handed this pass's slice of the pending set to the goal path"
        );
    }
    record_dispatch_state(
        store,
        &**orchestrator,
        metrics,
        &verdict,
        pending.len(),
        unmeasurable,
        &counts,
        sources_unread,
        // `None`, not zero, when the log could not be read: a failed read is
        // not a pass that found nothing delivered.
        deliveries.map(|_| counts.delivered as u64),
        commits,
        alerts,
    )
    .await;
    // The readback is published from here rather than from the row's own state:
    // it is a reading of the event stream and not a column of the account's
    // dispatch row, and giving the row columns it does not need would make the
    // account carry a second copy of something the stream already answers. The
    // two families name the same metric and are written from the same pass, so a
    // reader that selects by name still sees one tick.
    publish_handover_readback(metrics, &readback).await;

    // The write windows are read once per pass, beside the ledger's own
    // reading: the face that owes them has no other producer, and the pass is
    // the only loop that runs on this account's clock. A store with no window
    // table, and a read that failed, both publish nothing -- what the face must
    // never see is "no window is approved" standing in for "nobody looked".
    let windows = store.write_windows().await;
    if let Err(e) = &windows {
        warn!(
            error = %e,
            "change ledger: the write windows could not be read, so the writing face's reading \
             is absent this pass rather than zero"
        );
    }
    match write_window_reading_from(&windows, Utc::now()) {
        Some(reading) => publish_write_windows(metrics, &reading).await,
        None => debug!(
            "change ledger: this store answered no write windows, so no window reading was \
             published -- an absent cell, not a zero"
        ),
    }

    // Back to the loop, which keeps it for the next pass's empty read. Handed
    // back only when the pool was actually read: an `absent` verdict carried
    // forward would be the posture of a pass that knew nothing, which is the
    // thing being fixed.
    (verdict.reading != PoolReading::Absent).then_some(verdict)
}

/// The owed rows one project hands over as one task.
///
/// Assembled in the pass's own order -- the priority order the queue is read in
/// -- so the batch's first row is the most urgent one it holds, which is the row
/// whose change gives the task its id. A batch stops at [`ROWS_PER_HANDOVER`]:
/// past that the change one generation has to write gets longer than a
/// generation can write, and the whole batch comes back refused.
#[derive(Debug)]
struct HandoverBatch {
    project: String,
    rows: Vec<ChangeLedgerRow>,
    /// The highest generation among the rows it carries. A batch that re-arms
    /// goes out under the furthest slot any of its rows had spent, because the
    /// generation is what keeps a re-made handover from colliding with the task
    /// the previous attempt left on the graph.
    generation: u32,
}

impl HandoverBatch {
    fn new(row: &ChangeLedgerRow, generation: u32) -> Self {
        Self {
            project: dispatch_project_key(row),
            rows: vec![row.clone()],
            generation,
        }
    }

    /// Whether this row fits the batch, and if so put it in.
    ///
    /// `false` for a different project or a full batch: the caller opens the
    /// next one. Stated as one predicate so the two refusals cannot drift into
    /// "a batch of two projects", which would file work under the wrong
    /// project's anchor.
    fn offer(&mut self, row: &ChangeLedgerRow, generation: u32, cap: usize) -> bool {
        if self.project != dispatch_project_key(row) || self.rows.len() >= cap {
            return false;
        }
        self.push(row, generation);
        true
    }

    fn push(&mut self, row: &ChangeLedgerRow, generation: u32) {
        self.rows.push(row.clone());
        self.generation = self.generation.max(generation);
    }
}

/// Which change the graph is already working on, read once per pass.
///
/// The hand-over decision used to ask the graph per row, once for every
/// generation a change could have been filed under: on a queue of two thousand
/// rows that is thousands of lookups a pass to answer a question the pass had
/// already read the answer to. This holds that reading instead, keyed by the
/// change it is about rather than by the task id, because a batch's id is
/// derived from its first row and a lookup by identity is the only one that
/// finds the other rows of a batch.
struct HandoverIndex {
    held: HashMap<ChangeIdentity, Handover>,
}

impl HandoverIndex {
    fn read(tasks: &[Task]) -> Self {
        let mut held: HashMap<ChangeIdentity, Handover> = HashMap::new();
        for task in tasks {
            if !matches!(&task.task_type, TaskType::Custom(kind) if kind == DISPATCH_TASK_KIND) {
                continue;
            }
            let handover = classify_handover(task);
            for identity in dispatched_identities(task) {
                // A live task outranks a dead one: a change that was handed over
                // again after an environment refusal has both on the graph, and
                // the dead one must not read as the answer.
                if !matches!(
                    held.get(&identity),
                    Some(Handover::InFlight | Handover::Completed)
                ) {
                    held.insert(identity, handover);
                }
            }
        }
        Self { held }
    }

    fn held(&self, identity: &ChangeIdentity) -> Option<Handover> {
        self.held.get(identity).copied()
    }

    /// Drop what a task in flight was holding, once that task has been let go.
    ///
    /// Only the in-flight answer is dropped. A finished answer is one the index
    /// only ever holds in place of an in-flight one (`read` refuses to overwrite
    /// either with the other), and taking that one away would hand over work
    /// that has already been done. What is left after the drop is answered by
    /// [`owed_row`], which walks the generations on the graph itself.
    fn released(&mut self, identity: &ChangeIdentity) {
        if matches!(self.held.get(identity), Some(Handover::InFlight)) {
            self.held.remove(identity);
        }
    }
}

/// What one owed row's graph row says about it.
///
/// Two answers, and every row read reaches exactly one of them: that is what
/// makes the pass's counts add up to the set it read, whichever way the pass
/// went. A pass that hands nothing over is not a pass that found nothing.
enum Owed {
    /// A task holds the row, and its own row says what became of the change.
    Held(Handover),
    /// No task holds it: this is the generation its handover goes out under.
    NoTask { generation: u32 },
}

/// Whether a task holds this owed row, and the generation the handover goes out
/// under when none does.
///
/// The graph is read before the submission rather than the submission's answer
/// being read after it: the goal path treats a repeated id as a fault, so a pass
/// that submitted blind would leave a line saying the handover failed while the
/// change was in fact handed over. What is read is the row and not its presence:
/// a change whose last handover the environment returned is still owed, and the
/// id it already holds would otherwise read as work in progress for the rest of
/// the account's life. The generation the handover goes out under is the first
/// slot the graph does not hold.
async fn owed_row(
    orchestrator: &Arc<dyn OrchestratorControl>,
    row: &ChangeLedgerRow,
    rearm_limit: u32,
) -> SFResult<Owed> {
    let mut generation = 0u32;
    while generation <= rearm_limit {
        let id = dispatch_task_id(&row.identity, generation);
        // A read that failed is not "no row holds this generation": the walk
        // would stop here and the row would be handed over under an id the
        // store may still hold, which the goal path treats as a fault. The
        // caller counts the row as owed-and-not-handed-over and says why.
        let task = match orchestrator.get_task_checked(&id).await {
            Ok(task) => task,
            Err(e) => return Err(e),
        };
        let Some(task) = task else {
            break;
        };
        match classify_handover(&task) {
            // An environment's refusal is not this change's answer, so the next
            // generation is where its handover goes -- unless the budget is
            // spent, and then the change is left owed and named instead of
            // re-filed forever.
            Handover::DeadEnvironment if generation < rearm_limit => generation += 1,
            // A row this loop closed because the account had already settled the
            // change says nothing about the work: it never ran. A landed row
            // that stops being true -- a regression, a decision taken back --
            // comes back owed, and counting the closed hand-over as this
            // change's answer would leave the reopened row reading as "already
            // handed over" for the rest of the account's life. The next
            // generation is where it goes, like an environment refusal.
            // A hand-over the loop let go to batch its row never ran either, so
            // it is not an answer about the change: the next generation is
            // where the row goes, and the pass that folded it files it there in
            // the same breath. Reading it as the change's answer would put the
            // row down as "already handed over" forever, which is the shape
            // this whole exception exists to avoid.
            Handover::DeadWork
                if generation < rearm_limit
                    && (closed_as_settled(&task) || folded_for_batching(&task)) =>
            {
                generation += 1
            }
            verdict => return Ok(Owed::Held(verdict)),
        }
    }
    Ok(Owed::NoTask { generation })
}

/// One pass's own counts, as the account records them and the reading face
/// publishes them.
///
/// The fields are the columns of one row of the dispatch table and the cells of
/// one tick of the metric store, and they are one struct so the two cannot
/// drift: a count added here is added to both or to neither. `rearmed` is the
/// one that is an annotation rather than an outcome -- a row re-armed and then
/// submitted is in both numbers -- so the pass's arithmetic is `submitted +
/// already + failed + dead_environment + held_back == pending`, with
/// `unmeasurable` counted separately because those rows were never in the
/// dispatched set to begin with.
///
/// `held_back` is the one count with two causes: a pass with no upstream that
/// can serve hands nothing over at all, and a pass that has already handed over
/// [`HANDOVERS_PER_PASS`] rows leaves the rest to a later one. The fact about
/// the row is the same either way -- owed, no task holds it, and this pass did
/// not hand it over -- and which of the two it was is the pass's verdict rather
/// than its count, since a paused pass submits nothing at all: a pass that
/// submitted and still has rows left is one whose slice was spent. Keeping both
/// in one cell is also what keeps the arithmetic above an equality. A cell added
/// to absorb what the bound left behind, without being subtracted from the same
/// sum, would put the reading a reader already takes off this row -- owed minus
/// everything accounted for -- off zero, and that line sitting at zero is what
/// catches a pass that lost track of rows.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct TickCounts {
    submitted: usize,
    already: usize,
    dead_environment: usize,
    held_back: usize,
    rearmed: usize,
    failed: usize,
    /// Owed rows a commit on the line claims to have landed. An annotation over
    /// the outcomes above, not one of them: the row is still owed until its
    /// check measures true, and delivery is the separate fact that its diff
    /// reached the line.
    delivered: usize,
}

/// What one pass read back off the set it handed over.
///
/// Counted over the same rows the counts above are counted over, and in the same
/// pass, so the two readings are about one set: `events` is how many owed changes
/// still have their handovers in the stream, `products` how many of those left a
/// deliverable, and `unreadable` how many the pass could not read at all. The
/// third one is not a nicety -- without it a read that failed and a run that
/// produced nothing are the same two numbers, which is the confusion this whole
/// reading exists to end.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct HandoverCensus {
    events: usize,
    products: usize,
    unreadable: usize,
}

impl HandoverCensus {
    /// Count one change's handovers into the pass's totals.
    ///
    /// One row per change, so the entries add: a change with handovers and
    /// without a deliverable is counted in the first number only, and that is
    /// the difference between the two that a reader subtracts.
    fn absorb(&mut self, readback: &HandoverReadback) {
        if !readback.generations.is_empty() {
            self.events += 1;
        }
        if readback.product.is_some() {
            self.products += 1;
        }
    }
}

/// The names the per-pass counts are published under.
///
/// A closed set, so a reader counts cells rather than parsing names, and the
/// order here is the order they are written in. The values are the account's own
/// numbers, taken after they were computed and before they were written -- the
/// same ones, not a second computation of them.
///
/// This is one half of the metric's label set and [`HandoverReadout`] is the
/// other: these are what the pass did with the set it read, and those are what
/// the handovers had left behind when it read them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DispatchReadout {
    Pending,
    Submitted,
    Already,
    Failed,
    DeadEnvironment,
    HeldBack,
    Rearmed,
    Unmeasurable,
    /// The size of the ledger's pending set as the ledger holds it, which is
    /// `pending` and `unmeasurable` together: the two cells the pass splits that
    /// set into by whether it could measure each row this tick. It is a cell of
    /// its own rather than something a reader adds up because the sum is only
    /// the ledger's number while both halves stay published -- and the face that
    /// owes the reading asks for the account's own count, not for a validation
    /// of the pass's arithmetic.
    LedgerPending,
    /// How many rows are owed at each band, from the whole owed set rather than
    /// from this pass's slice -- like [`DispatchReadout::LedgerPending`], an
    /// account-level count carried in the same family because it is read at the
    /// same tick about the same set.
    ///
    /// Five cells rather than one cell with a band label: the family's label set
    /// is the readout, and a second label whose value is which band the count is
    /// about would make the series identity depend on the reading's subject.
    ///
    /// These are the cells that make the band order visible. The pass hands out
    /// the highest band it holds, so a P0 that stays owed across passes reads as
    /// a number that is not falling while the rest of the set moves -- which is
    /// the only shape in which "the urgent work is not getting through" is
    /// sayable without watching individual rows.
    OwedP0,
    OwedP1,
    OwedP2,
    OwedP3,
    OwedUnstated,
    /// How many rows the account holds in each state, from its own census
    /// rather than from this pass's slice.
    ///
    /// Two cells, because the account has two states. `state_pending` is the
    /// whole owed set as the account holds it -- it has to equal
    /// `change_ledger_pending`, and that equality is the reading: the pass's own
    /// split and the account's census counting the same rows. `state_landed` is
    /// the complement. When the account still had six states these cells were the
    /// only place a row held as `undecided` showed up at all; that hole is closed
    /// by there being no such state -- such a row is pending, and it is in the
    /// pass's columns with the reason it is stuck. What the census still splits
    /// out -- rows judged out of the account, rows nothing could measure -- rides
    /// on the face census by reason, not on this cell.
    StatePending,
    StateLanded,
    /// The demand side of the same loop: how many of the declarations the
    /// intake holds have been answered by a landing, and how many are still
    /// owed.
    ///
    /// Every other cell here answers "what does the account still owe". These
    /// two are the only place the platform says whether the work it was asked
    /// for was actually done, and they are read from the intake joined to the
    /// account rather than from this pass's slice: a demand is answered by a
    /// measurement that may have happened many passes ago, on a row this pass
    /// never looked at.
    ///
    /// They are cells of this metric because they are the closure of the same
    /// set: `state_pending` falling while `demand_satisfied` does not move is
    /// the shape of a ledger that is emptying itself by retiring rows, which is
    /// the reading these two exist to make visible.
    DemandSatisfied,
    DemandOwed,
    /// The tree's own account of what reached it: how many commits in the
    /// landing window touched product code, and how many of those named a change
    /// in their body.
    ///
    /// Read from the window the delivery reading uses, and beside it, because
    /// these answer the question the delivery cells cannot: a delivery says a
    /// commit named a change the ledger already holds, and a commit that named
    /// nothing reaches the tree and leaves the account untouched -- no delivery
    /// to miss, no row to settle, nothing that fails anywhere. That silence is
    /// what these two cells make countable. Split rather than published as one
    /// "unaccounted" number because the window slides: the plain difference is
    /// only meaningful next to the count it was taken from.
    CommitsInWindow,
    CommitsTrailered,
    /// How many of those commits the account carries a row for -- a landing
    /// wrote the revision back, or a document named the commit as its source.
    ///
    /// The third side of the same window, and the only one read from the
    /// account rather than from the tree. It exists because the other two can
    /// only say whether the commit *said* what it was: a commit declared from
    /// its diff names no change in its body and is accountable all the same, and
    /// a commit that names one is not accountable until the landing writes the
    /// revision back. Read from outside the process this is the one cell a
    /// reader had to take by hand over the database; it is a product reading now.
    CommitsClaimed,
    /// What the account is holding in front of the rest of itself: how many
    /// changes a commit delivered while the account still owes them, and how
    /// many other rows are measured at a revision one of them delivered.
    ///
    /// The ordering half of the account. A band says what a document asked for;
    /// this says what the line is actually carrying, which is the one quantity
    /// that can move a change to the front without anybody stating that it is
    /// urgent. `held_landings` alone cannot say whether one change is holding
    /// one row or the whole owed set, and `blocking_rows` alone cannot say how
    /// much is behind them, so the pair is the reading.
    BlockingRows,
    HeldLandings,
    /// Rows whose documents name more than one face. The folded `block` column
    /// answers `none` both for "nobody named a face" and for "the documents
    /// disagree", so this cell is what keeps the second from reading as the
    /// first.
    BlockConflicts,
}

impl DispatchReadout {
    const ALL: &'static [DispatchReadout] = &[
        DispatchReadout::Pending,
        DispatchReadout::Submitted,
        DispatchReadout::Already,
        DispatchReadout::Failed,
        DispatchReadout::DeadEnvironment,
        DispatchReadout::HeldBack,
        DispatchReadout::Rearmed,
        DispatchReadout::Unmeasurable,
        DispatchReadout::LedgerPending,
        DispatchReadout::OwedP0,
        DispatchReadout::OwedP1,
        DispatchReadout::OwedP2,
        DispatchReadout::OwedP3,
        DispatchReadout::OwedUnstated,
        DispatchReadout::StatePending,
        DispatchReadout::StateLanded,
        DispatchReadout::DemandSatisfied,
        DispatchReadout::DemandOwed,
        DispatchReadout::CommitsInWindow,
        DispatchReadout::CommitsTrailered,
        DispatchReadout::CommitsClaimed,
        DispatchReadout::BlockingRows,
        DispatchReadout::HeldLandings,
        DispatchReadout::BlockConflicts,
    ];

    /// The band a count cell is about, for the five that are about one.
    ///
    /// `None` for every other cell, which is how the publish loop tells the two
    /// kinds of value apart without a second list.
    fn band(self) -> Option<ChangePriority> {
        match self {
            DispatchReadout::OwedP0 => Some(ChangePriority::P0),
            DispatchReadout::OwedP1 => Some(ChangePriority::P1),
            DispatchReadout::OwedP2 => Some(ChangePriority::P2),
            DispatchReadout::OwedP3 => Some(ChangePriority::P3),
            DispatchReadout::OwedUnstated => Some(ChangePriority::Unstated),
            _ => None,
        }
    }

    /// The state a census cell is about, for the ones that are about one.
    ///
    /// Separate from [`Self::band`] because the two axes cross: the bands
    /// partition the owed set and the states partition the whole account, and
    /// the point of publishing both is that a reader can see the two partitions
    /// are of the same set.
    fn state(self) -> Option<ChangeState> {
        match self {
            DispatchReadout::StatePending => Some(ChangeState::Pending),
            DispatchReadout::StateLanded => Some(ChangeState::Landed),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Submitted => "submitted",
            Self::Already => "already",
            Self::Failed => "failed",
            Self::DeadEnvironment => "dead_environment",
            Self::HeldBack => "held_back",
            Self::Rearmed => "rearmed",
            Self::Unmeasurable => "unmeasurable",
            Self::LedgerPending => "change_ledger_pending",
            Self::OwedP0 => "owed_p0",
            Self::OwedP1 => "owed_p1",
            Self::OwedP2 => "owed_p2",
            Self::OwedP3 => "owed_p3",
            Self::OwedUnstated => "owed_unstated",
            Self::StatePending => "state_pending",
            Self::StateLanded => "state_landed",
            Self::DemandSatisfied => "demand_satisfied",
            Self::DemandOwed => "demand_owed",
            Self::CommitsInWindow => "commits_in_window",
            Self::CommitsTrailered => "commits_trailered",
            Self::CommitsClaimed => "commits_claimed",
            Self::BlockingRows => "blocking_rows",
            Self::HeldLandings => "held_landings",
            Self::BlockConflicts => "block_conflicts",
        }
    }
}

/// Publish one pass's counts, one cell per readout.
///
/// The readout is the whole label set, and the pass's own answer to why the tick
/// looks the way it does is a family of its own -- [`publish_dispatch_verdict`].
/// It used to be two more labels here, so that a count and its reason were one
/// series, and that is the shape a gauge cannot carry: a label whose value
/// changes with the tick is not part of a series' identity, and the store keeps
/// the newest row of every label set it has ever held and exempts it from its
/// own sweep, so every combination a pass ever reached stayed behind as its last
/// value and was served for ever. A combination nothing produces any more then
/// read as a live count -- and the panel's `max` across label sets preferred it
/// whenever it was the larger of the two, which for a count that falls to zero
/// is every time it matters. The same reasoning, and the same repair, as the
/// verdict's own family: enumerate a closed set under a fixed key set and write
/// every cell, rather than let the value move the key.
///
/// A failure to publish is raised and not fatal, for the reason a failure to
/// record the row is: the pass already happened, and a loop that gave up the
/// handover because the reading face was closed would trade the working half for
/// the recorded half.
async fn publish_dispatch_rows(
    metrics: Option<&Arc<dyn MetricsBackend>>,
    state: &DispatchState,
    owed: Option<&[(ChangePriority, usize)]>,
    census: Option<&[(ChangeState, u64)]>,
    demand: Option<DemandClosure>,
    blocking: Option<BlockingSurface>,
    // The three counts off the same window as the deliveries. `None` when the
    // window, or the account's answer about it, could not be read: not writing
    // the cells leaves the last read visible with its timestamp, which is a
    // known earlier tick -- writing zeros would say the tree's whole window
    // answered to the account.
    commits: Option<CommitWindow>,
) {
    let Some(metrics) = metrics else {
        return;
    };
    for readout in DispatchReadout::ALL {
        let value = match readout {
            DispatchReadout::Pending => state.pending,
            DispatchReadout::Submitted => state.submitted,
            DispatchReadout::Already => state.already,
            DispatchReadout::Failed => state.failed,
            DispatchReadout::DeadEnvironment => state.dead_environment,
            DispatchReadout::HeldBack => state.held_back,
            DispatchReadout::Rearmed => state.rearmed,
            DispatchReadout::Unmeasurable => state.unmeasurable,
            DispatchReadout::LedgerPending => state.pending + state.unmeasurable,
            // Both cells or neither. A store that cannot answer publishes
            // nothing for either, because a satisfied count without the owed
            // one cannot be read: the pair is the reading, and half of it would
            // let a dashboard show demands being answered while the unpaid
            // remainder it is to be judged against is missing.
            DispatchReadout::DemandSatisfied | DispatchReadout::DemandOwed => {
                let Some(closure) = demand else {
                    continue;
                };
                if matches!(readout, DispatchReadout::DemandSatisfied) {
                    closure.satisfied
                } else {
                    closure.owed
                }
            }
            // All three or none, for the reason the demand pair gives: a
            // "held landings" count with no "holding rows" beside it cannot be
            // read as anything, and a conflict count taken from a store that
            // could not answer would say the documents agree.
            DispatchReadout::CommitsInWindow
            | DispatchReadout::CommitsTrailered
            | DispatchReadout::CommitsClaimed => {
                let Some(window) = commits else {
                    continue;
                };
                let count = match readout {
                    DispatchReadout::CommitsInWindow => window.touching,
                    DispatchReadout::CommitsTrailered => window.trailered,
                    _ => window.claimed,
                };
                u64::try_from(count).unwrap_or(u64::MAX)
            }
            DispatchReadout::BlockingRows
            | DispatchReadout::HeldLandings
            | DispatchReadout::BlockConflicts => {
                let Some(surface) = blocking else {
                    continue;
                };
                match readout {
                    DispatchReadout::BlockingRows => surface.holders,
                    DispatchReadout::HeldLandings => surface.held_landings,
                    _ => surface.block_conflicts,
                }
            }
            // A band cell is written only when this pass managed to count the
            // owed set. Skipped rather than zeroed: a zero says the urgent work
            // is done, which is the one wrong answer, and a cell left at its
            // last value is at least the truth as of a known earlier tick --
            // the store stamps every write, so the staleness reads.
            _ => {
                // The census cells skip for the same reason the band cells do:
                // a zero written for a count that failed is the account saying
                // it owes nothing in a state nobody managed to read.
                if let Some(wanted) = readout.state() {
                    let Some(count) = census.and_then(|counts| {
                        counts
                            .iter()
                            .find(|(found, _)| *found == wanted)
                            .map(|(_, rows)| *rows)
                    }) else {
                        continue;
                    };
                    count
                } else {
                    let Some(band) = readout.band() else {
                        continue;
                    };
                    let Some(count) = owed.and_then(|counts| {
                        counts
                            .iter()
                            .find(|(found, _)| *found == band)
                            .map(|(_, rows)| *rows)
                    }) else {
                        continue;
                    };
                    u64::try_from(count).unwrap_or(u64::MAX)
                }
            }
        };
        let mut labels = HashMap::new();
        labels.insert(
            crate::LABEL_READOUT.to_string(),
            readout.as_str().to_string(),
        );
        if let Err(e) = metrics
            .record_gauge(metric_names::CHANGE_DISPATCH_READOUTS, value as f64, labels)
            .await
        {
            warn!(
                error = %e,
                readout = readout.as_str(),
                "change ledger: this pass's count could not be published, so the reading face \
                 is missing a cell this pass held"
            );
        }
    }
}

/// The names what the pass read back off the handovers is published under.
///
/// A closed set of its own, on the same metric and the same `readout` label as
/// [`DispatchReadout`]: both answer questions about the one set the pass read, and
/// a reader selecting by that name sees one tick rather than two. They are two
/// enumerations rather than one because one of them is a column of the account's
/// dispatch row and this one is not -- a readback that went into that struct
/// would need columns for numbers the event stream already answers, and a column
/// is a second original. Together the two are the metric's whole label set, which
/// is what the reading face's own test asserts.
///
/// The three cells are one reading and have to be taken together: a change whose
/// handovers left nothing and a change whose handovers could not be read are both
/// absent from the second cell, and a reader that took the second cell alone
/// would call a failed read a change that produced nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HandoverReadout {
    Events,
    Products,
    Unreadable,
}

impl HandoverReadout {
    const ALL: &'static [HandoverReadout] = &[
        HandoverReadout::Events,
        HandoverReadout::Products,
        HandoverReadout::Unreadable,
    ];

    fn as_str(self) -> &'static str {
        match self {
            Self::Events => "handover_events",
            Self::Products => "handover_products",
            Self::Unreadable => "handover_unreadable",
        }
    }
}

/// Publish what the pass read back off the handovers, one cell per readout.
///
/// Every cell on every pass, like the counts beside it and for the same reason:
/// the store renders a gauge from the newest row of every label set it has ever
/// held and releases none, so a cell written only when it has a value would go on
/// being served at its last one. A failure to publish is raised and not fatal, on
/// the same grounds as the rest of the reading face: the pass happened, and the
/// reading is its view rather than its record.
async fn publish_handover_readback(
    metrics: Option<&Arc<dyn MetricsBackend>>,
    readback: &HandoverCensus,
) {
    let Some(metrics) = metrics else {
        return;
    };
    for readout in HandoverReadout::ALL {
        let value = match readout {
            HandoverReadout::Events => readback.events,
            HandoverReadout::Products => readback.products,
            HandoverReadout::Unreadable => readback.unreadable,
        };
        let mut labels = HashMap::new();
        labels.insert(
            crate::LABEL_READOUT.to_string(),
            readout.as_str().to_string(),
        );
        if let Err(e) = metrics
            .record_gauge(metric_names::CHANGE_DISPATCH_READOUTS, value as f64, labels)
            .await
        {
            warn!(
                error = %e,
                readout = readout.as_str(),
                "change ledger: what this pass read back off the handovers could not be \
                 published, so the reading face is missing a cell this pass held"
            );
        }
    }
}

/// Publish the verdict the pass reached, as one cell per combination of the two
/// closed sets: `1` on the combination this pass holds and `0` on the rest.
///
/// Every cell on every pass, rather than the one the pass reached. A key set
/// whose cells are written only when they occur is a key set that goes on being
/// served: the store renders a gauge from the newest row of each of its label
/// sets and releases none of them, so the pass that moves from one verdict to
/// another would leave the old one at `1` and a reader asking "what is the
/// reason now" would be answered by both for ever. Writing the zero is also what
/// makes the two closed sets readable as a set: a reader sees that a combination
/// it never encounters is not one the pass is holding, which an absent cell
/// cannot say, because absent is also what a deployment with no dispatch loop at
/// all renders as.
///
/// Bounded by construction, and small: the cells a fleet of passes can create
/// are the product of the two enumerations, not of the ticks they have run.
/// The reason half of the reading is not on the counts' own family, which is
/// where it was: the reason is what changes, and a value that changes belongs in
/// the cells rather than in the key.
///
/// A failure to publish is raised and not fatal, on the same grounds as the
/// counts: the pass already happened, and the verdict is in the account's own
/// row whether or not the reading face took it.
async fn publish_dispatch_verdict(
    metrics: Option<&Arc<dyn MetricsBackend>>,
    state: &DispatchState,
) {
    let Some(metrics) = metrics else {
        return;
    };
    for decision in DispatchDecision::ALL {
        for pool in PoolReading::ALL {
            let holds = decision == state.decision && pool == state.pool;
            let mut labels = HashMap::new();
            labels.insert(
                crate::LABEL_DECISION.to_string(),
                decision.as_str().to_string(),
            );
            labels.insert(
                crate::LABEL_POOL_READING.to_string(),
                pool.as_str().to_string(),
            );
            if let Err(e) = metrics
                .record_gauge(
                    metric_names::CHANGE_DISPATCH_VERDICT,
                    if holds { 1.0 } else { 0.0 },
                    labels,
                )
                .await
            {
                warn!(
                    error = %e,
                    decision = decision.as_str(),
                    pool_reading = pool.as_str(),
                    "change ledger: this pass's verdict could not be published, so the reading \
                     face is missing a cell of it"
                );
            }
        }
    }
}

/// What the account's write windows say at one instant.
///
/// Five counts, and no one of them is derivable from the others: `approved` is
/// the windows that stand, `overlap` is the scopes with more than one live
/// approved writer, `inconsistent` is the windows that were approved and then
/// withdrawn, `self_approved` is the open windows nobody but their writer
/// approved, and `registered` is every row the table holds whichever state it is
/// in.
///
/// `registered` is here so the others cannot lie by being zero. A table with no
/// writer publishes `approved = 0` every pass, and a zero on that cell is read as
/// "measured: no window is in force" -- the same words a system where nobody
/// records windows at all would produce. Publishing the row count beside it makes
/// the pair say which of the two is true without the reader needing the help text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct WriteWindowReading {
    approved: u64,
    overlap: u64,
    inconsistent: u64,
    self_approved: u64,
    registered: u64,
}

/// Reduce the account's write windows to those five counts.
///
/// Pure, and the only implementation of the rule: the store hands back every row
/// it holds, and which of them are approvals is decided here, so a second reader
/// cannot answer it differently. The counting is over the rows and not over a
/// query, because the revoked row and the self-approved row are the rows the
/// reading exists for, and a query filtered by the approval rule would make both
/// of them unreachable.
fn write_window_reading(windows: &[WriteWindow], now: DateTime<Utc>) -> WriteWindowReading {
    let mut reading = WriteWindowReading {
        registered: windows.len() as u64,
        ..WriteWindowReading::default()
    };
    // One live approved writer per scope, so a scope two accounts are writing
    // under is counted once however many rows either of them left behind.
    let mut writers_by_scope: HashMap<&str, HashSet<&str>> = HashMap::new();
    for window in windows {
        if window.inconsistent() {
            reading.inconsistent += 1;
        }
        if window.self_approved(now) {
            reading.self_approved += 1;
        }
        if !window.approved(now) {
            continue;
        }
        reading.approved += 1;
        writers_by_scope
            .entry(window.path_scope.as_str())
            .or_default()
            .insert(window.writer.as_str());
    }
    reading.overlap = writers_by_scope
        .values()
        .filter(|writers| writers.len() > 1)
        .count() as u64;
    reading
}

/// What a pass may publish from the store's answer.
///
/// `Ok(Some(rows))` is a measurement, even when the rows are empty: a table that
/// can be read and holds nothing says no window is approved, and that is a zero
/// the face may show. `Ok(None)` and a failed read are both "nothing was
/// measured", and the two are folded here rather than at the publisher because
/// the publisher's only question is whether there is a reading -- the difference
/// between them is a log line, and it is written where the answer arrives.
fn write_window_reading_from(
    answer: &SFResult<Option<Vec<WriteWindow>>>,
    now: DateTime<Utc>,
) -> Option<WriteWindowReading> {
    match answer {
        Ok(Some(windows)) => Some(write_window_reading(windows, now)),
        Ok(None) | Err(_) => None,
    }
}

/// The names the write-window counts are published under.
///
/// A closed set for the same reason the dispatch counts are one: the face that
/// owes this reading takes a name out of the roster and asks the store for it,
/// and a cell written under a name the roster does not hold would be a series
/// no reader selects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WriteWindowReadout {
    Approved,
    Overlap,
    Inconsistent,
    SelfApproved,
    Registered,
}

impl WriteWindowReadout {
    const ALL: &'static [WriteWindowReadout] = &[
        WriteWindowReadout::Approved,
        WriteWindowReadout::Overlap,
        WriteWindowReadout::Inconsistent,
        WriteWindowReadout::SelfApproved,
        WriteWindowReadout::Registered,
    ];

    fn as_str(self) -> &'static str {
        match self {
            Self::Approved => "write_window_approved",
            Self::Overlap => "write_window_overlap",
            Self::Inconsistent => "write_window_inconsistent",
            Self::SelfApproved => "write_window_self_approved",
            Self::Registered => "write_window_registered",
        }
    }

    fn count(self, reading: &WriteWindowReading) -> u64 {
        match self {
            Self::Approved => reading.approved,
            Self::Overlap => reading.overlap,
            Self::Inconsistent => reading.inconsistent,
            Self::SelfApproved => reading.self_approved,
            Self::Registered => reading.registered,
        }
    }
}

/// Publish one pass's write-window counts, every cell on every pass.
///
/// Every cell, so a window that lapsed stops being counted rather than standing
/// at the last value it had while it was open -- the same reason the dispatch
/// sheet enumerates its cells. A failure to publish is raised and not fatal:
/// the pass already happened, and the face losing one tick is smaller than the
/// pass stopping to keep it.
async fn publish_write_windows(
    metrics: Option<&Arc<dyn MetricsBackend>>,
    reading: &WriteWindowReading,
) {
    let Some(metrics) = metrics else {
        return;
    };
    for readout in WriteWindowReadout::ALL {
        let mut labels = HashMap::new();
        labels.insert(
            crate::LABEL_READOUT.to_string(),
            readout.as_str().to_string(),
        );
        if let Err(e) = metrics
            .record_gauge(
                metric_names::CHANGE_WRITE_WINDOWS,
                readout.count(reading) as f64,
                labels,
            )
            .await
        {
            warn!(
                error = %e,
                readout = readout.as_str(),
                "change ledger: this pass's write-window count could not be published, so the \
                 reading face is missing a cell this pass held"
            );
        }
    }
}

/// Write one pass's own reading, and never let a failure to write it stop the
/// pass.
///
/// A pass that could not record what it did still did it, and a loop that gave
/// up on the handover because the reading's table was missing would trade the
/// working half for the recorded half. The failure is raised where it is a
/// problem for a reader: it says the pause is not on record, which reads as a
/// silent stop, and that is the one thing this table exists to prevent.
///
/// One parameter per column written, for the same reason the pass itself takes
/// one per collaborator: a struct here would restate the row's shape in a type
/// that exists only to hold it, and the next column would then have to be added
/// in two places.
///
/// This also asks the account the two questions its per-face census can answer
/// with an action -- name a face for the unclaimed work, retire one that has
/// held nothing for a period -- because the census is read here. Reading it a
/// second time for them would be two snapshots of one account taken a moment
/// apart, and a finding published from one while the ask is computed from the
/// other is a reader's disagreement waiting to happen.
#[allow(clippy::too_many_arguments)]
async fn record_dispatch_state(
    store: &dyn ChangeLedgerStore,
    orchestrator: &dyn OrchestratorControl,
    metrics: Option<&Arc<dyn MetricsBackend>>,
    verdict: &PoolVerdict,
    pending: usize,
    unmeasurable: usize,
    counts: &TickCounts,
    sources_unread: &[&'static str],
    delivered: Option<u64>,
    // The tree's window reading, read by the caller beside the deliveries.
    commits: Option<CommitWindow>,
    // The firing alerts this pass could read, or `None` when nobody could look.
    // Read by the caller so that one pass reads the surface once.
    alerts: Option<&[cog_core::PersistedAlert]>,
) {
    let alert_pile = alerts.map(|alerts| crate::face_lifecycle::alert_pile(alerts, Utc::now()));
    let state = DispatchState {
        // Written for every pass, empty when every intake answered: `None` is
        // reserved for rows that predate the column, and a pass that reused it
        // would make "we read everything" and "this row never said" one value.
        sources_unread: Some(sources_unread.join(",")),
        decision: verdict.decision,
        pool: verdict.reading,
        pending: pending as u64,
        submitted: counts.submitted as u64,
        already: counts.already as u64,
        failed: counts.failed as u64,
        dead_environment: counts.dead_environment as u64,
        held_back: counts.held_back as u64,
        rearmed: counts.rearmed as u64,
        delivered,
        unmeasurable: unmeasurable as u64,
        resume_at_unix: verdict.resume_at_unix,
        evidenced_recovery_unix: verdict.evidenced_recovery_unix,
        quota_window_secs: verdict.quota_window_secs,
        window_pace: verdict.window_pace,
    };
    if let Err(e) = store.record_dispatch_state(&state).await {
        warn!(
            error = %e,
            decision = state.decision.as_str(),
            "change ledger: what this pass decided could not be recorded, so the decision is \
             only in this line"
        );
    }
    // The band counts are the account's own, read after the pass acted rather
    // than derived from the slice it handed out. They answer "what is still owed
    // at each band", which is the cell a reader watches to see whether the
    // urgent work is draining; the slice answers a different question and would
    // make a band that this pass happened to fill out look empty.
    //
    // A failed count publishes nothing, and says so: the cells then hold their
    // last values, and a reader that wants to know how old they are has the
    // stamp every write carries.
    let owed = match store.owed_by_band().await {
        Ok(counts) => Some(counts),
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the owed set could not be counted by band, so this pass \
                 publishes no band cell"
            );
            None
        }
    };
    // The account's census, read here rather than reused from the read that
    // sized the outstanding batch: that one was taken before the pass acted, and
    // these cells answer what the account holds as of this pass. A failed read
    // publishes nothing for the same reason a failed band count does.
    let census = match store.census().await {
        Ok(counts) => Some(counts),
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the account's census could not be read, so this pass publishes \
                 no state cell"
            );
            None
        }
    };
    // Published from the same struct the row was built from, and after it: the
    // account is the record and the reading face is a view of it, so the two
    // cannot say different things about one pass.
    // The demand side, read here for the same reason the census is: it is a
    // property of the account as of this pass, not of the slice this pass handed
    // out. `None` covers both "this store cannot answer" and "the read failed",
    // and both publish nothing rather than a zero -- a demand count of zero and
    // a demand count nobody took read identically on the panel, and it is the
    // second that a failing join produces.
    let demand = match store.demand_closure().await {
        Ok(closure) => closure,
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the demand closure could not be read, so this pass publishes \
                 no demand cell"
            );
            None
        }
    };
    // What the account is holding in front of itself, read beside the demand
    // side and for the same reason: it is a property of the whole account as of
    // this pass. A failed read publishes nothing rather than zeros -- "nothing
    // is blocked" and "nobody could look" are different answers, and the first
    // is the one that stops anyone from looking twice.
    let blocking = match store.blocking_surface().await {
        Ok(surface) => surface,
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the blocking surface could not be read, so this pass publishes \
                 no blocking cell"
            );
            None
        }
    };
    // The count says work is held; only a name says where to start. One line per
    // pass names the holders, because the action this reading calls for is on a
    // change and a reader that has to search the account for it is reading a
    // different order than the one the count came from. A failed read says so
    // and names nobody, rather than reading as an empty list.
    match store.blocking_holders().await {
        Ok(Some(holders)) if !holders.is_empty() => {
            // Bounded on purpose: one line is an annotation, and an account that
            // came to hold thousands of rows would otherwise turn this into a
            // dump. The remainder is a count, not silence.
            /// Rows one account line names before it summarises the rest as a count: a line
            /// is an annotation, and an account that came to hold thousands of rows would
            /// otherwise turn it into a dump.
            // cap: fixed — 与 CHANGE_LEDGER_PASS_INTERVAL 的维护节拍、属主租约同一条约定：一轮要装得下它
            // keep: 删掉这个界：一行是注解不是转储：拥有上千行的账若照单一遍，注解就变成了本体
            const NAMED: usize = 20;
            let named: Vec<String> = holders
                .iter()
                .take(NAMED)
                .map(|holder| {
                    format!(
                        "{}:{}:{} holds {}",
                        holder.identity.kind,
                        holder.identity.scope,
                        holder.identity.literal,
                        holder.held
                    )
                })
                .collect();
            info!(
                holders = holders.len(),
                unnamed = holders.len().saturating_sub(NAMED),
                named = ?named,
                "change ledger: changes holding the line"
            );
        }
        Ok(_) => {}
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the blocking holders could not be read, so this pass names none"
            );
        }
    }
    publish_dispatch_rows(
        metrics,
        &state,
        owed.as_deref(),
        census.as_deref(),
        demand,
        blocking,
        commits,
    )
    .await;
    // The same account, grouped by the face its documents named. Read here and
    // not from the owed slice for the reason the census is not: a face is a
    // property of everything the account holds, not of the rows one pass
    // happened to look at.
    let blocks = match store.block_census().await {
        Ok(counts) => counts,
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the per-face census could not be read, so this pass publishes \
                 no face cell"
            );
            None
        }
    };
    publish_block_census(metrics, blocks.as_deref()).await;
    // The census says where the account's headings stand; these are the two
    // questions it can answer with an action. Asked from the pass that already
    // holds the seat and has just read the census, so the finding and the ask
    // come from one reading rather than from two that can disagree.
    crate::face_lifecycle::dispatch_face_lifecycle(
        orchestrator,
        blocks.as_deref(),
        alert_pile.as_ref(),
        Utc::now(),
    )
    .await;
    publish_dispatch_verdict(metrics, &state).await;
}

/// Publish the account grouped by face: landed, owed, how much of what is owed
/// nobody has asked about, and how long the face's longest-waiting owed row has
/// gone without a measurement.
///
/// Every face on every pass, including the ones that owe nothing, because a
/// face that stopped being written would go on being served at its last value
/// and a face that finished would be indistinguishable from one that is still
/// being asked about. A store that cannot group publishes nothing at all rather
/// than a set of zeros: zeros would say every face is empty, which is the one
/// answer that stops anybody from asking again.
async fn publish_block_census(
    metrics: Option<&Arc<dyn MetricsBackend>>,
    census: Option<&[BlockCensus]>,
) {
    let Some(metrics) = metrics else {
        return;
    };
    let Some(census) = census else {
        return;
    };
    for face in census {
        let mut cells = vec![
            ("landed", face.landed as f64),
            ("owed", face.owed as f64),
            ("retired", face.retired as f64),
            // Written on every face on every pass even at zero, unlike the age
            // below: `owed` says a face still holds work, and this says how much
            // of it nobody has even asked about. A face that skips the cell
            // would read as one with nothing unsettled, which is the answer that
            // stops anyone from looking. It is a part of `owed`, not a fourth
            // bucket, so the three counts above remain the face's population.
            ("undecided", face.undecided as f64),
        ];
        // An absence is not a zero: no age says every owed row in this face has
        // been measured, which is a different fact from none of them having
        // waited. The cell is skipped rather than written as zero, and the stamp
        // on the last write is what tells a reader it is old.
        if let Some(secs) = face.oldest_unmeasured_secs {
            cells.push(("oldest_unmeasured_seconds", secs as f64));
        }
        for (reading, value) in cells {
            if let Err(e) = publish_face_reading(metrics, face.block.clone(), reading, value).await
            {
                warn!(
                    error = %e,
                    block = face.block.as_str(),
                    reading,
                    "change ledger: a face's count could not be published"
                );
            }
        }
    }
}

async fn publish_face_reading(
    metrics: &Arc<dyn MetricsBackend>,
    block: ChangeBlock,
    reading: &str,
    value: f64,
) -> SFResult<()> {
    let mut labels = HashMap::new();
    labels.insert(crate::LABEL_BLOCK.to_string(), block.as_str().to_string());
    labels.insert(crate::LABEL_READING.to_string(), reading.to_string());
    metrics
        .record_gauge(metric_names::CHANGE_BLOCK_CENSUS, value, labels)
        .await
}

/// The cells one pass of the in-effect check walks into, and what each carries.
///
/// Split out of the publish below so the mapping can be read and exercised on
/// its own: the two facts are on two names, and the one that is easy to get
/// wrong is which of them says what. The state family is `1` on the answer this
/// pass reached and `0` on the other two -- every cell every pass, because the
/// store serves the newest row of every label set it has ever held, so a cell
/// written only when it occurs goes on standing at its last value. The age
/// carries the seconds only when the answer is `waiting`, and `0` otherwise: a
/// reader asks it "how long" only where the state family says `waiting`, and
/// the two are published together so the zero cannot be read on its own.
fn in_effect_cells(reading: InEffectReading) -> [(&'static str, f64); 3] {
    let reached = reading.state();
    ["waiting", "shipped", "unmeasured"]
        .map(|state| (state, if state == reached { 1.0 } else { 0.0 }))
}

/// Publish what the in-effect pass learned: the answer as one cell per state,
/// and the age of the oldest wait beside it.
async fn publish_in_effect_reading(
    metrics: Option<&Arc<dyn MetricsBackend>>,
    reading: InEffectReading,
) {
    let Some(metrics) = metrics else {
        return;
    };
    let cells = in_effect_cells(reading);
    for (state, value) in cells {
        let mut labels = HashMap::new();
        // "state", not "reading": this family answers which of three states the
        // pass reached, and the sibling census family already spends "reading"
        // on which count a cell carries. One label key answering two questions
        // is how a selector written against the other family silently matches
        // nothing here.
        labels.insert(crate::LABEL_STATE.to_string(), state.to_string());
        if let Err(e) = metrics
            .record_gauge(metric_names::CHANGE_LEDGER_IN_EFFECT, value, labels)
            .await
        {
            warn!(
                error = %e,
                state,
                "change ledger: what the in-effect check found could not be published, so the \
                 reading face is missing this pass's answer"
            );
        }
    }
    let age = match reading {
        InEffectReading::Waiting(seconds) => seconds as f64,
        InEffectReading::Shipped | InEffectReading::Unmeasured => 0.0,
    };
    if let Err(e) = metrics
        .record_gauge(
            metric_names::CHANGE_LEDGER_OUT_OF_EFFECT_OLDEST_SECONDS,
            age,
            HashMap::new(),
        )
        .await
    {
        warn!(
            error = %e,
            "change ledger: the age of the oldest landed change that is not running could not be \
             published"
        );
    }
}

/// Publish what the re-measurement intake is holding, and give the pass's own
/// summary line the same numbers.
///
/// The intake is the only path a row retired under a rule outside the measured
/// tree has back into the account, and until this existed the whole of it was a
/// log line -- one that a busy pod rotates away within a minute. A request that
/// stopped folding therefore left nothing a reader could select: the producer
/// had done its part, the queue was durable, and nothing anywhere said it was
/// not moving.
///
/// A failed read publishes nothing rather than zeros. A gauge keeps the value it
/// was last given, so writing `0` here would turn a blind pass into a *drained*
/// one, which is the more reassuring of the two readings and the false one.
async fn record_remeasure_backlog(
    metrics: Option<&Arc<dyn MetricsBackend>>,
    store: &dyn ChangeLedgerStore,
) -> Option<RemeasureBacklog> {
    let backlog = match store.remeasurement_backlog().await {
        Ok(backlog) => backlog,
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the re-measurement intake could not be counted, so this pass \
                 publishes no depth -- whatever the series last said is still standing"
            );
            return None;
        }
    };
    let Some(metrics) = metrics else {
        // No reading face is published; the summary line still carries the
        // number, and returning it here is what makes the two agree.
        return Some(backlog);
    };
    if let Err(e) = metrics
        .record_gauge(
            metric_names::CHANGE_LEDGER_REMEASURE_PENDING,
            backlog.pending as f64,
            HashMap::new(),
        )
        .await
    {
        warn!(
            error = %e,
            "change ledger: how many re-measurement requests are waiting could not be published"
        );
    }
    if let Err(e) = metrics
        .record_gauge(
            metric_names::CHANGE_LEDGER_REMEASURE_OLDEST_SECONDS,
            backlog.oldest_seconds.unwrap_or(0) as f64,
            HashMap::new(),
        )
        .await
    {
        warn!(
            error = %e,
            "change ledger: how long the oldest re-measurement request has been waiting could \
             not be published"
        );
    }
    Some(backlog)
}

/// The two halves of the account an unsettled count is kept for.
///
/// One family with a label rather than two names: the two sweeps ask the same
/// question of different sets and fail for the same reasons, and what a reader
/// needs is both answers side by side and the ability to select either. Folding
/// them into one `{reason}` cell would return the reading to what it was before
/// the landed sweep existed -- a landed row whose claim stopped being answerable
/// is a different fact from a row that never landed.
const MEASURE_HALVES: [&str; 2] = ["outstanding", "landed"];

/// Make every cell of the measure-unsettled family exist, at zero, once.
///
/// Written at start-up rather than per pass. A counter is rendered from its
/// accumulated total on every scrape, so a pass that wrote zero would add a row
/// saying what the previous scrape already said, to an append-only table with a
/// capacity bound. But a series is only rendered if the store has seen its name
/// at all, so the cells cannot wait for the first row to become unmeasurable
/// either: until then the surface would not carry the series, and a reader
/// cannot tell a family that has counted nothing from one that was never wired.
/// The seed adds zero, so a restart into a store that already holds counts does
/// not lose them.
async fn seed_measure_unsettled(metrics: Option<&Arc<dyn MetricsBackend>>) {
    let Some(metrics) = metrics else {
        return;
    };
    for reason in UnsettledReason::ALL {
        for half in MEASURE_HALVES {
            let labels = HashMap::from([
                (crate::LABEL_REASON.to_string(), reason.as_str().to_string()),
                (crate::LABEL_HALF.to_string(), half.to_string()),
            ]);
            if let Err(e) = metrics
                .record_counter(
                    metric_names::CHANGE_LEDGER_MEASURE_UNSETTLED_TOTAL,
                    0.0,
                    labels,
                )
                .await
            {
                warn!(
                    error = %e,
                    reason = reason.as_str(),
                    half,
                    "change ledger: a measure-unsettled cell could not be seeded at zero, so its \
                     series is absent from the reading surface until it first counts something"
                );
            }
        }
    }
}

/// Add the rows that entered the unsettleable set this pass, per half and
/// reason.
///
/// Only entries are counted. A known unsettleable row is asked again once its
/// retry window is past, so counting the set's size would read one permanently
/// unreadable row as a rate that climbs every pass, and the bound on the
/// consumer side is "a whole batch entered", not "a batch is standing there".
///
/// A half that entered nothing is not written at all: the series was seeded at
/// start-up, and a zero adds no information to the accumulated total.
async fn publish_measure_unsettled(
    metrics: Option<&Arc<dyn MetricsBackend>>,
    outstanding: &HashMap<UnsettledReason, usize>,
    landed: &HashMap<UnsettledReason, usize>,
) {
    let Some(metrics) = metrics else {
        return;
    };
    for (half, counts) in [
        (MEASURE_HALVES[0], outstanding),
        (MEASURE_HALVES[1], landed),
    ] {
        for (reason, count) in counts {
            if *count == 0 {
                continue;
            }
            let labels = HashMap::from([
                (crate::LABEL_REASON.to_string(), reason.as_str().to_string()),
                (crate::LABEL_HALF.to_string(), half.to_string()),
            ]);
            if let Err(e) = metrics
                .record_counter(
                    metric_names::CHANGE_LEDGER_MEASURE_UNSETTLED_TOTAL,
                    *count as f64,
                    labels,
                )
                .await
            {
                warn!(
                    error = %e,
                    reason = reason.as_str(),
                    half,
                    rows = *count,
                    "change ledger: rows that entered the unsettleable set this pass could not \
                     be counted, so the reading is short by this pass's entries"
                );
            }
        }
    }
}

/// What the pool's snapshot says this pass should do.
///
/// Pure, and that is on purpose: this is the judgement that has to be right
/// exactly when the pool is down, which is when it cannot be exercised on the
/// live system. The three answers are the three states a snapshot can be in, and
/// the third one is a state rather than an error -- no snapshot is not a healthy
/// pool. Treating it as one would leave a process with no source at all handing
/// work over for ever, which is the behaviour this gate exists to end; treating
/// it as a sick pool would stop dispatch for a missing observer, which is a
/// driver traded for a reading.
///
/// `None` here means one thing only: whatever asked has nothing to go on. The
/// two ways that happens are told apart by the caller, not by this function --
/// a process with no pool source published at all, which is a deployment fact
/// and is warned about where the loop is built, and a source that is published
/// and answered nothing this pass, which is what the caller carries the last
/// real reading over for. Reading only this function would show the cold-start
/// answer being taken in both cases; that is the caller's business to narrow,
/// and it is narrowed there because the answer differs.
///
/// The resume bound is whatever the snapshot's own evidence supports, read
/// through the contract's [`LlmPoolStatus::resume_wait_secs`] rather than chosen
/// here: an upstream that stated when it serves again is waited for to that
/// instant, and our own probe cadence gets one observation window added, because
/// resuming at a probe is resuming before the probe's outcome exists. When both
/// are stated the *earlier* one is the answer -- it is the first moment worth
/// looking again -- so the bound recorded is the soonest supportable one, while
/// the upstream's own stated instant travels beside it in
/// `evidenced_recovery_unix` and a reader can always tell the upstream's promise
/// from this process's cadence. The window is this loop's own period, the next
/// time it would look anyway, so no new number enters the account.
fn pool_verdict(
    status: Option<&LlmPoolStatus>,
    now_unix: i64,
    observation_secs: u64,
) -> PoolVerdict {
    let Some(status) = status else {
        return PoolVerdict {
            decision: DispatchDecision::Proceed,
            reading: PoolReading::Absent,
            resume_at_unix: 0,
            evidenced_recovery_unix: 0,
            // not-a-bound: 0 是「这一轮没有窗口」的记录值
            quota_window_secs: 0,
            pool_size: 0,
            window_pace: None,
            measurable_pool_size: 0,
        };
    };
    let resume_at_unix = if status.unavailable {
        status
            .resume_wait_secs(now_unix, observation_secs)
            .map(|wait| now_unix.saturating_add(wait as i64))
            .unwrap_or(0)
    } else {
        0
    };
    PoolVerdict {
        decision: if status.unavailable {
            DispatchDecision::PausedLlmPoolUnavailable
        } else {
            DispatchDecision::Proceed
        },
        reading: if status.unavailable {
            PoolReading::Unavailable
        } else {
            PoolReading::Available
        },
        resume_at_unix,
        evidenced_recovery_unix: status.evidenced_recovery_unix,
        quota_window_secs: status.quota_window_secs,
        pool_size: status.pool_size,
        // `measured_upstreams == 0` is "not paced" -- the field's own meaning --
        // and writing that pace down would make "no window was measured" and
        // "a window measured to allow nothing" the same three zeros.
        window_pace: (status.pace.measured_upstreams > 0).then_some(status.pace),
        // Members that answer `entitlement` can never be part of a measurement,
        // so they leave the denominator rather than holding it below the pool
        // size forever.
        measurable_pool_size: crate::ready_queue::measurable_pool_size(status),
    }
}

/// One pass's decision and the bounds it was read against.
///
/// `Copy` because the loop keeps the last one that read the pool and hands it to
/// the next pass as its fallback: a small value travels better than a shared
/// cell, and nothing in it needs to be mutated in place.
#[derive(Debug, Clone, Copy, PartialEq)]
struct PoolVerdict {
    decision: DispatchDecision,
    reading: PoolReading,
    resume_at_unix: i64,
    evidenced_recovery_unix: i64,
    quota_window_secs: u64,
    /// How many upstreams the pool is configured with, from the same snapshot.
    ///
    /// Carried so the batch bound can tell a pool-wide measurement from one
    /// that covered a subset: the pace sums the upstreams that reported a
    /// window, and a batch sized on that sum while other members went
    /// unmeasured would be sized by one ruler and refused by another.
    pool_size: usize,
    /// The window pace the same snapshot carried, when it carried a measurement.
    ///
    /// It rides the verdict rather than being read a second time from the
    /// snapshot: the batch bound and the recorded row then rest on one read of
    /// one payload, so a pass cannot size its batch from one window and write
    /// down another.
    window_pace: Option<LlmWindowPace>,
    /// How many members the measurement has to cover, from the same snapshot.
    ///
    /// Not `pool_size`: a member whose last refusal was `entitlement` will
    /// refuse the same way until someone changes the configuration, so a pool
    /// that contains one can never have a full measurement in those terms and
    /// the bound would fall back to the ceiling forever -- which is the
    /// unbounded dispatch this gate exists to stop.
    measurable_pool_size: usize,
}

/// How many rows this pass may hand over, given what the pool said about the
/// window it is spending.
///
/// The ceiling is the tick's own bound -- a maintenance tick, not a queue drain
/// -- and it stays as the answer whenever no window was measured, because a bound
/// this pass cannot derive is not a bound it may invent. What the pace adds is the
/// other direction: a window whose remaining allowance fits fewer than the ceiling
/// lowers the batch to what the window can actually pay for. Handing over more
/// than that is not extra throughput, it is a batch the same window refuses
/// request by request: a weekly window is spent in about twenty-six hours of
/// dispatch, and after it resets the allowance comes back along a time ramp, so
/// a batch sized to the ceiling meets a window that can pay for a fraction of
/// it. The refusal is not caused by the batch -- a smaller batch meets the same
/// wall -- but the batch is what turns one refusal into one per row.
///
/// `reserve_tokens` is one whole job, measured from finished jobs, and it is the
/// right divisor rather than an average call: the pace's own `blocked` rule
/// compares the same two numbers, so a batch of one is admitted exactly when the
/// gateway would not refuse it. `measured_upstreams == 0` or a zero reserve is
/// "nothing measured", which is the ceiling, never zero -- zero here would stop
/// dispatch for a missing measurement, which is a driver traded for a reading.
/// What this pass may hand over, and which branch produced that number.
///
/// The reason travels with the number because every fallback lands on the same
/// ceiling: "the window pays for more than one pass may carry" and "no bound
/// could be derived" are the same integer and opposite facts, and the second is
/// what happens on a degraded pool -- only the upstreams that still report a
/// window are measured, which is exactly the state this gate exists for. A pass
/// that handed over unbounded must not read like a healthy one, so the pass
/// logs this pair rather than only the arithmetic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BatchBound {
    budget: usize,
    reason: &'static str,
}

fn handovers_for_this_pass(verdict: &PoolVerdict, ceiling: usize) -> BatchBound {
    let Some(pace) = verdict.window_pace else {
        return BatchBound {
            budget: ceiling,
            reason: "no_measurement",
        };
    };
    // The same derivation the ready-queue publisher uses, so the two dispatch
    // paths cannot size their batches by different rules. It also carries the
    // guard this file used to lack: a pace summed over a subset of the pool is
    // not a bound for the pool.
    let Some(fits) =
        crate::ready_queue::jobs_the_window_can_pay_for(&pace, verdict.measurable_pool_size)
    else {
        // `window_pace` is only set when at least one upstream was measured, so
        // the remaining ways to get no bound are a missing job cost and a
        // measurement that covers fewer upstreams than the pool has. They are
        // different operational facts: the first says the ledger of finished
        // jobs is too thin to price one, the second says the pool is degraded.
        let reason = if pace.reserve_tokens == 0 {
            "no_reserve"
        } else {
            "partial_pool"
        };
        return BatchBound {
            budget: ceiling,
            reason,
        };
    };
    // The cast cannot lose a real batch: `ceiling` is single digits in the
    // hundreds and `fits` only matters below it, so saturating at `ceiling`
    // first keeps a huge remaining allowance from wrapping anything.
    if fits >= ceiling as u64 {
        BatchBound {
            budget: ceiling,
            reason: "ceiling",
        }
    } else {
        BatchBound {
            budget: fits as usize,
            reason: "window",
        }
    }
}

/// Wall-clock seconds, for comparing against instants an upstream stated.
///
/// The database clock is used for everything this loop writes; this is the other
/// direction -- the snapshot's bounds are unix seconds from the gateway's own
/// clock, and a bound can only be compared with a clock of the same kind.
fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// The outstanding rows this pass did not hand over, by state.
///
/// Named as a field rather than left to be inferred from the counts above: the
/// states left out of the handover are left out for reasons, and a line that
/// reported only what was submitted would leave a reader unable to tell a ledger
/// with nothing owed from one whose whole outstanding set sits in a state nothing
/// can act on.
fn held_back_summary(rows: &[ChangeLedgerRow]) -> String {
    // What is left out is no longer a state: every owed row is `pending`, and
    // the ones that were not handed over are the ones carrying a reason for it.
    let unmeasurable = rows
        .iter()
        .filter(|row| row.unsettled_reason.is_some())
        .count();
    let judged_out = rows
        .iter()
        .filter(|row| row.retire_reason.is_some())
        .count();
    let mut parts: Vec<String> = Vec::new();
    if unmeasurable > 0 {
        parts.push(format!("unmeasurable {unmeasurable}"));
    }
    if judged_out > 0 {
        parts.push(format!("judged-out {judged_out}"));
    }
    parts.join(", ")
}

/// How many of these rows a pass would have judged.
///
/// The same two rules the loop applies -- an identity inside its unanswered
/// window is not asked again, and the batch is bounded -- so a count taken when
/// the tree could not be opened reports what went unmeasured rather than what
/// was read.
fn would_judge(
    rows: &[ChangeLedgerRow],
    unsettled: &HashMap<ChangeIdentity, UnsettledCheck>,
    now: Instant,
) -> usize {
    rows.iter()
        .filter(|row| match unsettled.get(&row.identity) {
            Some(known) => !still_unanswered(known, now),
            None => true,
        })
        .take(MEASUREMENTS_PER_PASS)
        .count()
}

/// One pass's unanswered rows by reason, as a single field.
///
/// Every reason in the closed set is named, zero included. A field per reason
/// would be a second copy of the set, and it would go stale the moment the set
/// grew; a line naming only what happened leaves the reader counting absences.
/// The set is the code's, so the line is rendered from it.
fn reason_summary(by_reason: &HashMap<UnsettledReason, usize>) -> String {
    UnsettledReason::ALL
        .iter()
        .map(|reason| {
            format!(
                "{} {}",
                reason.as_str(),
                by_reason.get(reason).copied().unwrap_or(0)
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Whether a check already known not to be settleable is left alone this pass.
///
/// The window is what makes leaving a row alone a deferral rather than a
/// verdict: past it the check is run again, so a tree that gained what the check
/// was looking for is noticed without anything having to be restarted.
fn still_unanswered(known: &UnsettledCheck, now: Instant) -> bool {
    now.duration_since(known.since) < UNMEASURABLE_RETRY
}

/// Compress one round's outstanding rows into one line.
///
/// The two kinds of "oldest" are named separately: never measured (`measured_at`
/// is empty) and measured while still outstanding. The first says something
/// entered the account that nothing has looked at; the second says it was looked
/// at and is still owed. One number covering both would state them as one fact.
/// A `landed` row is not outstanding -- the query excludes it -- so one showing
/// up here means the storage filter broke, not that the ledger grew a row.
///
/// The rows are split by what is keeping each one owed: a row nothing could
/// measure, a row the census judged out of the account, and the rest. The reason
/// is the whole answer to why a row will not settle, and it is a property of the
/// row rather than of one pass -- the pass's own `unsettled` field counts only the
/// rows *that* pass asked, so a row it did not reach, which over passes is most of
/// them, never appears there. Reasons are rendered in the closed set's order so
/// two readings diff cleanly, and a row measured before the reason was persisted
/// reads as `unstated` rather than being dropped, so each breakdown sums to its
/// row count.
fn outstanding_summary(rows: &[ChangeLedgerRow]) -> String {
    // `pending` covers three shapes now that it is the only owed state, and the
    // reason columns are what tells them apart.
    let stuck: Vec<&ChangeLedgerRow> = rows
        .iter()
        .filter(|row| row.state == ChangeState::Pending && row.unsettled_reason.is_some())
        .collect();
    let mut reasoned: Vec<String> = Vec::new();
    if !stuck.is_empty() {
        let mut parts: Vec<String> = UnsettledReason::ALL
            .iter()
            .filter_map(|reason| {
                let m = stuck
                    .iter()
                    .filter(|row| row.unsettled_reason.as_deref() == Some(reason.as_str()))
                    .count();
                (m > 0).then(|| format!("{} {}", reason.as_str(), m))
            })
            .collect();
        // A reason outside the judge's closed set is a row written before the
        // reason column existed. Counted rather than dropped so the parts sum to
        // the row count -- a breakdown that does not add up is a reading nobody
        // can act on.
        let unstated = stuck.len()
            - stuck
                .iter()
                .filter_map(|row| row.unsettled_reason.as_deref())
                .filter(|r| {
                    UnsettledReason::ALL
                        .iter()
                        .any(|known| known.as_str() == *r)
                })
                .count();
        if unstated > 0 {
            parts.push(format!("unstated {unstated}"));
        }
        reasoned.push(format!(
            "unmeasurable {} ({})",
            stuck.len(),
            parts.join(", ")
        ));
    }
    let retired: Vec<&ChangeLedgerRow> = rows
        .iter()
        .filter(|row| row.retire_reason.is_some())
        .collect();
    if !retired.is_empty() {
        let parts: Vec<String> = RetireReason::ALL
            .iter()
            .filter_map(|reason| {
                let m = retired
                    .iter()
                    .filter(|row| row.retire_reason == Some(*reason))
                    .count();
                (m > 0).then(|| format!("{} {}", reason.as_str(), m))
            })
            .collect();
        reasoned.push(format!(
            "judged-out {} ({})",
            retired.len(),
            parts.join(", ")
        ));
    }
    let plain = rows
        .iter()
        .filter(|row| {
            row.state.is_outstanding()
                && row.unsettled_reason.is_none()
                && row.retire_reason.is_none()
        })
        .count();
    if plain > 0 {
        reasoned.push(format!("owed {}", plain));
    }
    if rows.iter().any(|row| !row.state.is_outstanding()) {
        reasoned.push(format!(
            "landed {} (the storage filter broke)",
            rows.iter()
                .filter(|row| !row.state.is_outstanding())
                .count()
        ));
    }
    let by_state = reasoned.join(", ");
    let never_measured = rows.iter().filter(|row| row.measured_at.is_none()).count();
    match rows.iter().filter_map(|row| row.measured_at).min() {
        Some(oldest) => format!(
            "{} outstanding: {by_state}; never measured {never_measured}; oldest measurement {}",
            rows.len(),
            oldest.to_rfc3339()
        ),
        None => format!(
            "{} outstanding: {by_state}; never measured {never_measured}",
            rows.len()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::change_measure::GONE_KIND;
    use chrono::{TimeZone, Utc};
    use cog_core::{ChangeIdentity, ChangeLedgerEvent, LiveRevisionGap, SFError, SFResult};

    /// The hand-over of exactly one row.
    ///
    /// Most of what is worth stating about a hand-over -- its id, its rank, the
    /// project it hangs under -- is a property of a batch of one, and a batch of
    /// one is what those cases were written against. Naming the shape here keeps
    /// them reading as the statements they are instead of as calls that have to
    /// spell out a slice every time.
    fn dispatch_one(row: &ChangeLedgerRow, generation: u32) -> Task {
        dispatch_task(std::slice::from_ref(row), generation)
    }

    fn row(state: ChangeState, measured_at: Option<i64>) -> ChangeLedgerRow {
        ChangeLedgerRow {
            identity: ChangeIdentity::new("grep", "crates/x", "fn thing"),
            state,
            title: None,
            assertion: None,
            sources: Vec::new(),
            first_seen_at: Utc.timestamp_opt(1_760_000_000, 0).unwrap(),
            measured_at: measured_at.map(|s| Utc.timestamp_opt(s, 0).unwrap()),
            measured_rev: None,
            delivered_rev: None,
            landed_at: None,
            unsettled_reason: None,
            retire_reason: None,
            retired_at: None,
        }
    }

    /// A row under work filed for a project says which change it owes; saying
    /// nothing is not the same answer as owing nothing.
    ///
    /// The absence of a `change_identity` reads the same whichever way it came
    /// about, so the row has to carry the third answer explicitly or the two
    /// get confused with each other: work that lost its hand-over would be
    /// read as work that never had one, and a row that genuinely belongs to no
    /// change would be chased as a missing binding forever.
    #[test]
    fn a_row_that_never_answered_which_change_it_owes_is_not_one_that_owes_none() {
        let handed_over = dispatch_one(&row(ChangeState::Pending, None), 0);
        match owed_change(&handed_over) {
            OwedChange::HandedOver(identity) => {
                assert_eq!(Some(identity), dispatched_identity(&handed_over))
            }
            other => panic!("a hand-over owes the change it was submitted for: {other:?}"),
        }

        let declared = Task::new(
            "declared".to_string(),
            TaskType::Custom("replan".into()),
            serde_json::json!({ (INPUT_ACCOUNT_FREE): true }),
        );
        assert_eq!(
            owed_change(&declared),
            OwedChange::DeclaredFree,
            "一条明说自己不欠账的行就是明说过了"
        );

        let silent = Task::new(
            "silent".to_string(),
            TaskType::Custom("replan".into()),
            serde_json::json!({}),
        );
        assert_eq!(
            owed_change(&silent),
            OwedChange::Unanswered,
            "没有身份也没声明不欠账，是没回答，不是不欠"
        );

        // The marker is a JSON value in a payload anybody can write, so the
        // answer counts only in the one spelling that means yes. `"yes"`, `1`
        // and `null` are all something other than the declared answer, and a
        // reader that took any truthy value would accept them as one.
        for spelling in [
            serde_json::json!("yes"),
            serde_json::json!(1),
            serde_json::json!(null),
        ] {
            let row = Task::new(
                "marked".to_string(),
                TaskType::Custom("replan".into()),
                serde_json::json!({ (INPUT_ACCOUNT_FREE): spelling.clone() }),
            );
            assert_eq!(
                owed_change(&row),
                OwedChange::Unanswered,
                "{spelling} is not the declared answer"
            );
        }
    }

    /// Work hung under a project the account hands changes over into must answer
    /// the question, and the project's anchor is the one row that legitimately
    /// does not.
    ///
    /// The anchor is where work hangs, not work: nothing reads it as a change
    /// and nothing runs it, so asking it which change it owes would count every
    /// project by its own anchor.
    #[test]
    fn work_under_a_handover_project_that_owes_nothing_must_say_so() {
        let project = dispatch_project_key(&row(ChangeState::Pending, None));
        assert!(project.starts_with(DISPATCH_PROJECT_PREFIX));

        let under = |input: serde_json::Value| {
            let mut task = Task::new(
                "child".to_string(),
                TaskType::Custom("generated".into()),
                input,
            );
            task.goal_id = Some(project.clone());
            task
        };

        assert!(
            unanswered_under_handover_project(&under(serde_json::json!({}))),
            "项目下的活没说自己欠不欠账，这一拍要把它数出来"
        );
        assert!(
            !unanswered_under_handover_project(&under(
                serde_json::json!({ (INPUT_ACCOUNT_FREE): true })
            )),
            "明说自己不欠账的活是回答过的"
        );

        let handed_over = dispatch_one(&row(ChangeState::Pending, None), 0);
        assert_eq!(
            handed_over.goal_id.as_deref(),
            Some(project.as_str()),
            "这个用例的前提：交接行就落在这个项目里"
        );
        assert!(
            !unanswered_under_handover_project(&handed_over),
            "交接行带着它欠的那条变更"
        );

        assert!(
            !unanswered_under_handover_project(&dispatch_project_root_for(&project)),
            "项目锚点是挂活的地方，不是要被记到某条变更上的活"
        );

        let mut elsewhere = under(serde_json::json!({}));
        elsewhere.goal_id = Some("goal-elsewhere".into());
        assert!(
            !unanswered_under_handover_project(&elsewhere),
            "不在交接项目下的行不归这本账问"
        );
    }

    /// A retirement that says another account answered it holds only while that
    /// account carries a gate.
    ///
    /// The column is text, so "nothing" has more than one spelling: a writer that
    /// meant nothing may have written an empty string, a dash, or left the column
    /// out. Every one of those is "no gate", and reading any of them as an answer
    /// would keep a row retired on the strength of a field that says nothing.
    #[test]
    fn a_retirement_answered_elsewhere_holds_only_while_a_gate_is_there() {
        assert!(answered_elsewhere_holds(Some("test:scripts/a.test.sh")));
        assert!(!answered_elsewhere_holds(Some("")));
        assert!(!answered_elsewhere_holds(Some("   ")));
        assert!(!answered_elsewhere_holds(Some("-")));
        assert!(!answered_elsewhere_holds(None));
    }

    /// The quota is the smallest batch that sweeps the landed set within the
    /// bound, at both ends: the sweep it buys fits, and one row fewer does not.
    ///
    /// Only the first half would pass for any large number, and a quota that is
    /// merely big enough is a quota nobody can argue about when it is raised --
    /// the reading that has to hold is that nothing smaller would do.
    #[test]
    fn the_quota_is_the_smallest_batch_that_sweeps_within_the_bound() {
        let pass = Duration::from_secs(300);
        let bound = Duration::from_secs(3600);
        let landed = 1369u64;
        let quota = reopen_quota(landed, pass, bound) as u128;
        // The window the sweep takes: quota passes, each `pass` long, covering
        // `landed` rows.
        let swept_in = |batch: u128| (landed as u128) * pass.as_secs() as u128 / batch;
        assert!(
            swept_in(quota) <= bound.as_secs() as u128,
            "a batch of {quota} takes {}s to sweep the landed set, past the {}s bound",
            swept_in(quota),
            bound.as_secs()
        );
        assert!(
            swept_in(quota - 1) > bound.as_secs() as u128,
            "a batch of {} would already have stayed within the bound",
            quota - 1
        );
    }

    /// A ledger with nothing landed asks for no batch at all.
    #[test]
    fn no_landed_rows_ask_for_nothing() {
        assert_eq!(reopen_quota(0, Duration::from_secs(300), REOPEN_BOUND), 0);
    }

    /// The quota moves with the size of the set, so the window does not: the
    /// parameter a person would otherwise re-tune as the ledger grows is derived
    /// instead, and this is the reading that says so.
    ///
    /// Stated as a number of passes rather than as a ratio, because a ratio is
    /// what the rounding breaks: ten times the rows buys a batch one ceiling
    /// short of ten times the batch, and the window -- which is the thing the
    /// bound is about -- is unmoved.
    #[test]
    fn the_window_holds_as_the_landed_set_grows() {
        let pass = CHANGE_LEDGER_PASS_INTERVAL;
        let budget = REOPEN_BOUND.as_secs() / pass.as_secs();
        for landed in [1u64, 10, 1000, 10_000, 100_000, 1_000_000] {
            let quota = reopen_quota(landed, pass, REOPEN_BOUND) as u64;
            assert!(quota > 0, "a landed set of {landed} must get a batch");
            let rounds = landed.div_ceil(quota);
            assert!(
                rounds <= budget,
                "a landed set of {landed} sweeps in {rounds} passes, past the {budget} \
                 the bound allows -- the batch is too small for the window it promises"
            );
        }
    }

    /// How many rows, split by what keeps each one owed, and how many nobody has
    /// looked at -- all of it readable off the one line.
    ///
    /// Every row here is `pending`: that is the only owed state, and the split
    /// that used to be a state word is now the reason beside the row.
    #[test]
    fn the_summary_splits_the_owed_rows_by_what_still_holds_them() {
        let rows = vec![
            row(ChangeState::Pending, None),
            ChangeLedgerRow {
                state: ChangeState::Pending,
                unsettled_reason: Some(UnsettledReason::KindWithoutPredicate.as_str().to_string()),
                ..row(ChangeState::Pending, Some(1_760_000_000))
            },
            row(ChangeState::Pending, Some(1_760_000_100)),
        ];
        assert_eq!(
            outstanding_summary(&rows),
            "3 outstanding: unmeasurable 1 (kind_without_predicate 1), owed 2; \
             never measured 1; oldest measurement 2025-10-09T08:53:20+00:00"
        );
    }

    /// The unmeasurable rows are split by the reason they are stuck, in the
    /// closed set's order -- so the parts sum to the bucket's own count.
    ///
    /// This is the reading the pass's own `unsettled` field cannot give: that
    /// field counts only the rows the pass asked, so a row the pass did not reach
    /// is missing from it entirely, and "why is this stuck" is unanswerable from
    /// the ledger once the log rolls.
    ///
    /// A row with no reason is not unmeasurable: no constructor can build one,
    /// so a row without a reason either was measured and found absent or was
    /// written before the column existed -- and both are owed work with nothing
    /// to argue about, which is what the `owed` count says.
    #[test]
    fn the_summary_splits_the_unmeasurable_rows_by_reason() {
        let stuck = |reason: Option<&str>| ChangeLedgerRow {
            state: ChangeState::Pending,
            unsettled_reason: reason.map(str::to_string),
            ..row(ChangeState::Pending, Some(1_760_000_000))
        };
        let rows = vec![
            stuck(Some("scope_outside_tree")),
            stuck(Some("kind_without_predicate")),
            stuck(Some("scope_outside_tree")),
            stuck(None),
            row(ChangeState::Pending, Some(1_760_000_000)),
        ];
        assert_eq!(
            outstanding_summary(&rows),
            "5 outstanding: unmeasurable 3 \
             (kind_without_predicate 1, scope_outside_tree 2), owed 2; \
             never measured 0; oldest measurement 2025-10-09T08:53:20+00:00"
        );
    }

    /// With nothing measured, there is no oldest measurement -- an absent one
    /// must not be reported as a time.
    #[test]
    fn all_unmeasured_rows_report_no_measurement_time() {
        let rows = vec![
            row(ChangeState::Pending, None),
            row(ChangeState::Pending, None),
        ];
        assert_eq!(
            outstanding_summary(&rows),
            "2 outstanding: owed 2; never measured 2"
        );
    }

    /// Reasons are ordered by the closed set, not by row order: the same rows in
    /// a different order read out as the same line, or every diff of two readings
    /// would be noise.
    #[test]
    fn the_reason_order_does_not_follow_the_row_order() {
        let stuck = |reason: UnsettledReason| ChangeLedgerRow {
            state: ChangeState::Pending,
            unsettled_reason: Some(reason.as_str().to_string()),
            ..row(ChangeState::Pending, None)
        };
        let rows = vec![
            stuck(UnsettledReason::KindWithoutPredicate),
            stuck(UnsettledReason::ScopeOutsideTree),
        ];
        assert_eq!(
            outstanding_summary(&rows),
            "2 outstanding: unmeasurable 2 (kind_without_predicate 1, scope_outside_tree 1); \
             never measured 2"
        );
    }

    /// The same row under a different scope, so a set of rows can be told apart
    /// by the identity the pass keys its memory on.
    fn row_at(scope: &str) -> ChangeLedgerRow {
        ChangeLedgerRow {
            identity: ChangeIdentity::new("grep", scope, "fn thing"),
            ..row(ChangeState::Pending, None)
        }
    }

    /// Every reason in the closed set is named on the line, zeroes included. A
    /// reason that emptied has to read as zero rather than vanish: a missing key
    /// and a reason nobody thought to count look the same to the reader.
    #[test]
    fn the_reason_line_names_every_reason_including_the_empty_ones() {
        let mut by_reason = HashMap::new();
        by_reason.insert(UnsettledReason::ScopeOutsideTree, 12);
        by_reason.insert(UnsettledReason::GitFailed, 1);
        assert_eq!(
            reason_summary(&by_reason),
            "revision_unreadable 0, kind_without_predicate 0, predicate_is_a_rendering 0, scope_outside_tree 12, scope_absent_in_revision 0, git_failed 1"
        );
    }

    /// With nothing unanswerable the line still says so, all four at zero: the
    /// absence of the field would otherwise be the only thing saying it, and an
    /// absent field is not a reading.
    #[test]
    fn a_pass_that_could_settle_everything_still_names_the_reasons() {
        assert_eq!(
            reason_summary(&HashMap::new()),
            "revision_unreadable 0, kind_without_predicate 0, predicate_is_a_rendering 0, scope_outside_tree 0, scope_absent_in_revision 0, git_failed 0"
        );
    }

    /// What a dead tree left unjudged, counted the way the loop would have read
    /// it: a row inside its unanswered window is not one this pass was going to
    /// judge, and once that window is up it is.
    #[test]
    fn a_dead_tree_counts_what_this_pass_would_have_judged() {
        let now = Instant::now();
        let rows: Vec<ChangeLedgerRow> = (0..5).map(|n| row_at(&format!("crates/{n}"))).collect();
        let mut unsettled = HashMap::new();
        unsettled.insert(
            ChangeIdentity::new("grep", "crates/0", "fn thing"),
            UnsettledCheck {
                why: "the scope is not in this revision".into(),
                since: now,
            },
        );
        assert_eq!(would_judge(&rows, &unsettled, now), 4);
        assert_eq!(would_judge(&rows, &HashMap::new(), now), 5);
        assert_eq!(would_judge(&rows, &unsettled, now + UNMEASURABLE_RETRY), 5);
    }

    /// The count is of what a pass judges, not of what it read: past the batch
    /// bound the rows beyond it were not going to be judged either, and counting
    /// them would overstate what the failure cost.
    #[test]
    fn the_batch_bound_is_what_a_pass_judges_not_what_it_read() {
        let rows: Vec<ChangeLedgerRow> = (0..MEASUREMENTS_PER_PASS + 1)
            .map(|n| row_at(&format!("crates/{n}")))
            .collect();
        assert_eq!(
            would_judge(&rows, &HashMap::new(), Instant::now()),
            MEASUREMENTS_PER_PASS
        );
    }

    /// A row left alone for not being settleable is asked again once its window
    /// is up. Without the second half, "cannot tell" would harden into "never
    /// looked at again" and a tree that gained the path would go unnoticed.
    #[test]
    fn a_row_is_left_alone_only_until_its_window_is_up() {
        let now = Instant::now();
        let fresh = UnsettledCheck {
            why: "the scope is not in this revision".into(),
            since: now,
        };
        assert!(still_unanswered(&fresh, now));
        assert!(still_unanswered(
            &fresh,
            now + UNMEASURABLE_RETRY - Duration::from_secs(1)
        ));
        assert!(!still_unanswered(&fresh, now + UNMEASURABLE_RETRY));
    }

    /// A landed row in the outstanding set is a broken storage filter, and this
    /// line has to name it rather than fold it into the total.
    #[test]
    fn a_landed_row_in_the_outstanding_set_is_named_as_such() {
        let rows = vec![row(ChangeState::Landed, Some(1_760_000_000))];
        assert_eq!(
            outstanding_summary(&rows),
            "1 outstanding: landed 1 (the storage filter broke); never measured 0; \
             oldest measurement 2025-10-09T08:53:20+00:00"
        );
    }

    /// The id has to be a function of the identity and of nothing else: this loop
    /// re-reads the same outstanding set every period, and an id that moved
    /// between passes would file the same change again on every one of them.
    #[test]
    fn the_task_id_is_the_same_string_for_the_same_identity() {
        let one = ChangeIdentity::new("grep", "crates/x", "fn thing");
        let two = ChangeIdentity::new("grep", "crates/x", "fn thing");
        assert_eq!(dispatch_task_id(&one, 0), dispatch_task_id(&two, 0));
        assert!(dispatch_task_id(&one, 0).starts_with(DISPATCH_TASK_PREFIX));
    }

    /// Two changes in the same part of the tree are two tasks of one project,
    /// not two projects.
    ///
    /// This is the whole difference between a listing that can be summed and a
    /// listing of one-row entries: the goal path mints an id per submission
    /// when the task carries none, and this loop submits one task at a time, so
    /// a task that leaves the loop without a goal lands as its own project. The
    /// assertions are on the pairing -- same scope shares, different scope does
    /// not, and the trailing slash is not a second directory -- rather than on
    /// the literal id, because what has to hold is the grouping.
    #[test]
    fn changes_in_the_same_part_of_the_tree_share_a_project() {
        let with_scope = |scope: &str| {
            let mut handed = row(ChangeState::Pending, Some(1_760_000_000));
            handed.identity = ChangeIdentity::new("grep", scope, "fn thing");
            dispatch_one(&handed, 0).goal_id
        };
        let crates = with_scope("crates");
        // First the claim every line below rests on: the task leaves the loop
        // naming a project at all. Without it the comparisons hold trivially --
        // `None` equals `None` -- and the failure would read as a grouping bug
        // instead of the missing assignment it is.
        let key = crates
            .clone()
            .expect("a dispatched change must name its project");
        assert_eq!(
            crates,
            with_scope("crates"),
            "the same scope must land in the same project"
        );
        assert_eq!(
            crates,
            with_scope("crates/"),
            "a trailing slash is the same directory, not a second project"
        );
        assert_ne!(
            crates,
            with_scope("deploy/helm/cogneva/files/cogneva.json"),
            "two different scopes must not be summed into one project"
        );
        assert!(
            key.starts_with(DISPATCH_PROJECT_PREFIX),
            "the listing has to be able to tell an account-opened project from a \
             submitted goal, got {key}"
        );
        // The root of the repository is still a place, and it still needs a name
        // that is not the empty string: an empty goal id reads as "no project".
        let root = with_scope("").expect("the repository root is still a project");
        assert!(root.starts_with(DISPATCH_PROJECT_PREFIX));
        assert_ne!(root, key);
    }

    /// A project with no root is a group replanning cannot hang work on, and a
    /// project with two roots is refused rather than guessed at -- so a
    /// dispatched change must not be a root of its own project.
    ///
    /// Measured on 2026-10-29: 223 dispatched rows across 35 projects, every one
    /// of them a root, six projects already holding two or more. Those six read
    /// as projects replanning declines to touch, which is the same finding as a
    /// project with no work in it from the outside.
    #[test]
    fn a_dispatched_change_hangs_under_its_projects_anchor() {
        let handed = row(ChangeState::Pending, Some(1_760_000_000));
        let task = dispatch_one(&handed, 0);
        let root = dispatch_project_root(&handed);

        let project = task.goal_id.clone().expect("the change names its project");
        assert_eq!(
            root.goal_id.as_deref(),
            Some(project.as_str()),
            "the anchor belongs to the project it anchors: {root:?}"
        );
        assert_eq!(
            root.parent_task_id, None,
            "the anchor is the row with no parent: {root:?}"
        );
        assert_eq!(root.id, dispatch_project_root_id(&project));
        assert!(
            !root.is_executable,
            "the anchor is where work hangs, not work: {root:?}"
        );
        assert_eq!(
            task.parent_task_id.as_deref(),
            Some(root.id.as_str()),
            "the change hangs under the anchor, so the group holds exactly one root: {task:?}"
        );
    }

    /// However many changes one part of the tree holds, they name one anchor: a
    /// second anchor would be the second root that gets the whole project
    /// refused, and the id has to be stable for the batch to stay idempotent.
    #[test]
    fn one_project_names_one_anchor_however_many_changes_it_holds() {
        let scoped = |scope: &str, literal: &str| {
            let mut handed = row(ChangeState::Pending, Some(1_760_000_000));
            handed.identity = ChangeIdentity::new("grep", scope, literal);
            handed
        };
        let first = scoped("crates", "fn a");
        let second = scoped("crates/", "fn b");
        let elsewhere = scoped("deploy", "fn c");

        assert_eq!(
            dispatch_project_root(&first).id,
            dispatch_project_root(&second).id,
            "one part of the tree is one project, so it names one anchor"
        );
        assert_eq!(
            dispatch_one(&first, 0).parent_task_id,
            dispatch_one(&second, 0).parent_task_id
        );
        assert_ne!(
            dispatch_project_root(&first).id,
            dispatch_project_root(&elsewhere).id,
            "two parts of the tree are two projects, so two anchors"
        );
    }

    /// A project written before the anchor existed holds one root per change,
    /// and replanning refuses a group with two roots rather than guessing. The
    /// hand-over cannot fix a project it never touches again -- a project whose
    /// changes have all finished is never handed anything -- so the settle pass
    /// writes the anchor and hangs the strays under it.
    #[tokio::test]
    async fn a_project_written_with_two_roots_is_hung_under_one_anchor() {
        let graph = Arc::new(
            FakeGraph::default()
                .holding_root_change("change-a", "change-ledger:crates")
                .holding_root_change("change-b", "change-ledger:crates"),
        );
        let control: Arc<dyn OrchestratorControl> = graph.clone();

        let settled = settle_dispatch_parents(&control)
            .await
            .expect("the graph is readable here");

        assert_eq!(
            settled.anchored, 1,
            "the project had no anchor: {settled:?}"
        );
        assert_eq!(settled.reparented, 2, "both rows were roots: {settled:?}");
        assert_eq!(settled.failed, 0);
        let anchor = graph
            .held("change-ledger-project:crates")
            .expect("the anchor is on the graph");
        assert_eq!(anchor.goal_id.as_deref(), Some("change-ledger:crates"));
        assert_eq!(anchor.parent_task_id, None);
        assert!(!anchor.is_executable);
        for id in ["change-a", "change-b"] {
            let row = graph.held(id).expect("the change is still on the graph");
            assert_eq!(
                row.parent_task_id.as_deref(),
                Some("change-ledger-project:crates"),
                "the change hangs under the anchor now: {row:?}"
            );
        }
    }

    /// The settle must be free when the graph is already in shape, or every
    /// start would rewrite a project that never needed it -- and one root is a
    /// shape: a project holding a single change is a project replanning can
    /// hang work on.
    #[tokio::test]
    async fn a_project_already_holding_one_root_costs_no_write() {
        let graph = Arc::new(
            FakeGraph::default()
                .holding_root_change("only-change", "change-ledger:deploy")
                .holding_root_change("change-a", "change-ledger:crates")
                .holding_root_change("change-b", "change-ledger:crates"),
        );
        let control: Arc<dyn OrchestratorControl> = graph.clone();
        settle_dispatch_parents(&control)
            .await
            .expect("the graph is readable here");

        let settled = settle_dispatch_parents(&control)
            .await
            .expect("the graph is readable here");

        assert_eq!(
            settled,
            SettledProjects::default(),
            "a second settle finds nothing left to do"
        );
    }

    /// A change handed over before the criterion existed carries none, and a
    /// change that has stopped being owed is never handed over again -- so the
    /// settle pass writes it. Measured on 2026-10-30: 2328 dispatched rows, none
    /// of them carrying a criterion, which is the largest block of work the
    /// project views draw with no answer to "is it finished".
    ///
    /// The scope is pinned too: this pass writes criteria on changes, and a row
    /// of another kind is not one -- a blanket "fill every row" would rewrite
    /// work whose "done" is somebody else's to define.
    #[tokio::test]
    async fn a_change_handed_over_before_the_criterion_existed_is_given_one() {
        let graph = Arc::new(
            FakeGraph::default()
                .holding_root_change("change-a", "change-ledger:crates")
                .holding_other_kind("not-a-change", "self_signal"),
        );
        let control: Arc<dyn OrchestratorControl> = graph.clone();

        let settled = settle_dispatch_parents(&control)
            .await
            .expect("the graph is readable here");

        assert_eq!(settled.criteria, 1, "{settled:?}");
        assert_eq!(settled.failed, 0, "{settled:?}");
        assert_eq!(settled.remaining, 0, "{settled:?}");
        assert_eq!(
            graph
                .held("change-a")
                .expect("still on the graph")
                .how_it_ends(),
            vec![DISPATCH_ACCEPTANCE.to_string()],
            "the change has to say what closes it"
        );
        assert!(
            graph
                .held("not-a-change")
                .expect("still on the graph")
                .how_it_ends()
                .is_empty(),
            "a row of another kind is not this pass's to fill"
        );
        assert_eq!(
            settle_dispatch_parents(&control)
                .await
                .expect("the graph is readable here"),
            SettledProjects::default(),
            "a second settle finds nothing left to do"
        );
    }

    /// One settle writes a batch and reports the rest on `remaining`, so the
    /// loop can come back instead of holding the pool against a burst of
    /// thousands of writes.
    #[tokio::test]
    async fn a_settle_writes_one_batch_and_says_how_much_is_left() {
        let mut graph = FakeGraph::default();
        let total = SETTLE_BATCH + 3;
        for i in 0..total {
            graph =
                graph.holding_root_change(&format!("change-{i}"), &format!("change-ledger/p{i}"));
        }
        let control: Arc<dyn OrchestratorControl> = Arc::new(graph);

        let settled = settle_dispatch_parents(&control)
            .await
            .expect("the graph is readable here");
        assert_eq!(settled.criteria, SETTLE_BATCH, "{settled:?}");
        assert_eq!(settled.remaining, 3, "{settled:?}");

        let settled = settle_dispatch_parents(&control)
            .await
            .expect("the graph is readable here");
        assert_eq!(settled.criteria, 3, "{settled:?}");
        assert_eq!(settled.remaining, 0, "{settled:?}");

        let tasks = control.get_all_tasks().await;
        assert_eq!(
            tasks.iter().filter(|t| !t.states_how_it_ends()).count(),
            0,
            "after the second settle every change says what closes it"
        );
    }

    /// 结算读不到图，不是「已经补完了」。
    ///
    /// 这一趟的进度只看 `remaining`：折叠读回一份空图，`remaining` 就是 0，
    /// 调用方据此把 `parents_settled` 立起来，这一趟回填此后一辈子不再跑。所以
    /// 读不到要有自己的答案（`None`），调用方见到它就不立这一格。
    #[tokio::test]
    async fn a_settle_that_cannot_read_the_graph_is_not_a_settle_that_finished() {
        let graph = Arc::new(FakeGraph::default().forgetting_the_graph());
        let control: Arc<dyn OrchestratorControl> = graph.clone();

        assert!(
            settle_dispatch_parents(&control).await.is_none(),
            "读不到图的一拍既没补上什么、也没法说还剩多少——它不该答成「补完了」"
        );
    }

    /// 回填普通行时读不到那一行，不是「这行不在了」：它留到下一拍。
    ///
    /// 当作行没了就会 `continue`，`remaining` 停在 0 —— 这一趟于是宣布自己补完了，
    /// 而那一行的判据此后没人再写。
    #[tokio::test]
    async fn a_dispatched_row_that_cannot_be_read_keeps_the_back_fill_asking() {
        let row = ChangeLedgerRow {
            identity: ChangeIdentity::new("grep", "crates/x", "fn a"),
            ..row(ChangeState::Pending, None)
        };
        // 今天写下的行自带判据（by construction），这里要的是那一代之前写下的
        // 行：判据空着，才在回填的射程里。
        let mut orphan = dispatch_one(&row, 0);
        orphan.terminal.clear();
        let graph = Arc::new(FakeGraph::default().forgetting_the_graph());
        let control: Arc<dyn OrchestratorControl> = graph.clone();
        let mut settled = SettledProjects::default();

        fill_dispatch_criteria(&control, std::slice::from_ref(&orphan), &mut settled).await;

        assert_eq!(settled.criteria, 0, "{settled:?}");
        assert_eq!(settled.failed, 0, "读不到不是写失败：{settled:?}");
        assert_eq!(settled.remaining, 1, "读不到的行要留到下一拍：{settled:?}");
    }

    /// 下发这一趟读不到图，就一条都不下发。
    ///
    /// 折叠读会让交接索引空着：每一行欠账都被当成「图上没有」，于是照 generation 0
    /// 再投一次 —— 那个 id 很可能还在库里，目标那条路对重复 id 是直接报错的。与
    /// 上面普查、欠账集读不到时给的是同一个答案：这一趟什么也不交出去。
    #[tokio::test]
    async fn a_pass_that_cannot_read_the_graph_hands_nothing_over() {
        let rows: Vec<ChangeLedgerRow> = ["fn a", "fn b"]
            .iter()
            .map(|literal| ChangeLedgerRow {
                identity: ChangeIdentity::new("grep", "crates/x", *literal),
                ..row(ChangeState::Pending, None)
            })
            .collect();
        let store = FakeLedger {
            rows: rows.clone(),
            ..Default::default()
        };
        let graph = Arc::new(FakeGraph::default().forgetting_the_graph());
        let control: Arc<dyn OrchestratorControl> = graph.clone();

        dispatch_pass(
            &store,
            &control,
            &HashMap::new(),
            None,
            None,
            None,
            None,
            &[],
            None,
            None,
            None,
            None,
        )
        .await;

        assert!(
            graph.submitted().is_empty(),
            "读不到图的一趟不该把欠账按 generation 0 再投一次：{:?}",
            graph.submitted()
        );
        assert!(
            store.written().is_empty(),
            "读不到图的一趟没有可写的读数，不该写出一行"
        );
    }

    /// 代次那一问答不上来时，欠账留在账上，不按 generation 0 投出去。
    ///
    /// 代次走查的每一步都是「这一代有没有被占着」。读不出来当成「没有」，走查就断在
    /// 这里、照那一代投出去——而那个 id 很可能还在库里，目标那条路对重复 id 是直接
    /// 报错的，此后每一趟都报。所以读不到时这一行按「欠着、这一趟没交出去」记账。
    #[tokio::test]
    async fn an_owed_row_whose_generation_cannot_be_read_is_left_owed() {
        let row = ChangeLedgerRow {
            identity: ChangeIdentity::new("grep", "crates/x", "fn a"),
            ..row(ChangeState::Pending, None)
        };
        let store = FakeLedger {
            rows: vec![row.clone()],
            ..Default::default()
        };
        let graph =
            Arc::new(FakeGraph::default().with_unreadable(&dispatch_task_id(&row.identity, 0)));
        let control: Arc<dyn OrchestratorControl> = graph.clone();

        dispatch_pass(
            &store,
            &control,
            &HashMap::new(),
            None,
            None,
            None,
            None,
            &[],
            None,
            None,
            None,
            None,
        )
        .await;

        assert!(
            graph.submitted().is_empty(),
            "代次读不到时不该照那一代投出去：{:?}",
            graph.submitted()
        );
        let state = store.written().pop().expect("the pass wrote its row");
        assert_eq!(
            state.held_back, 1,
            "这一行是「欠着、这一趟没交出去」：{state:?}"
        );
        assert_eq!(state.submitted, 0, "{state:?}");
        assert_eq!(state.failed, 0, "读不到不是投递失败：{state:?}");
    }

    /// 放回交接之前的那一读问不上来时，这一条不收回。
    ///
    /// 收回是照着「这条从没开始」的结论去取消一行；读不出来就不能得出这个结论，
    /// 而 store 那边取消一条已经在跑的任务是不会抱怨的——这一读就是拦它的那道门。
    #[tokio::test]
    async fn a_hand_over_that_cannot_be_read_is_not_taken_back() {
        let rows: Vec<ChangeLedgerRow> = ["fn a", "fn b", "fn c"]
            .iter()
            .map(|literal| ChangeLedgerRow {
                identity: ChangeIdentity::new("grep", "crates/x", *literal),
                ..row(ChangeState::Pending, None)
            })
            .collect();
        let store = FakeLedger {
            rows: rows.clone(),
            ..Default::default()
        };
        let mut graph = FakeGraph::default();
        for row in &rows {
            graph = graph.holding_handover(row, TaskStatus::Pending);
        }
        let unreadable = dispatch_task_id(&rows[0].identity, 0);
        let graph = Arc::new(graph.with_unreadable(&unreadable));
        let control: Arc<dyn OrchestratorControl> = graph.clone();

        dispatch_pass(
            &store,
            &control,
            &HashMap::new(),
            None,
            None,
            None,
            None,
            &[],
            None,
            None,
            None,
            None,
        )
        .await;

        let kept = graph.held(&unreadable).expect("它还拿着那一行");
        assert_eq!(
            kept.status,
            TaskStatus::Pending,
            "读不到「从没开始」的那一条不能被收回"
        );
        assert!(
            !graph.cancelled().iter().any(|(id, _)| id == &unreadable),
            "读不到的一条不该被取消：{:?}",
            graph.cancelled()
        );
    }

    /// A dispatched change declares a rank below the one a task lands on by
    /// default, and the rest of the row is unchanged by that.
    ///
    /// The rank is what admission reads, so this is the whole difference between
    /// a customer's goal waiting behind a thousand housekeeping rows and not: the
    /// loop states its own rank instead of leaving it at the default the graph
    /// fills in. Asserting the payload too keeps the extraction honest -- moving
    /// the construction into its own function must not quietly drop the marker
    /// the change-generation path is routed on.
    #[test]
    fn a_dispatched_change_declares_a_rank_below_the_default() {
        let task = dispatch_one(&row(ChangeState::Pending, Some(1_760_000_000)), 0);
        let default_rank =
            Task::new("t", TaskType::Custom("x".into()), serde_json::json!({})).priority;
        assert!(
            task.priority < default_rank,
            "a dispatched change must rank below the default ({default_rank}), got {}",
            task.priority
        );
        assert!(task.id.starts_with(DISPATCH_TASK_PREFIX));
        assert_eq!(task.input["task_kind"], DISPATCH_TASK_KIND);
        assert_eq!(task.input["evolution_mode"], "generate_change");
    }

    /// 一个派出项目说得出自己属于哪一面，而它的变更行不带面。
    ///
    /// 面写在锚点上，是因为分解器与归属读数都从目标那一行取：这条目标分解不了时，
    /// 判退行带着的就是这一格；空着，那一行只能读成 `no_face`，谁也说不清该谁动
    /// ——2026-11-03 实测的两条正 firing 里有一条就是这么来的。
    ///
    /// 变更行不带面是**故意的**：带上面它就成了某个面的活，而人员那一路会把该面
    /// 所有没主的行绑到那个面上的人，等于把这几千条共享队列里的行交到一个人手上。
    /// 所以这一格钉两头，缺一头都是错。
    #[test]
    fn a_dispatched_project_declares_its_face_and_leaves_its_changes_in_the_queue() {
        let row = row(ChangeState::Pending, Some(1_760_000_000));
        let anchor = dispatch_project_root(&row);
        assert_eq!(
            anchor.face_id.as_deref(),
            Some(DISPATCH_FACE),
            "锚点没有面，这条目标判退时就只能读成 no_face"
        );
        let task = dispatch_one(&row, 0);
        assert_eq!(task.goal_id, anchor.goal_id);
        assert_eq!(
            task.face_id, None,
            "派出的变更带上面会把共享队列里的行绑到一个人手上"
        );
    }

    /// 交出去的每一条变更都说清「做完」是什么意思，而且说的就是账自己那个终态。
    ///
    /// 这一格挡的是空着：现网 2300 多条派出行一条验收标准都没有，项目视图里
    /// 每一条都是关不掉的活。判据必须落在账的两个终态上——写成「产物看着没问题」
    /// 这类话，就没有任何一条读数能把它清掉。
    #[test]
    fn a_dispatched_change_states_what_done_means_in_the_account_s_own_terms() {
        let task = dispatch_one(&row(ChangeState::Pending, Some(1_760_000_000)), 0);
        assert_eq!(task.how_it_ends(), vec![DISPATCH_ACCEPTANCE.to_string()]);
        assert!(
            DISPATCH_ACCEPTANCE.contains(ChangeState::Landed.as_str()),
            "验收标准点名的不是账上唯一的终态：{DISPATCH_ACCEPTANCE}"
        );
        assert!(
            !DISPATCH_ACCEPTANCE.contains("retired"),
            "验收标准还点名了账上已经没有的终态，那一行永远等不到：{DISPATCH_ACCEPTANCE}"
        );
        assert!(
            DISPATCH_ACCEPTANCE.contains("outstanding"),
            "没写清它清掉的正是这一行欠着的那一格：{DISPATCH_ACCEPTANCE}"
        );
    }

    /// A stated band lifts the handover by exactly the band's own rank, so the
    /// order the pass hands rows over in survives into the graph that decides
    /// what runs next.
    ///
    /// Asserted as a ladder rather than as four literals: what has to hold is
    /// that the rank rises with the band, that the least urgent stated band is
    /// still above every unstated row, and that a row nobody prioritised keeps
    /// the floor the previous rule established. Pinning the numbers would pass
    /// for a mapping that is ordered and wrong about the floor.
    #[test]
    fn a_stated_band_lifts_the_handover_the_way_it_orders_the_read() {
        let with_band = |band: ChangePriority| {
            let mut handed = row(ChangeState::Pending, Some(1_760_000_000));
            handed.sources = vec![ChangeSource {
                doc: "2026-10-21_doc.md".into(),
                verdict: None,
                priority: band,
                block: ChangeBlock::NONE,
            }];
            dispatch_one(&handed, 0).priority
        };
        let ladder: Vec<i32> = [
            ChangePriority::Unstated,
            ChangePriority::P3,
            ChangePriority::P2,
            ChangePriority::P1,
            ChangePriority::P0,
        ]
        .into_iter()
        .map(with_band)
        .collect();
        assert!(
            ladder.windows(2).all(|pair| pair[0] < pair[1]),
            "the rank must rise with the band, got {ladder:?}"
        );
        let default_rank =
            Task::new("t", TaskType::Custom("x".into()), serde_json::json!({})).priority;
        assert_eq!(ladder[0], DISPATCH_TASK_PRIORITY);
        assert!(
            ladder[0] < default_rank,
            "a row nobody prioritised keeps the floor below the default ({default_rank})"
        );
    }

    /// A change holding the line is filed at P0 whatever its documents said.
    ///
    /// The rank is the account's own measured answer, not a document's claim:
    /// a commit delivered this change and the tree has not confirmed it, so
    /// everything else measured at that revision stands on it. The pass takes
    /// it first, and filing the handover at the band its documents stated
    /// would undo that ordering one step later -- which is exactly the fault
    /// the band lift was added to fix.
    #[test]
    fn a_change_holding_the_line_is_filed_at_p0_whatever_its_documents_said() {
        let mut owed = row(ChangeState::Pending, Some(1_760_000_000));
        owed.sources = vec![ChangeSource {
            doc: "2026-10-21_doc.md".into(),
            verdict: None,
            priority: ChangePriority::Unstated,
            block: ChangeBlock::NONE,
        }];
        let quiet = dispatch_one(&owed, 0).priority;

        owed.delivered_rev = Some("abc1234".into());
        let holding = dispatch_one(&owed, 0).priority;

        assert_eq!(
            holding,
            DISPATCH_TASK_PRIORITY + i32::from(ChangePriority::P0.rank()),
            "a delivered but unconfirmed change is filed at the top band"
        );
        assert!(
            holding > quiet,
            "holding the line outranks every stated band"
        );

        // A document that states P0 and a row that holds the line are the same
        // rank: the account adds no sixth level for a consumer to learn.
        owed.state = ChangeState::Landed;
        owed.delivered_rev = Some("abc1234".into());
        let landed = dispatch_one(&owed, 0).priority;
        assert_eq!(landed, quiet, "a landed change holds nothing");
    }

    /// Generation 0 is the identity alone -- the id every handover carried before
    /// generations existed -- so a change dispatched earlier is still found under
    /// its own id and read as in flight rather than filed a second time. A re-arm
    /// is the one thing that moves it, and it has to move it, or the goal path
    /// would take the repeated id for the handover already under way.
    #[test]
    fn only_a_rearm_moves_the_generation() {
        let id = ChangeIdentity::new("grep", "crates/x", "fn thing");
        let base = dispatch_task_id(&id, 0);
        assert_eq!(base.len(), DISPATCH_TASK_PREFIX.len() + 16);
        assert_ne!(dispatch_task_id(&id, 1), base);
        assert_ne!(dispatch_task_id(&id, 1), dispatch_task_id(&id, 2));
        assert!(!dispatch_task_id(&id, 1).starts_with(&format!("{base}-r0")));
    }

    /// A reader that wants every id under which one change was worked has to be
    /// handed the whole closed set by the crate that owns the rule. Two things
    /// go wrong otherwise: a caller that recomputes them is a second copy of the
    /// hash rule, and a caller that stops at generation 0 reports the tokens of
    /// a re-armed change as its first attempt's alone -- an undercount that
    /// reads exactly like a cheap change.
    #[test]
    fn every_generation_a_change_can_be_worked_under_is_handed_to_the_reader() {
        let id = ChangeIdentity::new("grep", "crates/x", "fn thing");
        let ids = dispatch_task_ids(&id);
        assert_eq!(ids.len() as u32, dispatch_rearm_limit() + 1);
        assert_eq!(ids[0], dispatch_task_id(&id, 0));
        assert_eq!(ids[0], handover_task_prefix(&id));
        let unique: std::collections::BTreeSet<&String> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len(), "generations must not share an id");
        // The ids of one change never read as the ids of another.
        let other = ChangeIdentity::new("grep", "crates/x", "fn other");
        assert!(dispatch_task_ids(&other).iter().all(|id| !ids.contains(id)));
    }

    /// Two identities that render the same string must not share an id. The
    /// flattened form separates its parts with the same character a literal is
    /// full of, so a split of `a:b:c` is two changes by what they name and one
    /// string by how they read -- and an id read off that string would hand over
    /// whichever of them came second and leave the other owed forever.
    #[test]
    fn identities_that_render_alike_get_different_task_ids() {
        let split_early = ChangeIdentity::new("grep", "a", "b:c");
        let split_late = ChangeIdentity::new("grep", "a:b", "c");
        assert_eq!(split_early.as_key(), split_late.as_key());
        assert_ne!(
            dispatch_task_id(&split_early, 0),
            dispatch_task_id(&split_late, 0)
        );
    }

    /// The derivation is the edge between a ledger row and the product of its
    /// handover: the graph's task table is pruned and cleared per workspace, so a
    /// reader cannot join to it, but a ledger row is kept, and its identity fixes
    /// the id of every handover it ever made. Recomputing the id and matching it
    /// as a prefix against the event stream is how the product is found again --
    /// which only works while this function still produces the id the graph was
    /// actually given. The pairs below were read off the live platform; if this
    /// function ever changes, those readers stop finding their rows and this goes
    /// red first, so the change has to be a migration rather than a quiet edit.
    #[test]
    fn the_id_a_ledger_row_derives_is_the_one_the_live_graph_was_given() {
        let veto = ChangeIdentity::new("grep", "crates/cog-eval/src", "veto");
        assert_eq!(dispatch_task_id(&veto, 0), "change-ledger-be840a05eb11635e");
        let gap = ChangeIdentity::new("grep", "crates/cog-reflection/src", "capability_gap");
        assert_eq!(dispatch_task_id(&gap, 0), "change-ledger-6622446d99af92a0");
    }

    /// A re-arm is a different row in the graph under a different id, and the
    /// ledger fixes that id too -- so a reader looking for the product has to
    /// reach the generation the change actually died on, not only the first.
    #[test]
    fn a_re_arm_derives_an_id_the_first_handover_did_not_use() {
        let identity = ChangeIdentity::new("grep", "crates/cog-eval/src", "veto");
        assert_eq!(
            dispatch_task_id(&identity, 1),
            "change-ledger-be840a05eb11635e-r1"
        );
        assert_ne!(
            dispatch_task_id(&identity, 1),
            dispatch_task_id(&identity, 0)
        );
    }

    /// The two verdicts a finished task can carry are opposites, and the row the
    /// graph holds does not say which without being read. An environment refusal
    /// leaves the change owed; the change's own failure does not.
    #[test]
    fn an_environment_refusal_is_told_from_the_works_own_failure() {
        let env = Task::new(
            "id".to_string(),
            TaskType::Custom("change_ledger".into()),
            serde_json::json!({}),
        );
        let mut dead_env = env.clone();
        dead_env.status = TaskStatus::Failed;
        dead_env.error = Some(
            "Agent execution error: terminal_env_failure: environment_error: \
             LLM upstream refused (auth_rejected)"
                .into(),
        );
        assert!(matches!(
            classify_handover(&dead_env),
            Handover::DeadEnvironment
        ));

        let mut dead_work = env.clone();
        dead_work.status = TaskStatus::Failed;
        dead_work.error = Some("degenerate_loop: the same failure repeated".into());
        assert!(matches!(classify_handover(&dead_work), Handover::DeadWork));

        // The typed channel answers on its own: a task that carries the cause as
        // a value is judged by it even when its text names nothing. The live
        // table leaves this field empty today, so both channels have to reach
        // the same verdict or the answer would depend on which one a task wrote.
        let mut typed = env.clone();
        typed.status = TaskStatus::Failed;
        typed.error = Some("Agent execution error: the run did not finish".into());
        typed.error_cause = Some(UpstreamFailure::Auth);
        assert!(matches!(
            classify_handover(&typed),
            Handover::DeadEnvironment
        ));

        let mut in_flight = env;
        in_flight.status = TaskStatus::Running;
        assert!(matches!(classify_handover(&in_flight), Handover::InFlight));
    }

    /// The re-arm budget is read from the executor's own matrix rather than
    /// written here: a literal would keep the two in step only until somebody
    /// changed the declared budget. The executor's *effective* budget for these
    /// failures is zero, and acting on that difference is what this module is.
    #[test]
    fn the_rearm_budget_is_the_task_types_rearm_budget() {
        assert_eq!(
            dispatch_rearm_limit(),
            crate::dag_executor::RetryMatrix::defaults()
                .max_retries(&TaskType::Custom(DISPATCH_TASK_KIND.to_string()))
        );
    }

    /// The goal is the change's own words. A title is a reading's restatement of
    /// what is wanted; the identity is only where to look, so it is the fallback
    /// and not the first choice.
    #[test]
    fn the_goal_prefers_the_title_and_falls_back_to_the_identity() {
        let titled = ChangeLedgerRow {
            title: Some("  make the gate read the  reading  ".into()),
            ..row(ChangeState::Pending, None)
        };
        assert_eq!(dispatch_goal(&titled), "make the gate read the reading");

        let asserted = ChangeLedgerRow {
            title: None,
            assertion: Some("the gate reads the reading".into()),
            ..row(ChangeState::Pending, None)
        };
        assert_eq!(dispatch_goal(&asserted), "the gate reads the reading");

        let bare = row(ChangeState::Pending, None);
        assert_eq!(dispatch_goal(&bare), bare.identity.as_key());
    }

    /// What was left out is on the line, by the reason it was left out.
    /// Otherwise a ledger whose whole outstanding set is unmeasurable reads
    /// exactly like one with nothing owed.
    #[test]
    fn the_held_back_line_names_every_row_that_was_not_handed_over() {
        let stuck = |reason: UnsettledReason| ChangeLedgerRow {
            unsettled_reason: Some(reason.as_str().to_string()),
            ..row(ChangeState::Pending, None)
        };
        let judged_out = |reason: RetireReason| ChangeLedgerRow {
            retire_reason: Some(reason),
            ..row(ChangeState::Pending, None)
        };
        let rows = vec![
            judged_out(RetireReason::Fixture),
            row(ChangeState::Pending, None),
            stuck(UnsettledReason::ScopeOutsideTree),
            stuck(UnsettledReason::KindWithoutPredicate),
        ];
        assert_eq!(held_back_summary(&rows), "unmeasurable 2, judged-out 1");
        assert_eq!(held_back_summary(&[row(ChangeState::Pending, None)]), "");
    }

    /// A `pending` row the pass could not settle is not handed over. It carries
    /// the state work is handed over in -- an unsettled look moves no state, so
    /// the row keeps whatever a document gave it -- and handing it over anyway
    /// would put a task on the goal path that no artifact can ever close, for a
    /// change the tree may already hold.
    #[test]
    fn a_row_the_pass_could_not_settle_is_not_handed_over() {
        let rows = vec![
            row_at("crates/a"),
            row_at("crates/b"),
            ChangeLedgerRow {
                state: ChangeState::Landed,
                ..row_at("crates/c")
            },
        ];
        let mut unsettled = HashMap::new();
        unsettled.insert(
            ChangeIdentity::new("grep", "crates/b", "fn thing"),
            UnsettledCheck {
                why: "the predicate is a finding written out".into(),
                since: Instant::now(),
            },
        );
        let handed = dispatchable(&rows, &unsettled);
        assert_eq!(handed.len(), 1, "{handed:?}");
        assert_eq!(handed[0].identity.scope, "crates/a");

        // And with nothing unanswered, the pending row comes back: the exclusion
        // is the pass's own finding and not a property of the state.
        assert_eq!(dispatchable(&rows, &HashMap::new()).len(), 2);
    }

    /// A principle ledger row, with only the columns this intake reads set.
    fn principle_row(
        slug: &str,
        check_kind: Option<PrincipleCheckKind>,
        lead: Option<&str>,
    ) -> PrincipleRow {
        PrincipleRow {
            slug: slug.to_string(),
            lead: lead.map(str::to_string),
            carrier_path: None,
            carrier_sha256: None,
            host_gate: None,
            where_red: None,
            platform_gate: None,
            check_kind,
            priority: ChangePriority::Unstated,
            state: None,
            refusals: 0,
            last_refused_at: None,
            first_seen_at: Utc.timestamp_opt(1_760_000_000, 0).unwrap(),
            measured_at: None,
            measured_rev: None,
        }
    }

    /// A principle ledger row as the gates left it: refused, with the count, the
    /// instant of the last refusal and the gate that did the refusing.
    ///
    /// Built on `principle_row` so that the two readings' fixtures differ in
    /// exactly what the readings differ in -- a fixture assembled from scratch
    /// could drift in a column neither intake reads and hide that.
    fn refused_principle_row(
        slug: &str,
        check_kind: Option<PrincipleCheckKind>,
        lead: Option<&str>,
        host_gate: Option<&str>,
        refusals: i64,
        last_refused_at: Option<i64>,
    ) -> PrincipleRow {
        PrincipleRow {
            host_gate: host_gate.map(str::to_string),
            refusals,
            last_refused_at: last_refused_at.map(|at| Utc.timestamp_opt(at, 0).unwrap()),
            ..principle_row(slug, check_kind, lead)
        }
    }

    /// An unpaid principle whose tier is declared becomes a check against the
    /// tree's own declaration of its gate.
    ///
    /// All three parts of the identity are the mapping. The kind is `grep`,
    /// because what lands the row is the tree carrying a declaration. The scope is
    /// the platform's sources, where the principle ledger's own look reads that
    /// declaration from -- a narrower one would report a principle as ungated
    /// while the account that says it is owed finds its gate. The literal is the
    /// declaration's own words up to the slug, without the comment marker: both
    /// ends are word characters, which is what makes the judge anchor it and what
    /// keeps a longer slug from closing this row.
    #[test]
    fn an_unpaid_principle_becomes_a_check_against_the_trees_declaration() {
        let (rows, unaimed) = principle_debt_readings(
            &[principle_row(
                "feedback_x",
                Some(PrincipleCheckKind::Tree),
                Some("a reading must be quoted with its construction"),
            )],
            None,
        );
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(unaimed.is_empty(), "{}", unaimed.summary());
        assert_eq!(rows[0].identity.kind, GREP_KIND);
        assert_eq!(rows[0].identity.scope, PRINCIPLE_GATE_SCOPE);
        assert_eq!(rows[0].identity.literal, "principle: feedback_x");
        assert_eq!(rows[0].source.doc, PRINCIPLE_LEDGER_SOURCE);
        assert_eq!(rows[0].source.verdict, None);
        assert_eq!(rows[0].source.priority, ChangePriority::Unstated);
        // A rule nothing has refused carries no assertion: the account holds a
        // count, and a zero in it is not a statement that the rule was kept.
        assert_eq!(rows[0].assertion, None);
        // The goal is a short title and then the details. The first line is what
        // the landing header shows, so it has to name the rule in few words; the
        // details name the lane the tier puts the check in and the rule's own
        // sentence, because a goal that named only the slug would tell a
        // generator where to look and not what is wanted there.
        assert_eq!(
            rows[0].title.as_deref(),
            Some(
                "Gate: x\n\nGive the principle `feedback_x` the gate it is owed: a check answering \
                 from this tree at one revision, the way the platform's own tests answer, declared \
                 in the header of the test that carries it. The rule itself: a reading must be \
                 quoted with its construction"
            )
        );
    }

    /// A temporary repository holding exactly the files given, committed on
    /// `main`, so a reading of declarations is asked of a tree and not of a mock.
    fn repo_holding(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let bare = dir.path().join("bare");
        let work = dir.path().join("work");
        std::fs::create_dir_all(&work).expect("the scratch worktree");
        let bare_s = bare.to_str().expect("a path this host can spell");
        let work_s = work.to_str().expect("a path this host can spell");
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .output()
                .expect("git on the test host");
            assert!(
                out.status.success(),
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        git(&["init", "-q", "--bare", "-b", "main", bare_s]);
        git(&["--git-dir", bare_s, "config", "user.email", "t@example.com"]);
        git(&["--git-dir", bare_s, "config", "user.name", "t"]);
        for (path, body) in files {
            let full = work.join(path);
            std::fs::create_dir_all(full.parent().expect("a parent")).expect("the fixture dir");
            std::fs::write(full, body).expect("the fixture file");
        }
        git(&["--git-dir", bare_s, "--work-tree", work_s, "add", "--all"]);
        git(&[
            "--git-dir",
            bare_s,
            "--work-tree",
            work_s,
            "commit",
            "-q",
            "-m",
            "fixture",
        ]);
        dir
    }

    /// A landing that predates the parent reading gets one at the revision it
    /// landed at, not at today's.
    ///
    /// The distinction is the whole point of the column: asked at today's parent,
    /// a row that landed days ago answers "already there" every time, and the
    /// count of landings a pipeline reports would say it built nothing. The
    /// revision comes from the account's event log, which the fake stands in for
    /// with the row's own `measured_rev`; the tree is real, so the two answers
    /// are the tree's.
    #[tokio::test]
    async fn a_landing_from_before_the_column_gets_its_parent_read_at_its_own_revision() {
        let dir = repo_holding(&[("crates/a/src/lib.rs", "pub fn a() {}\n")]);
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let work = dir.path().join("work");
        std::fs::write(
            work.join("crates/a/src/lib.rs"),
            "pub fn a() {}\npub fn b() {}\n",
        )
        .expect("the second revision's file");
        let bare = dir.path().join("bare");
        let bare_s = bare.to_str().expect("a spellable path");
        let work_s = work.to_str().expect("a spellable path");
        for args in [
            vec!["--git-dir", bare_s, "--work-tree", work_s, "add", "--all"],
            vec![
                "--git-dir",
                bare_s,
                "--work-tree",
                work_s,
                "commit",
                "-q",
                "-m",
                "second",
            ],
        ] {
            let out = std::process::Command::new("git")
                .args(&args)
                .output()
                .expect("git on the test host");
            assert!(
                out.status.success(),
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        let landed_rev = tree.rev().await.expect("the second head resolves");

        let brought = ChangeIdentity::new(GREP_KIND, "crates/a/src/lib.rs", "pub fn b()");
        let already = ChangeIdentity::new(GREP_KIND, "crates/a/src/lib.rs", "pub fn a()");
        let landed = |identity: ChangeIdentity| ChangeLedgerRow {
            identity,
            measured_rev: Some(landed_rev.clone()),
            ..row(ChangeState::Landed, Some(1_760_000_100))
        };
        let store = FakeLedger {
            rows: vec![landed(brought.clone()), landed(already.clone())],
            ..Default::default()
        };

        let written = backfill_parent_observations(&store, &tree, 10).await;
        assert_eq!(written, 2, "both landings are filled in one pass");
        let observations = store.parent_observations();
        assert_eq!(
            observations
                .iter()
                .find(|(identity, _)| identity == &brought)
                .map(|(_, reading)| reading.as_str()),
            Some("absent"),
            "the parent does not hold this literal, so this landing brought it"
        );
        assert_eq!(
            observations
                .iter()
                .find(|(identity, _)| identity == &already)
                .map(|(_, reading)| reading.as_str()),
            Some("satisfied"),
            "the parent already held this literal, so the landing recorded it"
        );

        // A second sweep writes nothing: the row has left the set of landings
        // without a reading, and rewriting it would let a later pass speak for a
        // landing it did not see.
        assert_eq!(
            backfill_parent_observations(&store, &tree, 10).await,
            0,
            "a landing that already has a reading is not written again"
        );
    }

    /// A gate outside the sources is found where it is declared, not where the
    /// account has always looked.
    ///
    /// The tree is the authority here for the reason it is everywhere else in
    /// this account: the declaration is a line in a file, and whether that file
    /// sits under `crates/` is not a fact about whether the rule is enforced.
    #[tokio::test]
    async fn a_declaration_outside_the_sources_is_read_where_it_is_written() {
        let dir = repo_holding(&[
            (
                "deploy/scripts/tests/gate.test.sh",
                "#!/usr/bin/env bash\n# principle: feedback_deploy\n",
            ),
            (
                "crates/x/tests/gate_test.rs",
                "//! principle: feedback_source\n",
            ),
            // A document whose heading is the declaration, character for
            // character: the shape matches, and what keeps it out of the account
            // is that a document is not a carrier.
            (
                "docs/notes.md",
                "# principle: feedback_quoted\n\nThis heading is not a gate.\n",
            ),
        ]);
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let rev = tree.rev().await.expect("the fixture revision");
        let scopes = declared_gate_scopes(&tree, Some(&rev))
            .await
            .expect("a readable tree is a reading");
        // The rule declared in the sources keeps the identity it has always had:
        // the reading must not rewrite the root of a row that closes there.
        assert!(
            !scopes.contains_key("feedback_source"),
            "a rule declared under the sources moved the root of its row: {scopes:?}"
        );
        assert_eq!(
            scopes.get("feedback_deploy").map(String::as_str),
            Some("deploy/scripts/tests")
        );
        // Prose is not a gate: a document quoting the declaration must not close
        // the row of a rule nothing enforces.
        assert!(
            !scopes.contains_key("feedback_quoted"),
            "a quoted declaration was read as a gate: {scopes:?}"
        );
        // A tree that was never resolved is no reading at all, so nothing is
        // relocated on a pass whose tree could not be found.
        assert!(
            declared_gate_scopes(&tree, None).await.is_none(),
            "an unresolved revision produced a reading"
        );
    }

    /// The retirement is owed exactly when the row is asked of a root its
    /// declaration no longer sits under.
    ///
    /// Each `None` here is a different reason, and a rule that collapsed them
    /// would retire rows that are exactly where they belong.
    #[test]
    fn a_retirement_is_owed_only_when_the_declaration_moved() {
        let mut declared = HashMap::new();
        declared.insert(
            "feedback_moved".to_string(),
            "deploy/scripts/tests".to_string(),
        );
        let identity =
            |kind: &str, scope: &str, literal: &str| ChangeIdentity::new(kind, scope, literal);
        assert_eq!(
            relocated_scope(
                &identity(GREP_KIND, PRINCIPLE_GATE_SCOPE, "principle: feedback_moved"),
                &declared
            ),
            Some("deploy/scripts/tests")
        );
        // Already asked of the root the declaration sits under: the ordinary
        // case, not a move.
        assert_eq!(
            relocated_scope(
                &identity(
                    GREP_KIND,
                    "deploy/scripts/tests",
                    "principle: feedback_moved"
                ),
                &declared
            ),
            None
        );
        // A rule this reading did not place anywhere else.
        assert_eq!(
            relocated_scope(
                &identity(
                    GREP_KIND,
                    PRINCIPLE_GATE_SCOPE,
                    "principle: feedback_elsewhere"
                ),
                &declared
            ),
            None
        );
        // Not a principle declaration at all.
        assert_eq!(
            relocated_scope(
                &identity(GREP_KIND, PRINCIPLE_GATE_SCOPE, "feedback_moved"),
                &declared
            ),
            None
        );
        assert_eq!(
            relocated_scope(
                &identity("exists", PRINCIPLE_GATE_SCOPE, "principle: feedback_moved"),
                &declared
            ),
            None
        );
    }

    /// A row left under the old root leaves the account on a real pass.
    ///
    /// The pure rule above only says which identities are owed a retirement; the
    /// pass is what writes it, and a pass that reads declarations from one place
    /// and rows from another can satisfy the rule and still leave the twin
    /// outstanding. Measured on 2026-10-22: after the intake started minting a
    /// rule's row under the root its gate is declared in, the row under `crates`
    /// was still measured against that root on every pass -- the same demand
    /// carried by two identities, one of which could never close.
    #[tokio::test]
    async fn a_pass_retires_the_row_the_declaration_left_behind() {
        let dir = repo_holding(&[(
            "deploy/scripts/tests/gate.test.sh",
            "#!/usr/bin/env bash\n# principle: feedback_deploy\n",
        )]);
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let store = FakeLedger {
            rows: vec![ChangeLedgerRow {
                identity: ChangeIdentity::new(
                    GREP_KIND,
                    PRINCIPLE_GATE_SCOPE,
                    "principle: feedback_deploy",
                ),
                ..row(ChangeState::Pending, None)
            }],
            ..Default::default()
        };
        let mut unsettled = HashMap::new();

        let snapshot = tree.snapshot().await.expect("the fixture is readable");
        let declared = declared_gate_scopes(&tree, Some(snapshot.rev()))
            .await
            .expect("a readable tree is a reading");
        assert!(
            declared.contains_key("feedback_deploy"),
            "the pass cannot relocate a rule whose declaration it did not read: {declared:?}"
        );

        measure_pass(&store, &tree, &mut unsettled, &[], None).await;

        let measurements = store.measurements();
        assert_eq!(measurements.len(), 1, "{measurements:?}");
        assert_eq!(
            measurements[0].state,
            ChangeState::Pending,
            "a relocation is a judgement about the row, not a completion of it"
        );
        assert_eq!(
            measurements[0].retire_reason,
            Some(RetireReason::Superseded),
            "the row is retired because the demand moved, not because its check passed"
        );
        assert!(
            !unsettled.contains_key(&ChangeIdentity::new(
                GREP_KIND,
                PRINCIPLE_GATE_SCOPE,
                "principle: feedback_deploy"
            )),
            "a retired row is not left waiting to be asked again"
        );
    }

    /// The reading that mints an unpaid rule's row asks it of the root the gate
    /// is declared under.
    #[test]
    fn an_unpaid_principle_is_asked_of_the_root_its_gate_is_declared_under() {
        let mut declared = HashMap::new();
        declared.insert(
            "feedback_deploy".to_string(),
            "deploy/scripts/tests".to_string(),
        );
        let (rows, unaimed) = principle_debt_readings(
            &[
                principle_row("feedback_deploy", Some(PrincipleCheckKind::Tree), None),
                principle_row("feedback_unwritten", Some(PrincipleCheckKind::Tree), None),
            ],
            Some(&declared),
        );
        assert!(unaimed.is_empty(), "{}", unaimed.summary());
        assert_eq!(
            rows[0].identity.scope, "deploy/scripts/tests",
            "the row was minted at the root the account has always used instead of the one \
             carrying its declaration: {rows:?}"
        );
        // A rule with no declaration anywhere keeps the historical root: the
        // absent reading is what says the gate is still owed.
        assert_eq!(rows[1].identity.scope, PRINCIPLE_GATE_SCOPE);
    }

    /// The goal's first line is the landing header, so it is written to fit
    /// there and to tell sibling rules apart.
    ///
    /// The two slugs are from the corpus and share their first 43 characters.
    /// Under a title budget of the goal's own the tails still differ; the
    /// collision this replaces came from the landing layer, where the header's
    /// template and the shared category prefix left too little room for a tail.
    #[test]
    fn a_principle_goal_opens_with_a_title_that_fits_and_differs() {
        let (rows, _) = principle_debt_readings(
            &[
                principle_row(
                    "feedback_an_absence_claim_needs_the_reader_s_own_root",
                    Some(PrincipleCheckKind::Tree),
                    None,
                ),
                principle_row(
                    "feedback_an_absence_claim_needs_the_reader_that_could_answer_it",
                    Some(PrincipleCheckKind::Tree),
                    None,
                ),
            ],
            None,
        );
        assert_eq!(rows.len(), 2, "{rows:?}");
        let titles: Vec<&str> = rows
            .iter()
            .map(|row| {
                row.title
                    .as_deref()
                    .expect("a row carries its goal")
                    .lines()
                    .next()
                    .unwrap_or_default()
            })
            .collect();

        for (title, row) in titles.iter().zip(&rows) {
            assert!(title.chars().count() <= GOAL_TITLE_CHARS, "{title}");
            let visible = title
                .strip_prefix("Gate: ")
                .expect("the title names the work")
                .trim_end_matches('…');
            // The row is the account's reading, not the ledger row it was read
            // off; its identity carries the slug the goal was derived from.
            let slug = row
                .identity
                .literal
                .strip_prefix(PRINCIPLE_DECLARATION_PREFIX)
                .expect("the identity literal is the declaration");
            let phrase = slug_phrase(slug);
            assert!(phrase.starts_with(visible), "severed word: {title}");
            let next = phrase[visible.len()..].chars().next();
            assert!(
                next.is_none_or(is_title_boundary),
                "the cut lands on a word boundary, got {next:?}: {title}"
            );
        }
        assert_ne!(
            titles[0], titles[1],
            "sibling rules have to be distinguishable from the first line"
        );
    }

    /// Both ends of the literal are word characters, which is the condition the
    /// judge reads as "anchor this on word boundaries".
    ///
    /// Asserted here rather than left to a comment because the marker this
    /// constant deliberately omits is the thing that would break it: a literal
    /// beginning with the comment marker ends on a character no word can follow,
    /// so it stops being anchored and a longer slug that merely begins with this
    /// one closes the row. Measured in a fixture repository holding only
    /// `//! principle: feedback_xy`: `principle: feedback_x` misses when anchored,
    /// hits when not, and the exact slug hits either way.
    #[test]
    fn the_principle_literal_is_anchored_at_both_ends() {
        let literal = principle_literal("feedback_x");
        let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        assert!(literal.starts_with(PRINCIPLE_DECLARATION_PREFIX));
        assert!(!literal.starts_with("//"));
        assert!(word(literal.chars().next().expect("a literal has a first")));
        assert!(word(literal.chars().last().expect("a literal has a last")));
        // And the slug's own end is where it ends: nothing is appended that a
        // boundary would have to be found after.
        assert!(literal.ends_with("feedback_x"));
    }

    /// A tier a person holds is not work; a tier nobody declared still is.
    ///
    /// The first is the class the account itself defines as the rules that cannot
    /// be made into a gate: its look writes no state for a `judgement` row, so
    /// such a row stays in its unpaid set forever, and reading it here as work
    /// would mint a task no gate could close. It is counted rather than dropped,
    /// because how many rules no machine may ever check is a reading in its own
    /// right.
    ///
    /// The second is a rule that exists only as a memory. It enters, and the goal
    /// says what is missing about it -- the tier, which is what names the lane --
    /// instead of naming a lane this path would have had to invent. The criterion
    /// does not depend on the tier and so is the same either way: what lands the
    /// row is the tree carrying a header that declares the gate.
    #[test]
    fn a_principle_a_person_holds_is_not_work_and_one_with_no_tier_is() {
        let (rows, unaimed) = principle_debt_readings(
            &[
                principle_row(
                    "feedback_held",
                    Some(PrincipleCheckKind::Judgement),
                    Some("a person's"),
                ),
                principle_row("feedback_untiered", None, Some("nobody said")),
                principle_row("feedback_owed", Some(PrincipleCheckKind::Live), None),
            ],
            None,
        );
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert_eq!(rows[0].identity.literal, "principle: feedback_untiered");
        assert_eq!(
            rows[0].title.as_deref(),
            Some(
                "Gate: untiered\n\nGive the principle `feedback_untiered` the gate it is owed: a \
                 check the tree can be judged by, declared in the header of the test that carries \
                 it. The rule itself: nobody said"
            )
        );
        assert_eq!(rows[1].identity.literal, "principle: feedback_owed");
        // A row that arrived with no sentence still gets a goal: the rule's words
        // are carried when the reading has them, and their absence is not a reason
        // to hand over a bare slug. The title comes from the slug either way, so
        // the first line survives the landing header for a row the reading only
        // named.
        assert_eq!(
            rows[1].title.as_deref(),
            Some(
                "Gate: owed\n\nGive the principle `feedback_owed` the gate it is owed: a check \
                 answering from the running deployment's own readings, declared in the header of \
                 the test that carries it."
            )
        );
        assert_eq!(
            unaimed.summary(),
            "a-person-holds-this-by-its-own-declaration=1"
        );
    }

    /// The account's two faces are one subject, and the violation rides on the
    /// row the ungated face would have minted anyway.
    ///
    /// A rule can be enforced and refused at once -- that is a gate working -- and
    /// such a row is in the refused face and not in the unpaid one. Read as two
    /// intakes it would be written twice under one identity, and the second write
    /// would overwrite the first one's goal on every tick; read as one, the words
    /// do not depend on which face a slug arrived by.
    #[test]
    fn a_refused_principle_carries_the_violation_on_the_row_it_already_had() {
        let (rows, unaimed) = principle_debt_readings(
            &[
                refused_principle_row(
                    "feedback_refused",
                    Some(PrincipleCheckKind::Shape),
                    Some("only stage your own paths"),
                    Some("NARROW_ADD_RE"),
                    3,
                    Some(1_762_000_000),
                ),
                // Refused, and counted rather than aimed at, because the tier says no
                // machine may judge it: the count is the reading, and it is counted
                // apart from the rows this intake can aim.
                refused_principle_row(
                    "feedback_refused_held",
                    Some(PrincipleCheckKind::Judgement),
                    Some("a person's"),
                    Some("NARROW_ADD_RE"),
                    1,
                    Some(1_762_000_000),
                ),
            ],
            None,
        );
        assert_eq!(rows.len(), 1, "{rows:?}");
        // Refused is not the same as aimable: the second fixture is in the
        // account's refused face and is still counted rather than read as work,
        // because its tier says no machine may ever judge it.
        assert_eq!(
            unaimed.summary(),
            "a-person-holds-this-by-its-own-declaration=1"
        );
        assert_eq!(rows[0].identity.kind, GREP_KIND);
        assert_eq!(rows[0].identity.scope, PRINCIPLE_GATE_SCOPE);
        assert_eq!(rows[0].identity.literal, "principle: feedback_refused");
        // One name for one subject, whichever face the row was read off.
        assert_eq!(rows[0].source.doc, PRINCIPLE_LEDGER_SOURCE);
        assert_eq!(
            rows[0].assertion.as_deref(),
            Some(
                "This principle has been refused work 3 times, most recently at \
                 2025-11-01T12:26:40+00:00, by the host gate declared as `NARROW_ADD_RE`."
            )
        );
        assert_eq!(
            rows[0].title.as_deref(),
            Some(
                "Gate: refused\n\nGive the principle `feedback_refused` the gate it is owed: a \
                 check answering from the shape of the act it rules out, decided before the act, \
                 declared in the header of the test that carries it. The rule itself: only stage \
                 your own paths. This principle has been refused work 3 times, most recently at \
                 2025-11-01T12:26:40+00:00, by the host gate declared as `NARROW_ADD_RE`."
            )
        );
    }

    /// The gate column's sentinel is not a gate, and a refusal whose evidence has
    /// no gate to name is still a refusal.
    ///
    /// `-` is what that column holds when the host's registry was read and the
    /// rule was not in it -- a reading of the registry and not an organ that
    /// refused -- so printing it would put a gate named `` `-` `` into the goal and
    /// the assertion. The count and the instant are the evidence either way, and a
    /// count with no instant drops the instant instead of substituting one.
    #[test]
    fn a_refusal_with_no_gate_to_name_still_carries_its_count() {
        let evidence = refusal_evidence(&refused_principle_row(
            "feedback_x",
            Some(PrincipleCheckKind::Tree),
            None,
            Some(HOST_REGISTRY_READ_NO_GATE),
            1,
            None,
        ));
        assert_eq!(evidence, "once");
        // And a count with no instant names the gate when there is one.
        assert_eq!(
            refusal_evidence(&refused_principle_row(
                "feedback_x",
                Some(PrincipleCheckKind::Tree),
                None,
                Some("CIRCLED_CHARS"),
                2,
                None,
            )),
            "2 times, by the host gate declared as `CIRCLED_CHARS`"
        );
    }

    /// One principle is one row, however many faces read it.
    ///
    /// A rule can be unenforced and refused at once, which puts it in both faces,
    /// and both queries answer with the account's own row -- so the refusal count
    /// is on whichever copy is kept and the dropped one carries nothing the kept
    /// one lacks. Asserted rather than argued because two rows for one subject is
    /// what the write cannot express: identity is the key, and the title of
    /// whichever write ran last is the one that stays.
    #[test]
    fn a_rule_read_off_both_faces_becomes_one_row() {
        let faces = principle_faces(
            vec![refused_principle_row(
                "feedback_x",
                Some(PrincipleCheckKind::Tree),
                Some("a rule"),
                None,
                2,
                None,
            )],
            vec![
                refused_principle_row(
                    "feedback_x",
                    Some(PrincipleCheckKind::Tree),
                    Some("a rule"),
                    None,
                    2,
                    None,
                ),
                refused_principle_row(
                    "feedback_y",
                    Some(PrincipleCheckKind::Tree),
                    Some("another rule"),
                    None,
                    1,
                    None,
                ),
            ],
        );
        assert_eq!(faces.len(), 2, "{faces:?}");
        assert_eq!(faces[0].slug, "feedback_x");
        assert_eq!(faces[1].slug, "feedback_y");
        // And the readings minted from the merged list are one identity per
        // subject, each carrying the violation it was read with.
        let (rows, unaimed) = principle_debt_readings(&faces, None);
        assert!(unaimed.is_empty(), "{}", unaimed.summary());
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert_eq!(rows[0].identity.literal, "principle: feedback_x");
        assert_eq!(rows[1].identity.literal, "principle: feedback_y");
        assert!(rows.iter().all(|row| row.assertion.is_some()), "{rows:?}");
    }

    /// The band rides on the source, and the two silences stay apart.
    ///
    /// Which band an owed rule carries is the rule's document own word, read off
    /// the principle row; this path only carries it. A row that states nothing
    /// files `unstated` -- not a band this path invented, and not `None`, since
    /// the source always reaches a database. Both halves are asserted because a
    /// path that stood in a default band would still satisfy the first one.
    #[test]
    fn a_rules_band_rides_on_the_source_its_document_spoke_through() {
        let mut stated = principle_row(
            "feedback_p0",
            Some(PrincipleCheckKind::Shape),
            Some("state a band"),
        );
        stated.priority = ChangePriority::P0;
        let silent = principle_row(
            "feedback_silent",
            Some(PrincipleCheckKind::Shape),
            Some("state nothing"),
        );
        let (rows, _) = principle_debt_readings(&[stated, silent], None);
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert_eq!(rows[0].source.priority, ChangePriority::P0);
        assert_eq!(rows[1].source.priority, ChangePriority::Unstated);
    }

    /// Every tier of the closed set is classified, and exactly three of them are
    /// work.
    ///
    /// Read off `PrincipleCheckKind::ALL` rather than written out as three names,
    /// so a tier added to the contract without a decision here fails this test as
    /// well as the exhaustive match -- the count is the assertion that catches a
    /// tier silently falling out of the intake.
    #[test]
    fn the_machine_tiers_are_the_three_the_intake_aims_at() {
        let lanes: Vec<&str> = PrincipleCheckKind::ALL
            .iter()
            .filter_map(|kind| check_lane(*kind))
            .collect();
        assert_eq!(lanes.len(), 3, "{lanes:?}");
        assert_eq!(check_lane(PrincipleCheckKind::Judgement), None);
        for kind in PrincipleCheckKind::ALL
            .iter()
            .filter(|kind| **kind != PrincipleCheckKind::Judgement)
        {
            let lane = check_lane(*kind).unwrap_or_else(|| panic!("{kind} has no lane"));
            assert!(!lane.is_empty());
        }
    }

    /// A snapshot saying no upstream can serve stops the pass, and the bound it
    /// stops until is the earliest one the evidence supports -- here the instant
    /// the upstream itself stated, which is sooner than our next probe would be.
    #[test]
    fn an_unavailable_pool_pauses_the_pass_at_the_earliest_stated_bound() {
        let now = 1_760_000_000i64;
        let status = LlmPoolStatus {
            unavailable: true,
            evidenced_recovery_unix: now + 100,
            next_attempt_unix: now + 1_000,
            unavailable_upstreams: vec!["https://a.example|m".to_string()],
            quota_window_secs: 2_592_000,
            ..Default::default()
        };
        let verdict = pool_verdict(Some(&status), now, 300);
        assert_eq!(verdict.decision, DispatchDecision::PausedLlmPoolUnavailable);
        assert_eq!(verdict.reading, PoolReading::Unavailable);
        // The upstream's instant is sooner than the probe's outcome would be, so
        // it is the bound -- and it is carried as itself, not as the derived
        // number, so a reader can still see it was the upstream that said so.
        assert_eq!(verdict.resume_at_unix, now + 100);
        assert_eq!(verdict.evidenced_recovery_unix, now + 100);
        assert_eq!(verdict.quota_window_secs, 2_592_000);
    }

    /// With no instant stated, the only bound is our own probe cadence, and one
    /// observation window is added to it: the pass may not resume at a probe it
    /// has not yet seen the result of.
    #[test]
    fn a_probe_cadence_bound_gets_one_observation_window_added() {
        let now = 1_760_000_000i64;
        let status = LlmPoolStatus {
            unavailable: true,
            evidenced_recovery_unix: 0,
            next_attempt_unix: now + 100,
            ..Default::default()
        };
        let verdict = pool_verdict(Some(&status), now, 300);
        assert_eq!(verdict.decision, DispatchDecision::PausedLlmPoolUnavailable);
        assert_eq!(verdict.resume_at_unix, now + 400);
        // No instant was stated, so nothing is claimed to have been.
        assert_eq!(verdict.evidenced_recovery_unix, 0);
    }

    /// An unavailable pool with no bound in the future is a pause with no known
    /// end, which is a state of its own -- not "resume now". Reading it as an
    /// imminent recovery is exactly the reading a spent weekly quota produces.
    ///
    /// The stated instant is already past and no probe cadence is on record, so
    /// nothing lies ahead: the contract's own function answers `None` and the
    /// pass records no instant rather than inventing one.
    #[test]
    fn a_pause_with_no_future_bound_states_no_resume_instant() {
        let now = 1_760_000_000i64;
        let status = LlmPoolStatus {
            unavailable: true,
            evidenced_recovery_unix: now - 1,
            next_attempt_unix: 0,
            ..Default::default()
        };
        let verdict = pool_verdict(Some(&status), now, 300);
        assert_eq!(verdict.decision, DispatchDecision::PausedLlmPoolUnavailable);
        assert_eq!(verdict.resume_at_unix, 0);
        // The spent instant is still reported as what the upstream said, even
        // though it cannot be the bound: it is what a reader needs to tell a
        // stale statement from no statement at all.
        assert_eq!(verdict.evidenced_recovery_unix, now - 1);
    }

    /// A healthy pool dispatches, and the reading says the pass knew it could.
    #[test]
    fn an_available_pool_dispatches_and_says_it_knew() {
        let now = 1_760_000_000i64;
        let status = LlmPoolStatus {
            unavailable: false,
            ..Default::default()
        };
        let verdict = pool_verdict(Some(&status), now, 300);
        assert_eq!(verdict.decision, DispatchDecision::Proceed);
        assert_eq!(verdict.reading, PoolReading::Available);
        assert_eq!(verdict.resume_at_unix, 0);
    }

    /// No snapshot is not a healthy pool: the pass proceeds -- a missing observer
    /// must not become a driver -- but the reading keeps "dispatched blind" apart
    /// from "dispatched behind a healthy pool".
    #[test]
    fn an_absent_snapshot_dispatches_but_is_not_reported_as_healthy() {
        let now = 1_760_000_000i64;
        let verdict = pool_verdict(None, now, 300);
        assert_eq!(verdict.decision, DispatchDecision::Proceed);
        assert_eq!(verdict.reading, PoolReading::Absent);
        assert_eq!(verdict.resume_at_unix, 0);
        assert_ne!(verdict.reading, PoolReading::Available);
    }

    /// The verdict carries the window only when one was measured, so "not paced"
    /// and "a window measured to allow nothing" stay two readings.
    #[test]
    fn the_verdict_carries_the_window_only_when_one_was_measured() {
        let now = 1_760_000_000i64;
        let measured = LlmPoolStatus {
            pace: LlmWindowPace {
                measured_upstreams: 2,
                allowance_tokens: 10_000_000,
                spent_tokens: 9_000_000,
                reserve_tokens: 500_000,
                reserve_population: 5,
                window_secs: 604_800,
                window_start_unix: now - 86_400,
            },
            ..Default::default()
        };
        assert_eq!(
            pool_verdict(Some(&measured), now, 300).window_pace,
            Some(measured.pace),
            "a measured window rides the verdict"
        );

        let unmeasured = LlmPoolStatus {
            pace: LlmWindowPace {
                measured_upstreams: 0,
                allowance_tokens: 0,
                spent_tokens: 0,
                reserve_tokens: 0,
                reserve_population: 0,
                window_secs: 0,
                window_start_unix: 0,
            },
            ..Default::default()
        };
        assert_eq!(
            pool_verdict(Some(&unmeasured), now, 300).window_pace,
            None,
            "no measurement is not a window of zero"
        );
        assert_eq!(pool_verdict(None, now, 300).window_pace, None);
    }

    /// The batch is what the remaining allowance pays for, never more than the
    /// tick's ceiling, and never zero for a window nobody measured.
    #[test]
    fn the_handover_batch_is_bounded_by_what_the_window_can_pay_for() {
        let now = 1_760_000_000i64;
        let with_pace = |measured: usize, allowance: u64, spent: u64, reserve: u64| {
            let status = LlmPoolStatus {
                pace: LlmWindowPace {
                    measured_upstreams: measured,
                    allowance_tokens: allowance,
                    spent_tokens: spent,
                    reserve_tokens: reserve,
                    reserve_population: 5,
                    window_secs: 604_800,
                    window_start_unix: 0,
                },
                ..Default::default()
            };
            pool_verdict(Some(&status), now, 300)
        };

        // The reason rides with the number: three of these branches return the
        // ceiling, and the pass's log line has to be able to say which one.
        let bound = |verdict: &PoolVerdict, ceiling: usize| {
            let b = handovers_for_this_pass(verdict, ceiling);
            (b.budget, b.reason)
        };

        // Nothing to derive a bound from: no snapshot, a snapshot with no
        // measurement, and a window with no job cost yet. All three are the
        // ceiling, and the first two are one reason because the verdict keeps
        // only a measured pace (`measured_upstreams == 0` is not a pace).
        assert_eq!(
            bound(&pool_verdict(None, now, 300), 200),
            (200, "no_measurement")
        );
        assert_eq!(bound(&with_pace(0, 0, 0, 0), 200), (200, "no_measurement"));
        assert_eq!(
            bound(&with_pace(1, 9_000_000, 0, 0), 200),
            (200, "no_reserve")
        );

        // Four whole jobs fit: four, not two hundred -- the point of the bound.
        assert_eq!(
            bound(&with_pace(1, 5_000_000, 3_000_000, 500_000), 200),
            (4, "window")
        );

        // A window with more than the ceiling left is capped by the ceiling.
        assert_eq!(
            bound(&with_pace(1, 100_000_000, 0, 500_000), 200),
            (200, "ceiling")
        );

        // Less left than one job costs is zero handovers: every task this pass
        // would hand over is one the gateway refuses on the same numbers.
        assert_eq!(
            bound(&with_pace(1, 1_000_000, 900_000, 500_000), 200),
            (0, "window")
        );
        // Spent past the allowance (a snapshot read after the window moved) is
        // still zero, not a wrapped-around huge number.
        assert_eq!(
            bound(&with_pace(1, 1_000_000, 2_000_000, 500_000), 200),
            (0, "window")
        );

        // A pace summed over one member of a three-upstream pool is not a bound
        // for the pool: the other two were never measured, so nothing says the
        // batch they would serve is refused. The ceiling stands.
        let partial_pool = LlmPoolStatus {
            pace: LlmWindowPace {
                measured_upstreams: 1,
                allowance_tokens: 1_000_000,
                spent_tokens: 900_000,
                reserve_tokens: 500_000,
                reserve_population: 5,
                window_secs: 604_800,
                window_start_unix: 0,
            },
            pool_size: 3,
            ..Default::default()
        };
        assert_eq!(
            bound(&pool_verdict(Some(&partial_pool), now, 300), 200),
            (200, "partial_pool")
        );
    }

    // ── The pass's own arithmetic, driven end to end ──
    //
    // The counts a pass writes are the only reading of what it did, and the way
    // they fail is by not adding up to the set the pass read -- most of all on
    // the pass that handed nothing over, whose counts used to be four structural
    // zeroes because the pause returned before the classification ran. So these
    // drive the real `dispatch_pass` over a ledger in memory and a graph the test
    // writes, and read back the row and the cells it produced.

    /// A ledger holding what a test put in it, keeping the rows the pass wrote.
    ///
    /// The read side is the two calls the pass makes, with the same exclusions
    /// the real store applies; everything else answers empty, because a pass that
    /// never asks for it has no business getting an answer out of a double.
    #[derive(Default)]
    struct FakeLedger {
        rows: Vec<ChangeLedgerRow>,
        written: std::sync::Mutex<Vec<DispatchState>>,
        measured: std::sync::Mutex<Vec<ChangeMeasurement>>,
        delivered: std::sync::Mutex<Vec<(ChangeIdentity, String)>>,
        reopened: std::sync::Mutex<Vec<ChangeReopen>>,
        parent_observations: std::sync::Mutex<Vec<(ChangeIdentity, String)>>,
        /// Rows a measurement has moved out of the owed set.
        ///
        /// `rows` is the fixture and is never mutated, so without this a row
        /// measured to a terminal state would still come back from
        /// `outstanding` forever -- and a pass whose order of steps is the thing
        /// under test would be indistinguishable from one that ran them the
        /// other way round.
        settled: std::sync::Mutex<std::collections::HashSet<ChangeIdentity>>,
        /// Why a row is not being worked on. Seeded by a test that wants a block
        /// somebody else declared, and written by the pass under test.
        blocked: std::sync::Mutex<std::collections::HashMap<ChangeIdentity, String>>,
        /// When each of those blocks was first stamped. Kept beside the reasons
        /// because the reading the pass publishes is a count *and* an age, and a
        /// double that could only say the first would let a pass publish a wait
        /// that never started.
        blocked_at: std::sync::Mutex<std::collections::HashMap<ChangeIdentity, std::time::Instant>>,
        /// The revision each identity landed at, for the tests where that is not
        /// the row's `measured_rev`.
        ///
        /// A landed row is re-checked on a timer and each re-check moves
        /// `measured_rev` to the revision it was asked at; the landing revision
        /// survives only in the event log, which this double does not keep. So a
        /// test that needs the two apart -- the state the live account is in for
        /// every row the sweep touched after the image was built -- names the
        /// landing here.
        landings: std::sync::Mutex<std::collections::HashMap<ChangeIdentity, String>>,
        /// The re-measurement requests a producer queued, unfolded.
        ///
        /// A test seeds this to say "someone corrected a rule and asked about
        /// these identities"; the pass under test folds them by measuring and
        /// removing them, so what is left here after a pass is what it did not
        /// answer.
        remeasurements: std::sync::Mutex<Vec<ChangeIdentity>>,
        /// Whether the intake's own reading fails. A store that cannot count the
        /// queue is a different reading from an empty one, and the only way a
        /// test can tell them apart is to build the first.
        backlog_unreadable: bool,
        /// Whether reading back the pool stamps fails. Same distinction on the
        /// other intake: a count that was not taken is not a count of zero.
        pool_wait_unreadable: bool,
        /// The readings a producer queued through the intake's door. A pass that
        /// declares a commit is only observable here: the row it becomes enters
        /// on the *next* fold, so a test that read rows would see nothing and
        /// could not tell "declared" from "refused".
        declarations: std::sync::Mutex<Vec<ChangeReading>>,
        /// Whether the account's answer about which revisions it carries fails.
        /// A failed answer and an account holding none of them are the same
        /// shape and different readings, and only a double that can fail tells
        /// a reader that the pass kept them apart.
        claims_unreadable: bool,
    }

    impl FakeLedger {
        fn written(&self) -> Vec<DispatchState> {
            self.written.lock().unwrap().clone()
        }

        /// Every block the double holds, by scope, so a test compares a list
        /// rather than a hash map's iteration order.
        fn blocks(&self) -> Vec<(String, String)> {
            let mut held: Vec<(String, String)> = self
                .blocked
                .lock()
                .unwrap()
                .iter()
                .map(|(identity, reason)| (identity.scope.clone(), reason.clone()))
                .collect();
            held.sort();
            held
        }

        fn parent_observations(&self) -> Vec<(ChangeIdentity, String)> {
            self.parent_observations.lock().unwrap().clone()
        }

        fn deliveries(&self) -> Vec<(ChangeIdentity, String)> {
            self.delivered.lock().unwrap().clone()
        }

        fn measured(&self) -> Vec<ChangeIdentity> {
            self.measurements()
                .into_iter()
                .map(|measurement| measurement.identity)
                .collect()
        }

        fn measurements(&self) -> Vec<ChangeMeasurement> {
            self.measured.lock().unwrap().clone()
        }

        fn reopens(&self) -> Vec<ChangeReopen> {
            self.reopened.lock().unwrap().clone()
        }

        /// What a producer queued through the intake, in the order it arrived.
        fn declarations(&self) -> Vec<ChangeReading> {
            self.declarations.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl ChangeLedgerStore for FakeLedger {
        async fn record_readings(
            &self,
            _readings: &[ChangeReading],
            _first_seen_rev: Option<&str>,
        ) -> SFResult<usize> {
            Ok(0)
        }
        async fn record_delivery(&self, identity: &ChangeIdentity, rev: &str) -> SFResult<()> {
            self.delivered
                .lock()
                .unwrap()
                .push((identity.clone(), rev.to_string()));
            Ok(())
        }
        // The three blocked columns travel together by the migration's own
        // CHECK, so the double tracks the one that says which wait it is: a
        // reason present is a block, and the condition and the start are carried
        // beside it or not at all.
        async fn stamp_pool_block(&self, _unblock_condition: &str) -> SFResult<u64> {
            let settled = self.settled.lock().unwrap().clone();
            let mut blocked = self.blocked.lock().unwrap();
            let mut touched = 0;
            for row in &self.rows {
                // Handed over means the tree will be asked again, and a row the
                // census judged out has nothing new to answer.
                if !row.state.is_outstanding()
                    || row.retire_reason.is_some()
                    || settled.contains(&row.identity)
                {
                    continue;
                }
                match blocked.get(&row.identity).map(String::as_str) {
                    // Unblocked: this pass is the one that finds it stuck.
                    None => {
                        blocked.insert(
                            row.identity.clone(),
                            cog_core::BlockedReason::PoolUnavailable
                                .as_str()
                                .to_string(),
                        );
                        // The first sighting is the one that starts the wait,
                        // the same way the real statement's COALESCE does.
                        self.blocked_at
                            .lock()
                            .unwrap()
                            .insert(row.identity.clone(), std::time::Instant::now());
                        touched += 1;
                    }
                    // Already waiting on the pool: the statement matches the row
                    // again (it is a row of the update), but the start stays put.
                    Some(pool) if pool == cog_core::BlockedReason::PoolUnavailable.as_str() => {
                        touched += 1
                    }
                    // Somebody else's block is not this pass's to overwrite.
                    Some(_) => {}
                }
            }
            Ok(touched)
        }
        async fn clear_pool_block(&self) -> SFResult<u64> {
            let mut blocked = self.blocked.lock().unwrap();
            let before = blocked.len();
            let pool = cog_core::BlockedReason::PoolUnavailable.as_str();
            blocked.retain(|_, reason| reason != pool);
            self.blocked_at
                .lock()
                .unwrap()
                .retain(|identity, _| blocked.contains_key(identity));
            Ok((before - blocked.len()) as u64)
        }
        async fn pool_wait(&self) -> SFResult<PoolWait> {
            if self.pool_wait_unreadable {
                return Err(SFError::Database("the table could not be read".into()));
            }
            let pool = cog_core::BlockedReason::PoolUnavailable.as_str();
            let blocked = self.blocked.lock().unwrap();
            let stamped: Vec<&ChangeIdentity> = blocked
                .iter()
                .filter(|(_, reason)| reason.as_str() == pool)
                .map(|(identity, _)| identity)
                .collect();
            if stamped.is_empty() {
                // No row carries the block: `None`, not zero -- the same
                // distinction the real store keeps with `min()` over an empty
                // set.
                return Ok(PoolWait::default());
            }
            let at = self.blocked_at.lock().unwrap();
            let oldest = stamped
                .iter()
                .filter_map(|identity| at.get(*identity))
                .map(|stamped_at| stamped_at.elapsed().as_secs())
                .max()
                .unwrap_or(0);
            Ok(PoolWait {
                rows: stamped.len() as u64,
                oldest_seconds: Some(oldest),
            })
        }
        async fn declare(&self, readings: &[ChangeReading]) -> SFResult<usize> {
            // The real store is idempotent per (document, identity) and counts
            // only what it newly queued; the double answers the same way so a
            // pass that declares the same commit twice cannot read as two.
            let mut queued = 0;
            let mut held = self.declarations.lock().unwrap();
            for reading in readings {
                if held.iter().any(|seen| {
                    seen.source.doc == reading.source.doc && seen.identity == reading.identity
                }) {
                    continue;
                }
                held.push(reading.clone());
                queued += 1;
            }
            Ok(queued)
        }
        async fn fold_declarations(
            &self,
            _limit: usize,
            _first_seen_rev: Option<&str>,
        ) -> SFResult<usize> {
            Ok(0)
        }
        async fn fold_retirements(&self, _limit: usize) -> SFResult<usize> {
            Ok(0)
        }
        async fn pending_declarations(&self) -> SFResult<u64> {
            Ok(0)
        }
        async fn pending_retirements(&self) -> SFResult<u64> {
            Ok(0)
        }
        async fn claimed_revisions(
            &self,
            revisions: &[String],
        ) -> SFResult<std::collections::HashSet<String>> {
            // Answered from the same two columns the statement reads -- the
            // delivery stamp and a document that names the revision -- rather
            // than from a set a test seeds by hand. A double with its own
            // answer would agree with the test that built it and say nothing
            // about whether the product asks the store the right question.
            if self.claims_unreadable {
                return Err(SFError::Database("the account cannot answer".into()));
            }
            let asked: std::collections::HashSet<&str> =
                revisions.iter().map(String::as_str).collect();
            let mut claimed = std::collections::HashSet::new();
            for row in &self.rows {
                let docs = row.delivered_rev.iter().map(String::as_str).chain(
                    row.sources
                        .iter()
                        .filter_map(|source| source.doc.strip_prefix("git:")),
                );
                for rev in docs {
                    let prefix = revision_prefix(rev);
                    if asked.contains(prefix) {
                        claimed.insert(prefix.to_string());
                    }
                }
            }
            // A delivery this double just stamped is not yet on a row.
            for (_, rev) in self.delivered.lock().unwrap().iter() {
                let prefix = revision_prefix(rev);
                if asked.contains(prefix) {
                    claimed.insert(prefix.to_string());
                }
            }
            Ok(claimed)
        }
        async fn apply_measurement(&self, measurement: &ChangeMeasurement) -> SFResult<()> {
            self.measured.lock().unwrap().push(measurement.clone());
            if !measurement.state.is_outstanding() {
                self.settled
                    .lock()
                    .unwrap()
                    .insert(measurement.identity.clone());
            }
            Ok(())
        }
        async fn outstanding(&self, limit: usize) -> SFResult<Vec<ChangeLedgerRow>> {
            let settled = self.settled.lock().unwrap();
            Ok(self
                .rows
                .iter()
                .filter(|row| {
                    row.state.is_outstanding()
                        && row.retire_reason.is_none()
                        && !settled.contains(&row.identity)
                })
                .take(limit)
                .cloned()
                .collect())
        }
        async fn events(
            &self,
            _identity: &ChangeIdentity,
            _limit: usize,
        ) -> SFResult<Vec<ChangeLedgerEvent>> {
            Ok(Vec::new())
        }
        async fn owed_by_band(&self) -> SFResult<Vec<(ChangePriority, usize)>> {
            Ok(ChangePriority::ALL
                .into_iter()
                .map(|band| {
                    let rows = self
                        .rows
                        .iter()
                        .filter(|row| {
                            row.state.is_outstanding()
                                && row.retire_reason.is_none()
                                && row.priority() == band
                        })
                        .count();
                    (band, rows)
                })
                .collect())
        }
        async fn landed_due(&self, limit: usize) -> SFResult<Vec<ChangeLedgerRow>> {
            Ok(self
                .rows
                .iter()
                .filter(|row| row.state == ChangeState::Landed)
                .take(limit)
                .cloned()
                .collect())
        }
        async fn landed_at_revision(
            &self,
            limit: usize,
        ) -> SFResult<Vec<(ChangeIdentity, Option<String>)>> {
            // With no event log to read, the row's own revision stands in for the
            // landing unless the test names one, which is the only way this
            // double can hold the state the two differ in.
            let landings = self.landings.lock().unwrap();
            Ok(self
                .rows
                .iter()
                .filter(|row| row.state == ChangeState::Landed)
                .take(limit)
                .map(|row| {
                    let landed = landings
                        .get(&row.identity)
                        .cloned()
                        .or_else(|| row.measured_rev.clone());
                    (row.identity.clone(), landed)
                })
                .collect())
        }

        async fn landed_touching(
            &self,
            paths: &[String],
            limit: usize,
        ) -> SFResult<Vec<ChangeLedgerRow>> {
            Ok(self
                .rows
                .iter()
                .filter(|row| {
                    row.state == ChangeState::Landed && scope_is_touched(&row.identity, paths)
                })
                .take(limit)
                .cloned()
                .collect())
        }
        async fn landed_awaiting_parent_observation(
            &self,
            limit: usize,
        ) -> SFResult<Vec<(ChangeIdentity, String)>> {
            // The fake has no event log, so a landed row that carries a revision
            // is the one this stand-in can offer; the real read answers from the
            // first transition into `landed` instead.
            Ok(self
                .rows
                .iter()
                .filter(|row| row.state == ChangeState::Landed && row.measured_rev.is_some())
                .take(limit)
                .map(|row| {
                    (
                        row.identity.clone(),
                        row.measured_rev.clone().unwrap_or_default(),
                    )
                })
                .collect())
        }

        async fn record_parent_observation(
            &self,
            identity: &ChangeIdentity,
            observation: &str,
        ) -> SFResult<bool> {
            // The "first one wins" rule the database enforces is repeated here so
            // a test can see a second write refused rather than trusting the
            // SQL: a backfill that overwrote a landing's reading would make the
            // column say whatever ran last.
            let mut written = self.parent_observations.lock().unwrap();
            if written.iter().any(|(known, _)| known == identity) {
                return Ok(false);
            }
            written.push((identity.clone(), observation.to_string()));
            Ok(true)
        }

        async fn retired_surface_moved(&self, limit: usize) -> SFResult<Vec<ChangeLedgerRow>> {
            Ok(self
                .rows
                .iter()
                .filter(|row| row.retire_reason == Some(RetireReason::SurfaceMoved))
                .take(limit)
                .cloned()
                .collect())
        }
        async fn retired_answered_elsewhere(&self, limit: usize) -> SFResult<Vec<ChangeLedgerRow>> {
            Ok(self
                .rows
                .iter()
                .filter(|row| row.retire_reason == Some(RetireReason::AnsweredElsewhere))
                .take(limit)
                .cloned()
                .collect())
        }
        async fn request_remeasurement(
            &self,
            identity: &ChangeIdentity,
            _source: &str,
        ) -> SFResult<()> {
            let mut queued = self.remeasurements.lock().unwrap();
            if !queued.iter().any(|known| known == identity) {
                queued.push(identity.clone());
            }
            Ok(())
        }
        async fn pending_remeasurements(&self, limit: usize) -> SFResult<Vec<ChangeIdentity>> {
            Ok(self
                .remeasurements
                .lock()
                .unwrap()
                .iter()
                .take(limit)
                .cloned()
                .collect())
        }
        async fn mark_remeasured(&self, identity: &ChangeIdentity) -> SFResult<()> {
            self.remeasurements
                .lock()
                .unwrap()
                .retain(|known| known != identity);
            Ok(())
        }
        async fn remeasurement_backlog(&self) -> SFResult<RemeasureBacklog> {
            if self.backlog_unreadable {
                return Err(SFError::Database("the intake could not be counted".into()));
            }
            let queued = self.remeasurements.lock().unwrap();
            Ok(RemeasureBacklog {
                pending: queued.len() as u64,
                // The double keeps no declaration times, so it can say whether
                // anything is waiting and not for how long. A made-up age would
                // be a number a test could not tell from a measured one; `None`
                // is the empty queue's answer and `Some(0)` claims only that the
                // request exists, which is all this double knows.
                oldest_seconds: if queued.is_empty() { None } else { Some(0) },
            })
        }
        async fn record_reopen(&self, reopen: &ChangeReopen) -> SFResult<()> {
            self.reopened.lock().unwrap().push(reopen.clone());
            Ok(())
        }
        async fn get(&self, identity: &ChangeIdentity) -> SFResult<Option<ChangeLedgerRow>> {
            Ok(self
                .rows
                .iter()
                .find(|row| row.identity == *identity)
                .cloned())
        }
        async fn census(&self) -> SFResult<Vec<(ChangeState, u64)>> {
            let mut by_state: HashMap<ChangeState, u64> = HashMap::new();
            for row in &self.rows {
                *by_state.entry(row.state).or_default() += 1;
            }
            Ok(by_state.into_iter().collect())
        }
        async fn funnel(&self, _days: u32) -> SFResult<Vec<cog_core::ChangeFunnelDay>> {
            unimplemented!("the dispatch cases do not read the ladder")
        }
        async fn record_dispatch_state(&self, state: &DispatchState) -> SFResult<()> {
            self.written.lock().unwrap().push(state.clone());
            Ok(())
        }
    }

    /// A graph the test writes, with the two calls the pass makes answered from
    /// it: `get_task` says what holds a row, and `submit_goal_auto` records what
    /// was handed over -- or refuses everything, for the pass whose handovers
    /// cannot be taken.
    #[derive(Default)]
    struct FakeGraph {
        // Behind a lock so the two write calls the settle pass makes -- `add_task`
        // and `replace_task` -- can be answered from a `&self`, the way the real
        // graph answers them.
        tasks: std::sync::Mutex<HashMap<String, Task>>,
        refuse_submissions: bool,
        submitted: std::sync::Mutex<Vec<String>>,
        /// The tasks themselves, not just their ids: what a hand-over carried
        /// cannot be reconstructed from the id the goal path answered with, and
        /// the id it answered with is the graph's to choose, not the task's.
        handed: std::sync::Mutex<Vec<Task>>,
        /// Every cancellation the code under test asked for, with the reason it
        /// gave. Kept apart from the row so a test can read *why* a row was
        /// closed without parsing the sentence back out of its error column.
        cancelled: std::sync::Mutex<Vec<(String, String)>>,
        /// 测试用：读图的那几条都问不上来（模拟一个读不出来的 store）。
        graph_unreadable: bool,
        /// 测试用：整份行表读得出，但读这些 id 的那一问答不上来。
        unreadable_ids: std::sync::Mutex<std::collections::HashSet<String>>,
    }

    impl FakeGraph {
        fn holding(self, id: &str, status: TaskStatus) -> Self {
            let mut task = Task::new(
                id.to_string(),
                TaskType::Custom(DISPATCH_TASK_KIND.into()),
                serde_json::json!({}),
            );
            task.status = status;
            if status == TaskStatus::Failed {
                // The environment's own refusal, which is the one failure a
                // re-arm is for.
                task.error_cause = Some(UpstreamFailure::Auth);
            }
            self.tasks.lock().unwrap().insert(id.to_string(), task);
            self
        }

        fn holding_dead_work(self, id: &str) -> Self {
            let mut task = Task::new(
                id.to_string(),
                TaskType::Custom(DISPATCH_TASK_KIND.into()),
                serde_json::json!({}),
            );
            task.status = TaskStatus::Failed;
            task.error = Some("degenerate_loop: the same failure repeated".into());
            self.tasks.lock().unwrap().insert(id.to_string(), task);
            self
        }

        /// A hand-over the settlement sweep closed, in the shape it leaves it:
        /// the reason comes from the sweep's own writer, so a reader that
        /// stopped recognising it would fail here rather than in production.
        fn holding_closed_as_settled(self, row: &ChangeLedgerRow) -> Self {
            let mut task = dispatch_one(row, 0);
            task.status = TaskStatus::Cancelled;
            task.error = Some(settled_row_reason(row));
            self.tasks.lock().unwrap().insert(task.id.clone(), task);
            self
        }

        /// A cancelled hand-over whose reason is given rather than written: the
        /// forms a reader has to recognise without a live writer.
        fn holding_cancelled_with(self, id: &str, reason: &str) -> Self {
            let mut task = Task::new(
                id.to_string(),
                TaskType::Custom(DISPATCH_TASK_KIND.into()),
                serde_json::json!({}),
            );
            task.status = TaskStatus::Cancelled;
            task.error = Some(reason.to_string());
            self.tasks.lock().unwrap().insert(id.to_string(), task);
            self
        }

        /// A row of the shape the hand-over wrote before the project anchor
        /// existed: a change in a project, and a root of it.
        fn holding_root_change(self, id: &str, project: &str) -> Self {
            let mut task = Task::new(
                id.to_string(),
                TaskType::Custom(DISPATCH_TASK_KIND.into()),
                serde_json::json!({}),
            );
            task.goal_id = Some(project.to_string());
            self.tasks.lock().unwrap().insert(id.to_string(), task);
            self
        }

        /// A row hung under a hand-over project with the payload given: what a
        /// decomposition of a dispatched change leaves behind, and what the
        /// same decomposition declares when it owes no change of its own.
        fn holding_under(self, id: &str, project: &str, input: serde_json::Value) -> Self {
            let mut task = Task::new(id.to_string(), TaskType::Custom("generated".into()), input);
            task.goal_id = Some(project.to_string());
            task.status = TaskStatus::Pending;
            self.tasks.lock().unwrap().insert(id.to_string(), task);
            self
        }

        /// A row of some other kind, so a settle's scope can be read: this pass
        /// writes criteria on changes, not on everything the graph holds.
        fn holding_other_kind(self, id: &str, kind: &str) -> Self {
            let task = Task::new(
                id.to_string(),
                TaskType::Custom(kind.into()),
                serde_json::json!({}),
            );
            self.tasks.lock().unwrap().insert(id.to_string(), task);
            self
        }

        /// The hand-over row this loop would file for `row`, held by the graph
        /// in `status`: the payload carries the change's identity, which is what
        /// the sweep reads a row back by.
        fn holding_handover(self, row: &ChangeLedgerRow, status: TaskStatus) -> Self {
            let mut task = dispatch_one(row, 0);
            task.status = status;
            self.tasks.lock().unwrap().insert(task.id.clone(), task);
            self
        }

        /// A task put on the graph as it stands, for the rows a test needs to
        /// set up beyond a status: a hand-over that already started, say.
        fn holding_task(self, task: Task) -> Self {
            self.tasks.lock().unwrap().insert(task.id.clone(), task);
            self
        }

        /// A hand-over carrying several rows, the way a pass files them now.
        fn holding_batch(self, rows: &[ChangeLedgerRow], status: TaskStatus) -> Self {
            let mut task = dispatch_task(rows, 0);
            task.status = status;
            self.tasks.lock().unwrap().insert(task.id.clone(), task);
            self
        }

        /// A row hanging under a hand-over by `parent_task_id`, the way the
        /// planner's decomposition does -- with no `blocked_by` edge, so the
        /// graph's own cancellation does not reach it.
        fn holding_child_of(self, row: &ChangeLedgerRow, id: &str, status: TaskStatus) -> Self {
            let mut task = Task::new(
                id.to_string(),
                TaskType::Custom("replan".into()),
                serde_json::json!({}),
            );
            task.parent_task_id = Some(dispatch_task_id(&row.identity, 0));
            task.status = status;
            self.tasks.lock().unwrap().insert(id.to_string(), task);
            self
        }

        fn cancelled(&self) -> Vec<(String, String)> {
            self.cancelled.lock().unwrap().clone()
        }

        /// The row stored under `id`, as the graph now holds it.
        fn held(&self, id: &str) -> Option<Task> {
            self.tasks.lock().unwrap().get(id).cloned()
        }

        fn refusing(mut self) -> Self {
            self.refuse_submissions = true;
            self
        }

        /// 读图的那几条这一拍都问不上来：一个读不出来的 store 的形状。
        fn forgetting_the_graph(mut self) -> Self {
            self.graph_unreadable = true;
            self
        }

        /// 整份行表照常读得出，只有这一个 id 的那一问答不上来。
        fn with_unreadable(self, id: &str) -> Self {
            self.unreadable_ids.lock().unwrap().insert(id.to_string());
            self
        }

        fn submitted(&self) -> Vec<String> {
            self.submitted.lock().unwrap().clone()
        }

        /// Every task the goal path took, whole.
        fn handed(&self) -> Vec<Task> {
            self.handed.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl OrchestratorControl for FakeGraph {
        async fn submit_goal(&self, _goal: &str, _tasks: Vec<Task>) -> SFResult<()> {
            Ok(())
        }
        async fn submit_goal_auto(&self, _goal: &str, tasks: Vec<Task>) -> SFResult<Vec<String>> {
            if self.refuse_submissions {
                return Err(SFError::Agent("the goal path would not take it".into()));
            }
            let ids = tasks.iter().map(|task| task.id.clone()).collect::<Vec<_>>();
            self.submitted.lock().unwrap().extend(ids.clone());
            self.handed.lock().unwrap().extend(tasks);
            Ok(ids)
        }
        async fn assign_task(&self, _task_id: &str, _agent_id: &str) -> SFResult<()> {
            Ok(())
        }
        async fn add_task(&self, task: Task) -> SFResult<()> {
            self.tasks.lock().unwrap().insert(task.id.clone(), task);
            Ok(())
        }
        async fn replace_task(&self, task: Task) -> SFResult<()> {
            self.tasks.lock().unwrap().insert(task.id.clone(), task);
            Ok(())
        }
        async fn crew_can_retry(&self, _task_ids: &[String]) -> bool {
            false
        }
        async fn crew_retry_all(&self, _task_ids: &[String]) -> usize {
            0
        }
        async fn get_ready_tasks(&self) -> Vec<Task> {
            Vec::new()
        }
        async fn get_all_tasks(&self) -> Vec<Task> {
            self.tasks.lock().unwrap().values().cloned().collect()
        }
        /// 如实报错的那两条读：只有 store 读不出来时才走 `Err`，其余照内存答。
        async fn get_all_tasks_checked(&self) -> SFResult<Vec<Task>> {
            if self.graph_unreadable {
                return Err(SFError::Database(
                    "store unavailable: cannot read the task graph".into(),
                ));
            }
            Ok(self.get_all_tasks().await)
        }
        async fn get_task_checked(&self, task_id: &str) -> SFResult<Option<Task>> {
            if self.graph_unreadable || self.unreadable_ids.lock().unwrap().contains(task_id) {
                return Err(SFError::Database(format!(
                    "store unavailable: cannot read task {task_id}"
                )));
            }
            Ok(self.get_task(task_id).await)
        }
        async fn push_to_dlq(&self, _task_id: &str, _error: String) -> SFResult<bool> {
            Ok(false)
        }
        async fn retry_task(&self, _task_id: &str) -> SFResult<()> {
            Ok(())
        }
        async fn dlq_len(&self) -> SFResult<usize> {
            Ok(0)
        }
        async fn start_task(&self, _task_id: &str) -> SFResult<()> {
            Ok(())
        }
        async fn complete_task(
            &self,
            _task_id: &str,
            _result: serde_json::Value,
        ) -> SFResult<Vec<String>> {
            Ok(Vec::new())
        }
        async fn fail_task(
            &self,
            _task_id: &str,
            _error: String,
            _cause: Option<UpstreamFailure>,
        ) -> SFResult<(bool, Vec<String>, bool)> {
            Ok((false, Vec::new(), false))
        }
        async fn fail_task_after(
            &self,
            _task_id: &str,
            _error: String,
            _cause: Option<UpstreamFailure>,
            _retry_after_secs: Option<u64>,
        ) -> SFResult<(bool, Vec<String>, bool)> {
            Ok((false, Vec::new(), false))
        }
        async fn cancel_task(&self, _task_id: &str) -> SFResult<Vec<String>> {
            Ok(Vec::new())
        }
        async fn cancel_task_with_reason(
            &self,
            task_id: &str,
            reason: String,
        ) -> SFResult<Vec<String>> {
            let mut tasks = self.tasks.lock().unwrap();
            let Some(task) = tasks.get_mut(task_id) else {
                return Err(SFError::TaskFailed {
                    task_id: task_id.to_string(),
                    reason: "not in this graph".into(),
                });
            };
            // The real store refuses a terminal row, and the sweep relies on
            // that refusal staying where it is rather than on its own filter.
            if task.status.is_terminal() {
                return Err(SFError::TaskFailed {
                    task_id: task_id.to_string(),
                    reason: format!("Cannot cancel task in {:?} state", task.status),
                });
            }
            task.status = TaskStatus::Cancelled;
            task.error = Some(reason.clone());
            self.cancelled
                .lock()
                .unwrap()
                .push((task_id.to_string(), reason));
            Ok(Vec::new())
        }
        async fn get_task(&self, task_id: &str) -> Option<Task> {
            self.tasks.lock().unwrap().get(task_id).cloned()
        }
        async fn schedule_task(&self, _task_id: &str) -> SFResult<()> {
            Ok(())
        }
        async fn check_timeouts(&self) -> Vec<(String, bool, Vec<String>, bool)> {
            Vec::new()
        }
        async fn get_dependents(&self, _task_id: &str) -> Option<Vec<Task>> {
            None
        }
        async fn get_dependencies(&self, _task_id: &str) -> Option<Vec<Task>> {
            None
        }
        async fn get_graph(&self) -> (Vec<Task>, Vec<(String, String)>) {
            (Vec::new(), Vec::new())
        }
        async fn delete_task(&self, _task_id: &str) -> SFResult<()> {
            Ok(())
        }
        async fn all_completed(&self) -> bool {
            false
        }
        async fn replay_dlq(&self, _task_id: &str) -> SFResult<bool> {
            Ok(false)
        }
    }

    /// A pool whose configured upstreams can serve: the reading that ends a
    /// wait declared on the pool's account.
    struct ServingPool;

    #[async_trait::async_trait]
    impl cog_core::LlmPoolStatusSource for ServingPool {
        async fn status(&self) -> Option<LlmPoolStatus> {
            Some(LlmPoolStatus {
                unavailable: false,
                pool_size: 1,
                ..Default::default()
            })
        }
    }

    /// A pool whose snapshot says no configured upstream can serve.
    struct DeadPool;

    #[async_trait::async_trait]
    impl cog_core::LlmPoolStatusSource for DeadPool {
        async fn status(&self) -> Option<LlmPoolStatus> {
            Some(LlmPoolStatus {
                unavailable: true,
                ..Default::default()
            })
        }
    }

    /// A pool source that is published and answers nothing this pass -- the
    /// gateway and the store rolling together, which is an ordinary sight during
    /// a deployment rather than a fault.
    struct SilentPool;

    #[async_trait::async_trait]
    impl cog_core::LlmPoolStatusSource for SilentPool {
        async fn status(&self) -> Option<LlmPoolStatus> {
            None
        }
    }

    /// The identity every column of one pass has to add up to: the rows it was
    /// owed are exactly the rows it placed somewhere, whichever way it went.
    ///
    /// `rearmed` is not in the sum because it is an annotation rather than a
    /// placement -- a row re-armed and then submitted is in both numbers -- and
    /// `unmeasurable` is not either because those rows were never dispatched:
    /// they are `pending` in state and excluded from the set by the very
    /// predicate that reads it.
    fn assert_the_counts_add_up(state: &DispatchState) {
        assert_eq!(
            state.submitted
                + state.already
                + state.failed
                + state.dead_environment
                + state.held_back,
            state.pending,
            "the columns do not add up to what was owed: {state:?}"
        );
        assert!(
            state.rearmed <= state.submitted,
            "a row re-armed and not submitted is not a re-arm the pass performed: {state:?}"
        );
    }

    // ── The second face of "is it done" ──
    //
    // Driven over a real repository and a ledger in memory, because what the pass
    // turns on is a revision being or not being on a line of development, and
    // that question is answered by git. The state a reader acts on is the set the
    // pass keeps across ticks -- a row arriving in it, leaving it, or staying
    // where it was when the reading could not be taken -- so the tests read that
    // set back rather than the counts, which are the pass's own line.

    /// A repository with two commits on `main`, and both hashes: a landed row
    /// can have been measured at either, and only one of them is running.
    /// Run git and insist it succeeded, so a fixture that cannot build fails at
    /// the line that broke rather than as a mystery in the test below.
    fn git_ok(args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .args(args)
            .output()
            .expect("git on the test host");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// An empty bare repository beside a work tree, both in a temporary
    /// directory.
    fn scratch_repo() -> (tempfile::TempDir, String, String) {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let bare = dir.path().join("bare");
        let work = dir.path().join("work");
        std::fs::create_dir_all(&work).expect("the scratch worktree");
        let bare = bare
            .to_str()
            .expect("a path this host can spell")
            .to_string();
        let work = work
            .to_str()
            .expect("a path this host can spell")
            .to_string();
        git_ok(&["init", "-q", "--bare", "-b", "main", &bare]);
        git_ok(&[
            "--git-dir",
            &bare,
            "config",
            "user.email",
            "tree@cogneva.invalid",
        ]);
        git_ok(&["--git-dir", &bare, "config", "user.name", "tree"]);
        (dir, bare, work)
    }

    /// Commit whatever the work tree holds and name the revision it made.
    fn commit_all(bare: &str, work: &str, message: &str) -> String {
        git_ok(&["--git-dir", bare, "--work-tree", work, "add", "--all"]);
        git_ok(&[
            "--git-dir",
            bare,
            "--work-tree",
            work,
            "commit",
            "-q",
            "-m",
            message,
        ]);
        git_ok(&["--git-dir", bare, "rev-parse", "HEAD"])
            .trim()
            .to_string()
    }

    fn two_revision_repo() -> (tempfile::TempDir, String, String) {
        let (dir, bare, work) = scratch_repo();
        std::fs::write(std::path::Path::new(&work).join("file"), "first")
            .expect("the fixture file");
        let first = commit_all(&bare, &work, "fixture");
        std::fs::write(std::path::Path::new(&work).join("file"), "second")
            .expect("the fixture file");
        let second = commit_all(&bare, &work, "fixture");
        (dir, first, second)
    }

    /// Commit whatever the work tree holds, stamped at `unix` rather than at the
    /// host's clock, and name the revision it made.
    ///
    /// The stamp is the fixture: a test about how long something has been
    /// waiting cannot be written against commits that were all made this second.
    fn commit_all_at(bare: &str, work: &str, message: &str, unix: i64) -> String {
        git_ok(&["--git-dir", bare, "--work-tree", work, "add", "--all"]);
        let stamp = format!("@{unix} +0000");
        let out = std::process::Command::new("git")
            .args([
                "--git-dir",
                bare,
                "--work-tree",
                work,
                "commit",
                "-q",
                "-m",
                message,
            ])
            .env("GIT_AUTHOR_DATE", &stamp)
            .env("GIT_COMMITTER_DATE", &stamp)
            .output()
            .expect("git on the test host");
        assert!(
            out.status.success(),
            "git commit at {stamp} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        git_ok(&["--git-dir", bare, "rev-parse", "HEAD"])
            .trim()
            .to_string()
    }

    /// A repository in which one file was present and then deleted, returning
    /// the revision the deletion was recorded in.
    ///
    /// The deletion is not the tip: a surface that left is followed by a tree
    /// that moved on, which is the shape the real account has and the one in
    /// which "the scope is absent now" and "the commit that took it out" are
    /// different revisions.
    fn repo_with_a_deleted_scope() -> (tempfile::TempDir, String) {
        let (dir, bare, work) = scratch_repo();
        // Nested under a top-level entry that stays: a scope whose top level is
        // gone reads as a check about another tree, and never reaches the
        // history question this fixture is for.
        std::fs::create_dir_all(std::path::Path::new(&work).join("crates"))
            .expect("the fixture directory");
        std::fs::write(std::path::Path::new(&work).join("crates/gone.rs"), "here")
            .expect("the fixture file");
        std::fs::write(std::path::Path::new(&work).join("crates/stays.rs"), "here")
            .expect("the fixture file");
        commit_all(&bare, &work, "fixture");
        std::fs::remove_file(std::path::Path::new(&work).join("crates/gone.rs"))
            .expect("the fixture file can be removed");
        let exited = commit_all(&bare, &work, "remove the surface");
        std::fs::write(
            std::path::Path::new(&work).join("crates/stays.rs"),
            "moved on",
        )
        .expect("the fixture file");
        commit_all(&bare, &work, "move on");
        (dir, exited)
    }

    /// A repository in which one file was present, deleted, and then put back,
    /// with the deletion and the return separated by a commit that touched
    /// something else.
    ///
    /// The gap is the shape the real account has and the one that makes the two
    /// facts different: "the scope is absent" was true at the revision that
    /// retired the row and is false at the tip, and neither revision is the
    /// deletion commit. The literal is written into the restored file so the
    /// check has something to find; a literal absent from it is the same fixture
    /// with a predicate that does not hold.
    fn repo_with_a_restored_scope(literal: &str) -> (tempfile::TempDir, String) {
        let (dir, bare, work) = scratch_repo();
        std::fs::create_dir_all(std::path::Path::new(&work).join("crates"))
            .expect("the fixture directory");
        std::fs::write(std::path::Path::new(&work).join("crates/gone.rs"), "here")
            .expect("the fixture file");
        std::fs::write(std::path::Path::new(&work).join("crates/stays.rs"), "here")
            .expect("the fixture file");
        commit_all(&bare, &work, "fixture");
        std::fs::remove_file(std::path::Path::new(&work).join("crates/gone.rs"))
            .expect("the fixture file can be removed");
        let exited = commit_all(&bare, &work, "remove the surface");
        std::fs::write(
            std::path::Path::new(&work).join("crates/stays.rs"),
            "moved on",
        )
        .expect("the fixture file");
        commit_all(&bare, &work, "move on");
        std::fs::write(
            std::path::Path::new(&work).join("crates/gone.rs"),
            format!("back\n{literal}\n"),
        )
        .expect("the fixture file");
        commit_all(&bare, &work, "the surface returns");
        (dir, exited)
    }

    /// A row the census already judged out because its scope left the tree. It
    /// is still `pending`: the judgement is about the row's place in the
    /// account, not a claim that the change is in the tree.
    fn retired_row(scope: &str, measured_rev: Option<&str>) -> ChangeLedgerRow {
        ChangeLedgerRow {
            state: ChangeState::Pending,
            measured_rev: measured_rev.map(str::to_string),
            retire_reason: Some(RetireReason::SurfaceMoved),
            retired_at: Some(Utc.timestamp_opt(1_760_000_100, 0).unwrap()),
            ..pending_row(scope)
        }
    }

    /// A landed row that names the revision it was measured at.
    fn landed_row(scope: &str, measured_rev: Option<&str>) -> ChangeLedgerRow {
        ChangeLedgerRow {
            state: ChangeState::Landed,
            measured_rev: measured_rev.map(str::to_string),
            ..pending_row(scope)
        }
    }

    /// The same match the store's query makes: the whole tree is touched by any
    /// path, a path equals the scope, or it sits below the scope read as a
    /// directory. The spellings the account holds are folded first, because the
    /// double has to answer for the same rows the query would.
    fn scope_is_touched(identity: &ChangeIdentity, paths: &[String]) -> bool {
        let scope = identity
            .scope
            .trim()
            .trim_start_matches("./")
            .trim_end_matches('/');
        if scope.is_empty() || scope == "." {
            return !paths.is_empty();
        }
        paths.iter().any(|path| {
            let path = path.trim_start_matches("./");
            path == scope || path.starts_with(&format!("{scope}/"))
        })
    }

    /// The window and the diff answer the same question from two sides, and the
    /// diff is the side that does not wait: a landed row whose scope a revision
    /// moved is asked in the pass that sees the move, even though the window's
    /// quota over this account reaches a different row first.
    #[tokio::test]
    async fn a_landed_row_whose_scope_moved_is_asked_without_waiting_for_the_window() {
        let (dir, first, second) = two_revision_repo();
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let snapshot = tree.snapshot().await.expect("the fixture is readable");
        // Two landed rows, so the window's quota is one. The double hands rows
        // back in the order they were written, so the untouched row is the one
        // the window reaches; the moved one is reached only by the diff.
        let store = FakeLedger {
            rows: vec![
                landed_row("crates/untouched", Some(&second)),
                landed_row("file", Some(&first)),
            ],
            ..Default::default()
        };
        let mut unsettled = HashMap::new();

        let pass = reopen_pass(
            &store,
            &tree,
            &snapshot,
            &mut unsettled,
            &["file".to_string()],
        )
        .await;
        let touched = pass.touched;

        let measured = store.measured();
        assert_eq!(
            touched, 1,
            "the moved path reaches exactly the one landed row it names: {measured:?}"
        );
        assert!(
            measured.contains(&ChangeIdentity::new("grep", "file", "fn thing")),
            "the row whose file moved was asked again: {measured:?}"
        );

        // The same account with no moved path: the window alone reaches one row,
        // which is what makes the assertion above a reading about the diff rather
        // than about the pass asking everything it can see.
        let quiet = FakeLedger {
            rows: vec![
                landed_row("crates/untouched", Some(&second)),
                landed_row("file", Some(&first)),
            ],
            ..Default::default()
        };
        let mut unsettled = HashMap::new();
        let touched = reopen_pass(&quiet, &tree, &snapshot, &mut unsettled, &[])
            .await
            .touched;

        assert_eq!(
            touched, 0,
            "no path moved, so nothing was reached by the diff"
        );
        assert!(
            !quiet
                .measured()
                .contains(&ChangeIdentity::new("grep", "file", "fn thing")),
            "without a moved path the row waits for the window: {:?}",
            quiet.measured()
        );
    }

    /// A row retired under a classification rule that has since been corrected
    /// is asked again when a producer says so -- and the tree, not the producer,
    /// says what the row is now.
    ///
    /// Without this the correction has nowhere to arrive. `outstanding` holds a
    /// retired row out as answered, and the three retirement reads cover only the
    /// reasons whose ground is falsifiable from here, so a `fixture` retirement
    /// stays retired for as long as the account exists no matter what the rule
    /// that made it says today. Measured on the live account: nineteen real
    /// principles retired as fixtures, their principle rows saying `unenforced`,
    /// and no read in the account that would ever look at them again.
    #[tokio::test]
    async fn a_queued_remeasurement_is_folded_by_measuring_the_row() {
        let (dir, bare, work) = scratch_repo();
        std::fs::write(std::path::Path::new(&work).join("file"), "fn thing\n")
            .expect("the fixture file");
        commit_all(&bare, &work, "fixture");
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let snapshot = tree.snapshot().await.expect("the fixture is readable");
        let identity = ChangeIdentity::new("grep", "file", "fn thing");
        let retired = ChangeLedgerRow {
            retire_reason: Some(RetireReason::Fixture),
            ..pending_row("file")
        };
        let store = FakeLedger {
            rows: vec![retired],
            ..Default::default()
        };
        store
            .request_remeasurement(&identity, "test:corrected-rule")
            .await
            .expect("queue the request");

        let mut unsettled = HashMap::new();
        let pass = reopen_pass(&store, &tree, &snapshot, &mut unsettled, &[]).await;

        assert_eq!(
            pass.remeasured,
            1,
            "the request is folded by measuring the row: {:?}",
            store.measured()
        );
        assert!(
            store.measured().contains(&identity),
            "the tree answered for the row rather than the requester: {:?}",
            store.measured()
        );
        assert!(
            store
                .pending_remeasurements(10)
                .await
                .expect("read the queue")
                .is_empty(),
            "a request is folded only once its measurement is written"
        );
    }

    /// A row the corrected rule no longer calls a fixture, and whose change the
    /// tree does not hold either, comes back as owed.
    ///
    /// This is the shape of the live case: the nineteen principles were retired
    /// as fixtures, the recogniser was corrected, and the tree does not carry a
    /// gate for any of them. The honest reading is `pending` -- a change still
    /// owed -- not `retired`, and the account can only say that by measuring.
    #[tokio::test]
    async fn a_queued_remeasurement_of_a_change_the_tree_does_not_hold_becomes_owed() {
        let (dir, _first, _second) = two_revision_repo();
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let snapshot = tree.snapshot().await.expect("the fixture is readable");
        let identity = ChangeIdentity::new("grep", "file", "fn thing");
        let store = FakeLedger {
            rows: vec![ChangeLedgerRow {
                retire_reason: Some(RetireReason::Fixture),
                ..pending_row("file")
            }],
            ..Default::default()
        };
        store
            .request_remeasurement(&identity, "test:corrected-rule")
            .await
            .expect("queue the request");

        let mut unsettled = HashMap::new();
        let pass = reopen_pass(&store, &tree, &snapshot, &mut unsettled, &[]).await;

        assert_eq!(
            pass.remeasured,
            1,
            "the request is folded: {:?}",
            store.measured()
        );
        let written = store.measurements();
        assert_eq!(
            written.last().map(|m| m.state),
            Some(ChangeState::Pending),
            "the fixture the tree does not carry is an owed change, not a silence: {written:?}"
        );
        assert!(
            store
                .pending_remeasurements(10)
                .await
                .expect("read the queue")
                .is_empty(),
            "the request is folded once its measurement is written"
        );
    }

    /// What the intake holds is published every pass, and a pass that could not
    /// count it publishes nothing rather than a zero.
    ///
    /// This is the reading the intake never had. Everything else about it is
    /// durable -- the requests are rows, the fold is a write -- but whether the
    /// queue was moving lived only in a log line, on a pod that writes enough
    /// per second to rotate that line away inside a minute. A zero written on a
    /// pass that could not look would be the one wrong answer that reads as the
    /// best one: a drained queue.
    #[tokio::test]
    async fn the_intake_publishes_what_it_holds_and_nothing_when_it_cannot_count() {
        let identity = ChangeIdentity::new("grep", "file", "fn thing");
        let store = FakeLedger::default();
        store
            .request_remeasurement(&identity, "test:corrected-rule")
            .await
            .expect("queue the request");

        let gauges = std::sync::Arc::new(RecordingGauges::default());
        let metrics: std::sync::Arc<dyn MetricsBackend> = gauges.clone();
        let backlog = record_remeasure_backlog(Some(&metrics), &store).await;
        assert_eq!(
            backlog,
            Some(RemeasureBacklog {
                pending: 1,
                oldest_seconds: Some(0),
            }),
            "the summary line carries the same reading the series does"
        );
        assert_eq!(
            gauges.gauges(),
            vec![
                ("cogneva_change_ledger_remeasure_pending".to_string(), 1.0),
                (
                    "cogneva_change_ledger_remeasure_oldest_seconds".to_string(),
                    0.0
                ),
            ],
            "both numbers are written, in one order, on every pass"
        );

        // The reading comes down when the queue does. A gauge that was only
        // written while something was waiting would leave the last depth
        // standing after the fold that emptied it.
        store
            .mark_remeasured(&identity)
            .await
            .expect("fold the request");
        let gauges = std::sync::Arc::new(RecordingGauges::default());
        let metrics: std::sync::Arc<dyn MetricsBackend> = gauges.clone();
        let empty = record_remeasure_backlog(Some(&metrics), &store).await;
        assert_eq!(
            empty,
            Some(RemeasureBacklog {
                pending: 0,
                oldest_seconds: None,
            }),
            "an empty queue has no age, which is not the same fact as an age of zero"
        );
        assert_eq!(
            gauges.gauges()[0].1,
            0.0,
            "the depth is written back down to zero"
        );

        // A pass that could not count the intake says so and writes nothing: the
        // series keeps standing at whatever the last pass measured, which a
        // reader can tell apart from a measured zero.
        let unreadable = FakeLedger {
            backlog_unreadable: true,
            ..Default::default()
        };
        let gauges = std::sync::Arc::new(RecordingGauges::default());
        let metrics: std::sync::Arc<dyn MetricsBackend> = gauges.clone();
        assert_eq!(
            record_remeasure_backlog(Some(&metrics), &unreadable).await,
            None,
            "a count that was not taken is not a count of zero"
        );
        assert!(
            gauges.gauges().is_empty(),
            "a blind pass must not overwrite the last measured depth: {:?}",
            gauges.gauges()
        );
    }

    /// A landed row whose scope this revision does not hold cannot be settled,
    /// and it keeps its `measured_at`, so it holds the head of the staleness
    /// order forever. The pass has to say so: the settled-row count is the same
    /// whether the sweep finished or spent its batch on rows that answer nothing,
    /// and the second pass has to show the same row held rather than re-asked.
    #[tokio::test]
    async fn a_landed_row_the_tree_cannot_settle_is_counted_and_then_held() {
        let (dir, first, _second) = two_revision_repo();
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let snapshot = tree.snapshot().await.expect("the fixture is readable");
        let store = FakeLedger {
            rows: vec![landed_row("file/inner", Some(&first))],
            ..Default::default()
        };
        let mut unsettled = HashMap::new();

        let pass = reopen_pass(&store, &tree, &snapshot, &mut unsettled, &[]).await;

        assert_eq!(
            pass.unsettleable
                .get(&UnsettledReason::ScopeAbsentInRevision)
                .copied(),
            Some(1),
            "the row the tree could not settle is counted by its reason: {:?}",
            pass.unsettleable
        );
        assert_eq!(
            pass.rechecked, 0,
            "a row that settled nothing was not re-checked"
        );
        assert!(
            store.measured().is_empty(),
            "a row that settled nothing was not written back: {:?}",
            store.measured()
        );
        assert!(
            unsettled.contains_key(&ChangeIdentity::new("grep", "file/inner", "fn thing")),
            "the row is remembered as unanswered"
        );

        // Inside its retry window the same row is skipped rather than asked
        // again, and the skip is a number the pass reports: the batch was spent
        // on waiting, not on the rest of the set.
        let held = reopen_pass(&store, &tree, &snapshot, &mut unsettled, &[]).await;
        assert_eq!(
            held.held, 1,
            "the row is held by its retry window, not re-asked"
        );
        assert!(
            held.unsettleable.is_empty(),
            "a held row was not asked, so it was not counted again: {:?}",
            held.unsettleable
        );
    }

    /// A landed row whose scope the history deleted is settled as retired, at
    /// the revision the scope left, rather than held as unsettleable forever.
    ///
    /// The check cannot be answered and no later look will answer it: the
    /// surface is gone. Held as `unsettleable`, the row keeps its `measured_at`
    /// and sits at the head of the staleness order with an age that reads as
    /// neglect nobody can repair. Retired, it says the thing that is true -- the
    /// work was measured here and its surface left -- and it names the commit
    /// that took the surface out, which is the fact a reader would otherwise
    /// have to reconstruct from the history.
    ///
    /// The row below [`a_landed_row_the_tree_cannot_settle_is_counted_and_then_held`]
    /// is the other half: a scope this line never held stays unsettleable,
    /// because there is no deletion to name and no surface that moved.
    #[tokio::test]
    async fn a_landed_row_whose_scope_was_deleted_is_retired_at_the_revision_it_left() {
        let (dir, exited) = repo_with_a_deleted_scope();
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let snapshot = tree.snapshot().await.expect("the fixture is readable");
        let store = FakeLedger {
            rows: vec![landed_row("crates/gone.rs", Some(&exited))],
            ..Default::default()
        };
        let mut unsettled = HashMap::new();

        let pass = reopen_pass(&store, &tree, &snapshot, &mut unsettled, &[]).await;

        assert_eq!(pass.retired, 1, "the row was settled as retired");
        assert_eq!(
            pass.rechecked, 0,
            "a retirement is not a re-check: the claim did not still hold"
        );
        assert!(
            pass.unsettleable.is_empty(),
            "the row is settled, not counted as a check the tree cannot answer: {:?}",
            pass.unsettleable
        );
        assert!(
            !unsettled.contains_key(&ChangeIdentity::new("grep", "crates/gone.rs", "fn thing")),
            "a retired row is not left waiting to be asked again"
        );

        let measurements = store.measurements();
        assert_eq!(measurements.len(), 1, "the retirement was written back");
        let retirement = &measurements[0];
        assert_eq!(
            retirement.state,
            ChangeState::Pending,
            "the row is judged out, not completed"
        );
        assert_eq!(
            retirement.retire_reason,
            Some(RetireReason::SurfaceMoved),
            "the reason distinguishes a surface that moved from a check that was\n             never about this tree"
        );
        assert_eq!(
            retirement.measured_rev.as_deref(),
            Some(exited.as_str()),
            "the revision named is where the scope exited, not the tree the pass read"
        );
        assert_ne!(
            retirement.measured_rev.as_deref(),
            Some(snapshot.rev()),
            "the deletion commit and the tree read are different revisions here, so the\n             assertion above is about the history and not about the tip"
        );

        // The retirement is how the row left, and the reopen is the record that it
        // held once. Without it the series would be missing exactly the case its
        // answer column exists for, and a reader would see only the reopens whose
        // surface was still there.
        let reopens = store.reopens();
        assert_eq!(
            reopens.len(),
            1,
            "the row left `landed`, so the reopen was recorded"
        );
        assert_eq!(
            reopens[0].scope_present,
            Some(false),
            "the surface had left, which is the answer a reader needs to tell this \
             apart from a criterion that stopped holding where it still lives"
        );
    }

    /// A reopen in a surface that is still there says so, and says the other way.
    ///
    /// The two stories behind one reopen must not arrive under one word: a
    /// surface removed under a claim that held is a decision somebody made, and
    /// a check that stopped holding inside a surface that is still here is a
    /// regression. This is the second. The scope is `file` and the tree still
    /// has it; what left is the literal the check looks for.
    #[tokio::test]
    async fn a_reopen_records_that_the_surface_was_still_there() {
        let (dir, _first, _second) = two_revision_repo();
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let snapshot = tree.snapshot().await.expect("the fixture is readable");
        let store = FakeLedger {
            rows: vec![landed_row("file", None)],
            ..Default::default()
        };
        let mut unsettled = HashMap::new();

        let pass = reopen_pass(&store, &tree, &snapshot, &mut unsettled, &[]).await;

        assert_eq!(
            pass.reopened, 1,
            "the check no longer holds in a scope still here"
        );
        let reopens = store.reopens();
        assert_eq!(reopens.len(), 1);
        assert_eq!(
            reopens[0].scope_present,
            Some(true),
            "the scope is in this tree, so the answer is `true` and not an absence"
        );
        assert_eq!(
            reopens[0].measured_rev,
            snapshot.rev(),
            "the revision is the one the pass read, not the one the row last held at"
        );
    }

    /// A re-check that still holds writes no arrival reading.
    ///
    /// This pass asks rows that are already landed, and it writes the answer back
    /// so `measured_at` can order the set. The write must not carry a parent
    /// observation: the parent of *this* revision held the row's artifact already
    /// -- the row was landed -- so every row the account had as done would come
    /// back saying its artifact was "already there", which is precisely the one
    /// reading the column exists to tell apart from a real arrival. Rows that
    /// arrived before the column existed would be rewritten as if the column had
    /// answered for them.
    #[tokio::test]
    async fn a_recheck_that_still_holds_writes_no_arrival_reading() {
        let (dir, _first, _second) = two_revision_repo();
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let snapshot = tree.snapshot().await.expect("the fixture is readable");
        let store = FakeLedger {
            rows: vec![ChangeLedgerRow {
                identity: ChangeIdentity::new("grep", "file", "second"),
                ..landed_row("file", None)
            }],
            ..Default::default()
        };
        let mut unsettled = HashMap::new();

        let pass = reopen_pass(&store, &tree, &snapshot, &mut unsettled, &[]).await;

        assert_eq!(pass.rechecked, 1, "the row's check still holds at the tip");
        assert_eq!(pass.reopened, 0, "nothing left landed, so nothing reopened");
        let measurements = store.measurements();
        assert_eq!(measurements.len(), 1, "the re-check was written back");
        assert_eq!(
            measurements[0].state,
            ChangeState::Landed,
            "the check holds, so the row keeps its state"
        );
        assert_eq!(
            measurements[0].parent_observation, None,
            "a re-check is not an arrival: the parent of this revision already had it"
        );
    }

    /// A retired row whose scope came back is measured again.
    ///
    /// `landed` names the deletion commit and is true of it; the surface is not
    /// gone from the tree. Without this read nothing in the account would ask
    /// again -- the row is out of the outstanding set by state and out of the
    /// landed set by state -- so the retirement would be the account's last word
    /// about a tree that no longer matches it.
    #[tokio::test]
    async fn a_retired_row_whose_scope_came_back_is_measured_again() {
        let (dir, exited) = repo_with_a_restored_scope("fn thing");
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let snapshot = tree.snapshot().await.expect("the fixture is readable");
        let store = FakeLedger {
            rows: vec![retired_row("crates/gone.rs", Some(&exited))],
            ..Default::default()
        };
        let mut unsettled = HashMap::new();

        let pass = reopen_pass(&store, &tree, &snapshot, &mut unsettled, &[]).await;

        assert_eq!(
            pass.restored, 1,
            "the retired row's scope is back, so it was measured again"
        );
        assert_eq!(
            pass.retired, 0,
            "the row is already retired; the pass that questions a retirement does not \
             write another one"
        );
        let measurements = store.measurements();
        assert_eq!(measurements.len(), 1, "the new measurement was written");
        assert_eq!(
            measurements[0].state,
            ChangeState::Landed,
            "the restored surface holds the check: {:?}",
            measurements[0]
        );
        assert_eq!(
            measurements[0].measured_rev.as_deref(),
            Some(snapshot.rev()),
            "the new measurement names the tree it read, not the revision the surface left at"
        );
        assert_ne!(
            measurements[0].measured_rev.as_deref(),
            Some(exited.as_str()),
            "the two revisions are different in this fixture, so the assertion above is about \
             the tree and not about the retirement's carried revision"
        );
    }

    /// A retired row whose scope is still gone writes nothing.
    ///
    /// The read reaches every retired row every pass, so a pass that wrote
    /// "still absent" would touch the whole set forever: the rows would never be
    /// quiet and the write would be a fact about the pass rather than about the
    /// tree. Silence is the answer here, and the count says the pass looked.
    #[tokio::test]
    async fn a_retired_row_whose_scope_is_still_gone_is_left_alone() {
        let (dir, exited) = repo_with_a_deleted_scope();
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let snapshot = tree.snapshot().await.expect("the fixture is readable");
        let store = FakeLedger {
            rows: vec![retired_row("crates/gone.rs", Some(&exited))],
            ..Default::default()
        };
        let mut unsettled = HashMap::new();

        let pass = reopen_pass(&store, &tree, &snapshot, &mut unsettled, &[]).await;

        assert_eq!(pass.restored, 0, "the scope is still absent");
        assert!(
            store.measurements().is_empty(),
            "nothing was settled, so nothing was written: {:?}",
            store.measurements()
        );
    }

    /// A restored scope whose predicate no longer holds is measured to that
    /// answer rather than left retired.
    ///
    /// The question the second look asks is the ordinary one -- does the check
    /// hold at this revision -- and its answer is whatever the judge says. The
    /// retirement said the surface left, which is why the row is here at all;
    /// it does not say the surface came back holding what was asked of it.
    #[tokio::test]
    async fn a_restored_scope_that_no_longer_holds_is_measured_to_its_new_answer() {
        let (dir, exited) = repo_with_a_restored_scope("fn something else");
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let snapshot = tree.snapshot().await.expect("the fixture is readable");
        let store = FakeLedger {
            rows: vec![retired_row("crates/gone.rs", Some(&exited))],
            ..Default::default()
        };
        let mut unsettled = HashMap::new();

        let pass = reopen_pass(&store, &tree, &snapshot, &mut unsettled, &[]).await;

        assert_eq!(
            pass.restored, 1,
            "the scope is back, so the row was asked again"
        );
        let measurements = store.measurements();
        assert_eq!(measurements.len(), 1, "the new answer was written");
        assert_eq!(
            measurements[0].state,
            ChangeState::Pending,
            "the file is back without the literal: {:?}",
            measurements[0]
        );
    }

    /// The revision the workloads are running, held fixed for one test.
    struct FixedLive(LiveRevision);

    #[async_trait::async_trait]
    impl LiveRevisionSource for FixedLive {
        async fn live_revision(&self) -> LiveRevision {
            self.0.clone()
        }
    }

    /// A landed row the running revision does not carry is named, and one it
    /// does carry is not: the same tree, the same account, two rows, and the
    /// second face is the only thing that tells them apart.
    ///
    /// This is what "it landed" and "it is running" are told apart by, and a
    /// migration is the case that costs the most when they are confused: the
    /// file is in the tree, every tree-side reading is green, and the database
    /// is still shaped by the image the workloads actually run. The account
    /// asks it of every landed row rather than of the ones that look like a
    /// migration, because nothing in a row says which of them carries one.
    ///
    /// principle: feedback_a_change_carrying_a_migration_lands_only_when_the_mainline_moves
    #[tokio::test]
    async fn a_landed_row_the_running_revision_does_not_carry_is_named() {
        let (dir, first, second) = two_revision_repo();
        let store = FakeLedger {
            rows: vec![
                landed_row("crates/in-effect", Some(&first)),
                landed_row("crates/undeployed", Some(&second)),
                // Landed with no revision named. It cannot be placed on any
                // line, which is a third answer and not "in effect".
                landed_row("crates/unnamed", None),
            ],
            ..Default::default()
        };
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let mut out_of_effect = HashMap::new();

        live_revision_pass(
            &store,
            &tree,
            &FixedLive(LiveRevision::Known(first.clone())),
            &mut out_of_effect,
        )
        .await;

        assert_eq!(
            out_of_effect.len(),
            1,
            "only the row measured past the running revision is out of effect: {out_of_effect:?}"
        );
        let undeployed = ChangeIdentity::new("grep", "crates/undeployed", "fn thing");
        assert_eq!(
            out_of_effect.get(&undeployed).map(String::as_str),
            Some(second.as_str()),
            "the row is held with the revision it was measured at, not with a flag"
        );
        assert!(
            !out_of_effect.contains_key(&ChangeIdentity::new("grep", "crates/unnamed", "fn thing")),
            "a row nothing can place is counted apart, not reported as out of effect"
        );

        // And the same account against a revision that carries both: the row
        // leaves the set, which is the reading that says the rollout finished.
        live_revision_pass(
            &store,
            &tree,
            &FixedLive(LiveRevision::Known(second.clone())),
            &mut out_of_effect,
        )
        .await;
        assert!(
            out_of_effect.is_empty(),
            "a row in the running revision is not out of effect: {out_of_effect:?}"
        );
    }

    /// A row whose re-check ran at a revision the image does not carry is still
    /// in effect. What the image has or has not is the commit that carried the
    /// change, and a re-check moves the row's own revision to the tree it asked
    /// at, which is always ahead of the image by at least one rollout.
    ///
    /// The live account is in this state for every row the sweep touched since
    /// the image was built, so reading the row's own revision reported the swept
    /// set as landed and not running and fed an alert about a lag that was not
    /// there.
    #[tokio::test]
    async fn a_re_check_does_not_make_a_landed_change_look_undeployed() {
        let (dir, first, second) = two_revision_repo();
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let in_effect = ChangeIdentity::new("grep", "crates/in-effect", "fn thing");
        // Landed at `first`; the row's own revision now names `second`, which is
        // the revision the last re-check asked at.
        let store = FakeLedger {
            rows: vec![landed_row("crates/in-effect", Some(&second))],
            ..Default::default()
        };
        store
            .landings
            .lock()
            .unwrap()
            .insert(in_effect.clone(), first.clone());
        let mut out_of_effect = HashMap::new();

        let reading = live_revision_pass(
            &store,
            &tree,
            &FixedLive(LiveRevision::Known(first.clone())),
            &mut out_of_effect,
        )
        .await;

        assert_eq!(
            reading,
            InEffectReading::Shipped,
            "the commit that carried the change is in the running image, so nothing is waiting"
        );
        assert!(
            out_of_effect.is_empty(),
            "a re-check at a newer revision is not a landing the image lacks: {out_of_effect:?}"
        );

        // The mirror image, which the same reading has to keep: a change that
        // landed at a revision the image does not carry is a wait, however old
        // the revision its re-check ran at.
        let undeployed = ChangeIdentity::new("grep", "crates/undeployed", "fn thing");
        let store = FakeLedger {
            rows: vec![landed_row("crates/undeployed", Some(&first))],
            ..Default::default()
        };
        store
            .landings
            .lock()
            .unwrap()
            .insert(undeployed.clone(), second.clone());
        let mut out_of_effect = HashMap::new();

        let reading = live_revision_pass(
            &store,
            &tree,
            &FixedLive(LiveRevision::Known(first)),
            &mut out_of_effect,
        )
        .await;

        assert!(
            matches!(reading, InEffectReading::Waiting(_)),
            "a landing the running image does not carry is a wait: {reading:?}"
        );
        assert_eq!(
            out_of_effect.get(&undeployed).map(String::as_str),
            Some(second.as_str()),
            "the row is held with the revision that landed it: {out_of_effect:?}"
        );
    }

    /// The per-row answer the pass splits its reading on: the revision the
    /// running image descends from is on the line, and one it does not carry is
    /// off it -- told apart by the ancestor set alone.
    ///
    /// Written as its own case because these two sides are the whole of the
    /// reading: a classifier that answered "in line" for every revision the
    /// repository can resolve would publish a rollout that had finished on the
    /// first pass after any landing, which is the collapse this pass exists to
    /// avoid. The two revisions here are both real commits in the fixture and
    /// differ only in where the running revision stands relative to them.
    #[tokio::test]
    async fn a_landing_revision_is_placed_on_one_side_of_the_running_line() {
        let (dir, first, second) = two_revision_repo();
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let reach = tree
            .reach(&first)
            .await
            .expect("the fixture's first commit is a revision this tree can place");

        assert_eq!(
            landed_side(&reach, &first),
            LandedSide::InLine,
            "the revision the line was read from is on its own line"
        );
        assert_eq!(
            landed_side(&reach, &second),
            LandedSide::OffLine,
            "a commit the running revision does not descend from is off the line"
        );
        assert_eq!(
            LandedSide::OffLine.as_str(),
            "off-line",
            "the side is named when it is written down, and the name says which side"
        );
    }

    /// A row that stops being landed leaves the set: it is not out of effect any
    /// more, it is not done any more, and those are two different facts that the
    /// next landing of the same identity would otherwise read as one.
    #[tokio::test]
    async fn a_row_that_is_no_longer_landed_leaves_the_set() {
        let (dir, first, second) = two_revision_repo();
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let mut out_of_effect = HashMap::new();

        let landed = FakeLedger {
            rows: vec![landed_row("crates/x", Some(&second))],
            ..Default::default()
        };
        live_revision_pass(
            &landed,
            &tree,
            &FixedLive(LiveRevision::Known(first.clone())),
            &mut out_of_effect,
        )
        .await;
        assert_eq!(out_of_effect.len(), 1);

        let reopened = FakeLedger {
            rows: vec![pending_row("crates/x")],
            ..Default::default()
        };
        live_revision_pass(
            &reopened,
            &tree,
            &FixedLive(LiveRevision::Known(first)),
            &mut out_of_effect,
        )
        .await;
        assert!(
            out_of_effect.is_empty(),
            "a row that is no longer landed is not held as out of effect: {out_of_effect:?}"
        );
    }

    /// The age this pass reports is the distance from the landing commit, not
    /// from the moment the process first looked.
    ///
    /// Both are "an age", and only one of them answers the question a reader
    /// has. A process that started a minute ago and finds a change that landed
    /// two hours ago has a two-hour lag to report; the uptime would say a
    /// minute, and the number would shrink every time the deployment restarted
    /// -- exactly when a reader is most likely to be looking.
    #[tokio::test]
    async fn the_age_of_a_landed_row_is_taken_from_its_landing_commit() {
        let now = chrono::Utc::now().timestamp();
        let (dir, bare, work) = scratch_repo();
        std::fs::write(std::path::Path::new(&work).join("file"), "first")
            .expect("the fixture file");
        let first = commit_all_at(&bare, &work, "fixture", now - 8000);
        std::fs::write(std::path::Path::new(&work).join("file"), "second")
            .expect("the fixture file");
        // The row being held is the one measured at this commit, so this is the
        // clock its age is read from: two hours before the pass looks.
        let second = commit_all_at(&bare, &work, "fixture", now - 7200);

        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let store = FakeLedger {
            rows: vec![landed_row("crates/undeployed", Some(&second))],
            ..Default::default()
        };
        let mut out_of_effect = HashMap::new();

        let age = live_revision_pass(
            &store,
            &tree,
            &FixedLive(LiveRevision::Known(first.clone())),
            &mut out_of_effect,
        )
        .await;
        let InEffectReading::Waiting(age) = age else {
            panic!("a row is held, so the pass has an age to report: {age:?}");
        };
        assert!(
            (7100..=7300).contains(&age),
            "the row landed two hours before the pass, so the pass reports about that: {age}"
        );

        // Against a revision that carries it, nothing is held and there is no
        // age -- not zero, which would read as a landing this very second.
        let age = live_revision_pass(
            &store,
            &tree,
            &FixedLive(LiveRevision::Known(second)),
            &mut out_of_effect,
        )
        .await;
        assert_eq!(
            age,
            InEffectReading::Shipped,
            "nothing is out of effect, so nothing is old -- and that is a reading, not an absent one"
        );
    }

    /// A landing this host's clock has not reached yet is dropped rather than
    /// read as a negative age: `max` over signed distances would let a clock
    /// that disagrees with the repository become the answer for the whole set.
    #[test]
    fn an_age_is_never_negative_and_an_empty_set_has_none() {
        assert_eq!(
            oldest_landing_age(1000, []),
            None,
            "nothing waiting, no age"
        );
        assert_eq!(
            oldest_landing_age(1000, [1200, 1300]),
            None,
            "landings stamped after now are not an age"
        );
        assert_eq!(
            oldest_landing_age(1000, [900, 990, 1200]),
            Some(100),
            "the oldest real one is the answer, and the future stamp is dropped"
        );
    }

    /// A hand-over that never started and holds one row is taken back, so its
    /// row goes out in the batch this pass is already building.
    ///
    /// This is the queue's measured shape on 2026-11-07: 1954 owed rows held by
    /// 1911 never-started one-row hand-overs, 1714 of them in one project, and
    /// every pass handing over nothing -- `submitted: 0` -- because the rows a
    /// batch could have carried were each spoken for by a task that had not
    /// moved. One row per task is a planning round, a context and a sandbox for
    /// every row, which is the whole cost this batching exists to divide.
    ///
    /// Taken back is not thrown away: the row is handed over again in the same
    /// pass, one generation on, and the hand-over that let it go says on its own
    /// row that it never ran -- a cancellation nobody can read back that way
    /// would leave the row looking answered for the rest of the account's life.
    #[tokio::test]
    async fn a_one_row_handover_that_never_started_is_taken_back_for_its_batch() {
        let rows: Vec<ChangeLedgerRow> = ["fn a", "fn b"]
            .iter()
            .map(|literal| ChangeLedgerRow {
                identity: ChangeIdentity::new("grep", "crates/x", *literal),
                ..row(ChangeState::Pending, None)
            })
            .collect();
        let store = FakeLedger {
            rows: rows.clone(),
            ..Default::default()
        };
        let mut graph = FakeGraph::default();
        for row in &rows {
            graph = graph.holding_handover(row, TaskStatus::Pending);
        }
        let graph = Arc::new(graph);
        let control: Arc<dyn OrchestratorControl> = graph.clone();

        dispatch_pass(
            &store,
            &control,
            &HashMap::new(),
            None,
            None,
            None,
            None,
            &[],
            None,
            None,
            None,
            None,
        )
        .await;

        for row in &rows {
            let id = dispatch_task_id(&row.identity, 0);
            let task = graph.held(&id).expect("放回去的那条交接还在图上");
            assert_eq!(task.status, TaskStatus::Cancelled, "没开始的交接该被放回去");
            assert!(
                declares(
                    task.error.as_deref().unwrap_or_default(),
                    FOLDED_HANDOVER_PREFIX
                ),
                "放回去的理由没有声明「这条没跑过」，下一拍会把它读成这个变更的答案：{:?}",
                task.error
            );
        }

        let state = store.written().pop().expect("the pass wrote its row");
        assert_eq!(state.submitted, 2, "两条欠账该在这一拍全部出去");
        assert_the_counts_add_up(&state);

        let batch = graph
            .handed()
            .into_iter()
            .find(|task| task.input.get(cog_core::INPUT_CHANGE_IDENTITIES).is_some())
            .expect("两条欠账该由一笔交接承载");
        let carried = dispatched_identities(&batch);
        assert_eq!(carried.len(), 2, "两条挂在同一个任务上：{carried:?}");
        assert_eq!(
            batch.id,
            dispatch_task_id(&carried[0], 1),
            "放回去的行落在下一代号上，不跟被放回去的那条抢同一个 id"
        );
    }

    /// A hand-over that already ran is left to its own attempt.
    ///
    /// The distinction the fold turns on: one that never started has nothing to
    /// lose, and one that did has an attempt on record and a retry account the
    /// executor already settled. Letting the second go would throw away work to
    /// buy a queue slot.
    #[tokio::test]
    async fn a_handover_that_started_is_left_to_its_own_attempt() {
        let rows: Vec<ChangeLedgerRow> = ["fn a", "fn b", "fn c"]
            .iter()
            .map(|literal| ChangeLedgerRow {
                identity: ChangeIdentity::new("grep", "crates/x", *literal),
                ..row(ChangeState::Pending, None)
            })
            .collect();
        let store = FakeLedger {
            rows: rows.clone(),
            ..Default::default()
        };
        let mut started = dispatch_one(&rows[0], 0);
        started.started_at = Some(Utc::now());
        let graph = FakeGraph::default().holding_task(started);
        let graph = Arc::new(rows[1..].iter().fold(graph, |graph, row| {
            graph.holding_handover(row, TaskStatus::Pending)
        }));
        let control: Arc<dyn OrchestratorControl> = graph.clone();

        dispatch_pass(
            &store,
            &control,
            &HashMap::new(),
            None,
            None,
            None,
            None,
            &[],
            None,
            None,
            None,
            None,
        )
        .await;

        let kept = graph
            .held(&dispatch_task_id(&rows[0].identity, 0))
            .expect("跑过的那条还在图上");
        assert_eq!(
            kept.status,
            TaskStatus::Pending,
            "跑过的那条被放回去了：它记着自己这一次尝试，放回去就是丢掉这一次"
        );
        assert!(graph
            .cancelled()
            .iter()
            .all(|(id, _)| id != &dispatch_task_id(&rows[0].identity, 0)));

        let state = store.written().pop().expect("the pass wrote its row");
        assert_eq!(state.submitted, 2, "另外两条该成批出去");
        assert_eq!(state.already, 1, "跑过的那条读作已经派出去了");
    }

    /// A project with nothing to batch keeps its one-row hand-over.
    ///
    /// Folding a lone row buys nothing: it goes straight back out as another
    /// one-row task, at one more write. The guard is a cost guard -- releasing
    /// that row costs a cancellation and saves nothing -- so it has to be the
    /// count of *other* rows that decide, not the number of foldable ones.
    #[tokio::test]
    async fn a_lone_row_is_not_taken_back() {
        let only = pending_row("crates/x");
        let store = FakeLedger {
            rows: vec![only.clone()],
            ..Default::default()
        };
        let graph = Arc::new(FakeGraph::default().holding_handover(&only, TaskStatus::Pending));
        let control: Arc<dyn OrchestratorControl> = graph.clone();

        dispatch_pass(
            &store,
            &control,
            &HashMap::new(),
            None,
            None,
            None,
            None,
            &[],
            None,
            None,
            None,
            None,
        )
        .await;

        let held = graph
            .held(&dispatch_task_id(&only.identity, 0))
            .expect("这一行还该在图里");
        assert_eq!(held.status, TaskStatus::Pending, "独一份的行也被放回去了");
        let state = store.written().pop().expect("the pass wrote its row");
        assert_eq!(state.submitted, 0);
        assert_eq!(state.already, 1);
    }

    /// A hand-over that already carries several rows stays where it is: it is
    /// the batch this rule exists to produce, not a queue slot to buy back.
    #[tokio::test]
    async fn a_batch_is_never_taken_back() {
        let rows: Vec<ChangeLedgerRow> = ["fn a", "fn b"]
            .iter()
            .map(|literal| ChangeLedgerRow {
                identity: ChangeIdentity::new("grep", "crates/x", *literal),
                ..row(ChangeState::Pending, None)
            })
            .collect();
        let store = FakeLedger {
            rows: rows.clone(),
            ..Default::default()
        };
        let graph = Arc::new(FakeGraph::default().holding_batch(&rows, TaskStatus::Pending));
        let control: Arc<dyn OrchestratorControl> = graph.clone();

        dispatch_pass(
            &store,
            &control,
            &HashMap::new(),
            None,
            None,
            None,
            None,
            &[],
            None,
            None,
            None,
            None,
        )
        .await;

        let batch_id = dispatch_task_id(&rows[0].identity, 0);
        let held = graph.held(&batch_id).expect("这一批还该在图里");
        assert_eq!(held.status, TaskStatus::Pending, "一条多行的交接被拆回去了");
        assert!(graph.cancelled().is_empty(), "{:?}", graph.cancelled());
    }

    /// Every way this reading can fail to be taken leaves the set exactly as it
    /// was. That is not the same as clearing it and not the same as reporting
    /// nothing out of effect: what the pass knew is still true as of the last
    /// time it could look, and the line says which reading could not be taken.
    #[tokio::test]
    async fn a_reading_that_cannot_be_taken_moves_nothing() {
        let (dir, first, _second) = two_revision_repo();
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        // A row that a reading, if it were taken, would find in effect -- so a
        // pass that took the reading and failed to take it would be visible as a
        // change to the set rather than as nothing happening.
        let store = FakeLedger {
            rows: vec![landed_row("crates/in-effect", Some(&first))],
            ..Default::default()
        };
        let held = ChangeIdentity::new("grep", "crates/undeployed", "fn thing");
        let mut out_of_effect = HashMap::new();
        out_of_effect.insert(held.clone(), "0".repeat(40));

        for live in [
            LiveRevision::Unmeasurable(LiveRevisionGap::NoUnanimousMainTag),
            LiveRevision::Unmeasurable(LiveRevisionGap::ClusterUnreadable),
            // A revision the cluster names and this tree cannot place: a third
            // fault, and the one that would otherwise be read as every landed
            // row being out of effect at once.
            LiveRevision::Known("0".repeat(40)),
        ] {
            live_revision_pass(&store, &tree, &FixedLive(live.clone()), &mut out_of_effect).await;
            assert_eq!(
                out_of_effect.keys().collect::<Vec<_>>(),
                vec![&held],
                "{live:?} moved the set instead of leaving it as it was"
            );
        }
    }

    /// A pass that could not look does not report a finished rollout.
    ///
    /// The single thing this test exists for: while the answer was an `Option`,
    /// a blind pass and a rolled-out line were the same `None`, so the reading
    /// published from it would have said "shipped" to every reader during an
    /// outage of the live-revision source -- the one moment nobody can see the
    /// rollout at all. The cells are asserted with the values they are written
    /// with, because the mapping is what a reader downstream selects on.
    #[tokio::test]
    async fn a_pass_that_could_not_look_is_not_a_pass_that_found_nothing_waiting() {
        let (dir, _first, second) = two_revision_repo();
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let store = FakeLedger {
            rows: vec![landed_row("crates/undeployed", Some(&second))],
            ..Default::default()
        };
        let mut out_of_effect = HashMap::new();

        for gap in [
            LiveRevisionGap::NoUnanimousMainTag,
            LiveRevisionGap::ClusterUnreadable,
        ] {
            let reading = live_revision_pass(
                &store,
                &tree,
                &FixedLive(LiveRevision::Unmeasurable(gap)),
                &mut out_of_effect,
            )
            .await;
            assert_eq!(
                reading,
                InEffectReading::Unmeasured,
                "{gap:?} is a reading that was not taken, not a line that shipped"
            );
            assert_eq!(
                in_effect_cells(reading),
                [("waiting", 0.0), ("shipped", 0.0), ("unmeasured", 1.0)],
                "a blind pass names itself in the family and nothing else"
            );
        }

        // The same account against a revision that carries the row: it has
        // shipped, and that answer is now the one the cells carry.
        out_of_effect.clear();
        let reading = live_revision_pass(
            &store,
            &tree,
            &FixedLive(LiveRevision::Known(second)),
            &mut out_of_effect,
        )
        .await;
        assert_eq!(reading, InEffectReading::Shipped);
        assert_eq!(
            in_effect_cells(reading),
            [("waiting", 0.0), ("shipped", 1.0), ("unmeasured", 0.0)],
            "the three cells are one family: the reached answer is the only one set"
        );
    }

    fn pending_row(scope: &str) -> ChangeLedgerRow {
        ChangeLedgerRow {
            identity: ChangeIdentity::new("grep", scope, "fn thing"),
            ..row(ChangeState::Pending, None)
        }
    }

    /// 事件流的替身：记住钉住的批次与被关掉的轮次。
    #[derive(Default)]
    struct FakeRounds {
        open: std::sync::Mutex<Option<RoundOpened>>,
        opened: std::sync::Mutex<Vec<RoundOpened>>,
        closed: std::sync::Mutex<Vec<String>>,
        broken: bool,
    }

    impl FakeRounds {
        fn broken() -> Self {
            Self {
                broken: true,
                ..Self::default()
            }
        }
        fn with(round: RoundOpened) -> Self {
            Self {
                open: std::sync::Mutex::new(Some(round)),
                ..Self::default()
            }
        }
        fn opened(&self) -> Vec<RoundOpened> {
            self.opened.lock().unwrap().clone()
        }
        fn closed(&self) -> Vec<String> {
            self.closed.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl RoundEvents for FakeRounds {
        fn writer(&self) -> &str {
            "change-ledger"
        }
        async fn open(&self, round: &RoundOpened) -> SFResult<()> {
            if self.broken {
                return Err(SFError::Database("no stream".into()));
            }
            *self.open.lock().unwrap() = Some(round.clone());
            self.opened.lock().unwrap().push(round.clone());
            Ok(())
        }
        async fn current(&self) -> SFResult<Option<RoundOpened>> {
            if self.broken {
                return Err(SFError::Database("no stream".into()));
            }
            Ok(self.open.lock().unwrap().clone())
        }
        async fn close(&self, round: &str, _actor: &str) -> SFResult<()> {
            self.closed.lock().unwrap().push(round.to_string());
            *self.open.lock().unwrap() = None;
            Ok(())
        }
    }

    fn round_with(batch: &[&str]) -> RoundOpened {
        RoundOpened {
            round: "round-open".into(),
            ledger_rev: String::new(),
            code_rev: String::new(),
            batch: batch.iter().map(|s| s.to_string()).collect(),
            actor: "change-ledger".into(),
            at: Utc::now(),
        }
    }

    /// 没有开着的一轮：开一轮，批次就是这一刻可下发的那些。
    #[tokio::test]
    async fn a_pass_with_no_round_pins_the_batch_it_is_about_to_dispatch() {
        let rounds = FakeRounds::default();
        let pending = vec![pending_row("crates/a"), pending_row("crates/b")];
        let pinned = pinned_batch(&rounds, &pending, pending.clone())
            .await
            .expect("pinning must succeed against a working stream");
        assert_eq!(pinned.len(), 2, "开轮那一拍下发的就是这一批，不多不少");
        let opened = rounds.opened();
        assert_eq!(opened.len(), 1);
        let ids: Vec<String> = pending
            .iter()
            .map(|r| handover_task_prefix(&r.identity))
            .collect();
        assert_eq!(opened[0].batch, ids, "钉住的清单就是这一拍要发的那些");
    }

    /// 开着一轮时只发那一轮的：**这一条在没有钉批时是红的**——那版会把两条都发出去。
    #[tokio::test]
    async fn an_open_round_narrows_the_dispatch_to_its_own_batch() {
        // 批次里钉的是**派发任务号**（`handover_task_prefix`），不是身份串：
        // 拿身份串去钉，这一轮永远匹配不到任何一条，测试就测的是「钉批失效」。
        let pinned_id = handover_task_prefix(&pending_row("crates/a").identity);
        let rounds = FakeRounds::with(round_with(&[pinned_id.as_str()]));
        let pending = vec![pending_row("crates/a"), pending_row("crates/b")];
        let pinned = pinned_batch(&rounds, &pending, pending.clone())
            .await
            .expect("读得到就得钉得住");
        assert_eq!(pinned.len(), 1, "这一轮钉住的只有一条，第二条不属于这一批");
        assert_eq!(pinned[0].identity, pending[0].identity);
        assert!(rounds.opened().is_empty(), "已经开着的一轮不该再开一条");
    }

    /// 一条都不欠了：关轮，再按这一刻欠着的开新的一轮。只钉不关会把循环钉死。
    #[tokio::test]
    async fn a_round_whose_batch_is_no_longer_owed_is_closed_and_replaced() {
        let stale = round_with(&["no-such-change"]);
        let rounds = FakeRounds::with(stale);
        let pending = vec![pending_row("crates/a")];
        let pinned = pinned_batch(&rounds, &pending, pending.clone())
            .await
            .expect("pinning must succeed");
        assert_eq!(
            rounds.closed(),
            vec!["round-open".to_string()],
            "旧的一轮该关掉"
        );
        assert_eq!(pinned.len(), 1);
        let opened = rounds.opened();
        assert_eq!(opened.len(), 1, "关轮之后要开新的一轮");
        assert_eq!(
            opened[0].batch,
            vec![handover_task_prefix(&pending[0].identity)]
        );
    }

    /// 读不到批次就这一拍不下发：退回「没有钉住」等于把这道判据静默关掉。
    #[tokio::test]
    async fn an_unreadable_round_hands_nothing_over() {
        let rounds = FakeRounds::broken();
        let pending = vec![pending_row("crates/a")];
        assert!(
            pinned_batch(&rounds, &pending, pending.clone())
                .await
                .is_err(),
            "读不到不是「没有开着一轮」，也不是「没有欠着的」"
        );
    }

    fn firing(face: Option<&str>) -> cog_core::PersistedAlert {
        let mut labels = serde_json::Map::new();
        if let Some(face) = face {
            labels.insert(
                cog_core::alerts::ALERT_FACE_LABEL.to_string(),
                serde_json::Value::String(face.to_string()),
            );
        }
        cog_core::PersistedAlert {
            rule: "some_rule".into(),
            dedup_key: format!("some_rule/{face:?}"),
            severity: "warning".into(),
            state: "firing".into(),
            message: "something is wrong".into(),
            labels: serde_json::Value::Object(labels),
            fired_at: Utc.timestamp_opt(1_760_000_000, 0).unwrap(),
            last_seen_at: None,
            acknowledged_at: None,
            acknowledged_by: None,
        }
    }

    /// A change the account has settled cannot keep a hand-over row open.
    ///
    /// The row exists to be worked on, and the account closing the change
    /// underneath it is the row's own criterion met: leaving it open puts work
    /// nothing will ever do into the same pending count as work still owed, and
    /// the executor keeps picking it up for a change already closed. Measured on
    /// 2026-11-04: 456 of 2150 open hand-over rows were for identities the
    /// account already held as `landed` or `retired`.
    ///
    /// The third row is the other side of the same reading: a change the account
    /// still owes keeps its row, because closing that one would throw away work.
    #[tokio::test]
    async fn a_pass_closes_the_rows_of_changes_the_account_has_settled() {
        let landed = ChangeLedgerRow {
            identity: ChangeIdentity::new("grep", "crates/a/src/landed.rs", "fn landed()"),
            ..row(ChangeState::Landed, Some(1_760_000_100))
        };
        // Judged out of the account, and therefore still owed: the census
        // stopping asking is not the change being made.
        let judged_out = ChangeLedgerRow {
            identity: ChangeIdentity::new("grep", "crates/a/src/judged.rs", "fn judged()"),
            retire_reason: Some(RetireReason::Fixture),
            ..row(ChangeState::Pending, None)
        };
        let owed = pending_row("crates/a/src/owed.rs");
        let store = FakeLedger {
            rows: vec![landed.clone(), judged_out.clone(), owed.clone()],
            ..Default::default()
        };
        let graph = Arc::new(
            FakeGraph::default()
                .holding_handover(&landed, TaskStatus::Pending)
                .holding_handover(&judged_out, TaskStatus::Scheduled)
                .holding_handover(&owed, TaskStatus::Pending)
                // The planner hangs its decomposition under `parent_task_id`,
                // which the graph's own cascade does not follow.
                .holding_child_of(&landed, "replan-schedule-dead", TaskStatus::Pending),
        );
        let control: Arc<dyn OrchestratorControl> = graph.clone();

        dispatch_pass(
            &store,
            &control,
            &HashMap::new(),
            None,
            None,
            None,
            None,
            &[],
            None,
            None,
            None,
            None,
        )
        .await;

        {
            let id = dispatch_task_id(&landed.identity, 0);
            let held = graph.held(&id).expect("这一行还该在图里");
            assert_eq!(
                held.status,
                TaskStatus::Cancelled,
                "账上已经 landed 的行还开着，它会一直排在未结里"
            );
            let why = held.error.unwrap_or_default();
            assert!(
                why.contains(ChangeState::Landed.as_str()),
                "关掉时的理由没有点名账上的终态：{why}"
            );
            assert!(
                declares(&why, SETTLED_HANDOVER_PREFIX),
                "关掉时的理由没有声明「这是账上已结、不是活干完了」，重开时读不回来：{why}"
            );
        }
        // 被判出账的行仍然是待办：它的身份还欠着一句话，只是普查不再追问。
        // 把它的活关掉，等于用「不查了」冒充「做完了」。
        assert_eq!(
            graph
                .held(&dispatch_task_id(&judged_out.identity, 0))
                .expect("这一行还该在图里")
                .status,
            TaskStatus::Scheduled,
            "被判出账的行不是已结，它的活不能跟着关"
        );
        assert_eq!(
            graph
                .held(&dispatch_task_id(&owed.identity, 0))
                .unwrap()
                .status,
            TaskStatus::Pending,
            "账上还欠着的变更，它那一行不能被当成历史关掉"
        );
        // The decomposition under a closed hand-over goes with it: the graph's
        // cascade follows `blocked_by`, and these rows hang under
        // `parent_task_id`, so nothing else would ever reach them.
        assert_eq!(
            graph.held("replan-schedule-dead").unwrap().status,
            TaskStatus::Cancelled,
            "挂在已结案行下面的子任务还开着，它会继续为一条结了的变更排队"
        );
    }

    /// A pass says out loud how much work under a hand-over project never
    /// answered which change it owes, and counts it without closing it.
    ///
    /// The row and the break look the same from the account's side: neither has
    /// an identity. Counting is what tells the two apart -- a pass that stayed
    /// silent let a decomposition lose its binding and nothing said so, and the
    /// rows would keep being read as work that was never owed a change.
    #[tokio::test]
    async fn the_pass_counts_work_under_a_handover_that_never_said_which_change_it_owes() {
        let handed = pending_row("crates/a/src/handed.rs");
        let project = dispatch_project_key(&handed);
        let store = FakeLedger {
            rows: vec![handed.clone()],
            ..Default::default()
        };
        let graph = Arc::new(
            FakeGraph::default()
                .holding_handover(&handed, TaskStatus::Pending)
                .holding_under("a-decomposition", &project, serde_json::json!({}))
                .holding_under(
                    "a-declared-free-row",
                    &project,
                    serde_json::json!({ (INPUT_ACCOUNT_FREE): true }),
                ),
        );
        let control: Arc<dyn OrchestratorControl> = graph.clone();

        let tasks = control.get_all_tasks().await;
        let closed = close_settled_dispatch_rows(&control, &tasks, &store, &HashSet::new()).await;

        assert_eq!(
            closed.unanswered,
            1,
            "没说自己欠不欠账的那一行没被数出来：{}",
            closed.line()
        );
        assert!(
            closed.line().contains("unanswered=1"),
            "这一拍的读数里读不到它：{}",
            closed.line()
        );
        assert_eq!(
            graph.held("a-decomposition").unwrap().status,
            TaskStatus::Pending,
            "数出来不等于关掉：没回答的行里也可能有活要干"
        );
    }

    /// A settled account is not a reason to interrupt a run, and not a verdict
    /// about a row the account has no opinion of.
    ///
    /// A running row may be writing the diff that lands next, so cancelling it
    /// would discard the work in flight. A row whose identity the account does
    /// not hold at all says nothing about whether the change is owed -- it is
    /// counted and asked again rather than closed on a silence.
    #[tokio::test]
    async fn a_run_in_flight_and_a_row_the_account_cannot_place_are_left_open() {
        let landed = ChangeLedgerRow {
            identity: ChangeIdentity::new("grep", "crates/a/src/landed.rs", "fn landed()"),
            ..row(ChangeState::Landed, Some(1_760_000_100))
        };
        let absent = ChangeLedgerRow {
            identity: ChangeIdentity::new("grep", "crates/gone.rs", "fn gone()"),
            ..row(ChangeState::Pending, None)
        };
        let store = FakeLedger {
            rows: vec![landed.clone()],
            ..Default::default()
        };
        let graph = Arc::new(
            FakeGraph::default()
                .holding_handover(&landed, TaskStatus::Running)
                .holding_handover(&absent, TaskStatus::Pending)
                .holding_other_kind("a-decomposed-leaf", "generated"),
        );
        let control: Arc<dyn OrchestratorControl> = graph.clone();

        let tasks = control.get_all_tasks().await;
        let closed = close_settled_dispatch_rows(&control, &tasks, &store, &HashSet::new()).await;

        assert_eq!(
            graph
                .held(&dispatch_task_id(&landed.identity, 0))
                .unwrap()
                .status,
            TaskStatus::Running,
            "正在跑的那一行被账上的终态打断了"
        );
        assert_eq!(closed.unaccounted, 1);
        assert_eq!(
            closed.remaining, 1,
            "身份在账上找不到的那一行还开着，下一拍要再问一次"
        );
        assert!(
            graph.cancelled().is_empty(),
            "这一拍没有任何一行该被关：{:?}",
            graph.cancelled()
        );
        assert_eq!(
            graph.held("a-decomposed-leaf").unwrap().status,
            TaskStatus::Pending,
            "没有身份的行不是这个循环交给图的行，不该被它关"
        );
    }

    /// The alert surface is the second place work with no owner shows up, and a
    /// pass whose account is unreadable still has to ask about it: an alert
    /// ringing with nobody's name on it is the finding, and it does not become
    /// invisible because the ledger could not be read this time.
    #[tokio::test]
    async fn a_pass_asks_about_unowned_alerts_even_with_no_account_census() {
        let store = FakeLedger::default();
        let graph = Arc::new(FakeGraph::default());
        let control: Arc<dyn OrchestratorControl> = graph.clone();

        // Three alerts with no face, one with a face they outgrow.
        let alerts = vec![
            firing(None),
            firing(None),
            firing(None),
            firing(Some("tasks")),
        ];
        dispatch_pass(
            &store,
            &control,
            &HashMap::new(),
            None,
            None,
            None,
            None,
            &[],
            None,
            None,
            Some(&alerts),
            None,
        )
        .await;

        let asked = graph.submitted();
        assert!(
            asked.iter().any(|id| id.starts_with("face-propose-")),
            "the pass did not ask about the unowned alerts: {asked:?}"
        );

        // The other side of the same reading: alerts that all carry a face ask
        // for nothing, so the submission above came from the pile and not from
        // the pass running at all.
        let graph = Arc::new(FakeGraph::default());
        let control: Arc<dyn OrchestratorControl> = graph.clone();
        dispatch_pass(
            &store,
            &control,
            &HashMap::new(),
            None,
            None,
            None,
            None,
            &[],
            None,
            None,
            Some(&[firing(Some("tasks")), firing(Some("tasks"))]),
            None,
        )
        .await;
        assert!(graph.submitted().is_empty(), "{:?}", graph.submitted());
    }

    /// A pass that hands over places every owed row: the one the graph already
    /// holds, the one whose handover the environment killed and which therefore
    /// goes out again, and the one nothing has ever held.
    #[tokio::test]
    async fn the_counts_of_a_pass_that_hands_over_add_up_to_the_pending_set() {
        let store = FakeLedger {
            rows: vec![
                pending_row("crates/a"),
                pending_row("crates/b"),
                pending_row("crates/c"),
                // A terminal state is not owed, and must not be counted.
                ChangeLedgerRow {
                    state: ChangeState::Landed,
                    ..pending_row("crates/d")
                },
            ],
            ..Default::default()
        };
        let at =
            |row: &ChangeLedgerRow, generation: u32| dispatch_task_id(&row.identity, generation);
        let graph = Arc::new(
            FakeGraph::default()
                .holding(&at(&store.rows[0], 0), TaskStatus::Running)
                .holding(&at(&store.rows[1], 0), TaskStatus::Failed),
        );
        let control: Arc<dyn OrchestratorControl> = graph.clone();

        dispatch_pass(
            &store,
            &control,
            &HashMap::new(),
            None,
            None,
            None,
            None,
            &[],
            None,
            None,
            None,
            None,
        )
        .await;

        let state = store.written().pop().expect("the pass wrote its row");
        assert_eq!(state.decision, DispatchDecision::Proceed);
        assert_eq!(state.pending, 3);
        assert_eq!(state.already, 1, "the row the graph already holds");
        assert_eq!(state.submitted, 2, "the re-armed row and the fresh one");
        assert_eq!(state.rearmed, 1, "the row whose first handover was killed");
        assert_eq!(state.failed, 0);
        assert_eq!(state.dead_environment, 0);
        assert_eq!(state.held_back, 0);
        assert_the_counts_add_up(&state);
        // And the handovers are on the graph: the re-arm goes out under the
        // first generation nothing holds, and the fresh row under generation 0.
        // Each change travels with the anchor of the project it joins, because
        // a change that named no parent would be a root of its own project.
        let mut expected = vec![at(&store.rows[1], 1), at(&store.rows[2], 0)];
        for row in [&store.rows[1], &store.rows[2]] {
            let project = dispatch_one(row, 0)
                .goal_id
                .expect("a dispatched change names its project");
            expected.push(dispatch_project_root_id(&project));
        }
        expected.sort();
        let mut handed_over = graph.submitted();
        handed_over.sort();
        assert_eq!(handed_over, expected);
    }

    /// One pass hands over a bounded slice, and the rows it leaves are counted
    /// where it counts the ones a pause withholds -- so the arithmetic still
    /// closes on the set the pass read, not on the part of it the pass acted on.
    ///
    /// This is the row the bound exists for: without it a tick hands over
    /// whatever the backlog happens to be, and a hundred and thirty-nine rows in
    /// one tick is a burst the pool pays for at once and a reading no one can
    /// compare with the tick before it. What it costs is one cell's worth of
    /// meaning, which is why the rows left behind land in a cell that is already
    /// published: the residual line a reader takes off this row -- owed minus
    /// everything accounted for -- still has to come out at zero.
    #[tokio::test]
    async fn a_pass_hands_over_its_slice_and_the_rest_still_accounts_for_itself() {
        let over = HANDOVERS_PER_PASS + 1;
        let store = FakeLedger {
            rows: (0..over)
                .map(|i| pending_row(&format!("crates/slice{i}")))
                .collect(),
            ..Default::default()
        };
        let graph = Arc::new(FakeGraph::default());
        let control: Arc<dyn OrchestratorControl> = graph.clone();

        dispatch_pass(
            &store,
            &control,
            &HashMap::new(),
            None,
            None,
            None,
            None,
            &[],
            None,
            None,
            None,
            None,
        )
        .await;

        let state = store.written().pop().expect("the pass wrote its row");
        assert_eq!(state.decision, DispatchDecision::Proceed);
        assert_eq!(state.pending, over as u64);
        assert_eq!(
            state.submitted, HANDOVERS_PER_PASS as u64,
            "the pass handed over its slice and no more"
        );
        assert_eq!(state.held_back, 1, "and the row past the slice is counted");
        // Twice the changes, because every handover carries its project's
        // anchor and each row here is a project of its own. `submitted` still
        // counts changes: an anchor is a row this pass wrote, not work it
        // handed over, and counting it would put the arithmetic above off the
        // pending set it closes on.
        assert_eq!(graph.submitted().len(), HANDOVERS_PER_PASS * 2);
        assert_the_counts_add_up(&state);
    }

    /// One hand-over carries every row it was given, and its goal names them
    /// all.
    ///
    /// The two halves fail differently, which is why both are pinned. A payload
    /// that named only the first row leaves the rest looking un-handed-over, and
    /// the next pass files them again -- the batch would cost one task and be
    /// paid for as many. A goal that described only the first row produces a
    /// change that settles only the first: the batch lands one row of five and
    /// the other four come back on the next pass, so every pass pays the whole
    /// batch's price for a fifth of its work.
    #[test]
    fn a_handover_carries_every_row_it_was_given() {
        let named = |literal: &str, title: &str| ChangeLedgerRow {
            identity: ChangeIdentity::new("grep", "crates/x", literal),
            title: Some(title.to_string()),
            ..row(ChangeState::Pending, None)
        };
        let first = named("fn a", "第一项：给 a 配门");
        let second = named("fn b", "第二项：给 b 配门");
        let third = named("fn c", "第三项：给 c 配门");
        let batch = vec![first.clone(), second.clone(), third.clone()];

        let task = dispatch_task(&batch, 0);

        assert_eq!(
            task.id,
            dispatch_task_id(&first.identity, 0),
            "这批的 id 还是按第一行算的：读者要靠它从身份反推任务"
        );
        assert_eq!(
            dispatched_identities(&task),
            vec![
                first.identity.clone(),
                second.identity.clone(),
                third.identity.clone()
            ],
            "承载的那几项一个都不能少，否则下一拍会把它们当成没派过再派一次"
        );
        assert_eq!(
            dispatched_identity(&task),
            Some(first.identity.clone()),
            "单数那个词仍然是第一个身份：阶段归档只读它"
        );
        let goal = task.input["goal"].as_str().unwrap_or_default();
        for title in ["第一项", "第二项", "第三项"] {
            assert!(
                goal.contains(title),
                "目标里没写「{title}」，生成侧就只会做它看见的那一项：{goal}"
            );
        }
        // The acceptance is what a reader takes as "done". A batch that said
        // "this change" would read as done once the first of the three settled,
        // while the sweep it describes closes the task only when all of them
        // have.
        let acceptance = task.how_it_ends().join("\n");
        assert!(
            acceptance.contains("3") && acceptance.contains("每一条"),
            "一批的验收标准没有说清是三条都算：{acceptance}"
        );
    }

    /// A hand-over of one row says exactly what it always said.
    ///
    /// Batching must not change the price of a single row's goal: every reading
    /// of what a goal is worth was taken against that sentence, and a batch of
    /// one that reworded it would move all of them for a reason that has nothing
    /// to do with the goal.
    #[test]
    fn a_batch_of_one_asks_for_what_a_single_handover_always_did() {
        let only = row(ChangeState::Pending, Some(1_760_000_000));
        let batched = dispatch_task(std::slice::from_ref(&only), 0);
        assert_eq!(
            batched.input["goal"],
            serde_json::Value::String(dispatch_goal(&only))
        );
        assert_eq!(dispatched_identities(&batched), vec![only.identity.clone()]);
    }

    /// A batch takes rows of one project up to the cap the deployment states,
    /// and refuses a row of another project whatever room is left.
    ///
    /// Both refusals are the difference between one task and two wrong ones: a
    /// batch past the cap comes back truncated and loses everything in it, and a
    /// batch holding two projects files one project's work under another's
    /// anchor. The cap is a parameter here rather than the constant, because
    /// what a deployment states is exactly what has to be honoured.
    #[test]
    fn a_batch_takes_rows_of_one_project_up_to_the_cap_the_deployment_states() {
        let in_scope = |literal: &str| ChangeLedgerRow {
            identity: ChangeIdentity::new("grep", "crates/x", literal),
            ..row(ChangeState::Pending, None)
        };
        let a = in_scope("fn a");
        let b = in_scope("fn b");
        let c = in_scope("fn c");
        let other = ChangeLedgerRow {
            identity: ChangeIdentity::new("grep", "crates/y", "fn d"),
            ..row(ChangeState::Pending, None)
        };

        let mut batch = HandoverBatch::new(&a, 0);
        assert!(batch.offer(&b, 0, 2), "同项目、还在上限内，就该进这一批");
        assert!(
            !batch.offer(&c, 0, 2),
            "上限是部署说的那个数，不是「差不多就行」"
        );
        assert_eq!(batch.rows.len(), 2);

        let mut wide = HandoverBatch::new(&a, 0);
        assert!(
            !wide.offer(&other, 0, 10),
            "另一个项目的行是另一个任务：混在一起会把一个项目的工作挂到另一个项目的锚点下"
        );
        assert_eq!(wide.rows.len(), 1);
    }

    /// The batch size a deployment states is read, and a value that cannot mean
    /// a batch is refused with a reason rather than quietly replaced.
    #[test]
    fn a_batch_size_the_deployment_states_is_read_and_zero_means_derive_it() {
        assert_eq!(parse_rows_per_handover("12"), Ok(Some(12)));
        assert_eq!(parse_rows_per_handover(" 12 "), Ok(Some(12)));
        assert_eq!(
            parse_rows_per_handover("0"),
            Ok(None),
            "0 现在说的是「让图里的批次定」，不是「不限」：不限只由测量说出来，不由一个空串说出来"
        );
        assert_eq!(parse_rows_per_handover(""), Ok(None));
        assert!(parse_rows_per_handover("five").is_err());
    }

    // proves: changeLedger.rowsPerHandover
    /// The bound follows the graph's own batches: one above the largest that
    /// landed whole, and never a size a generation refused.
    ///
    /// One law, and nothing in it that a person picked. With nothing measured it
    /// stands at the smallest batch the reading can see. A batch of five landing
    /// argues for six. A six that comes back refused puts the bound back to five
    /// -- the largest proven size -- and a refusal of four, below what has
    /// already landed, does not shrink the proof, because five has been observed
    /// to work and four failing says something else was wrong. With no landing
    /// at all a refusal can only cap down to the floor: the bound never leaves
    /// the sizes the measurement can read.
    #[test]
    fn the_batch_bound_follows_the_graphs_batch_outcomes() {
        assert_eq!(rows_per_handover_bound(None, None), MIN_ROWS_PER_BATCH);
        assert_eq!(rows_per_handover_bound(Some(2), None), 3);
        assert_eq!(rows_per_handover_bound(Some(3), None), 4);
        assert_eq!(rows_per_handover_bound(Some(5), None), 6);
        assert_eq!(rows_per_handover_bound(Some(5), Some(6)), 5);
        assert_eq!(rows_per_handover_bound(Some(5), Some(4)), 6);
        assert_eq!(rows_per_handover_bound(Some(9), Some(7)), 10);
        assert_eq!(rows_per_handover_bound(None, Some(5)), MIN_ROWS_PER_BATCH);
        assert_eq!(
            rows_per_handover_bound(None, Some(1)),
            MIN_ROWS_PER_BATCH,
            "一条都被算作「批次」的拒绝不是关于批大小的证据，界不许掉到读不到的行数上"
        );
    }

    /// Every pass asks for the bound, whether or not the graph moved, and the
    /// observable's evaluation count is the evidence of it.
    ///
    /// Two passes over a graph with nothing measured keep the floor both times.
    /// Without the count, that steady bound and a loop that stopped after the
    /// first pass publish the same number.
    #[test]
    fn the_batch_bound_beat_counts_even_when_the_graph_does_not_move() {
        let now = Utc
            .with_ymd_and_hms(2026, 11, 13, 12, 0, 0)
            .unwrap()
            .timestamp();
        let observable = crate::observable::rows_per_handover_observable();
        let before = observable.evaluations();
        let (first, first_source) = batch_size_for_this_pass(&[], now);
        let (second, second_source) = batch_size_for_this_pass(&[], now);
        assert_eq!(first, MIN_ROWS_PER_BATCH);
        assert_eq!(second, first, "nothing measured is the same answer");
        assert_eq!(first_source, crate::observable::SOURCE_DERIVED);
        assert_eq!(second_source, first_source);
        assert!(
            observable.evaluations() >= before + 2,
            "two passes, two evaluations: {} -> {}",
            before,
            observable.evaluations()
        );
    }

    /// The measurement reads completed batches and refused ones, and nothing
    /// else off the task table.
    ///
    /// The environment refusal is the pool's answer and must not shrink the
    /// boundary; the cancelled task is a fold or a shutdown; the one-row
    /// hand-over is not a batch and says nothing about how many rows fit. The
    /// old refusal is outside the window: a generator replaced since then is not
    /// the one that failed.
    #[test]
    fn the_outcome_reading_counts_batches_and_ignores_everything_else() {
        let now = Utc.with_ymd_and_hms(2026, 11, 13, 12, 0, 0).unwrap();
        let at = now.timestamp();
        let rows = |n: usize| -> Vec<ChangeLedgerRow> {
            (0..n)
                .map(|i| ChangeLedgerRow {
                    identity: ChangeIdentity::new("grep", "crates/x", format!("fn row_{i}")),
                    ..row(ChangeState::Pending, None)
                })
                .collect()
        };
        let mut tasks: Vec<Task> = Vec::new();
        for (n, status, age_days) in [
            (3usize, TaskStatus::Completed, 2i64),
            (6, TaskStatus::Completed, 1),
            (7, TaskStatus::Failed, 1),
            (1, TaskStatus::Completed, 1),
            (9, TaskStatus::Failed, 0),
            (8, TaskStatus::Failed, 45),
        ] {
            let mut task = dispatch_task(&rows(n), 0);
            task.status = status;
            task.updated_at = now - chrono::Duration::days(age_days);
            // The 7-row failure is the work's own -- a size refusal. The 9-row
            // one is the pool's answer, which says nothing about rows per
            // batch, so it is marked as the environment's.
            if n == 9 {
                task.error_cause = Some(UpstreamFailure::Auth);
            }
            tasks.push(task);
        }
        let mut cancelled = dispatch_task(&rows(4), 0);
        cancelled.status = TaskStatus::Cancelled;
        tasks.push(cancelled);

        assert_eq!(
            measured_batch_sizes(&tasks, at),
            (Some(6), Some(7)),
            "落地最大的是 6 条那批；被退回的 7 条那批记下界，9 条那批是环境拒绝、8 条那批在窗口外、4 条那批被取消、1 条那批不是批次"
        );
    }

    /// A batch the account has not fully settled stays open.
    ///
    /// This is the whole of the batching contract: what closes a hand-over is
    /// every change it carried. A sweep that closed the task on its first row
    /// would retire the queue's record of four changes that nobody settled --
    /// exactly the state the sweep exists to prevent, arrived at from the other
    /// side.
    #[tokio::test]
    async fn a_batch_stays_open_while_any_change_it_carried_is_still_owed() {
        let settled = ChangeLedgerRow {
            identity: ChangeIdentity::new("grep", "crates/x", "fn settled"),
            ..row(ChangeState::Landed, Some(1_760_000_100))
        };
        let owed_row = ChangeLedgerRow {
            identity: ChangeIdentity::new("grep", "crates/x", "fn owed"),
            ..row(ChangeState::Pending, None)
        };
        let store = FakeLedger {
            rows: vec![settled.clone(), owed_row.clone()],
            ..Default::default()
        };
        let batch = vec![settled.clone(), owed_row.clone()];
        let graph = Arc::new(FakeGraph::default().holding_batch(&batch, TaskStatus::Pending));
        let control: Arc<dyn OrchestratorControl> = graph.clone();
        let id = dispatch_task_id(&settled.identity, 0);

        let still_owed: HashSet<ChangeIdentity> = [owed_row.identity.clone()].into_iter().collect();
        let tasks = control.get_all_tasks().await;
        let closed = close_settled_dispatch_rows(&control, &tasks, &store, &still_owed).await;
        assert_eq!(
            closed.landed,
            0,
            "其中一项还欠着，这一笔就不能算结清：{}",
            closed.line()
        );
        assert_eq!(
            graph.held(&id).map(|task| task.status),
            Some(TaskStatus::Pending),
            "半个批次结清不等于这一笔结清"
        );

        let tasks = control.get_all_tasks().await;
        let closed = close_settled_dispatch_rows(&control, &tasks, &store, &HashSet::new()).await;
        assert_eq!(closed.landed, 1, "{}", closed.line());
        assert_eq!(
            graph.held(&id).map(|task| task.status),
            Some(TaskStatus::Cancelled),
            "整批都结清了，这一笔才是关掉的"
        );
    }

    /// One pass files one task for a project, however many rows it owes there.
    ///
    /// The price of a hand-over is its fixed part -- a plan, a run's context, a
    /// sandbox round -- and that part does not grow with the rows the change
    /// carries. Measured on 2026-11-06: 87 hand-overs in a day carried one row
    /// each, and the queue held 1,957 rows, so the same work was priced 1,957
    /// times. What the counts keep saying is the row: `submitted` is still rows
    /// handed over, so the pass's arithmetic closes on the set it read.
    ///
    /// This graph has landed nothing, so the bound is the smallest batch the
    /// measurement can read; the claim is that the project's owed rows share a
    /// hand-over instead of each getting one.
    #[tokio::test]
    async fn a_pass_files_one_task_for_a_project_however_many_rows_it_owes() {
        let rows: Vec<ChangeLedgerRow> = ["fn a", "fn b"]
            .iter()
            .map(|literal| ChangeLedgerRow {
                identity: ChangeIdentity::new("grep", "crates/x", *literal),
                ..row(ChangeState::Pending, None)
            })
            .collect();
        let store = FakeLedger {
            rows: rows.clone(),
            ..Default::default()
        };
        let graph = Arc::new(FakeGraph::default());
        let control: Arc<dyn OrchestratorControl> = graph.clone();

        dispatch_pass(
            &store,
            &control,
            &HashMap::new(),
            None,
            None,
            None,
            None,
            &[],
            None,
            None,
            None,
            None,
        )
        .await;

        let state = store.written().pop().expect("the pass wrote its row");
        assert_eq!(
            state.submitted, 2,
            "读数按行算：派出去的是两条账，不是一个任务"
        );
        assert_the_counts_add_up(&state);
        assert_eq!(
            graph.submitted().len(),
            2,
            "一个批次只写锚点和它自己这两行：{}",
            graph.submitted().join(", ")
        );
        let task = graph
            .handed()
            .into_iter()
            .find(|task| task.input.get(cog_core::INPUT_CHANGE_IDENTITIES).is_some())
            .expect("承载变更的那一笔必须在派出去的两行里");
        let carried = dispatched_identities(&task);
        assert_eq!(
            carried.len(),
            2,
            "一个项目这一拍欠的两条都挂在同一个任务上：{carried:?}"
        );
        assert_eq!(
            task.id,
            dispatch_task_id(&carried[0], 0),
            "任务的 id 按它承载的第一行算：读者要靠它从身份反推任务"
        );
    }

    /// A change a commit names is recorded against its row, and stays owed.
    ///
    /// Delivery is not the account's `landed`: the diff reached the line, and
    /// whether the claim the row makes is true of the tree is still the
    /// measurement's to say. The pass therefore records the revision and hands
    /// the change over like any other owed row -- what changes is that the row
    /// now carries the one fact that tells "nobody finished this" apart from
    /// "it went in and did not do what it said".
    #[tokio::test]
    async fn a_change_a_commit_names_is_recorded_as_delivered_and_still_owed() {
        let store = FakeLedger {
            rows: vec![pending_row("crates/delivered")],
            ..Default::default()
        };
        let graph = Arc::new(FakeGraph::default());
        let control: Arc<dyn OrchestratorControl> = graph.clone();
        let mut deliveries = HashMap::new();
        deliveries.insert(
            dispatch_task_id(&store.rows[0].identity, 0),
            "abcdef123456".to_string(),
        );

        dispatch_pass(
            &store,
            &control,
            &HashMap::new(),
            None,
            None,
            None,
            None,
            &[],
            Some(&deliveries),
            None,
            None,
            None,
        )
        .await;

        let state = store.written().pop().expect("the pass wrote its row");
        assert_eq!(
            state.delivered,
            Some(1),
            "a change the line names is delivered"
        );
        assert_eq!(
            state.submitted, 1,
            "delivery does not take the change out of the owed set"
        );
        assert_eq!(
            store.deliveries(),
            vec![(store.rows[0].identity.clone(), "abcdef123456".to_string())],
            "the revision is written against the row, not only counted"
        );
        assert_the_counts_add_up(&state);
    }

    /// A settled row is not one the delivery pass walks, so a commit naming it
    /// records nothing against it.
    ///
    /// The pass reads the outstanding set, and `landed` / `retired` are not in
    /// it -- so "which commit carried this change" is answered only for rows
    /// that were still owed when the line carried them. A change that landed
    /// and settled before this column existed never gets the annotation, which
    /// is why the first reading of the count is the number of owed rows with a
    /// landing commit, not the number of landing commits on the line: the two
    /// counts are of different sets, and reading the larger one as the expected
    /// value would call a healthy zero a broken reader.
    #[tokio::test]
    async fn a_settled_row_is_never_walked_so_its_landing_commit_records_nothing() {
        let store = FakeLedger {
            rows: vec![landed_row("crates/settled", Some("111111111111"))],
            ..Default::default()
        };
        let graph = Arc::new(FakeGraph::default());
        let control: Arc<dyn OrchestratorControl> = graph.clone();
        let mut deliveries = HashMap::new();
        deliveries.insert(
            dispatch_task_id(&store.rows[0].identity, 0),
            "abcdef123456".to_string(),
        );

        dispatch_pass(
            &store,
            &control,
            &HashMap::new(),
            None,
            None,
            None,
            None,
            &[],
            Some(&deliveries),
            None,
            None,
            None,
        )
        .await;

        assert!(
            store.deliveries().is_empty(),
            "a settled row is not walked, so its landing commit is written nowhere"
        );
        let state = store.written().pop().expect("the pass wrote its row");
        assert_eq!(
            state.delivered,
            Some(0),
            "the pass measured: zero of the owed rows carries a landing commit"
        );
        assert_the_counts_add_up(&state);
    }

    /// A commit log that could not be read writes no delivery count at all.
    ///
    /// The unreadable branch is the whole reason the column is nullable: a pass
    /// that wrote zero would report "nothing was delivered" on exactly the pass
    /// that knew nothing, and the next reader would compare it with a pass that
    /// read the log and found the same number.
    #[tokio::test]
    async fn a_commit_log_that_could_not_be_read_writes_no_delivery_count() {
        let store = FakeLedger {
            rows: vec![pending_row("crates/unread")],
            ..Default::default()
        };
        let graph = Arc::new(FakeGraph::default());
        let control: Arc<dyn OrchestratorControl> = graph.clone();

        dispatch_pass(
            &store,
            &control,
            &HashMap::new(),
            None,
            None,
            None,
            None,
            &[],
            None,
            None,
            None,
            None,
        )
        .await;

        let state = store.written().pop().expect("the pass wrote its row");
        assert_eq!(
            state.delivered, None,
            "unread is not zero: zero is a measurement this pass did not take"
        );
    }

    /// A source that answers nothing does not become permission to hand work
    /// over: the posture the last real reading put dispatch in is what a silent
    /// pass does, and the reading says the pass read nothing so a reader can tell
    /// it from one that read a healthy pool.
    ///
    /// This is the shape that cost a batch: one tick during a rollout read
    /// nothing, took it for a healthy pool, and handed 133 rows to a pool whose
    /// every request came back refused.
    #[tokio::test]
    async fn a_silent_source_keeps_the_posture_the_last_reading_put_dispatch_in() {
        let store = FakeLedger {
            rows: vec![pending_row("crates/a"), pending_row("crates/b")],
            ..Default::default()
        };
        let graph = Arc::new(FakeGraph::default());
        let control: Arc<dyn OrchestratorControl> = graph.clone();
        let paused = PoolVerdict {
            decision: DispatchDecision::PausedLlmPoolUnavailable,
            reading: PoolReading::Unavailable,
            resume_at_unix: 1_760_000_000,
            evidenced_recovery_unix: 1_759_999_000,
            quota_window_secs: 2_592_000,
            pool_size: 0,
            window_pace: None,
            measurable_pool_size: 0,
        };

        let read_back = dispatch_pass(
            &store,
            &control,
            &HashMap::new(),
            Some(&SilentPool),
            Some(paused),
            None,
            None,
            &[],
            None,
            None,
            None,
            None,
        )
        .await;

        let state = store.written().pop().expect("the pass wrote its row");
        assert_eq!(state.decision, DispatchDecision::PausedLlmPoolUnavailable);
        assert_eq!(
            state.pool,
            PoolReading::Absent,
            "the reading is this pass's own: it read nothing"
        );
        assert_eq!(state.pending, 2);
        assert_eq!(state.held_back, 2, "owed, and not handed anywhere");
        assert_eq!(state.submitted, 0);
        assert!(
            graph.submitted().is_empty(),
            "an unanswered read must not hand work over"
        );
        // The bounds travel with the posture: a pause carried over without them
        // would read as a pause with no known end, which is a different fact.
        assert_eq!(state.resume_at_unix, 1_760_000_000);
        assert_eq!(state.evidenced_recovery_unix, 1_759_999_000);
        assert_eq!(state.quota_window_secs, 2_592_000);
        assert!(
            read_back.is_none(),
            "an absent reading is not the posture to carry into the next pass"
        );
    }

    /// A paused pass says on the rows themselves why they are not moving, and
    /// the pass that can hand over again takes that wait back off -- while a
    /// block somebody else declared survives both.
    ///
    /// The account could not answer "why is this row not being worked on" before:
    /// two thousand rows nobody had reached and two thousand rows waiting on a
    /// pool with no reachable upstream read exactly alike off the state columns,
    /// and the two want different actions. The pass table held the pause, but
    /// nobody reads a pass table to decide whether one change should be chased,
    /// and a pending set that nothing is acting on reads the same as one nobody
    /// has reached. The reason lives on the row for that: a reader asking which
    /// work to send someone after can tell the two apart without correlating two
    /// tables, and the condition column says when the wait ends by itself.
    ///
    /// Both directions are here because each is a way to get this wrong: a clear
    /// written over every blocked row reports the person-blocked row as free the
    /// moment the pool comes back, and a stamp that overwrote whatever reason it
    /// found erases that same row on the way in.
    #[tokio::test]
    async fn a_paused_pass_marks_the_queue_as_waiting_on_the_pool_and_a_serving_pass_takes_it_back()
    {
        let waiting_on_a_person = pending_row("crates/b");
        let store = FakeLedger {
            rows: vec![pending_row("crates/a"), waiting_on_a_person.clone()],
            ..Default::default()
        };
        store.blocked.lock().unwrap().insert(
            waiting_on_a_person.identity.clone(),
            "owner_decision".to_string(),
        );

        let graph = Arc::new(FakeGraph::default());
        let control: Arc<dyn OrchestratorControl> = graph.clone();
        dispatch_pass(
            &store,
            &control,
            &HashMap::new(),
            Some(&DeadPool),
            None,
            None,
            None,
            &[],
            None,
            None,
            None,
            None,
        )
        .await;
        assert_eq!(
            store.blocks(),
            vec![
                ("crates/a".to_string(), "pool_unavailable".to_string()),
                ("crates/b".to_string(), "owner_decision".to_string()),
            ],
            "a pass that withheld the queue on the pool's account has to say so on the rows, \
             and a block somebody else declared is not its to relabel"
        );

        // The pool serves again. The wait this pass declared ends; the wait a
        // person owns does not, and nothing about a serving pool says it does.
        let graph = Arc::new(FakeGraph::default());
        let control: Arc<dyn OrchestratorControl> = graph.clone();
        dispatch_pass(
            &store,
            &control,
            &HashMap::new(),
            Some(&ServingPool),
            None,
            None,
            None,
            &[],
            None,
            None,
            None,
            None,
        )
        .await;
        assert_eq!(
            store.blocks(),
            vec![("crates/b".to_string(), "owner_decision".to_string())],
            "a clear keyed on 'blocked at all' would report the person-blocked row as free"
        );
    }

    /// What the queue is still stamped with is published on every pass, and the
    /// numbers come off the rows rather than off the pass's own verdict.
    ///
    /// The stamp outlives the pass that wrote it -- it is taken off by the next
    /// pass that can hand work over -- so a queue that keeps its rows stamped
    /// after the pool comes back is invisible everywhere else: every other
    /// reading about the pool is the pool's, and it goes green the moment the
    /// pool does. The row is the only witness, and this pass is the only place
    /// that asks it.
    #[tokio::test]
    async fn a_pass_publishes_what_the_queue_is_still_stamped_with() {
        fn published(gauges: &RecordingGauges, name: &str) -> Vec<f64> {
            gauges
                .gauges()
                .into_iter()
                .filter(|(n, _)| n == name)
                .map(|(_, value)| value)
                .collect()
        }
        const ROWS: &str = "cogneva_change_dispatch_pool_blocked_rows";
        const OLDEST: &str = "cogneva_change_dispatch_pool_blocked_oldest_seconds";

        let store = FakeLedger {
            rows: vec![pending_row("crates/a"), pending_row("crates/b")],
            ..Default::default()
        };

        // The pass that writes the stamps publishes the wait it just made: two
        // rows, and an age of zero because both started in this pass. A publish
        // that only happened once a wait had aged would be absent exactly when
        // the queue first went quiet, which is the state this reading exists to
        // make legible.
        let gauges = std::sync::Arc::new(RecordingGauges::default());
        let metrics: std::sync::Arc<dyn MetricsBackend> = gauges.clone();
        let graph = Arc::new(FakeGraph::default());
        let control: Arc<dyn OrchestratorControl> = graph.clone();
        dispatch_pass(
            &store,
            &control,
            &HashMap::new(),
            Some(&DeadPool),
            None,
            Some(&metrics),
            None,
            &[],
            None,
            None,
            None,
            None,
        )
        .await;
        assert_eq!(
            published(&gauges, ROWS),
            vec![2.0],
            "the pass has to publish how many rows it left stamped"
        );
        assert_eq!(
            published(&gauges, OLDEST),
            vec![0.0],
            "and how long the oldest of them has been waiting"
        );

        // A serving pass clears them and writes the zero back. A gauge written
        // only while something was stamped would leave the last depth standing
        // after the clear that emptied it.
        let gauges = std::sync::Arc::new(RecordingGauges::default());
        let metrics: std::sync::Arc<dyn MetricsBackend> = gauges.clone();
        let graph = Arc::new(FakeGraph::default());
        let control: Arc<dyn OrchestratorControl> = graph.clone();
        dispatch_pass(
            &store,
            &control,
            &HashMap::new(),
            Some(&ServingPool),
            None,
            Some(&metrics),
            None,
            &[],
            None,
            None,
            None,
            None,
        )
        .await;
        assert_eq!(
            published(&gauges, ROWS),
            vec![0.0],
            "a queue that drains cannot go on standing at its last depth"
        );
        assert_eq!(published(&gauges, OLDEST), vec![0.0]);

        // A store that cannot answer publishes nothing. Zero here would read as
        // "the queue is free", which is the one wrong answer that looks like the
        // best one -- and it would overwrite a real wait with it.
        let unreadable = FakeLedger {
            rows: vec![pending_row("crates/a")],
            pool_wait_unreadable: true,
            ..Default::default()
        };
        let gauges = std::sync::Arc::new(RecordingGauges::default());
        let metrics: std::sync::Arc<dyn MetricsBackend> = gauges.clone();
        let graph = Arc::new(FakeGraph::default());
        let control: Arc<dyn OrchestratorControl> = graph.clone();
        dispatch_pass(
            &unreadable,
            &control,
            &HashMap::new(),
            Some(&DeadPool),
            None,
            Some(&metrics),
            None,
            &[],
            None,
            None,
            None,
            None,
        )
        .await;
        assert!(
            published(&gauges, ROWS).is_empty(),
            "a reading that was not taken must not overwrite the last one taken: {:?}",
            published(&gauges, ROWS)
        );
        assert!(published(&gauges, OLDEST).is_empty());
    }

    /// The first pass after a start has nothing to carry over, and it behaves as
    /// it always did: it proceeds. A source that has never answered is the one
    /// case where a silent read is not evidence about the pool at all.
    #[tokio::test]
    async fn a_silent_source_with_nothing_to_carry_over_proceeds() {
        let store = FakeLedger {
            rows: vec![pending_row("crates/a")],
            ..Default::default()
        };
        let graph = Arc::new(FakeGraph::default());
        let control: Arc<dyn OrchestratorControl> = graph.clone();

        dispatch_pass(
            &store,
            &control,
            &HashMap::new(),
            Some(&SilentPool),
            None,
            None,
            None,
            &[],
            None,
            None,
            None,
            None,
        )
        .await;

        let state = store.written().pop().expect("the pass wrote its row");
        assert_eq!(state.decision, DispatchDecision::Proceed);
        assert_eq!(state.pool, PoolReading::Absent);
        assert_eq!(state.submitted, 1, "the cold start still hands over");
        assert!(
            !graph.submitted().is_empty(),
            "nothing to carry over is not a reason to stop"
        );
    }

    /// A pass names the intakes it could not read on its own row.
    ///
    /// A failed intake contributes no readings and the account keeps what it
    /// holds, which leaves exactly the rows of a pass that found nothing. The
    /// name is the only thing that separates them, and it has to outlive the
    /// process that wrote the warning.
    #[tokio::test]
    async fn a_pass_records_the_intakes_it_could_not_read() {
        let store = FakeLedger::default();
        let graph = Arc::new(FakeGraph::default());
        let control: Arc<dyn OrchestratorControl> = graph.clone();

        dispatch_pass(
            &store,
            &control,
            &HashMap::new(),
            None,
            None,
            None,
            None,
            &[INTAKE_PRINCIPLES],
            None,
            None,
            None,
            None,
        )
        .await;
        let state = store.written().pop().expect("the pass wrote its row");
        assert_eq!(
            state.sources_unread.as_deref(),
            Some("principles"),
            "a pass that lost its intake says so by name"
        );

        // Every source read is an empty string and not `None`: `None` is what a
        // row written before the column existed carries, and a reader that
        // conflated the two would report a read nothing performed.
        dispatch_pass(
            &store,
            &control,
            &HashMap::new(),
            None,
            None,
            None,
            None,
            &[],
            None,
            None,
            None,
            None,
        )
        .await;
        let state = store.written().pop().expect("the pass wrote its row");
        assert_eq!(state.sources_unread.as_deref(), Some(""));
    }

    /// A reading that was taken is what the loop carries forward. Read off the
    /// return value rather than the row, because that is the channel the loop
    /// uses and an absent reading must not travel through it.
    #[tokio::test]
    async fn only_a_reading_that_was_taken_travels_to_the_next_pass() {
        let store = FakeLedger::default();
        let control: Arc<dyn OrchestratorControl> = Arc::new(FakeGraph::default());

        let read = dispatch_pass(
            &store,
            &control,
            &HashMap::new(),
            Some(&DeadPool),
            None,
            None,
            None,
            &[],
            None,
            None,
            None,
            None,
        )
        .await
        .expect("a snapshot that said the pool is sick is a reading");

        assert_eq!(read.decision, DispatchDecision::PausedLlmPoolUnavailable);
        assert_eq!(read.reading, PoolReading::Unavailable);
    }

    /// The pass that hands nothing over still places every owed row. This is the
    /// one that used to fail: the pause returned before the classification ran,
    /// so the row said four zeroes beside a `pending` that was not zero, and the
    /// reading face was blind on exactly the passes it exists to describe.
    #[tokio::test]
    async fn a_pass_that_hands_nothing_over_still_accounts_for_every_owed_row() {
        let store = FakeLedger {
            rows: vec![
                pending_row("crates/a"),
                pending_row("crates/b"),
                pending_row("crates/c"),
            ],
            ..Default::default()
        };
        let held = dispatch_task_id(&store.rows[0].identity, 0);
        let graph = Arc::new(FakeGraph::default().holding(&held, TaskStatus::Running));
        let control: Arc<dyn OrchestratorControl> = graph.clone();

        dispatch_pass(
            &store,
            &control,
            &HashMap::new(),
            Some(&DeadPool),
            None,
            None,
            None,
            &[],
            None,
            None,
            None,
            None,
        )
        .await;

        let state = store.written().pop().expect("the pass wrote its row");
        assert_eq!(state.decision, DispatchDecision::PausedLlmPoolUnavailable);
        assert_eq!(state.pending, 3);
        // Whether a task holds a row, and what became of it, are answers the
        // graph gives and the pool's state does not change.
        assert_eq!(state.already, 1);
        assert_eq!(state.held_back, 2, "owed, held by nothing, handed nowhere");
        assert_eq!(state.submitted, 0);
        assert_eq!(state.failed, 0, "nothing was attempted, so nothing failed");
        assert_the_counts_add_up(&state);
        assert!(
            graph.submitted().is_empty(),
            "a paused pass hands nothing over"
        );
    }

    /// A row whose handovers the environment refused, at every generation the
    /// budget allows, is placed in the column that names it -- and it is not the
    /// same column as `already`, which is what the rows the graph holds read as.
    #[tokio::test]
    async fn the_environment_killed_rows_are_counted_apart_from_the_ones_in_flight() {
        let limit = dispatch_rearm_limit();
        let store = FakeLedger {
            rows: vec![pending_row("crates/a")],
            ..Default::default()
        };
        let mut graph = FakeGraph::default();
        for generation in 0..=limit {
            let id = dispatch_task_id(&store.rows[0].identity, generation);
            graph = graph.holding(&id, TaskStatus::Failed);
        }
        let graph: Arc<dyn OrchestratorControl> = Arc::new(graph);

        dispatch_pass(
            &store,
            &graph,
            &HashMap::new(),
            None,
            None,
            None,
            None,
            &[],
            None,
            None,
            None,
            None,
        )
        .await;

        let state = store.written().pop().expect("the pass wrote its row");
        assert_eq!(state.pending, 1);
        assert_eq!(state.dead_environment, 1);
        assert_eq!(state.already, 0);
        assert_eq!(state.submitted, 0);
        assert_eq!(state.rearmed, 0, "the budget is spent, so nothing re-armed");
        assert_the_counts_add_up(&state);
    }

    /// A handover the goal path would not take is a row placed, not a row
    /// dropped: the pass failed to file it, and the change is exactly as owed as
    /// it was.
    #[tokio::test]
    async fn a_handover_the_goal_path_would_not_take_is_counted_as_failed() {
        let store = FakeLedger {
            rows: vec![pending_row("crates/a"), pending_row("crates/b")],
            ..Default::default()
        };
        let graph: Arc<dyn OrchestratorControl> = Arc::new(FakeGraph::default().refusing());

        dispatch_pass(
            &store,
            &graph,
            &HashMap::new(),
            None,
            None,
            None,
            None,
            &[],
            None,
            None,
            None,
            None,
        )
        .await;

        let state = store.written().pop().expect("the pass wrote its row");
        assert_eq!(state.pending, 2);
        assert_eq!(state.failed, 2);
        assert_eq!(state.submitted, 0);
        assert_eq!(state.held_back, 0);
        assert_the_counts_add_up(&state);
    }

    /// The generation a row's handover goes out under, read off the graph
    /// without submitting anything: nothing held is generation zero, an
    /// environment refusal moves it on, a hand-over this loop closed because the
    /// account had settled the change moves it on as well (it never ran, so it is
    /// not the change's answer), and anything else the graph holds is the row's
    /// answer rather than a reason to file it again.
    #[tokio::test]
    async fn the_generation_walk_stops_at_the_first_slot_nothing_holds() {
        let limit = dispatch_rearm_limit();
        let row = pending_row("crates/a");
        let id = |generation: u32| dispatch_task_id(&row.identity, generation);
        let empty: Arc<dyn OrchestratorControl> = Arc::new(FakeGraph::default());
        assert!(matches!(
            owed_row(&empty, &row, limit).await,
            Ok(Owed::NoTask { generation: 0 })
        ));

        let killed_once = FakeGraph::default().holding(&id(0), TaskStatus::Failed);
        let killed_once: Arc<dyn OrchestratorControl> = Arc::new(killed_once);
        assert!(matches!(
            owed_row(&killed_once, &row, limit).await,
            Ok(Owed::NoTask { generation: 1 })
        ));

        // The re-armed handover is in flight: the row is placed, and no third
        // generation is filed behind it.
        let in_flight = FakeGraph::default()
            .holding(&id(0), TaskStatus::Failed)
            .holding(&id(1), TaskStatus::Running);
        let in_flight: Arc<dyn OrchestratorControl> = Arc::new(in_flight);
        assert!(matches!(
            owed_row(&in_flight, &row, limit).await,
            Ok(Owed::Held(Handover::InFlight))
        ));

        // The work's own failure is the change's answer, and it is not re-armed:
        // filing it again would hand over a change the graph has already judged.
        let dead_work: Arc<dyn OrchestratorControl> =
            Arc::new(FakeGraph::default().holding_dead_work(&id(0)));
        assert!(matches!(
            owed_row(&dead_work, &row, limit).await,
            Ok(Owed::Held(Handover::DeadWork))
        ));

        // A row this loop itself closed because the account had already settled
        // the change never ran, so it says nothing about the work. The account
        // coming back to the row -- a landed change that stopped being true, a
        // retirement a later decision took back -- makes it owed again, and
        // holding the closure as the change's fate would keep it from ever being
        // handed over a second time.
        let reopened = pending_row("crates/a/src/reopened.rs");
        let settled_version = ChangeLedgerRow {
            state: ChangeState::Landed,
            landed_at: Some(Utc.timestamp_opt(1_760_000_100, 0).unwrap()),
            ..reopened.clone()
        };
        let settled: Arc<dyn OrchestratorControl> =
            Arc::new(FakeGraph::default().holding_closed_as_settled(&settled_version));
        assert!(matches!(
            owed_row(&settled, &reopened, limit).await,
            Ok(Owed::NoTask { generation: 1 })
        ));

        // The same closure in the form the sweep used before it declared itself.
        // Those rows are on the line too, and a spelling change must not strand
        // them where a fresh reopening would have been handed over again.
        let unnamed: Arc<dyn OrchestratorControl> =
            Arc::new(FakeGraph::default().holding_cancelled_with(
                &dispatch_task_id(&reopened.identity, 0),
                "变更账上 grep:crates/a::fn thing 已经是 landed，这条执行行不会再被做：\
                 判据取账上那一行的状态，而那一条已经结了",
            ));
        assert!(matches!(
            owed_row(&unnamed, &reopened, limit).await,
            Ok(Owed::NoTask { generation: 1 })
        ));

        // A cancellation for any other reason is still the row's answer.
        let cancelled_by_hand: Arc<dyn OrchestratorControl> =
            Arc::new(FakeGraph::default().holding_cancelled_with(
                &dispatch_task_id(&reopened.identity, 0),
                "superseded by a different plan for this crate",
            ));
        assert!(matches!(
            owed_row(&cancelled_by_hand, &reopened, limit).await,
            Ok(Owed::Held(Handover::DeadWork))
        ));

        // Every generation the budget allows was refused by the environment, so
        // there is no next slot to file under: the row is left owed and named.
        let mut spent = FakeGraph::default();
        for generation in 0..=limit {
            spent = spent.holding(&id(generation), TaskStatus::Failed);
        }
        let spent: Arc<dyn OrchestratorControl> = Arc::new(spent);
        assert!(matches!(
            owed_row(&spent, &row, limit).await,
            Ok(Owed::Held(Handover::DeadEnvironment))
        ));
    }

    /// One cell of the reading face, selected the way a reader selects it.
    async fn published_cell(metrics: &Arc<dyn MetricsBackend>, readout: &str) -> f64 {
        let end = Utc::now() + chrono::Duration::seconds(1);
        let start = end - chrono::Duration::seconds(600);
        let samples = metrics
            .query_gauge_range(metric_names::CHANGE_DISPATCH_READOUTS.as_str(), start, end)
            .await
            .expect("the reading face is readable");
        samples
            .iter()
            .find(|sample| {
                sample.labels.get(crate::LABEL_READOUT).map(String::as_str) == Some(readout)
            })
            .unwrap_or_else(|| panic!("this pass published no cell for {readout}"))
            .value
    }

    /// One cell of the reading face, or `None` while no pass has published.
    ///
    /// [`published_cell`] insists on a cell, which is right for a pass the test
    /// drove itself; a test that starts the loop has to look before there is
    /// anything to look at.
    async fn readout_cell(metrics: &Arc<dyn MetricsBackend>, readout: &str) -> Option<f64> {
        let end = Utc::now() + chrono::Duration::seconds(1);
        let start = end - chrono::Duration::seconds(600);
        let samples = metrics
            .query_gauge_range(metric_names::CHANGE_DISPATCH_READOUTS.as_str(), start, end)
            .await
            .expect("the reading face is readable");
        samples
            .iter()
            .find(|sample| {
                sample.labels.get(crate::LABEL_READOUT).map(String::as_str) == Some(readout)
            })
            .map(|sample| sample.value)
    }

    /// The event store reaches the pass from the loop's own argument list.
    ///
    /// The test below starts at `dispatch_pass`, so it sees the store after the
    /// loop has already handed it over: turning that hand-off into `None` leaves
    /// it green while every deployment stops reading its handovers back, and the
    /// cells it publishes are zeros -- the same number a pass that read nothing
    /// writes. This one starts the loop and waits for the tick, so the value
    /// that arrives at the pass is the thing under test.
    #[tokio::test(start_paused = true)]
    async fn the_loop_hands_the_event_store_to_the_pass_that_reads_handovers_back() {
        let (dir, _first, _second) = two_revision_repo();
        let rows = vec![pending_row("crates/a"), pending_row("crates/b")];
        let ids: Vec<String> = rows
            .iter()
            .map(|row| dispatch_task_id(&row.identity, 0))
            .collect();
        let events = Arc::new(cog_test_support::MemoryStateBackend::new());
        events
            .append_event(
                &ids[0],
                &handover_event(serde_json::json!([{
                    "name": CRITERION_ARTIFACT_NAME,
                    "content": "diff --git a/kept b/kept\n",
                    "artifact_type": "change",
                }])),
            )
            .await
            .unwrap();
        events
            .append_event(&ids[1], &handover_event(serde_json::json!([])))
            .await
            .unwrap();
        let store: Arc<dyn ChangeLedgerStore> = Arc::new(FakeLedger {
            rows,
            ..Default::default()
        });
        let metrics: Arc<dyn MetricsBackend> =
            Arc::new(cog_test_support::MemoryMetricsBackend::new());
        let shutdown = ShutdownSignal::new();

        spawn_change_ledger_loop(
            store,
            None,
            Some(Arc::new(FakeGraph::default())),
            Some(Arc::new(SilentPool)),
            Some(Arc::clone(&metrics)),
            shutdown.clone(),
            CheckTree::new(dir.path().join("bare"), "main"),
            None,
            None,
            Some(events),
            None,
            None,
            // 三格快照：这条路径的用例不读它。
            None,
        );

        // The first tick is one pass interval away. Paused time makes that a
        // number of clock jumps rather than five minutes of waiting; the
        // deadline is on the loop's own clock, so a loop that never publishes
        // ends the test instead of hanging it.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3600);
        let value = loop {
            tokio::time::sleep(Duration::from_millis(250)).await;
            if let Some(value) = readout_cell(&metrics, "handover_events").await {
                break value;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the loop ran an hour without publishing a pass; the wiring below it is not \
                 reaching the table"
            );
        };
        shutdown.trigger();

        // The same two numbers the driven pass reads, reached through the
        // loop's own wiring: both handovers on record, one of them with a
        // product.
        assert_eq!(value, 2.0);
        assert_eq!(readout_cell(&metrics, "handover_products").await, Some(1.0));
    }

    /// The delivery is stamped for a row that is still owed, from the commit
    /// log alone -- and it is stamped *before* the measurement can settle the
    /// row, which is the only order that catches a change whose diff and whose
    /// check arrive in the same revision.
    ///
    /// Written as the two steps the pass runs rather than through the loop:
    /// the loop's timer is virtual in this harness and the tree read is a real
    /// subprocess, so a paused clock makes every look time out before it can
    /// settle anything. What this pins is the pair, in order; the loop body
    /// calls them in this same order and says why.
    #[tokio::test]
    async fn a_delivery_is_stamped_before_the_measurement_can_settle_the_row() {
        let pending = pending_row("file");
        let id = dispatch_task_id(&pending.identity, 0);
        let (dir, bare, work) = scratch_repo();
        std::fs::write(std::path::Path::new(&work).join("file"), "fn thing")
            .expect("the fixture file");
        let rev = commit_all(&bare, &work, &format!("fixture\n\nLanding change {id}"));

        let fake = FakeLedger {
            rows: vec![pending],
            ..Default::default()
        };
        let identity = fake.rows[0].identity.clone();
        let tree = CheckTree::new(dir.path().join("bare"), "main");

        let log = tree
            .landing_log(LANDING_LOG_COMMITS)
            .await
            .expect("the log reads");
        let deliveries = landing_trailers(&log);
        assert!(
            deliveries.contains_key(&id),
            "the fixture's commit has to name the handover the row is filed under"
        );

        // The pass's own order: stamp, then measure.
        stamp_deliveries(&fake, &deliveries, Some(&HashMap::new())).await;
        let mut unsettled = HashMap::new();
        measure_pass(&fake, &tree, &mut unsettled, &[], None).await;

        assert_eq!(
            fake.deliveries(),
            vec![(identity.clone(), rev.clone())],
            "the row is named in the log, so its delivery is a fact the account can keep"
        );
        let measurements = fake.measurements();
        assert_eq!(
            measurements.first().map(|m| m.state),
            Some(ChangeState::Landed),
            "and the same pass is the one that lands it: {measurements:?}"
        );
        assert_eq!(
            measurements[0].measured_rev.as_deref(),
            Some(rev.as_str()),
            "the measurement is taken at the revision the log was read at"
        );
    }

    /// 读不到批次清单时，只有批次带过的那一条说不出来——按自己 id 能盖的照盖，
    /// 盖不了的那条记成「没量出来」，不记成「没交付」。
    ///
    /// 折叠读在这里的代价是那一条永远读作「从没交付」：它留在欠账集里，下一趟
    /// 再被交出去一次，而库里其实已经有一笔跑完的活。
    #[tokio::test]
    async fn a_change_only_a_batch_carried_is_unmeasured_when_the_batch_list_cannot_be_read() {
        let anchor = pending_row("file");
        let behind = ChangeLedgerRow {
            identity: ChangeIdentity::new("grep", "file", "fn other"),
            ..pending_row("file")
        };
        let batch = dispatch_task(&[anchor.clone(), behind.clone()], 0);
        let mut deliveries = HashMap::new();
        deliveries.insert(batch.id.clone(), "rev-1".to_string());
        let fake = FakeLedger {
            rows: vec![anchor.clone(), behind.clone()],
            ..Default::default()
        };
        let carried = carried_handovers(std::slice::from_ref(&batch));

        let stamped = stamp_deliveries(&fake, &deliveries, None).await;
        assert_eq!(
            stamped.unmeasured, 1,
            "只有批次带过的那一条说不出话来：{stamped:?}"
        );
        assert_eq!(
            fake.deliveries(),
            vec![(anchor.identity.clone(), "rev-1".to_string())],
            "自己 id 名字下的那一笔照盖，读不到批次不影响它：{:?}",
            fake.deliveries()
        );

        // The same pass with the batch list read: the row behind the anchor is
        // reachable through the batch, so it is stamped and nothing is left
        // unmeasured. A test that only asserted the `None` half would stay green
        // if the batch edge stopped working altogether.
        //
        // The fake records every stamp without writing back through the row, so
        // the anchor is stamped a second time here; what this half pins is that
        // the row behind it is reachable and that nothing went unmeasured.
        let stamped = stamp_deliveries(&fake, &deliveries, Some(&carried)).await;
        assert_eq!(stamped.unmeasured, 0, "{:?}", fake.deliveries());
        assert!(stamped.recorded >= 1, "{:?}", fake.deliveries());
        assert!(
            fake.deliveries()
                .contains(&(behind.identity.clone(), "rev-1".to_string())),
            "批次带过的那一条要能被盖到：{:?}",
            fake.deliveries()
        );
    }

    /// 那一次读本身：读失败交 `None`，没有目标通路交 `Some(空)`。
    ///
    /// 两件事在折叠读里是一个答案，而这一个答案让被批次带过的每条欠账都读成
    /// 「从没交付」。
    #[tokio::test]
    async fn a_graph_that_cannot_be_read_is_not_a_graph_with_no_batches() {
        let no_goal_path = carried_batches(None).await;
        assert_eq!(
            no_goal_path,
            Some(HashMap::new()),
            "没有目标通路时确实没有批次，这是读数不是读失败"
        );
        let unreadable: Arc<dyn OrchestratorControl> =
            Arc::new(FakeGraph::default().forgetting_the_graph());
        assert!(
            carried_batches(Some(&unreadable)).await.is_none(),
            "读不到图不能答成「一条批次都没有」"
        );
    }

    /// The pass reads the handovers back over the same set it hands over, and
    /// the reading face carries what it found.
    ///
    /// The publish test below would stay green if nothing ever called the
    /// reader: the census would be published as zeros, and zeros are exactly
    /// what a reader cannot tell from a pass that read nothing. This is the test
    /// that fails when the wiring is dropped rather than when the shape is
    /// wrong.
    #[tokio::test]
    async fn the_pass_reads_back_what_the_handovers_of_the_set_it_read_have_left() {
        let store = FakeLedger {
            rows: vec![pending_row("crates/a"), pending_row("crates/b")],
            ..Default::default()
        };
        let graph: Arc<dyn OrchestratorControl> = Arc::new(FakeGraph::default());
        let events = cog_test_support::MemoryStateBackend::new();
        events
            .append_event(
                &dispatch_task_id(&store.rows[0].identity, 0),
                &handover_event(serde_json::json!([{
                    "name": CRITERION_ARTIFACT_NAME,
                    "content": "diff --git a/kept b/kept\n",
                    "artifact_type": "change",
                }])),
            )
            .await
            .unwrap();
        events
            .append_event(
                &dispatch_task_id(&store.rows[1].identity, 0),
                &handover_event(serde_json::json!([])),
            )
            .await
            .unwrap();
        let metrics = Arc::new(cog_test_support::MemoryMetricsBackend::new());
        let metrics: Arc<dyn MetricsBackend> = metrics.clone();

        dispatch_pass(
            &store,
            &graph,
            &HashMap::new(),
            Some(&SilentPool),
            None,
            Some(&metrics),
            Some(&events),
            &[],
            None,
            None,
            None,
            None,
        )
        .await;

        // Both rows were handed over and both left events; one of them produced.
        // The two numbers are the reading: a pass that reported one of them
        // would be answering "did anything get produced" with "was anything
        // handed over".
        assert_eq!(published_cell(&metrics, "handover_events").await, 2.0);
        assert_eq!(published_cell(&metrics, "handover_products").await, 1.0);
        assert_eq!(published_cell(&metrics, "handover_unreadable").await, 0.0);
    }

    // ── Getting back to what a handover produced ──

    /// The id a change's handovers carry, and the one a re-arm moves.
    ///
    /// Read before anything is built on it, because everything is: the reader
    /// below, and the graph's own answer about a change, both ask for the id of a
    /// generation out of the identity alone. Generation zero is asserted to be
    /// the bare prefix and not a prefix with a zero in it -- the ids handed out
    /// before generations existed are the ones already in the stream, and a
    /// reader that recomputed them differently would find nothing and call it a
    /// product that was never kept.
    #[test]
    fn the_id_is_the_prefix_the_identity_fixes_and_a_rearm_appends_its_generation() {
        let identity = ChangeIdentity::new("grep", "crates/a", "fn thing");
        let prefix = handover_task_prefix(&identity);

        assert!(prefix.starts_with(DISPATCH_TASK_PREFIX), "{prefix}");
        assert_eq!(dispatch_task_id(&identity, 0), prefix);
        assert_eq!(dispatch_task_id(&identity, 2), format!("{prefix}-r2"));
        // Two changes that differ only in where a part ends are two changes:
        // the parts are terminated as they are hashed, so the split of the same
        // characters cannot land on one id.
        assert_ne!(
            handover_task_prefix(&ChangeIdentity::new("grep", "crates/a", "fn thing")),
            handover_task_prefix(&ChangeIdentity::new("grep", "crates/a:fn", "thing")),
            "an id shared by two changes is one of them never being dispatched"
        );
    }

    /// The deliverable's name, written out here rather than read from the
    /// constant the reader matches on.
    ///
    /// The name is one string that two things have to agree about -- the reader
    /// in this file, and the acceptance criterion that counts artifacts under it
    /// at the field layer -- and a test that took it from the reader's own
    /// constant could only ever show the reader agreeing with itself. Written
    /// out, a change to what the reader looks for fails here instead of passing
    /// twice.
    const CRITERION_ARTIFACT_NAME: &str = "changes.diff";

    /// The deliverable of a run, as the plan-generation segment writes it.
    fn handover_event(artifacts: serde_json::Value) -> cog_core::Event {
        cog_core::Event {
            offset: 0,
            task_id: String::new(),
            event_type: "ralph_iteration".to_string(),
            payload: serde_json::json!({
                "iteration": 1,
                "snapshot": {
                    "plan": { "steps": [] },
                    "generation": { "content": serde_json::Value::Null, "artifacts": artifacts },
                },
            }),
            timestamp: Utc.timestamp_opt(1_760_000_000, 0).unwrap(),
        }
    }

    /// The change's product is found from the identity, and what it produced is
    /// what comes back.
    ///
    /// The id is recomputed from the identity and the events are read back
    /// through it, with nothing stored to connect the two -- which is the whole
    /// of what the identity edge is for. The diff comes back verbatim: a reader
    /// that only counted the artifact would leave "it can be retrieved" and "the
    /// count went up" as the same assertion, and they are not.
    #[tokio::test]
    async fn a_changes_product_is_read_back_from_the_id_its_identity_fixes() {
        let identity = ChangeIdentity::new("grep", "crates/a", "fn thing");
        let events = cog_test_support::MemoryStateBackend::new();
        events
            .append_event(
                &dispatch_task_id(&identity, 0),
                &handover_event(serde_json::json!([{
                    "name": CRITERION_ARTIFACT_NAME,
                    "content": "diff --git a/x b/x\n",
                    "artifact_type": "change",
                }])),
            )
            .await
            .unwrap();

        let readback = read_handover_products(&events, &identity).await.unwrap();

        assert_eq!(readback.generations, vec![0], "the events are still there");
        let product = readback.product.expect("the run recorded a deliverable");
        assert_eq!(product.generation, 0);
        assert_eq!(product.recorded_at, HANDOVER_GENERATION_ARTIFACTS);
        assert_eq!(product.diff, "diff --git a/x b/x\n");
        // And nothing of it is in another change's reading: the id is the
        // identity's, so a neighbour's events are not an answer about this one.
        let other = ChangeIdentity::new("grep", "crates/b", "fn thing");
        let readback = read_handover_products(&events, &other).await.unwrap();
        assert!(readback.generations.is_empty());
        assert!(readback.product.is_none());
    }

    /// A handover that ran and recorded nothing is not a handover that is gone,
    /// and the reading keeps the two apart.
    ///
    /// This is the shape production is in: the dispatched changes write their
    /// iterations and their generation's artifacts come back empty, because the
    /// pool refuses every one of them before the generator runs. Read as one
    /// number, that is the same zero as a change nothing was ever handed to --
    /// and a reader of the account would be told a product was lost.
    #[tokio::test]
    async fn a_handover_that_recorded_no_artifact_is_not_one_whose_events_are_gone() {
        let identity = ChangeIdentity::new("grep", "crates/a", "fn thing");
        let events = cog_test_support::MemoryStateBackend::new();
        events
            .append_event(
                &dispatch_task_id(&identity, 0),
                &handover_event(serde_json::json!([])),
            )
            .await
            .unwrap();

        let ran_and_recorded_nothing = read_handover_products(&events, &identity).await.unwrap();
        let never_handed_over = read_handover_products(
            &events,
            &ChangeIdentity::new("grep", "crates/z", "fn thing"),
        )
        .await
        .unwrap();

        assert_eq!(ran_and_recorded_nothing.generations, vec![0]);
        assert!(ran_and_recorded_nothing.product.is_none());
        assert!(never_handed_over.generations.is_empty());
        assert!(never_handed_over.product.is_none());
        assert_ne!(
            HandoverCensus::default(),
            {
                let mut census = HandoverCensus::default();
                census.absorb(&ran_and_recorded_nothing);
                census
            },
            "a run that produced nothing still has to move the events count, or the two \
             readings are one number again"
        );
    }

    /// The other segment's shape is read too, and the reading says which one it
    /// came from.
    ///
    /// A run that goes through the roundtable records its deliverable per round
    /// rather than once, and a reader that knew only the plan-generation path
    /// would answer "produced nothing" about it. Which path it was found at is
    /// part of the answer rather than a detail: it is how a reader tells which
    /// segment of the run produced the change.
    #[tokio::test]
    async fn the_roundtables_own_shape_is_read_and_named_as_where_it_came_from() {
        let identity = ChangeIdentity::new("grep", "crates/a", "fn thing");
        let events = cog_test_support::MemoryStateBackend::new();
        let mut event = handover_event(serde_json::json!([{
            "name": CRITERION_ARTIFACT_NAME,
            "content": "diff --git a/round-2 b/round-2\n",
            "artifact_type": "change",
        }]));
        // One round with nothing and a later one with the deliverable: the
        // newest round is the change's current attempt, so the later one is the
        // answer, and a reader that took the first match would report the round
        // that produced nothing.
        event.payload["snapshot"] = serde_json::json!({
            "roundtable": {
                "history": [
                    { "generation": { "content": "first", "artifacts": [] } },
                    { "generation": { "content": "second", "artifacts": [
                        { "name": CRITERION_ARTIFACT_NAME, "content": "diff --git a/r2 b/r2\n",
                          "artifact_type": "change" },
                    ] } },
                ],
            },
        });
        events
            .append_event(&dispatch_task_id(&identity, 0), &event)
            .await
            .unwrap();

        let readback = read_handover_products(&events, &identity).await.unwrap();

        let product = readback.product.expect("the roundtable recorded one");
        assert_eq!(product.recorded_at, HANDOVER_ROUNDTABLE_HISTORY);
        assert_eq!(product.diff, "diff --git a/r2 b/r2\n");
    }

    /// A deliverable the run recorded after more events than one page holds is
    /// still found.
    ///
    /// Measured against the live stream before it was written: the longest task
    /// holds 146 events and one of the deliverable-carrying events is the last of
    /// them, so a reader that read one page and stopped would answer "produced
    /// nothing" about the runs that took the longest -- the ones most likely to
    /// have produced something.
    #[tokio::test]
    async fn a_deliverable_past_the_first_page_is_still_found() {
        let identity = ChangeIdentity::new("grep", "crates/a", "fn thing");
        let events = cog_test_support::MemoryStateBackend::new();
        let task_id = dispatch_task_id(&identity, 0);
        for _ in 0..HANDOVER_EVENTS_PER_PAGE {
            events
                .append_event(&task_id, &handover_event(serde_json::json!([])))
                .await
                .unwrap();
        }
        events
            .append_event(
                &task_id,
                &handover_event(serde_json::json!([{
                    "name": CRITERION_ARTIFACT_NAME,
                    "content": "diff --git a/late b/late\n",
                    "artifact_type": "change",
                }])),
            )
            .await
            .unwrap();

        let readback = read_handover_products(&events, &identity).await.unwrap();

        assert_eq!(readback.generations, vec![0]);
        assert_eq!(
            readback.product.expect("the last page carries it").diff,
            "diff --git a/late b/late\n"
        );

        // The whole stream was read, not just the two pages it happens to take:
        // a page loop that stopped early, or one that re-read the page it just
        // had, would be correct about this run and wrong about a longer one.
        for _ in 0..HANDOVER_EVENTS_PER_PAGE {
            events
                .append_event(
                    &dispatch_task_id(&identity, 1),
                    &handover_event(serde_json::json!([])),
                )
                .await
                .unwrap();
        }
        let readback = read_handover_products(&events, &identity).await.unwrap();
        assert_eq!(
            readback.generations,
            vec![0, 1],
            "every generation that left events is one of the answers, in order"
        );
    }

    /// Every count the pass holds is a cell a reader can name, and the cells
    /// carry the numbers the row carries.
    ///
    /// One publish per readout, and the readout is the whole label set: the
    /// reason is a family of its own, and what this pins is that the counts did
    /// not take a label that moves. A count that carries the tick's reason is a
    /// count whose series changes identity whenever the reason does, and every
    /// identity the pass leaves behind is served for ever -- so the assertion
    /// below is the one that caught the old shape being unreadable, in the
    /// direction that matters: the frozen cell was the larger of the two and the
    /// reader's `max` believed it.
    ///
    /// Both enumerations are published here because one metric carries both: the
    /// pass's own counts and what the handovers had left when it read them. The
    /// set asserted below is therefore their union, which is also what the panel
    /// selects over -- a cell written under this name and left out of both
    /// enumerations would be a series with no reader that nothing counts.
    #[tokio::test]
    async fn the_reading_face_publishes_one_cell_per_count_and_the_passs_verdict() {
        let state = DispatchState {
            decision: DispatchDecision::PausedLlmPoolUnavailable,
            pool: PoolReading::Unavailable,
            pending: 155,
            submitted: 3,
            already: 12,
            failed: 1,
            dead_environment: 7,
            held_back: 132,
            rearmed: 2,
            delivered: None,
            unmeasurable: 5,
            resume_at_unix: 0,
            evidenced_recovery_unix: 0,
            quota_window_secs: 0,
            sources_unread: Some(String::new()),
            window_pace: None,
        };
        let readback = HandoverCensus {
            events: 40,
            products: 6,
            unreadable: 1,
        };
        let metrics = Arc::new(cog_test_support::MemoryMetricsBackend::new());
        let metrics: Arc<dyn MetricsBackend> = metrics.clone();
        // The account's own counts, as its census and its band count would
        // answer them. Both partitions are of the same owed set, and each cell
        // carries a non-zero count so a cell that is written from the wrong
        // index cannot hide by reading zero.
        let owed = [
            (ChangePriority::P0, 4usize),
            (ChangePriority::P1, 2),
            (ChangePriority::P2, 0),
            (ChangePriority::P3, 1),
            (ChangePriority::Unstated, 153),
        ];
        let census = [(ChangeState::Pending, 160u64), (ChangeState::Landed, 900)];
        // The demand side: what the documents asked for, and how much of it the
        // account holds as done. A pair, and the test carries a non-trivial pair
        // because a cell that only ever reads zero cannot tell a reading from an
        // absent one.
        let demand = DemandClosure {
            satisfied: 41,
            owed: 2085,
        };
        // What the account is holding in front of itself: eleven changes have
        // delivered a claim the tree has not confirmed, and 37 other rows are
        // measured at the revisions they delivered. Two conflicting faces as
        // well, because a cell that only ever reads zero cannot tell a reading
        // from an absent one.
        let blocking = BlockingSurface {
            holders: 11,
            held_landings: 37,
            block_conflicts: 2,
        };
        publish_dispatch_rows(
            Some(&metrics),
            &state,
            Some(&owed),
            Some(&census),
            Some(demand),
            Some(blocking),
            Some(CommitWindow {
                touching: 7,
                trailered: 3,
                claimed: 5,
            }),
        )
        .await;
        publish_dispatch_verdict(Some(&metrics), &state).await;
        publish_handover_readback(Some(&metrics), &readback).await;

        let end = Utc::now() + chrono::Duration::seconds(1);
        let start = end - chrono::Duration::seconds(600);
        let samples = metrics
            .query_gauge_range(metric_names::CHANGE_DISPATCH_READOUTS.as_str(), start, end)
            .await
            .expect("the reading face is readable");
        let mut published: HashMap<String, f64> = HashMap::new();
        for sample in &samples {
            assert_eq!(
                sample.labels.len(),
                1,
                "a count carries its readout and nothing else: a second label whose value \
                 moves with the tick is a new series on every move, and the store serves the \
                 last value of every series it has ever held: {:?}",
                sample.labels
            );
            let readout = sample
                .labels
                .get(crate::LABEL_READOUT)
                .expect("every cell names its readout")
                .clone();
            assert!(
                published.insert(readout, sample.value).is_none(),
                "a readout published twice would be a reader's sum counting it twice"
            );
        }
        // The closed set, all of it and nothing else: a count with no cell is a
        // number no reader can select, and a cell with no count is a series
        // nothing fills.
        assert_eq!(
            published
                .keys()
                .cloned()
                .collect::<std::collections::BTreeSet<_>>(),
            DispatchReadout::ALL
                .iter()
                .map(|readout| readout.as_str())
                .chain(HandoverReadout::ALL.iter().map(|readout| readout.as_str()))
                .map(str::to_string)
                .collect::<std::collections::BTreeSet<_>>()
        );
        assert_eq!(published["pending"], 155.0);
        assert_eq!(published["submitted"], 3.0);
        assert_eq!(published["already"], 12.0);
        assert_eq!(published["failed"], 1.0);
        assert_eq!(published["dead_environment"], 7.0);
        assert_eq!(published["held_back"], 132.0);
        assert_eq!(published["rearmed"], 2.0);
        assert_eq!(published["unmeasurable"], 5.0);
        // The tree's own window: the count and the part of it that named a
        // change, so the difference a reader takes is a subtraction of two
        // numbers the same pass read off the same history.
        assert_eq!(published["commits_in_window"], 7.0);
        assert_eq!(published["commits_trailered"], 3.0);
        // The account's own answer about the same window, and a number neither
        // of the other two gives: five of the seven revisions are already on a
        // row, so two of them are work the account has never heard of -- more
        // than the four that named no change, because a commit can be claimed by
        // a document without a trailer and trailered before the landing writes
        // back. The cells are not nested, which is why they are not folded.
        assert_eq!(published["commits_claimed"], 5.0);
        // The readback's own cells, and the difference between the two that is
        // the whole reason there are two: 40 changes still have handovers on
        // record and 6 of them left a deliverable, so the reading says 34 ran
        // and recorded nothing -- which is not the same statement as a change
        // nothing was ever handed to, and that one is the 0 in the first cell.
        assert_eq!(published["handover_events"], 40.0);
        assert_eq!(published["handover_products"], 6.0);
        assert_eq!(published["handover_unreadable"], 1.0);
        // The reader's own arithmetic, done on the cells rather than on the row:
        // the numbers a dashboard subtracts are the numbers the pass placed.
        assert_eq!(
            published["submitted"]
                + published["already"]
                + published["failed"]
                + published["dead_environment"]
                + published["held_back"],
            published["pending"]
        );
        // The ledger's pending set as the account holds it: the rows this pass
        // could hand over plus the ones it could not settle. Read off the two
        // halves rather than recomputed from the rows, so the face's number and
        // the pass's own split cannot disagree.
        assert_eq!(published["change_ledger_pending"], 160.0);
        // The demand pair, and the reason both cells are published together:
        // 41 answered against 2085 still owed is a loop that closes slowly, and
        // the satisfied count alone would read exactly like a loop that closed
        // every demand it was ever given.
        assert_eq!(published["demand_satisfied"], 41.0);
        assert_eq!(published["demand_owed"], 2085.0);
        // What is holding the line, and how much is behind it: eleven changes
        // delivered and still owed, holding 37 rows measured at their
        // revisions, and two rows whose documents name different faces. The
        // three are written together, so a reader never sees a held count with
        // no holder count beside it.
        assert_eq!(published["blocking_rows"], 11.0);
        assert_eq!(published["held_landings"], 37.0);
        assert_eq!(published["block_conflicts"], 2.0);
        // The band split, and the relation that makes it a reading rather than
        // five numbers: the bands partition the owed set, so they have to add up
        // to the state cells' total. A band that stopped being published, or a
        // rank the count dropped, shows up here as a sum that no longer closes.
        assert_eq!(published["owed_p0"], 4.0);
        assert_eq!(published["owed_p1"], 2.0);
        assert_eq!(
            published["owed_p2"], 0.0,
            "a band with no rows is still a cell"
        );
        assert_eq!(published["owed_p3"], 1.0);
        assert_eq!(published["owed_unstated"], 153.0);
        // The census, one cell per state the account holds. `state_landed` is
        // written too: it is the complement of the owed set, and a reader asking
        // "how much of this account is done" reads it rather than subtracting.
        assert_eq!(published["state_pending"], 160.0);
        assert_eq!(published["state_landed"], 900.0);
        assert_eq!(
            published["owed_p0"]
                + published["owed_p1"]
                + published["owed_p2"]
                + published["owed_p3"]
                + published["owed_unstated"],
            published["state_pending"],
            "the bands and the account's pending state are two partitions of one owed set"
        );
        // The pass's pending cell and the account's `pending` state are the
        // same population read two ways -- the rows this pass could hand over
        // plus the ones it could not settle -- and a disagreement between them
        // is the split losing a row.
        assert_eq!(
            published["change_ledger_pending"], published["state_pending"],
            "the pass's split and the account's census count the same rows"
        );

        // The verdict: the whole product of the two closed sets, every pass, so
        // that the cell the previous pass held is written back to zero rather
        // than left standing as the reason the debt is not moving.
        let samples = metrics
            .query_gauge_range(metric_names::CHANGE_DISPATCH_VERDICT.as_str(), start, end)
            .await
            .expect("the verdict is readable");
        let mut verdicts: HashMap<(String, String), f64> = HashMap::new();
        for sample in &samples {
            let decision = sample
                .labels
                .get(crate::LABEL_DECISION)
                .expect("every cell names its decision")
                .clone();
            let pool = sample
                .labels
                .get(crate::LABEL_POOL_READING)
                .expect("every cell names its pool reading")
                .clone();
            assert!(
                verdicts.insert((decision, pool), sample.value).is_none(),
                "a combination published twice is two cells a reader cannot take apart"
            );
        }
        let expected: std::collections::BTreeSet<(String, String)> = DispatchDecision::ALL
            .iter()
            .flat_map(|decision| {
                PoolReading::ALL
                    .iter()
                    .map(move |pool| (decision.as_str().to_string(), pool.as_str().to_string()))
            })
            .collect();
        assert_eq!(
            verdicts
                .keys()
                .cloned()
                .collect::<std::collections::BTreeSet<_>>(),
            expected,
            "the covered cells are the product of the two closed sets: a cell that is only \
             written when its combination occurs is a cell that goes on being served after \
             the pass has moved off it"
        );
        let held: Vec<&(String, String)> = verdicts
            .iter()
            .filter(|(_, value)| **value == 1.0)
            .map(|(cell, _)| cell)
            .collect();
        assert_eq!(
            held,
            vec![&(
                "paused_llm_pool_unavailable".to_string(),
                "unavailable".to_string()
            )],
            "exactly this pass's combination reads as one; two ones is a reader asking which \
             pass is current and being told there are two"
        );
    }

    /// Every face carries its undecided count, on every pass, at zero when it
    /// has none.
    ///
    /// `owed` alone answers "this face still holds work" for two different
    /// situations: a queue somebody is working through, and rows that were filed
    /// and then never looked at. The census is the only per-face reading the
    /// account has, so the second one has nowhere else to be seen -- the global
    /// dispatch readouts carry the undecided total but not which heading holds
    /// it.
    ///
    /// The cell is written even at zero, unlike the age beside it: a face that
    /// skipped the cell would be served at the previous tick's value by the
    /// gauge store, so a heading whose unsettled row was finally measured would
    /// go on reading as unsettled. And the three buckets are this face's
    /// population with or without the new cell -- `undecided` counts rows
    /// already inside `owed`, so a reader that adds it to the three counts these
    /// rows twice.
    #[tokio::test]
    async fn the_face_census_publishes_every_faces_undecided_count_every_pass() {
        let metrics = Arc::new(cog_test_support::MemoryMetricsBackend::new());
        let metrics: Arc<dyn MetricsBackend> = metrics.clone();
        let name = ChangeBlock::named("principles").expect("a face name");
        let census = [
            BlockCensus {
                block: ChangeBlock::NONE,
                landed: 3,
                owed: 5,
                retired: 1,
                undecided: 2,
                oldest_unmeasured_secs: Some(90),
                newest_activity_secs: Some(10),
            },
            BlockCensus {
                block: name.clone(),
                landed: 7,
                owed: 0,
                retired: 0,
                undecided: 0,
                oldest_unmeasured_secs: None,
                newest_activity_secs: Some(5),
            },
        ];
        publish_block_census(Some(&metrics), Some(&census)).await;

        let end = Utc::now() + chrono::Duration::seconds(1);
        let start = end - chrono::Duration::seconds(600);
        let samples = metrics
            .query_gauge_range(metric_names::CHANGE_BLOCK_CENSUS.as_str(), start, end)
            .await
            .expect("the census is readable");
        let mut published: HashMap<(String, String), f64> = HashMap::new();
        for sample in &samples {
            assert_eq!(
                sample.labels.len(),
                2,
                "a census cell carries its face and its reading and nothing else: {:?}",
                sample.labels
            );
            let block = sample
                .labels
                .get(crate::LABEL_BLOCK)
                .expect("every cell names its face")
                .clone();
            let reading = sample
                .labels
                .get(crate::LABEL_READING)
                .expect("every cell names its reading")
                .clone();
            assert!(
                published.insert((block, reading), sample.value).is_none(),
                "a cell published twice would be a reader's sum counting it twice"
            );
        }

        let cell = |block: &str, reading: &str| {
            *published
                .get(&(block.to_string(), reading.to_string()))
                .unwrap_or_else(|| {
                    panic!("{block}/{reading} is not on the census; published {published:?}")
                })
        };
        // The face that holds nothing owed still writes the cell, and it reads
        // zero: an absent cell would leave the last value standing.
        assert_eq!(cell("principles", "undecided"), 0.0);
        assert_eq!(cell("none", "undecided"), 2.0);
        // The part-of-owed relation, checked on the published cells rather than
        // on the struct: what makes this a reading and not a fourth bucket is
        // that it never exceeds the bucket it is counted inside.
        for face in ["none", "principles"] {
            assert!(
                cell(face, "undecided") <= cell(face, "owed"),
                "{face}'s undecided rows are a part of its owed rows"
            );
        }
        // The age is still skipped where there is none, which is what tells the
        // two kinds of cell apart: a missing age says every owed row has been
        // measured, a written zero would say the same thing as an old one.
        assert_eq!(cell("none", "oldest_unmeasured_seconds"), 90.0);
        assert!(
            !published.contains_key(&(
                "principles".to_string(),
                "oldest_unmeasured_seconds".to_string()
            )),
            "a face with nothing owed has no age to report"
        );
        // A store that could not group writes nothing at all rather than a set
        // of zeros, and the undecided cell must not be the exception that
        // invents a face.
        let empty: Arc<dyn MetricsBackend> =
            Arc::new(cog_test_support::MemoryMetricsBackend::new());
        publish_block_census(Some(&empty), None).await;
        assert!(
            empty
                .query_gauge_range(metric_names::CHANGE_BLOCK_CENSUS.as_str(), start, end)
                .await
                .expect("readable")
                .is_empty(),
            "an unreadable census publishes no cells, not zero ones"
        );
    }

    /// A pass that could not count the account publishes no band cell and no
    /// state cell, rather than publishing zeros.
    ///
    /// A zero is not a neutral placeholder here: `owed_p0 = 0` says the urgent
    /// work is done, and `state_pending = 0` says the account owes nothing;
    /// either is an answer a reader will act on. A skipped cell leaves the
    /// previous tick's count standing, and every write carries its own stamp, so
    /// "how old is this number" is readable. The pass says it could not count in
    /// its own log line.
    #[tokio::test]
    async fn a_pass_that_could_not_count_the_account_publishes_no_count_of_it() {
        let state = DispatchState {
            decision: DispatchDecision::Proceed,
            pool: PoolReading::Available,
            pending: 0,
            submitted: 0,
            already: 0,
            failed: 0,
            dead_environment: 0,
            held_back: 0,
            rearmed: 0,
            delivered: None,
            unmeasurable: 0,
            resume_at_unix: 0,
            evidenced_recovery_unix: 0,
            quota_window_secs: 0,
            sources_unread: Some(String::new()),
            window_pace: None,
        };
        let metrics: Arc<dyn MetricsBackend> =
            Arc::new(cog_test_support::MemoryMetricsBackend::new());
        publish_dispatch_rows(Some(&metrics), &state, None, None, None, None, None).await;

        let end = Utc::now() + chrono::Duration::seconds(1);
        let start = end - chrono::Duration::seconds(600);
        let samples = metrics
            .query_gauge_range(metric_names::CHANGE_DISPATCH_READOUTS.as_str(), start, end)
            .await
            .expect("the reading face is readable");
        let names: Vec<String> = samples
            .iter()
            .filter_map(|sample| sample.labels.get(crate::LABEL_READOUT).cloned())
            .collect();
        assert!(
            names.iter().all(|name| !name.starts_with("owed_")
                && !name.starts_with("state_")
                && !name.starts_with("demand_")
                // Named rather than matched by prefix: `held_back` is a cell of
                // the pass's own counts, and a prefix rule would take it for one
                // of the blocking cells and pass on a cell that was written.
                && name != "blocking_rows"
                && name != "held_landings"
                && name != "block_conflicts"),
            "no band, census, demand or blocking cell is written when the count failed: \
             {names:?}"
        );
        assert!(
            names.iter().any(|name| name == "pending"),
            "the pass's own counts are still published: {names:?}"
        );
    }

    fn commit(rev: &str, body: &str) -> String {
        format!("{rev}\u{1f}{body}\u{1f}\u{1e}")
    }

    #[test]
    fn a_landing_trailer_names_the_change_and_the_commit_that_carried_it() {
        let log = [
            commit(
                "aaaa",
                "fix(x): something\n\nLanding change change-ledger-0123456789abcdef-abcd\n",
            ),
            commit("bbbb", "docs: nothing landed here\n"),
        ]
        .concat();
        let landed = landing_trailers(&log);
        assert_eq!(
            landed.get("change-ledger-0123456789abcdef-abcd"),
            Some(&"aaaa".to_string())
        );
        assert_eq!(landed.len(), 1, "a body with no trailer names nothing");
    }

    /// The window reading has three numbers because each difference is the
    /// reading: how many commits touched product code, how many of those named a
    /// change, and how many the account already carries. One number alone would
    /// have no denominator.
    #[test]
    fn the_window_counts_the_commits_that_named_nothing_beside_the_ones_that_did() {
        let log = [
            commit("aaaa", "fix(x): one\n\nLanding change change-1\n"),
            commit("bbbb", "fix(x): two\n"),
            commit("cccc", "fix(x): three\n\nChange-Id: change-3\n"),
        ]
        .concat();
        let named = trailered_revisions(&log);
        assert_eq!(
            named,
            ["aaaa", "cccc"]
                .iter()
                .map(|rev| rev.to_string())
                .collect::<HashSet<_>>(),
            "a commit counts as having answered when it names a change at all, in either \
             trailer form -- not only when it names one the account holds"
        );
        let window = vec![
            ("aaaa".to_string(), 300),
            ("bbbb".to_string(), 200),
            ("cccc".to_string(), 100),
        ];
        // The account carries `aaaa` (the delivery wrote back) and `bbbb` (a
        // document names the commit); `cccc` named a change but its landing has
        // not written the row yet. So the claimed count is neither the trailered
        // one nor its complement, which is the point of publishing it.
        let claimed: HashSet<String> = ["aaaa", "bbbb"].iter().map(|rev| rev.to_string()).collect();
        assert_eq!(
            product_commits(&window, &named, &claimed),
            CommitWindow {
                touching: 3,
                trailered: 2,
                claimed: 2,
            },
            "one commit in three reached product code and named no change, and one of \
             the two that did name one is not on a row yet"
        );
    }

    /// The commit-window marks are bounded by the window they describe, so a
    /// process that lives for weeks does not keep a revision for every commit it
    /// ever answered for.
    ///
    /// Pruning is deliberately lazy: a set no larger than the window is left
    /// exactly as it is, because the marks it still carries belong to commits
    /// the next pass may see again, and forgetting one costs a second
    /// declaration of a commit the account already answered -- harmless but
    /// wrong in the log.
    #[test]
    fn the_announce_marks_are_dropped_only_once_they_outgrow_the_window() {
        let window: Vec<(String, i64)> = ["aaaa", "bbbb", "cccc"]
            .iter()
            .map(|rev| (rev.to_string(), 0))
            .collect();
        let mut small: HashSet<String> =
            ["aaaa", "old"].iter().map(|rev| rev.to_string()).collect();
        prune_announced(&mut small, &window);
        assert!(
            small.contains("old"),
            "a set no larger than the window is left alone: pruning it would forget a \
             commit the next pass may still see"
        );

        let mut large: HashSet<String> = ["aaaa", "old", "older", "oldest"]
            .iter()
            .map(|rev| rev.to_string())
            .collect();
        prune_announced(&mut large, &window);
        assert_eq!(
            large,
            ["aaaa".to_string()].into_iter().collect(),
            "everything outside the window is dropped once the set outgrows it"
        );
    }

    /// The claim question is asked about the window, in the account's own
    /// revision form, and a store that cannot answer yields nothing rather than
    /// an empty set.
    ///
    /// The distinction is the whole reason the cells are skipped rather than
    /// zeroed: an empty set means the account carries none of these commits,
    /// which is a reading; `None` means nobody asked successfully, and writing
    /// it as zero would make a broken store indistinguishable from a tree whose
    /// work the ledger never heard about.
    #[tokio::test]
    async fn the_claim_question_is_asked_about_the_window_and_a_failed_read_is_not_an_empty_set() {
        let ledger = FakeLedger {
            rows: vec![ChangeLedgerRow {
                delivered_rev: Some("abcdef1234567".to_string()),
                ..row(ChangeState::Landed, Some(1_760_000_100))
            }],
            ..Default::default()
        };
        // The row names a full revision; the window carries the twelve-character
        // prefix an image tag and a `git:` document are allowed to spell.
        let window = vec![
            ("abcdef123456".to_string(), 300),
            ("9999999999999".to_string(), 200),
        ];
        let claimed = claimed_in_window(&ledger, &window)
            .await
            .expect("the double answers");
        assert_eq!(
            claimed,
            ["abcdef123456".to_string()].into_iter().collect(),
            "the answer comes back in the prefixes that were asked about"
        );

        let broken = FakeLedger {
            claims_unreadable: true,
            ..Default::default()
        };
        assert!(
            claimed_in_window(&broken, &window).await.is_none(),
            "a store that failed to answer must not read as a set of none"
        );
    }

    /// The count is taken over the commits that touched product code: a commit
    /// that only wrote prose owes the account nothing and must not sit in the
    /// denominator.
    #[tokio::test]
    async fn the_window_names_only_commits_that_touched_the_path_it_was_asked_about() {
        let (dir, bare, work) = scratch_repo();
        std::fs::create_dir_all(std::path::Path::new(&work).join("crates/thing"))
            .expect("the fixture directory");
        std::fs::write(
            std::path::Path::new(&work).join("crates/thing/x"),
            "fn thing() {}",
        )
        .expect("the fixture file");
        let touched = commit_all(&bare, &work, "add a thing");
        std::fs::create_dir_all(std::path::Path::new(&work).join("docs"))
            .expect("the fixture directory");
        std::fs::write(std::path::Path::new(&work).join("docs/y.md"), "prose")
            .expect("the fixture file");
        let prose = commit_all(&bare, &work, "write prose");

        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let window = tree
            .landing_log_touching(LANDING_LOG_COMMITS, PRODUCT_CODE_PATH)
            .await
            .expect("the window reads");
        assert_eq!(
            window
                .iter()
                .map(|(rev, _)| rev.as_str())
                .collect::<Vec<_>>(),
            vec![touched.as_str()],
            "the commit that only touched docs ({prose}) is not work that owes the account"
        );
        assert!(
            window[0].1 > 0,
            "the commit time travels with the revision, so a reader can say how long ago the \
             newest one landed"
        );
    }

    /// The diff reader names a declaration without its modifiers, and ranks a
    /// comment below the code it wrote.
    ///
    /// Both rules are load-bearing for the identity that gets filed: `pub async
    /// fn x` and `fn x` have to name the same thing or a later check looks for a
    /// spelling the tree never had, and a comment is the first line a later edit
    /// rewrites, so taking the longest line in the diff would systematically
    /// pick the one least likely to still be there.
    #[test]
    fn the_diff_reader_strips_a_declarations_modifiers_and_ranks_comments_last() {
        let diff = "\
diff --git a/x.rs b/x.rs
--- a/x.rs
+++ b/x.rs
@@ -1,0 +1,3 @@
+pub(crate) async fn serve() {}
+    const MAX: usize = 4;
+// a comment that is much longer than either line of code above it
";
        assert_eq!(
            definitions_in_diff(diff),
            vec![
                ("x.rs".to_string(), "fn serve".to_string()),
                ("x.rs".to_string(), "const MAX".to_string()),
            ],
            "the modifiers are not part of the name, and the comment declares nothing"
        );
        let lines = written_lines_in_diff(diff);
        assert_eq!(
            lines.first().map(|(_, line)| line.as_str()),
            Some("pub(crate) async fn serve() {}"),
            "the longest line of code comes before the comment, however long the comment is"
        );
        assert!(
            lines
                .last()
                .map(|(_, line)| line.starts_with("// a comment"))
                .unwrap_or(false),
            "the comment is tried last: {lines:?}"
        );
    }

    /// The form a commit earns is the one the tree can still settle, and a
    /// commit whose only identity has moved is refused rather than filed.
    ///
    /// Every arm is checked against the tree at one revision on purpose: a
    /// declaration points at something the tree is asked about later, and a row
    /// filed at a path the artifact has left can never settle.
    #[tokio::test]
    async fn the_declaration_a_commit_earns_is_the_one_the_tree_can_still_settle() {
        let (dir, bare, work) = scratch_repo();
        let work_path = std::path::Path::new(&work);
        std::fs::create_dir_all(work_path.join("crates/thing")).expect("the fixture directory");
        std::fs::write(
            work_path.join("crates/thing/kept.rs"),
            "pub struct Kept;\n\npub fn run() {\n    let timeout_seconds = 30;\n}\n",
        )
        .expect("the fixture file");
        let added = commit_all(&bare, &work, "add the thing");

        std::fs::write(work_path.join("crates/thing/gone.rs"), "pub struct Gone;\n")
            .expect("the fixture file");
        let wrote = commit_all(&bare, &work, "write the dead one");
        std::fs::remove_file(work_path.join("crates/thing/gone.rs")).expect("remove it");
        let removed = commit_all(&bare, &work, "remove the dead one");

        std::fs::write(
            work_path.join("crates/thing/kept.rs"),
            "pub struct Kept;\n\npub fn run() {\n    let timeout_seconds = 47;\n}\n",
        )
        .expect("the fixture file");
        let rewritten = commit_all(&bare, &work, "wait longer");

        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let at = tree.rev().await.expect("the fixture resolves");

        assert_eq!(
            declaration_form(&tree, &at, &added).await.unwrap(),
            Ok(DeclarationForm::Exists("crates/thing/kept.rs".to_string())),
            "a file the commit added and the tree still has is named by its path"
        );
        assert_eq!(
            declaration_form(&tree, &at, &removed).await.unwrap(),
            Ok(DeclarationForm::Gone("crates/thing/gone.rs".to_string())),
            "a removal asks for an absence, which the judge reads directly"
        );
        assert_eq!(
            declaration_form(&tree, &at, &rewritten).await.unwrap(),
            Ok(DeclarationForm::Grep {
                scope: "crates/thing/kept.rs".to_string(),
                literal: "let timeout_seconds = 47;".to_string(),
            }),
            "a commit that rewrote one line is named by that line, trimmed as the check will \
             look for it"
        );
        assert_eq!(
            declaration_form(&tree, &at, &wrote).await.unwrap(),
            Err(ARTIFACT_MOVED_SINCE),
            "the file this commit wrote is no longer at the path it wrote it to, so the row it \
             would earn could never settle"
        );
    }

    /// A fresh commit that touched product code is queued into the account once,
    /// and nothing older is dragged in with it.
    ///
    /// The declaration is the only thing that moves the commit out of "work done
    /// around the account": the counts published beside it say how many such
    /// commits there are, and this is what makes the number smaller.
    #[tokio::test]
    async fn a_fresh_commit_that_named_no_change_is_declared_exactly_once() {
        let (dir, bare, work) = scratch_repo();
        let work_path = std::path::Path::new(&work);
        std::fs::create_dir_all(work_path.join("crates/thing")).expect("the fixture directory");
        std::fs::write(work_path.join("crates/thing/kept.rs"), "pub struct Kept;\n")
            .expect("the fixture file");
        let rev = commit_all(&bare, &work, "add the thing");

        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let at = tree.rev().await.expect("the fixture resolves");
        let window = tree
            .landing_log_touching(LANDING_LOG_COMMITS, PRODUCT_CODE_PATH)
            .await
            .expect("the window reads");
        let store = FakeLedger::default();
        let mut announced = HashSet::new();

        declare_unclaimed_commits(&store, &tree, &at, &window, &HashSet::new(), &mut announced)
            .await;

        let declared = store.declarations();
        assert_eq!(declared.len(), 1, "{declared:?}");
        assert_eq!(declared[0].identity.kind, "exists");
        assert_eq!(declared[0].identity.scope, "crates/thing/kept.rs");
        assert_eq!(declared[0].source.doc, format!("git:{rev}"));
        assert_eq!(
            declared[0].title.as_deref(),
            Some("add the thing"),
            "the row carries the commit's own words, so a reader does not have to resolve the \
             revision to know what the work was"
        );

        // The next pass sees the same commit and says nothing new about it.
        declare_unclaimed_commits(&store, &tree, &at, &window, &HashSet::new(), &mut announced)
            .await;
        assert_eq!(
            store.declarations().len(),
            1,
            "one line per commit; a pass that re-declared it would read as a second commit"
        );

        // A commit that named its change is the pipeline's, not this producer's.
        let named: HashSet<String> = [rev.clone()].into_iter().collect();
        let mut fresh = HashSet::new();
        declare_unclaimed_commits(&store, &tree, &at, &window, &named, &mut fresh).await;
        assert_eq!(store.declarations().len(), 1);
    }

    /// History is not news: a commit older than two passes is one the account
    /// never heard about and never will, and filing it now would enter a row
    /// that costs a measurement on every pass from here on.
    #[tokio::test]
    async fn a_commit_older_than_two_passes_is_not_declared() {
        let (dir, bare, work) = scratch_repo();
        let work_path = std::path::Path::new(&work);
        std::fs::create_dir_all(work_path.join("crates/thing")).expect("the fixture directory");
        std::fs::write(work_path.join("crates/thing/kept.rs"), "pub struct Kept;\n")
            .expect("the fixture file");
        let rev = commit_all(&bare, &work, "add the thing");

        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let at = tree.rev().await.expect("the fixture resolves");
        let old = Utc::now().timestamp() - (CHANGE_LEDGER_PASS_INTERVAL.as_secs() as i64 * 10);
        let store = FakeLedger::default();
        let mut announced = HashSet::new();
        declare_unclaimed_commits(
            &store,
            &tree,
            &at,
            &[(rev, old)],
            &HashSet::new(),
            &mut announced,
        )
        .await;
        assert!(
            store.declarations().is_empty(),
            "an old commit is counted, not declared"
        );
    }

    /// A tree that cannot be read is not an answer about the commit: the next
    /// pass asks again rather than leaving the work unaccounted for the one
    /// reason that might not be true.
    #[tokio::test]
    async fn a_commit_whose_tree_cannot_be_read_is_asked_again_on_the_next_pass() {
        let (dir, bare, work) = scratch_repo();
        let work_path = std::path::Path::new(&work);
        std::fs::create_dir_all(work_path.join("crates/thing")).expect("the fixture directory");
        std::fs::write(work_path.join("crates/thing/kept.rs"), "pub struct Kept;\n")
            .expect("the fixture file");
        commit_all(&bare, &work, "add the thing");

        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let window = tree
            .landing_log_touching(LANDING_LOG_COMMITS, PRODUCT_CODE_PATH)
            .await
            .expect("the window reads");
        let store = FakeLedger::default();
        let mut announced = HashSet::new();

        declare_unclaimed_commits(
            &store,
            &tree,
            "no-such-revision",
            &window,
            &HashSet::new(),
            &mut announced,
        )
        .await;
        assert!(
            store.declarations().is_empty(),
            "nothing can be declared about a tree that was not read"
        );
        assert!(
            announced.is_empty(),
            "the commit is unanswered, not answered with a failure"
        );

        let at = tree.rev().await.expect("the fixture resolves");
        declare_unclaimed_commits(&store, &tree, &at, &window, &HashSet::new(), &mut announced)
            .await;
        assert_eq!(
            store.declarations().len(),
            1,
            "the pass that can read the tree declares what the blind one could not"
        );
    }

    #[test]
    fn a_landing_from_before_the_trailer_existed_is_still_a_delivery() {
        // Every landing already on the tree was written by the generation that
        // named the change in a `Change-Id:` trailer and in the subject, not in
        // a `Landing change` line. A reader that knew only the current form
        // would read the entire history as never delivered.
        let log = commit(
            "ffff",
            "chore(cogneva): land change change-ledger-0123456789abcdef-abcd\n\n\
             Change-Id: change-ledger-0123456789abcdef-abcd\n\
             Signed-off-by: Luna#1822ab0e <luna-1822ab0e@cogneva.ai>\n",
        );
        assert_eq!(
            landing_trailers(&log)
                .get("change-ledger-0123456789abcdef-abcd")
                .map(String::as_str),
            Some("ffff")
        );
    }

    #[test]
    fn a_trailer_shaped_line_in_the_rationale_names_a_change_too() {
        // The rationale is free text. It is read like any other body line on
        // purpose: the id has to match a ledger row to matter, and a producer
        // quoting the trailer it was told to write is still naming that id.
        let log = commit(
            "gggg",
            "fix(x): something\n\n## Rationale\n\nLanding change change-ledger-0123456789abcdef-abcd\n",
        );
        assert_eq!(
            landing_trailers(&log)
                .get("change-ledger-0123456789abcdef-abcd")
                .map(String::as_str),
            Some("gggg")
        );
    }

    #[test]
    fn a_change_landed_twice_is_attributed_to_the_commit_the_log_names_first() {
        // The log is read newest first, so the first sighting is the later
        // commit; taking the last would date the delivery to a superseded try.
        let log = [
            commit(
                "newer",
                "Landing change change-ledger-0123456789abcdef-abcd\n",
            ),
            commit(
                "older",
                "Landing change change-ledger-0123456789abcdef-abcd\n",
            ),
        ]
        .concat();
        assert_eq!(
            landing_trailers(&log)
                .get("change-ledger-0123456789abcdef-abcd")
                .map(String::as_str),
            Some("newer")
        );
    }

    #[test]
    fn a_re_armed_handover_still_names_the_change_it_was_dispatched_under() {
        let identity = ChangeIdentity::new("grep", "crates/x", "fn thing");
        let mut deliveries = HashMap::new();
        deliveries.insert(dispatch_task_id(&identity, 1), "ccccc".to_string());
        assert_eq!(
            delivered_revision(&identity, &deliveries, &HashMap::new()),
            Some("ccccc"),
            "the generation is appended to the id, so equality would miss every re-armed \
             handover and read a delivered change as undelivered"
        );
    }

    #[test]
    fn another_changes_delivery_does_not_name_this_row() {
        let identity = ChangeIdentity::new("grep", "crates/x", "fn thing");
        let other = ChangeIdentity::new("grep", "crates/x", "fn other");
        let mut deliveries = HashMap::new();
        deliveries.insert(dispatch_task_id(&other, 0), "ddddd".to_string());
        assert_eq!(
            delivered_revision(&identity, &deliveries, &HashMap::new()),
            None
        );
    }

    /// A batch's commit names the batch, and a batch's id is the *first* row's.
    /// Every other row in it was carried under that id, so its own identity
    /// says nothing about it and the prefix rule alone cannot find it.
    ///
    /// Left as it was, this is not a small miss: a batch of five would report
    /// one delivered change and four that never were, and the ladder would
    /// understate shipping by exactly the batch factor -- which is the number
    /// the whole reading exists to give.
    #[test]
    fn a_row_carried_by_a_batch_reads_as_delivered_by_the_batchs_commit() {
        let anchor = row(ChangeState::Pending, None);
        let mut behind = row(ChangeState::Pending, None);
        behind.identity = ChangeIdentity::new("grep", "crates/x", "fn other");
        let batch = dispatch_task(&[anchor, behind.clone()], 0);
        let carried = carried_handovers(std::slice::from_ref(&batch));
        let mut deliveries = HashMap::new();
        deliveries.insert(batch.id.clone(), "eeeee".to_string());

        assert_eq!(
            delivered_revision(&behind.identity, &deliveries, &carried),
            Some("eeeee"),
            "the commit names the task the batch was dispatched under, and the row behind \
             the anchor was carried by that same task"
        );
        assert_eq!(
            delivered_revision(&behind.identity, &deliveries, &HashMap::new()),
            None,
            "without the batch map the row behind the anchor is invisible -- this is what \
             the reader did before batches were accounted for"
        );
    }

    /// A window row built from the fields the reading cares about, with the
    /// timestamps every test here keeps the same: the window was requested an
    /// hour ago, approved a minute ago, and expires in an hour unless the test
    /// says otherwise.
    fn window(writer: &str, approver: &str, scope: &str) -> WriteWindow {
        let now = Utc.with_ymd_and_hms(2026, 10, 20, 12, 0, 0).unwrap();
        WriteWindow {
            window_id: format!("{writer}:{scope}"),
            path_scope: scope.to_string(),
            writer: writer.to_string(),
            approver: approver.to_string(),
            requested_at: now - chrono::Duration::hours(1),
            approved_at: Some(now - chrono::Duration::minutes(1)),
            expires_at: Some(now + chrono::Duration::hours(1)),
            revoked_at: None,
        }
    }

    fn reading_at_noon(windows: &[WriteWindow]) -> WriteWindowReading {
        let now = Utc.with_ymd_and_hms(2026, 10, 20, 12, 0, 0).unwrap();
        write_window_reading(windows, now)
    }

    #[test]
    fn a_window_approved_by_its_writer_is_counted_apart_and_never_as_approved() {
        // The row says it was approved and the approver is the writer. It is
        // refused by the approval rule and still counted, because a row refused
        // and left invisible is a row nobody goes and corrects.
        let reading = reading_at_noon(&[window("operator", "operator", "crates/x")]);
        assert_eq!(
            reading.approved, 0,
            "a self-approval cannot be what the reading counts as an approved window"
        );
        assert_eq!(
            reading.self_approved, 1,
            "the refused row has to be nameable, or the refusal happens where nobody can see it"
        );
    }

    #[test]
    fn a_row_that_is_both_approved_and_revoked_is_counted_rather_than_read_as_revoked() {
        let mut row = window("worker", "operator", "crates/x");
        row.revoked_at = Some(Utc.with_ymd_and_hms(2026, 10, 20, 11, 0, 0).unwrap());
        let reading = reading_at_noon(&[row]);
        assert_eq!(
            reading.inconsistent, 1,
            "a window that stood and was then withdrawn is neither a window that stands nor \
             a request: it has a cell of its own so the withdrawal is not read as a request \
             that never had an approval"
        );
        assert_eq!(
            reading.approved, 0,
            "a row revoked at all is not a window that stands"
        );
    }

    #[test]
    fn two_writers_on_one_scope_are_an_overlap_and_two_scopes_are_not() {
        let one_scope = reading_at_noon(&[
            window("worker-a", "operator", "crates/x"),
            window("worker-b", "operator", "crates/x"),
        ]);
        assert_eq!(
            one_scope.overlap, 1,
            "two accounts writing under one scope is the overlap the face asks about, counted \
             once for the scope and not once per row"
        );
        assert_eq!(one_scope.approved, 2);

        let two_scopes = reading_at_noon(&[
            window("worker-a", "operator", "crates/x"),
            window("worker-b", "operator", "crates/y"),
        ]);
        assert_eq!(
            two_scopes.overlap, 0,
            "two windows on two scopes are two permissions, not one conflict"
        );
    }

    #[test]
    fn a_revoked_expired_or_unbounded_window_is_not_approved() {
        let now = Utc.with_ymd_and_hms(2026, 10, 20, 12, 0, 0).unwrap();

        let mut revoked = window("worker", "operator", "crates/x");
        revoked.revoked_at = Some(now - chrono::Duration::minutes(5));
        let mut expired = window("worker", "operator", "crates/y");
        expired.expires_at = Some(now - chrono::Duration::minutes(5));
        let mut unbounded = window("worker", "operator", "crates/z");
        unbounded.expires_at = None;
        let mut unnamed = window("worker", "", "crates/w");
        unnamed.approver = String::new();
        let mut unstamped = window("worker", "operator", "crates/v");
        unstamped.approved_at = None;

        let reading = reading_at_noon(&[revoked, expired, unbounded, unnamed, unstamped]);
        assert_eq!(
            reading.approved, 0,
            "each row is a way a permission can look approved without being one: revoked, \
             expired, unbounded, approved by nobody, and never approved at all"
        );
        assert_eq!(
            reading.inconsistent, 1,
            "only the revoked row carries both stamps; the other four were never withdrawn, \
             and a cell that counted them too would not be reading the record"
        );
        assert_eq!(reading.self_approved, 0);
        assert_eq!(
            reading.registered, 5,
            "five rows were handed over, so a zero on the approval cell is a \
             measurement of those five and not the shape of a table nobody writes"
        );
    }

    #[test]
    fn a_table_that_can_be_read_and_holds_nothing_is_a_reading_of_zero() {
        // Zero is a measurement -- no window is approved -- and it must not be
        // published as an absence. The absent case is `Ok(None)` and a failed
        // read, which produce no reading at all.
        let now = Utc.with_ymd_and_hms(2026, 10, 20, 12, 0, 0).unwrap();
        let empty = write_window_reading_from(&Ok(Some(Vec::new())), now)
            .expect("a readable empty table is a measurement, not an absent reading");
        assert_eq!(empty, WriteWindowReading::default());
        assert_eq!(empty.approved, 0);
        assert_eq!(
            empty.registered, 0,
            "a readable table with no rows is the one case where approved=0 does \
             mean nothing was ever recorded, and registered is the cell that says so"
        );

        assert_eq!(
            write_window_reading_from(&Ok(None), now),
            None,
            "a store with no window table has not measured anything, so publishing zero would \
             read as 'no window is approved'"
        );
        assert_eq!(
            write_window_reading_from(&Err(SFError::Database("relation missing".into())), now),
            None,
            "a failed read is not a table that holds nothing"
        );
    }

    /// One counter write: its name, its value, and the labels it carried.
    type CounterWrite = (String, f64, HashMap<String, String>);

    /// One gauge write, with the same shape, kept in the order it was made.
    type GaugeWrite = (String, f64, HashMap<String, String>);

    /// A metrics backend that keeps every gauge write, in order.
    ///
    /// Counters are unimplemented rather than recorded, for the reason the
    /// counter double above gives from the other side: a family that published a
    /// counter as a gauge would otherwise pass.
    #[derive(Default)]
    struct RecordingGauges {
        gauges: std::sync::Mutex<Vec<GaugeWrite>>,
    }

    impl RecordingGauges {
        fn gauges(&self) -> Vec<(String, f64)> {
            self.gauges
                .lock()
                .unwrap()
                .iter()
                .map(|(name, value, _)| (name.clone(), *value))
                .collect()
        }
    }

    #[async_trait::async_trait]
    impl MetricsBackend for RecordingGauges {
        async fn record_gauge(
            &self,
            name: cog_core::MetricName,
            value: f64,
            labels: HashMap<String, String>,
        ) -> SFResult<()> {
            self.gauges
                .lock()
                .unwrap()
                .push((name.as_str().to_string(), value, labels));
            Ok(())
        }
        async fn record_counter(
            &self,
            _: cog_core::MetricName,
            _: f64,
            _: HashMap<String, String>,
        ) -> SFResult<()> {
            unimplemented!("this family writes gauges only")
        }
        async fn record_histogram(
            &self,
            _: cog_core::MetricName,
            _: f64,
            _: HashMap<String, String>,
        ) -> SFResult<()> {
            unimplemented!("this family writes gauges only")
        }
        async fn query_gauge_range(
            &self,
            _: &str,
            _: chrono::DateTime<chrono::Utc>,
            _: chrono::DateTime<chrono::Utc>,
        ) -> SFResult<Vec<cog_core::MetricSample>> {
            unimplemented!()
        }
        async fn query_counter_range(
            &self,
            _: &str,
            _: chrono::DateTime<chrono::Utc>,
            _: chrono::DateTime<chrono::Utc>,
        ) -> SFResult<Vec<cog_core::MetricSample>> {
            unimplemented!()
        }
        async fn query_gauge_latest(&self, _: &str) -> SFResult<Vec<cog_core::MetricSample>> {
            unimplemented!()
        }
        async fn query_counter_totals(&self, _: &str) -> SFResult<Vec<cog_core::MetricSample>> {
            unimplemented!()
        }
        async fn query_histogram_totals(
            &self,
            _: &str,
        ) -> SFResult<Vec<cog_core::HistogramTotals>> {
            unimplemented!()
        }
        async fn query_histogram_range(
            &self,
            _: &str,
            _: chrono::DateTime<chrono::Utc>,
            _: chrono::DateTime<chrono::Utc>,
        ) -> SFResult<Vec<cog_core::MetricSample>> {
            unimplemented!()
        }
        async fn list_metric_names(&self, _: cog_core::MetricType) -> SFResult<Vec<String>> {
            unimplemented!()
        }
        async fn health_check(&self) -> SFResult<()> {
            Ok(())
        }
    }

    /// A metrics backend that keeps every counter write, in order.
    ///
    /// Gauges are kept in a list of their own rather than mixed in: a pass
    /// writes both kinds now, and the counter assertions must not start reading
    /// a gauge as a counter. What keeps a family from publishing its count under
    /// the wrong kind is the counters list itself -- `counters()` holds what was
    /// recorded *as* a counter, so a reading written as a gauge leaves it empty
    /// and every assertion on it fails.
    #[derive(Default)]
    struct RecordingCounters {
        counters: std::sync::Mutex<Vec<CounterWrite>>,
        gauges: std::sync::Mutex<Vec<GaugeWrite>>,
    }

    impl RecordingCounters {
        fn counters(&self) -> Vec<CounterWrite> {
            self.counters.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl MetricsBackend for RecordingCounters {
        async fn record_gauge(
            &self,
            name: cog_core::MetricName,
            value: f64,
            labels: HashMap<String, String>,
        ) -> SFResult<()> {
            self.gauges
                .lock()
                .unwrap()
                .push((name.as_str().to_string(), value, labels));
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
            _: cog_core::MetricName,
            _: f64,
            _: HashMap<String, String>,
        ) -> SFResult<()> {
            unimplemented!("this family writes counters only")
        }
        async fn query_gauge_range(
            &self,
            _: &str,
            _: chrono::DateTime<chrono::Utc>,
            _: chrono::DateTime<chrono::Utc>,
        ) -> SFResult<Vec<cog_core::MetricSample>> {
            unimplemented!()
        }
        async fn query_counter_range(
            &self,
            _: &str,
            _: chrono::DateTime<chrono::Utc>,
            _: chrono::DateTime<chrono::Utc>,
        ) -> SFResult<Vec<cog_core::MetricSample>> {
            unimplemented!()
        }
        async fn query_gauge_latest(&self, _: &str) -> SFResult<Vec<cog_core::MetricSample>> {
            unimplemented!()
        }
        async fn query_counter_totals(&self, _: &str) -> SFResult<Vec<cog_core::MetricSample>> {
            unimplemented!()
        }
        async fn query_histogram_totals(
            &self,
            _: &str,
        ) -> SFResult<Vec<cog_core::HistogramTotals>> {
            unimplemented!()
        }
        async fn query_histogram_range(
            &self,
            _: &str,
            _: chrono::DateTime<chrono::Utc>,
            _: chrono::DateTime<chrono::Utc>,
        ) -> SFResult<Vec<cog_core::MetricSample>> {
            unimplemented!()
        }
        async fn list_metric_names(&self, _: cog_core::MetricType) -> SFResult<Vec<String>> {
            unimplemented!()
        }
        async fn health_check(&self) -> SFResult<()> {
            Ok(())
        }
    }

    /// The cells this family can write, as `(reason, half, value)`, in a stable
    /// order so two runs compare.
    fn measure_writes(recording: &RecordingCounters) -> Vec<(String, String, f64)> {
        let mut writes: Vec<(String, String, f64)> = recording
            .counters()
            .into_iter()
            .map(|(name, value, labels)| {
                assert_eq!(
                    name,
                    metric_names::CHANGE_LEDGER_MEASURE_UNSETTLED_TOTAL.as_str(),
                    "the family has one name; another one here is a write nothing reads"
                );
                (
                    labels.get(crate::LABEL_REASON).cloned().unwrap_or_default(),
                    labels.get(crate::LABEL_HALF).cloned().unwrap_or_default(),
                    value,
                )
            })
            .collect();
        writes.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        writes
    }

    /// Every cell the family can write exists from start-up, at zero.
    ///
    /// The exporter renders the counters whose names the store has already
    /// seen, so a cell first written the hour it goes wrong would not exist on
    /// the surface until then, and its absence would read the same as a family
    /// that was never wired. Seeding is how the series is present while
    /// everything is answerable -- which is also the only state in which nobody
    /// is looking at it.
    #[tokio::test]
    async fn every_measure_unsettled_cell_exists_from_start_up_at_zero() {
        let recording = Arc::new(RecordingCounters::default());
        let metrics: Arc<dyn MetricsBackend> = recording.clone();

        seed_measure_unsettled(Some(&metrics)).await;

        let writes = measure_writes(&recording);
        let expected: Vec<(String, String, f64)> = {
            let mut cells: Vec<(String, String, f64)> = UnsettledReason::ALL
                .into_iter()
                .flat_map(|reason| {
                    MEASURE_HALVES.map(|half| (reason.as_str().to_string(), half.to_string(), 0.0))
                })
                .collect();
            cells.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
            cells
        };
        assert_eq!(
            writes, expected,
            "every reason on both halves, once, at zero: a missing cell is a series a reader \
             cannot tell from one that was never wired"
        );
    }

    /// A pass counts the rows that *become* unmeasurable, not the ones it asked
    /// again.
    ///
    /// Every pass re-asks the rows it already knows it cannot settle once their
    /// retry window is past, so a count of the set would read one permanently
    /// unreadable row as a rate that climbs every pass -- and the rule on the
    /// consumer side means "a whole batch became unmeasurable", not "a batch is
    /// standing there". The third row below is the discriminator: it is asked
    /// again, answers nothing again, and must add nothing.
    #[tokio::test]
    async fn a_pass_counts_the_rows_that_become_unmeasurable_and_not_the_ones_it_re_asks() {
        let dir = repo_holding(&[("crates/x/lib.rs", "fn thing() {}")]);
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        // A scope the tree could hold but this revision does not: the look says
        // nothing about the row and moves nothing, which is the only kind of
        // unsettled outcome that reaches this set. The reasons that are a
        // property of the row itself -- no evaluator, a predicate that is a
        // finding, a path this tree cannot hold -- move the row to `undecided`
        // and write it, so they are counted on the account's state and never
        // here.
        let absent = |scope: &str| ChangeLedgerRow {
            identity: ChangeIdentity::new(GONE_KIND, scope, "fn thing"),
            ..row(ChangeState::Pending, None)
        };
        let store = FakeLedger {
            rows: vec![
                absent("crates/gone_a.rs"),
                absent("crates/gone_b.rs"),
                // Known before this pass, and past its retry window, so it is
                // asked again rather than held.
                absent("crates/gone_c.rs"),
            ],
            ..Default::default()
        };
        let known = ChangeIdentity::new(GONE_KIND, "crates/gone_c.rs", "fn thing");
        let mut unsettled = HashMap::from([(
            known.clone(),
            UnsettledCheck {
                why: "asked an hour ago and answered nothing".to_string(),
                since: Instant::now() - UNMEASURABLE_RETRY - Duration::from_secs(60),
            },
        )]);
        let recording = Arc::new(RecordingCounters::default());
        let metrics: Arc<dyn MetricsBackend> = recording.clone();

        measure_pass(&store, &tree, &mut unsettled, &[], Some(&metrics)).await;

        assert!(
            unsettled.contains_key(&known),
            "the third row really was re-asked, or the assertion below would pass for the \
             wrong reason"
        );
        assert_eq!(
            measure_writes(&recording),
            vec![(
                UnsettledReason::ScopeAbsentInRevision.as_str().to_string(),
                "outstanding".to_string(),
                2.0
            )],
            "two rows entered and are counted; the re-asked row added nothing although it failed \
             for the same reason, which is the difference between a flow of entries and the size \
             of the set"
        );
    }
}
