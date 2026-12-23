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
    ChangeSource, ChangeState, DemandClosure, LiveRevision, LiveRevisionSource, MetricsBackend,
    OrchestratorControl, OwnerLeaseBroker, PrincipleCheckKind, PrincipleLedgerStore, PrincipleRow,
    RemeasureBacklog, RetireReason, SFResult, ShutdownSignal, WriteWindow,
};

use crate::change_measure::{
    CheckOutcome, CheckTree, Reach, Snapshot, UnsettledReason, DEV_DEPENDENCY_EDGE_KIND, GREP_KIND,
};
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

/// Where the debt registries live at the tracked revision.
const DEBT_REGISTRY_ROOT: &str = "crates/cogneva/debt";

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
/// most one entry per fresh commit in the window and the window does not grow
/// beyond its own length.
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

// A commit line identifies its change when the tree holds that literal in
// exactly one file: a line many files share cannot name one place, and a line
// still at its path names the commit that wrote it. No length floor, candidate
// count or per-pass count decides membership -- candidates are tried longest
// first, common lines fail the one-file check, and the fresh window is finite
// and derives its span from the pass interval.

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
        .filter(|(_, line)| !line.is_empty())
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
            .filter(|(_, literal)| literal.len() <= DECLARATION_WIDTH_LITERAL),
    );
    for (scope, literal) in candidates {
        if !tree.holds(at, &scope, &literal).await? {
            moved = true;
            continue;
        }
        if tree.files_holding(at, &literal).await? == 1 {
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
    for (rev, commit_at) in window {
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
                form
            }
            Ok(Err(why)) => {
                announced.insert(rev.clone());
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
                // Neither answered nor marked announced: a tree that could not
                // be read this pass says nothing about the commit, and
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

/// The change ids each landing commit in `log` names, with the newest commit
/// winning when a change was landed more than once.
pub fn landing_trailers(log: &str) -> HashMap<String, String> {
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

/// Which landing delivered each change, with "could not read the graph" kept
/// apart from "there is nothing to carry".
///
/// The only edge from a landing to a change is the task row. Folded, a failed
/// read answers "no task carried it", which is the same answer a change no task
/// names would get -- so every row a task carried keeps reading as never
/// delivered, stays owed, and is handed over a second time. `None` is that
/// unread graph; the stamp says how many rows it could not answer for.
///
/// A deployment with no goal path is `Some` of the empty map and not `None`:
/// with nothing to hand anything over, no task exists, and that is a reading
/// rather than a failure to read.
async fn deliveries_by_change(
    orchestrator: Option<&Arc<dyn OrchestratorControl>>,
    landings: &HashMap<String, String>,
) -> Option<HashMap<ChangeIdentity, String>> {
    let Some(orchestrator) = orchestrator else {
        return Some(HashMap::new());
    };
    match orchestrator.get_all_tasks_checked().await {
        Ok(tasks) => Some(crate::task_landing::landed_by_change(&tasks, landings)),
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the task graph could not be read, so which landing delivered \
                 a change is unmeasured this pass; no delivery is stamped"
            );
            None
        }
    }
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
    metrics: Option<Arc<dyn MetricsBackend>>,
    shutdown: ShutdownSignal,
    tree: CheckTree,
    principles: Option<Arc<dyn PrincipleLedgerStore>>,
    live_revision: Option<Arc<dyn LiveRevisionSource>>,
    // The firing alerts, read so that a face nobody's name is on is a finding
    // about work and not only about the account's own rows. Optional like the
    // loop's other collaborators: a process that holds no alert surface has
    // none to read, and a loop that refused to keep the account over that would
    // trade a missing intake for a missing ledger.
    alert_source: Option<Arc<dyn cog_core::ActiveAlertSource>>,
    events: Option<Arc<dyn cog_core::EventStore>>,
    // 三格快照的那一格：这一趟读得到现网 revision，而那条读数只有这里有。接上之后
    // 变更账读面就有一份「哪一行填了哪几格」的最新读数；不接就是 `None`，读面印
    // 「量不到」，而不是一份全空的快照。
    cells: Option<Arc<tokio::sync::RwLock<Option<cog_core::ChangeCellsSnapshot>>>>,
) {
    info!(
        interval_secs = CHANGE_LEDGER_PASS_INTERVAL.as_secs(),
        arbitrated = role.is_some(),
        task_rows_read = orchestrator.is_some(),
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
            "change ledger: no task graph is available, so this loop cannot say which landing \
             delivered a change, nor ask the faces about what the account holds"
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

    drop(cog_core::loop_health::spawn(
        CHANGE_LEDGER_LOOP,
        cog_core::loop_health::Cadence::Periodic(CHANGE_LEDGER_PASS_INTERVAL),
        shutdown.clone(),
        // Rebuilt per attempt, so everything the body consumes is cloned here.
        move |beat| {
            let store = store.clone();
            let role = role.clone();
            let orchestrator = orchestrator.clone();
            let metrics = metrics.clone();
            let shutdown = shutdown.clone();
            let tree = tree.clone();
            let principles = principles.clone();
            let live_revision = live_revision.clone();
            let alert_source = alert_source.clone();
            let events = events.clone();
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
                    let first_seen_rev = match tree.rev().await {
                        Ok(rev) => Some(rev),
                        Err(why) => {
                            debug!(
                                why = %why,
                                "change ledger: this pass could not read the tree's revision, so it records no revision rather than a guessed one"
                            );
                            None
                        }
                    };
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
                    invalidate_verdicts_for_baseline_move(orchestrator.as_ref(), &changed).await;
                    reopen_unverified_completed(orchestrator.as_ref()).await;
                    project_task_gaps(&*store, orchestrator.as_ref()).await;
                    read_pass(
                        &*store,
                        first_seen_rev.as_deref(),
                        events.as_ref(),
                        orchestrator.as_ref(),
                    )
                    .await;
                    debt_pass(
                        &tree,
                        first_seen_rev.as_deref(),
                        events.as_ref(),
                        orchestrator.as_ref(),
                    )
                    .await;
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
                        if let Some(unread) = principle_pass(
                            &**principles,
                            &tree,
                            first_seen_rev.as_deref(),
                            &*store,
                            events.as_ref(),
                            orchestrator.as_ref(),
                        )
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
                        // The commit names the task, and the task row names
                        // the changes it carried: the graph is read here to
                        // turn landings into deliveries. A pass whose commit
                        // log could not be read must not pay for a graph it
                        // has nothing to ask of.
                        //
                        // `None` from here is a graph that could not be read,
                        // which the stamp must not hear as "nothing was
                        // delivered": that reading keeps every owed row owed
                        // and hands it over again. A deployment with no goal
                        // path is the empty map -- there, no task exists.
                        let delivered =
                            deliveries_by_change(orchestrator.as_ref(), deliveries).await;
                        stamp_deliveries(&*store, delivered.as_ref()).await;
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
                    // The account's own reading, published once per pass, and
                    // after the measurement so every cell is as of what this
                    // pass found. A pass that returns early never reaches it.
                    {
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
                        // 读回的就是本拍真实在响的集合：条数本身是读数，没有上限，
                        // 也就没有「读满了所以不是普查」这一支。
                        let firing = match alert_source.as_ref() {
                            Some(source) => source.list_active_alerts(i64::MAX).await,
                            None => None,
                        };
                        publish_account_readings(
                            &*store,
                            orchestrator.as_deref(),
                            metrics.as_ref(),
                            unsettled.len(),
                            commits_read,
                            firing.as_deref(),
                            events.as_ref(),
                        )
                        .await;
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
/// Tasks whose cached completion verdict must be re-judged because the
/// baseline moved through their observable surface.
fn tasks_invalidated_by_baseline_move(
    tasks: Vec<cog_core::Task>,
    changed_paths: &[String],
) -> Vec<cog_core::Task> {
    if changed_paths.is_empty() {
        return Vec::new();
    }
    tasks
        .into_iter()
        .filter_map(|mut task| {
            let has_verdict = task
                .result
                .as_ref()
                .and_then(|result| result.get("completion_review"))
                .is_some();
            if !has_verdict
                || !matches!(
                    task.status,
                    cog_core::TaskStatus::Pending
                        | cog_core::TaskStatus::Scheduled
                        | cog_core::TaskStatus::Running
                )
            {
                return None;
            }
            if !cog_core::contract::observable_surface::baseline_move_affects_task(
                &task,
                changed_paths,
            ) {
                return None;
            }
            if !task.input.is_object() {
                task.input = serde_json::json!({});
            }
            if let Some(object) = task.input.as_object_mut() {
                object.insert(
                    "baseline_changed_paths".into(),
                    serde_json::json!(changed_paths),
                );
            }
            Some(task)
        })
        .collect()
}

/// Publish the baseline move to every task whose cached verdict the moved
/// paths touch, so the next run sees `baseline_changed_paths` in its context
/// and re-judges instead of reusing the cache. Tasks whose surfaces the move
/// did not touch are left alone.
async fn invalidate_verdicts_for_baseline_move(
    orchestrator: Option<&Arc<dyn OrchestratorControl>>,
    changed_paths: &[String],
) {
    if changed_paths.is_empty() {
        return;
    }
    let Some(orchestrator) = orchestrator else {
        return;
    };
    let tasks = match orchestrator.get_all_tasks_checked().await {
        Ok(tasks) => tasks,
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the task graph could not be read, so baseline move invalidation \
                 is unmeasured this pass"
            );
            return;
        }
    };
    for task in tasks_invalidated_by_baseline_move(tasks, changed_paths) {
        if let Err(e) = orchestrator.replace_task(task.clone()).await {
            warn!(
                task_id = %task.id,
                error = %e,
                "change ledger: could not mark the cached completion verdict stale after a                  baseline move"
            );
        }
    }
}

/// A completed task with cells but no independent completion-review verdict is
/// not terminal under the current gate: return it to pending with the reason
/// so it is verified again rather than counted as landed.
fn reopen_unverified_completed_task(task: &mut cog_core::Task) -> bool {
    if task.status != cog_core::TaskStatus::Completed {
        return false;
    }
    let has_cells = !task.terminal.trim().is_empty()
        || !task.now.trim().is_empty()
        || !task.gap.trim().is_empty();
    if !has_cells {
        return false;
    }
    let verified = task
        .result
        .as_ref()
        .and_then(|result| result.get("completion_review"))
        .and_then(|review| review.get("ok"))
        .and_then(|ok| ok.as_bool())
        == Some(true);
    if verified {
        return false;
    }
    task.status = cog_core::TaskStatus::Pending;
    if task.gap.trim().is_empty() {
        task.gap = "完成时没有独立的编辑改完验证结论，按新规则重新验证".to_string();
    }
    true
}

async fn reopen_unverified_completed(orchestrator: Option<&Arc<dyn OrchestratorControl>>) {
    let Some(orchestrator) = orchestrator else {
        return;
    };
    let tasks = match orchestrator.get_all_tasks_checked().await {
        Ok(tasks) => tasks,
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the task graph could not be read, so unverified completed \
                 tasks could not be reopened"
            );
            return;
        }
    };
    for mut task in tasks {
        if !reopen_unverified_completed_task(&mut task) {
            continue;
        }
        let id = task.id.clone();
        if let Err(e) = orchestrator.replace_task(task).await {
            warn!(
                task_id = %id,
                error = %e,
                "change ledger: could not reopen a completed task without a completion verdict"
            );
        }
    }
}

/// The change-ledger row a task's cells and completion verdict project to.
/// A task is landed only when its completion verdict passed, its gap is empty
/// and its row reached `Completed`; everything else stays pending with the gap
/// as the observation.
fn task_projection_measurement(
    task: &cog_core::Task,
) -> Option<cog_core::contract::change_ledger::ChangeMeasurement> {
    use cog_core::contract::change_ledger::{ChangeIdentity, ChangeMeasurement, ChangeState};
    let has_cells = !task.terminal.trim().is_empty()
        || !task.now.trim().is_empty()
        || !task.gap.trim().is_empty();
    if !has_cells && task.status != cog_core::TaskStatus::Completed {
        return None;
    }
    let verdict_ok = task
        .result
        .as_ref()
        .and_then(|result| result.get("completion_review"))
        .and_then(|review| review.get("ok"))
        .and_then(|ok| ok.as_bool())
        == Some(true);
    let landed =
        task.status == cog_core::TaskStatus::Completed && task.gap.trim().is_empty() && verdict_ok;
    let identity = ChangeIdentity::for_task(task.id.clone());
    let mut measurement = ChangeMeasurement::new(
        identity,
        if landed {
            ChangeState::Landed
        } else {
            ChangeState::Pending
        },
    );
    if !landed && !task.gap.trim().is_empty() {
        measurement.observation = Some(task.gap.clone());
    }
    Some(measurement)
}

/// Project every task's gap and completion conclusion into the change ledger
/// under its `task_id`, and leave it alone when the row already agrees and was
/// measured after the task last changed.
async fn project_task_gaps(
    store: &dyn ChangeLedgerStore,
    orchestrator: Option<&Arc<dyn OrchestratorControl>>,
) {
    let Some(orchestrator) = orchestrator else {
        return;
    };
    let tasks = match orchestrator.get_all_tasks_checked().await {
        Ok(tasks) => tasks,
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the task graph could not be read, so task gaps could not be projected"
            );
            return;
        }
    };
    for task in tasks {
        let Some(measurement) = task_projection_measurement(&task) else {
            continue;
        };
        match store.get(&measurement.identity).await {
            Ok(Some(row))
                if row.state == measurement.state
                    && row
                        .measured_at
                        .is_some_and(|measured| measured >= task.updated_at) =>
            {
                continue;
            }
            Ok(_) => {}
            Err(e) => {
                warn!(
                    task_id = %task.id,
                    error = %e,
                    "change ledger: task row could not be read before projection"
                );
            }
        }
        if let Err(e) = store.apply_measurement(&measurement).await {
            warn!(
                task_id = %task.id,
                error = %e,
                "change ledger: task gap projection failed"
            );
        }
    }
}

async fn read_pass(
    store: &dyn ChangeLedgerStore,
    first_seen_rev: Option<&str>,
    events: Option<&Arc<dyn cog_core::EventStore>>,
    orchestrator: Option<&Arc<dyn OrchestratorControl>>,
) {
    fold_pass(store, first_seen_rev, events, orchestrator).await;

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
async fn fold_pass(
    store: &dyn ChangeLedgerStore,
    first_seen_rev: Option<&str>,
    events: Option<&Arc<dyn cog_core::EventStore>>,
    orchestrator: Option<&Arc<dyn OrchestratorControl>>,
) {
    let pending_rows = match store.pending_declaration_rows(DECLARATIONS_PER_PASS).await {
        Ok(rows) => rows,
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the declarations about to be folded could not be read for the intent entry"
            );
            Vec::new()
        }
    };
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
    // Every document declaration is an arrival with deterministic triage before
    // it becomes a task; the idempotency key makes a re-read pass write nothing.
    file_declaration_intents(events, orchestrator, &pending_rows).await;
    match store.pending_declarations().await {
        Ok(0) => {}
        Ok(pending) => info!(
            pending,
            "change ledger: declarations queued and not yet folded"
        ),
        Err(e) => warn!(error = %e, "change ledger: could not read the intake backlog"),
    }
}

fn short_stable_hash(text: &str) -> String {
    cog_core::contract::change_ledger::stable_short_hash(text)
}

/// The observable-surface declaration deterministic structured entries derive
/// from their source fields: a path-shaped scope is observed through the
/// registered code-tree adapter.
fn structured_surface(scope: &str, literal: &str) -> Option<serde_json::Value> {
    let selector = scope.trim();
    if selector.is_empty() || !selector.contains('/') || selector.starts_with("principle:") {
        return None;
    }
    Some(serde_json::json!([{
        "kind": "code_tree",
        "selector": selector,
        "adapter": "git_diff",
        "read_params": {},
        "canonicalization": "normalized_diff",
        "expected_literal": literal,
    }]))
}

/// One document declaration arrives and is deterministically triaged as a task.
async fn file_declaration_intents(
    events: Option<&Arc<dyn cog_core::EventStore>>,
    orchestrator: Option<&Arc<dyn OrchestratorControl>>,
    declarations: &[ChangeReading],
) {
    for reading in declarations {
        let external = format!(
            "{}:{}:{}:{}",
            reading.identity.kind,
            reading.identity.scope,
            reading.identity.literal,
            reading.source.doc
        );
        let text = format!(
            "文档声明 {external}：{}",
            reading
                .assertion
                .as_deref()
                .or(reading.title.as_deref())
                .unwrap_or("要求一条变更")
        );
        let key = format!("{}:{external}", cog_core::SOURCE_DOC_DECLARATION);
        if let Some(store) = events {
            if matches!(store.event_id_for_idempotency(&key).await, Ok(Some(_))) {
                continue;
            }
        }
        let mut intent = cog_core::IntentRow::new(
            cog_core::SOURCE_DOC_DECLARATION,
            "ledger-declare",
            "",
            &text,
            None,
        );
        intent.idempotency_key = Some(key);
        let arrival = cog_core::record_arrival(events, intent).await;
        let Some(arrival) = arrival else {
            warn!(declaration = %external, "document declaration arrival did not land; no task is filed without it");
            continue;
        };
        let Some(orchestrator) = orchestrator else {
            debug!(declaration = %external, "declaration arrival recorded; no task graph is wired");
            continue;
        };
        let task_id = format!("doc-declaration-{}", short_stable_hash(&external));
        let scope = if reading.identity.scope.trim().is_empty() {
            reading.source.doc.clone()
        } else {
            reading.identity.scope.clone()
        };
        let literal = if reading.identity.literal.trim().is_empty() {
            scope.clone()
        } else {
            reading.identity.literal.clone()
        };
        let mut input = serde_json::json!({
            "goal": text,
            "kind": reading.identity.kind,
            "scope": scope,
            "literal": literal,
            "doc": reading.source.doc,
            "touches": [scope],
            "delivers": cog_core::Deliverable::Change.as_str(),
        });
        if let Some(surfaces) = structured_surface(&scope, &literal) {
            input[cog_core::contract::observable_surface::OBSERVABLE_SURFACES_KEY] = surfaces;
        }
        let mut task = cog_core::Task::new(
            task_id,
            cog_core::TaskType::Custom("doc_declaration".into()),
            input,
        );
        task.declare_deliverable(cog_core::DeliverableDeclaration::Stated {
            conclusion: cog_core::Deliverable::Change,
            by: Some("ledger-declare".to_string()),
            via: cog_core::StatementVia::Delivers,
        });
        task = task.with_cells(
            format!(
                "文档 {} 声明的变更（{external}）已在树上成立",
                reading.source.doc
            ),
            format!(
                "文档 {} 已声明这条变更，条目已到达并接手",
                reading.source.doc
            ),
            reading
                .assertion
                .clone()
                .or_else(|| reading.title.clone())
                .unwrap_or_else(|| format!("缺一次使声明 {external} 成立的变更")),
        );
        if let Err(error) = cog_core::submit_triaged_task(
            events,
            orchestrator.as_ref(),
            Some(arrival.as_str()),
            &text,
            task,
            "ledger-declare",
            "document declaration triaged as a task",
        )
        .await
        {
            warn!(declaration = %external, error = %error, "document declaration task did not land");
        }
    }
}

/// The deterministic task a newly read debt row files: a change whose terminal
/// is that the row is paid and gone, whose now names the row and whose gap asks
/// for the repayment.
fn debt_row_task(path: &str, external: &str, row: &str, text: &str) -> cog_core::Task {
    let task_id = format!("debt-row-{}", short_stable_hash(external));
    let first_col = row.split('\t').next().unwrap_or(row).trim();
    let scope = if first_col.contains('/') && !first_col.contains(' ') {
        first_col.to_string()
    } else {
        path.to_string()
    };
    let mut input = serde_json::json!({
        "goal": text,
        "registry_file": path,
        "row": row,
        "scope": scope,
        "literal": row,
        "touches": [scope],
        "delivers": cog_core::Deliverable::Change.as_str(),
    });
    if let Some(surfaces) = structured_surface(&scope, row) {
        input[cog_core::contract::observable_surface::OBSERVABLE_SURFACES_KEY] = surfaces;
    }
    let mut task = cog_core::Task::new(
        task_id,
        cog_core::TaskType::Custom("debt_row".into()),
        input,
    );
    task.declare_deliverable(cog_core::DeliverableDeclaration::Stated {
        conclusion: cog_core::Deliverable::Change,
        by: Some("debt-loop".to_string()),
        via: cog_core::StatementVia::Delivers,
    });
    task = task.with_cells(
        format!("欠账登记表 {path} 里这一行已还清并从登记表消失：{row}"),
        format!("环读到新的欠账行 {external}：{row}"),
        format!("缺一次偿还这条欠账的变更：{row}"),
    );
    task
}

/// Scan the debt registries (`crates/cogneva/debt/*.tsv`) once per pass; every
/// row not yet known is an arrival with deterministic triage.
async fn debt_pass(
    tree: &CheckTree,
    first_seen_rev: Option<&str>,
    events: Option<&Arc<dyn cog_core::EventStore>>,
    orchestrator: Option<&Arc<dyn OrchestratorControl>>,
) {
    let Some(rev) = first_seen_rev else {
        return;
    };
    let files = match tree.files_under(rev, DEBT_REGISTRY_ROOT).await {
        Ok(files) => files,
        Err(why) => {
            debug!(why = %why, "change ledger: debt registry directory could not be listed");
            return;
        }
    };
    for path in files.iter().filter(|path| path.ends_with(".tsv")) {
        let content = match tree.read_file(rev, path).await {
            Ok(content) => content,
            Err(why) => {
                warn!(path = %path, why = %why, "change ledger: a debt registry file could not be read");
                continue;
            }
        };
        for (index, line) in content.lines().enumerate() {
            let row = line.trim();
            if row.is_empty() || row.starts_with('#') {
                continue;
            }
            let external = format!("{path}:{}", index + 1);
            let text = format!("欠账行 {external}：{row}");
            let key = format!("{}:{external}", cog_core::SOURCE_DEBT);
            if let Some(store) = events {
                if matches!(store.event_id_for_idempotency(&key).await, Ok(Some(_))) {
                    continue;
                }
            }
            let mut intent =
                cog_core::IntentRow::new(cog_core::SOURCE_DEBT, "debt-loop", "", &text, None);
            intent.idempotency_key = Some(key);
            let arrival = cog_core::record_arrival(events, intent).await;
            let Some(arrival) = arrival else {
                warn!(row = %external, "debt row arrival did not land; no task is filed without it");
                continue;
            };
            let Some(orchestrator) = orchestrator else {
                continue;
            };
            let task = debt_row_task(path, &external, row, &text);
            if let Err(error) = cog_core::submit_triaged_task(
                events,
                orchestrator.as_ref(),
                Some(arrival.as_str()),
                &text,
                task,
                "debt-loop",
                "debt row triaged as a task",
            )
            .await
            {
                warn!(row = %external, error = %error, "debt row task did not land");
            }
        }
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
    events: Option<&Arc<dyn cog_core::EventStore>>,
    orchestrator: Option<&Arc<dyn OrchestratorControl>>,
) -> Option<&'static str> {
    let (readings, unaimed, refused) = match principle_readings(principles, tree, first_seen_rev)
        .await
    {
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
    // A principle the account says a gate has had to refuse is a violation that
    // asks for a change: it enters through the same arrival and deterministic
    // triage path as every other source, never by a second dispatch door.
    record_principle_violations(events, orchestrator, &refused).await;
    // The other direction of the same door, and it runs whether or not the
    // readings landed: a retirement whose ground has gone is not made any less
    // false by a write that failed, and the next pass would only ask again.
    restore_answered_elsewhere(principles, store).await;
    // Said only for a read that failed: the ledger answered, and what failed was
    // the write into this account.
    None
}

/// A principle violation's words: the slug, how often a gate refused it, where
/// the gate stands, and what change is owed.
fn principle_violation_text(row: &PrincipleRow) -> String {
    format!(
        "原则违反：原则 `{}` 被门拒绝 {} 次{}；需要一次变更让这棵树不再违反它。",
        row.slug,
        row.refusals,
        row.last_refused_at
            .map(|at| format!("（最近一次 {}）", at.to_rfc3339()))
            .unwrap_or_default(),
    )
}

/// The task definition a refused principle files: a change whose terminal is
/// "this tree no longer violates the principle", whose now names the refusal
/// count and whose gap names the missing change.
fn principle_violation_task(row: &PrincipleRow) -> cog_core::Task {
    let scope = row
        .where_red
        .clone()
        .or_else(|| row.host_gate.clone())
        .or_else(|| row.carrier_path.clone())
        .unwrap_or_else(|| format!("principle:{}", row.slug));
    let literal = format!("principle:{} 不再被门拒绝", row.slug);
    let task_id = format!("principle-violation-{}-{}", row.slug, row.refusals);
    let mut input = serde_json::json!({
        "goal": principle_violation_text(row),
        "slug": row.slug,
        "principle": row.lead,
        "carrier_path": row.carrier_path,
        "host_gate": row.host_gate,
        "where_red": row.where_red,
        "refusals": row.refusals,
        "scope": scope,
        "literal": literal,
        "touches": [scope.clone()],
        "delivers": cog_core::Deliverable::Change.as_str(),
    });
    if let Some(surfaces) = structured_surface(&scope, &literal) {
        input[cog_core::contract::observable_surface::OBSERVABLE_SURFACES_KEY] = surfaces;
    }
    let mut task = cog_core::Task::new(
        task_id,
        cog_core::TaskType::Custom("principle_violation".into()),
        input,
    );
    task.declare_deliverable(cog_core::DeliverableDeclaration::Stated {
        conclusion: cog_core::Deliverable::Change,
        by: Some("principle-ledger".to_string()),
        via: cog_core::StatementVia::Delivers,
    });
    task = task.with_cells(
        format!(
            "这棵树不再违反原则 `{}`：它的门不再拒绝任何一次提交",
            row.slug
        ),
        format!(
            "原则账显示 `{}` 被门拒绝 {} 次{}，尚无承接这项改正的任务",
            row.slug,
            row.refusals,
            row.last_refused_at
                .map(|at| format!("（最近一次 {}）", at.to_rfc3339()))
                .unwrap_or_default(),
        ),
        format!("缺一次按原则 `{}` 改正当前违反处的变更", row.slug),
    );
    task
}

/// Record one arrival and deterministic triage per refused principle. The
/// external identity is the slug plus the refusal count, so a pass that sees
/// the same refusal twice writes nothing new while a fresh refusal files again.
async fn record_principle_violations(
    events: Option<&Arc<dyn cog_core::EventStore>>,
    orchestrator: Option<&Arc<dyn OrchestratorControl>>,
    refused: &[PrincipleRow],
) {
    for row in refused.iter().filter(|row| row.refusals > 0) {
        let text = principle_violation_text(row);
        let external = format!("{}:{}", row.slug, row.refusals);
        let key = format!("principle:{external}");
        if let Some(store) = events {
            if matches!(store.event_id_for_idempotency(&key).await, Ok(Some(_))) {
                continue;
            }
        }
        let mut intent = cog_core::IntentRow::new("principle", "principle-ledger", "", &text, None);
        intent.idempotency_key = Some(key);
        let arrival = cog_core::record_arrival(events, intent).await;
        let Some(arrival) = arrival else {
            warn!(principle = %row.slug, "principle violation arrival did not land; no task is filed without it");
            continue;
        };
        match orchestrator {
            Some(orchestrator) => {
                let task = principle_violation_task(row);
                if let Err(error) = cog_core::submit_triaged_task(
                    events,
                    orchestrator.as_ref(),
                    Some(arrival.as_str()),
                    &text,
                    task,
                    "principle-ledger",
                    "principle violation triaged as a change task",
                )
                .await
                {
                    warn!(
                        principle = %row.slug,
                        error = %error,
                        "principle violation arrival recorded but no task was filed"
                    );
                }
            }
            None => {
                debug!(
                    principle = %row.slug,
                    "principle violation arrival recorded; no task graph is wired"
                );
            }
        }
    }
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
) -> Result<(Vec<ChangeReading>, Unaimed, Vec<PrincipleRow>), String> {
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
    let refused_rows = refused.clone();
    let (readings, unaimed) =
        principle_debt_readings(&principle_faces(unpaid, refused), scopes.as_ref());
    Ok((readings, unaimed, refused_rows))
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
    format!("{ACTION}{}", slug_phrase(&row.slug))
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

/// The retirement a row is owed because the registry that declared it has
/// itself been retired: `dev_dependency_edge` rows came from the private
/// code-debt registry, whose declaration no longer exists, and the public
/// crate contract now says a dev-dependency edge onto an unshipped crate is
/// legal. The row keeps its identity and is retired with a reason instead of
/// being deleted; a later measurement never needs to look at it again.
fn retired_declarer_reason(identity: &ChangeIdentity) -> Option<RetireReason> {
    (identity.kind == DEV_DEPENDENCY_EDGE_KIND).then_some(RetireReason::DeclarerRetired)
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
        if let Some(reason) = retired_declarer_reason(&row.identity) {
            let retirement = ChangeMeasurement::retired(row.identity.clone(), reason);
            match store.apply_measurement(&retirement).await {
                Ok(()) => {
                    retired += 1;
                    unsettled.remove(&row.identity);
                    warn!(
                        change = %row.identity,
                        reason = reason.as_str(),
                        "change ledger: the registry that declared this row was retired, so the                          row is retired by identity"
                    );
                }
                Err(e) => warn!(
                    change = %row.identity,
                    reason = reason.as_str(),
                    error = %e,
                    "change ledger: the row's declaring registry is retired and the row could                      not be retired, so it stays outstanding"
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
        if let Some(reason) = retired_declarer_reason(&row.identity) {
            let retirement = ChangeMeasurement::retired(row.identity.clone(), reason);
            match store.apply_measurement(&retirement).await {
                Ok(()) => {
                    pass.retired += 1;
                    unsettled.remove(&row.identity);
                    warn!(
                        change = %row.identity,
                        reason = reason.as_str(),
                        "change ledger: the registry that declared this row was retired, so the                          row is retired by identity"
                    );
                }
                Err(e) => warn!(
                    change = %row.identity,
                    reason = reason.as_str(),
                    error = %e,
                    "change ledger: the row's declaring registry is retired and the row could                      not be retired, so it stays outstanding"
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
            let scope_present = match tree.scope_present(snapshot, &row.identity).await {
                Ok(present) => Some(present),
                Err(why) => {
                    debug!(
                        why = %why,
                        "change ledger: whether the scope is still present could not be read; the row stays owed and carries its unsettled reason"
                    );
                    None
                }
            };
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
    // `None` when the task graph could not be read: the task row is the only
    // edge from a landing to a change, so no row's delivery is answerable and
    // each is counted as unmeasured rather than left reading as never delivered.
    delivered: Option<&HashMap<ChangeIdentity, String>>,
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
        let rev = match delivered {
            Some(landed) => landed.get(&row.identity).map(String::as_str),
            None => {
                // The task row is the only edge, and the graph holding it could
                // not be read: whether this change was delivered is unmeasured,
                // not "no".
                stamped.unmeasured += 1;
                None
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
            "change ledger: the task graph could not be read, so whether a landing delivered \
             these owed changes went unmeasured this pass; a later pass that reads the task \
             rows stamps them from the same sliding window"
        );
    }
    stamped
}

/// What one pass of the delivery stamp managed to say.
#[derive(Default, Debug, PartialEq, Eq)]
struct Stamped {
    /// Deliveries a commit on the line names, written to the account.
    recorded: usize,
    /// Owed rows whose delivery went unmeasured, in a pass that could not read
    /// the task graph: the graph may hold the task that carried them.
    unmeasured: usize,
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
// One cell of the account's reading per parameter: the counts come from
// different sources and a struct would only move the same list elsewhere.
#[allow(clippy::too_many_arguments)]
async fn publish_account_cells(
    metrics: Option<&Arc<dyn MetricsBackend>>,
    pending: Option<u64>,
    unmeasurable: u64,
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
            DispatchReadout::Pending => {
                let Some(pending) = pending else {
                    continue;
                };
                pending
            }
            DispatchReadout::Unmeasurable => unmeasurable,
            DispatchReadout::LedgerPending => {
                let Some(pending) = pending else {
                    continue;
                };
                pending + unmeasurable
            }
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

/// Publish what the account holds, once per pass.
///
/// These are the account's own numbers, read after the pass acted: the owed set
/// by band, the census by state, the demand closure, what is holding the line,
/// the landing window, and the write windows. The pass's own two numbers -- rows
/// owed and rows it could not settle -- are passed in because they are what this
/// pass read, not a second read of the account.
///
/// A store that cannot answer publishes nothing for that family rather than a
/// zero: a zero says the account owes nothing in a state nobody managed to read,
/// which is the one answer that stops anybody from asking again.
async fn publish_account_readings(
    store: &dyn ChangeLedgerStore,
    orchestrator: Option<&dyn OrchestratorControl>,
    metrics: Option<&Arc<dyn MetricsBackend>>,
    unmeasurable: usize,
    // The window's reading, or `None` when the window could not be read.
    commits: Option<CommitWindow>,
    // The firing alerts this pass could read, or `None` when nobody could look.
    alerts: Option<&[cog_core::PersistedAlert]>,
    events: Option<&Arc<dyn cog_core::EventStore>>,
) {
    let census = match store.census().await {
        Ok(counts) => Some(counts),
        Err(e) => {
            warn!(
                error = %e,
                "change ledger: the account's census could not be read, so this pass publishes \
                 no state or pending cell"
            );
            None
        }
    };
    let pending = census.as_ref().map(|counts| {
        counts
            .iter()
            .filter(|(state, _)| state.is_outstanding())
            .map(|(_, count)| *count)
            .sum::<u64>()
    });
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
    // `None` covers both "this store cannot answer" and "the read failed", and
    // both publish nothing rather than a zero -- a demand count of zero and a
    // demand count nobody took read identically on the panel, and it is the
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
    match store.blocking_holders().await {
        Ok(Some(holders)) if !holders.is_empty() => {
            // No cap: the line names every holder. The count above already says
            // how many there are, and a truncated list reads as the whole set to
            // a reader who does not subtract the remainder.
            let named: Vec<String> = holders
                .iter()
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
    publish_account_cells(
        metrics,
        pending,
        unmeasurable as u64,
        owed.as_deref(),
        census.as_deref(),
        demand,
        blocking,
        commits,
    )
    .await;
    // The same account, grouped by the face its documents named. A face is a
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
    if let Some(orchestrator) = orchestrator {
        // The census says where the account's headings stand; these are the
        // two questions it can answer with an action. Asked from the pass that
        // holds the seat and has just read the census, so the finding and the
        // ask come from one reading rather than from two that can disagree.
        let alert_pile = alerts.map(|alerts| crate::face_lifecycle::alert_pile(alerts, Utc::now()));
        crate::face_lifecycle::dispatch_face_lifecycle(
            orchestrator,
            blocks.as_deref(),
            alert_pile.as_ref(),
            Utc::now(),
            events,
        )
        .await;
    }
    // The write windows are read once per pass: the face that owes them has no
    // other producer. A store with no window table, and a read that failed,
    // both publish nothing -- what the face must never see is "no window is
    // approved" standing in for "nobody looked".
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
    use cog_core::contract::llm::UpstreamFailure;
    use cog_core::{
        ChangeIdentity, ChangeLedgerEvent, DispatchState, LiveRevisionGap, PoolWait, SFError,
        SFResult, Task, TaskStatus, TaskType,
    };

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

    /// A principle ledger row, with only the columns this intake reads set.
    fn principle_row(
        slug: &str,
        check_kind: Option<PrincipleCheckKind>,
        lead: Option<&str>,
    ) -> PrincipleRow {
        PrincipleRow {
            slug: slug.to_string(),
            themes: Vec::new(),
            applies_to_paths: Vec::new(),
            cross_cutting: false,
            lead: lead.map(str::to_string),
            body: None,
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

    /// A dev-dependency-edge row was declared by a registry that has since been
    /// retired, and the public crate contract says those edges are legal. The
    /// pass retires it by identity with its own reason; no look at the tree is
    /// asked, because no look can answer a demand whose declarer is gone.
    #[tokio::test]
    async fn a_dev_dependency_edge_row_is_retired_by_its_retired_declarer() {
        let dir = repo_holding(&[(
            "crates/cog-agent/Cargo.toml",
            "[dev-dependencies]\ncog-test-support = { path = \"../cog-test-support\" }\n",
        )]);
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let store = FakeLedger {
            rows: vec![ChangeLedgerRow {
                identity: ChangeIdentity::new(
                    DEV_DEPENDENCY_EDGE_KIND,
                    "crates/cog-agent/Cargo.toml",
                    "cog-test-support",
                ),
                ..row(ChangeState::Pending, None)
            }],
            ..Default::default()
        };
        let mut unsettled = HashMap::new();

        measure_pass(&store, &tree, &mut unsettled, &[], None).await;

        let measurements = store.measurements();
        assert_eq!(measurements.len(), 1, "{measurements:?}");
        assert_eq!(
            measurements[0].state,
            ChangeState::Pending,
            "a retirement keeps the row in the account, it does not land it"
        );
        assert_eq!(
            measurements[0].retire_reason,
            Some(RetireReason::DeclarerRetired),
            "the row is retired by the reason that its declaring registry is gone"
        );
        assert!(unsettled.is_empty(), "a retired row is not left waiting");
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
            let visible = title
                .strip_prefix("Gate: ")
                .expect("the title names the work")
                .trim_end();
            // The row is the account's reading, not the ledger row it was read
            // off; its identity carries the slug the goal was derived from.
            let slug = row
                .identity
                .literal
                .strip_prefix(PRINCIPLE_DECLARATION_PREFIX)
                .expect("the identity literal is the declaration");
            let phrase = slug_phrase(slug);
            assert_eq!(
                phrase, visible,
                "the title is the rule's whole phrase: {title}"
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
        /// 读图的那几条这一拍都问不上来：一个读不出来的 store 的形状。
        fn forgetting_the_graph(mut self) -> Self {
            self.graph_unreadable = true;
            self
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

    /// 那一次读本身：读失败交 `None`，没有目标通路交 `Some(空)`。
    ///
    /// 两件事在折叠读里是一个答案，而这一个答案让被批次带过的每条欠账都读成
    /// 「从没交付」。
    #[tokio::test]
    async fn a_graph_that_cannot_be_read_is_not_a_graph_with_no_tasks() {
        let no_goal_path = deliveries_by_change(None, &HashMap::new()).await;
        assert_eq!(
            no_goal_path,
            Some(HashMap::new()),
            "没有目标通路时确实没有任务，这是读数不是读失败"
        );
        let unreadable: Arc<dyn OrchestratorControl> =
            Arc::new(FakeGraph::default().forgetting_the_graph());
        assert!(
            deliveries_by_change(Some(&unreadable), &HashMap::new())
                .await
                .is_none(),
            "读不到图不能答成「一条任务都没有」"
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
        let metrics: Arc<dyn MetricsBackend> =
            Arc::new(cog_test_support::MemoryMetricsBackend::new());
        publish_account_cells(Some(&metrics), None, 0, None, None, None, None, None).await;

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
                && name != "blocking_rows"
                && name != "held_landings"
                && name != "block_conflicts"),
            "no band, census, demand or blocking cell is written when the count failed: \
             {names:?}"
        );
        assert!(
            !names.iter().any(|name| name == "pending"),
            "the pending count is not known, so it is not published: {names:?}"
        );
        assert!(
            names.iter().any(|name| name == "unmeasurable"),
            "the pass's own count is still published: {names:?}"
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

    #[test]
    fn the_diff_reader_drops_blank_added_lines() {
        let diff = "\
diff --git a/x.rs b/x.rs
--- a/x.rs
+++ b/x.rs
@@ -1,0 +1,2 @@
+
+pub fn keeper() {}
";
        let lines = written_lines_in_diff(diff);
        assert_eq!(
            lines
                .iter()
                .map(|(_, line)| line.as_str())
                .collect::<Vec<_>>(),
            vec!["pub fn keeper() {}"],
            "an empty added line cannot identify a change and must not become a candidate"
        );
    }

    /// A line many files hold names no single place; a line only one file
    /// holds still names its change without any length floor.
    #[tokio::test]
    async fn a_line_shared_by_another_file_does_not_name_the_change() {
        let (dir, bare, work) = scratch_repo();
        let work_path = std::path::Path::new(&work);
        std::fs::create_dir_all(work_path.join("crates/thing")).expect("the fixture directory");
        std::fs::write(
            work_path.join("crates/thing/a.rs"),
            "pub fn a() {\n    let shared_marker = 40;\n}\n",
        )
        .expect("the first fixture file");
        std::fs::write(
            work_path.join("crates/thing/b.rs"),
            "pub fn b() {\n    let shared_marker = 41;\n}\n",
        )
        .expect("the second fixture file");
        commit_all(&bare, &work, "two files share a line");

        std::fs::write(
            work_path.join("crates/thing/a.rs"),
            "pub fn a() {\n    let shared_marker = 41;\n}\n",
        )
        .expect("rewrite a to the shared line");
        let shared = commit_all(&bare, &work, "write a shared line");

        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let at = tree.rev().await.expect("the fixture resolves");
        assert_eq!(
            declaration_form(&tree, &at, &shared).await.unwrap(),
            Err(NO_JUDGEABLE_FORM),
            "a literal that another file also holds cannot identify this change"
        );

        std::fs::write(
            work_path.join("crates/thing/a.rs"),
            "pub fn a() {\n    let x = 7;\n}\n",
        )
        .expect("rewrite a to a unique short line");
        let unique = commit_all(&bare, &work, "write a unique short line");
        let at = tree
            .rev()
            .await
            .expect("the tree now holds the unique commit");
        assert_eq!(
            declaration_form(&tree, &at, &unique).await.unwrap(),
            Ok(DeclarationForm::Grep {
                scope: "crates/thing/a.rs".to_string(),
                literal: "let x = 7;".to_string(),
            }),
            "a short literal only this file holds names the change without a length floor"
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
    /// A task row carrying these changes, in the shape the generation path
    /// files one: the task id is assigned when the row is defined, and the row
    /// names every change it carries.
    fn task_for(rows: &[ChangeLedgerRow]) -> Task {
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
        // The trailer is parsed up to the first space, so the id has to be one
        // word; the identity's own rendering keeps the shape a reader can follow.
        let slug: String = rows[0]
            .identity
            .as_key()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        Task::new(
            format!("task-{slug}"),
            TaskType::Custom(cog_core::EVOLUTION_MODE_GENERATE_CHANGE.into()),
            serde_json::json!({
                (cog_core::INPUT_CHANGE_IDENTITY): identities[0].clone(),
                (cog_core::INPUT_CHANGE_IDENTITIES): identities,
            }),
        )
    }

    /// The delivery is stamped for a row that is still owed, from the commit
    /// log and the task row -- and it is stamped *before* the measurement can
    /// settle the row, which is the only order that catches a change whose
    /// diff and whose check arrive in the same revision.
    #[tokio::test]
    async fn a_delivery_is_stamped_before_the_measurement_can_settle_the_row() {
        let pending = pending_row("file");
        let task = task_for(std::slice::from_ref(&pending));
        let id = task.id.clone();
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
            "the fixture's commit has to name the task the row is filed under"
        );

        let delivered =
            crate::task_landing::landed_by_change(std::slice::from_ref(&task), &deliveries);
        // The pass's own order: stamp, then measure.
        stamp_deliveries(&fake, Some(&delivered)).await;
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

    /// 读不到任务图时，一条都盖不了：任务行是落库与变更之间唯一的一条边，
    /// 图没读到，这些欠账就记成「没量出来」，不记成「没交付」。
    ///
    /// 折叠读在这里的代价是它们永远读作「从没交付」：留在欠账集里，下一趟
    /// 再被交出去一次，而库里其实已经有一笔跑完的活。
    #[tokio::test]
    async fn a_change_whose_task_graph_cannot_be_read_is_unmeasured_not_undelivered() {
        let anchor = pending_row("file");
        let behind = ChangeLedgerRow {
            identity: ChangeIdentity::new("grep", "file", "fn other"),
            ..pending_row("file")
        };
        let batch = task_for(&[anchor.clone(), behind.clone()]);
        let mut deliveries = HashMap::new();
        deliveries.insert(batch.id.clone(), "rev-1".to_string());
        let fake = FakeLedger {
            rows: vec![anchor.clone(), behind.clone()],
            ..Default::default()
        };
        let delivered =
            crate::task_landing::landed_by_change(std::slice::from_ref(&batch), &deliveries);

        let stamped = stamp_deliveries(&fake, None).await;
        assert_eq!(
            stamped.unmeasured, 2,
            "图没读到，两条都说不出来：{stamped:?}"
        );
        assert_eq!(
            fake.deliveries(),
            Vec::new(),
            "不知道是哪条任务带过它们，就不能盖：{:?}",
            fake.deliveries()
        );

        // The same pass with the task graph read: both rows are reachable
        // through the task, so both are stamped and nothing is left unmeasured.
        // A test that only asserted the `None` half would stay green if the
        // task edge stopped working altogether.
        let stamped = stamp_deliveries(&fake, Some(&delivered)).await;
        assert_eq!(stamped.unmeasured, 0, "{:?}", fake.deliveries());
        assert!(stamped.recorded >= 1, "{:?}", fake.deliveries());
        assert!(
            fake.deliveries()
                .contains(&(behind.identity.clone(), "rev-1".to_string())),
            "任务带过的那一条要能被盖到：{:?}",
            fake.deliveries()
        );
    }

    #[test]
    fn a_refused_principle_files_a_change_task_with_scope_and_literal() {
        let row = PrincipleRow {
            slug: "feedback_x".into(),
            themes: Vec::new(),
            applies_to_paths: Vec::new(),
            cross_cutting: false,
            lead: Some("一条被拒绝的原则".into()),
            body: None,
            carrier_path: Some("memory/feedback_x.md".into()),
            carrier_sha256: None,
            host_gate: None,
            where_red: Some("crates/x/tests/y.rs".into()),
            platform_gate: None,
            check_kind: Some(PrincipleCheckKind::Tree),
            priority: ChangePriority::Unstated,
            state: Some(cog_core::PrincipleState::Enforced),
            refusals: 3,
            last_refused_at: None,
            first_seen_at: chrono::Utc::now(),
            measured_at: None,
            measured_rev: None,
        };
        let task = principle_violation_task(&row);
        assert_eq!(task.deliverable(), cog_core::Deliverable::Change);
        assert_eq!(task.input["scope"], "crates/x/tests/y.rs");
        assert!(task.input["literal"]
            .as_str()
            .unwrap()
            .contains("feedback_x"));
        assert!(task.terminal.contains("feedback_x"));
        assert!(task.gap.contains("feedback_x"));
        assert!(!task.now.trim().is_empty());
        assert!(principle_violation_text(&row).contains("3"));
    }

    #[derive(Default)]
    struct IntentRecorder {
        rows: std::sync::Mutex<Vec<cog_core::FactEvent>>,
        keys: std::sync::Mutex<HashMap<String, String>>,
    }

    #[async_trait::async_trait]
    impl cog_core::EventStore for IntentRecorder {
        fn writer(&self) -> &str {
            "test"
        }
        fn next_event_id(&self) -> String {
            format!("01EVENT{:017}", self.rows.lock().unwrap().len())
        }
        async fn append(&self, event: cog_core::FactEvent) -> SFResult<()> {
            if let cog_core::EventPayload::IntentRecorded(row) = &event.payload {
                if let Some(key) = row.idempotency_key.clone() {
                    self.keys
                        .lock()
                        .unwrap()
                        .insert(key, event.event_id.clone().unwrap_or_default());
                }
            }
            self.rows.lock().unwrap().push(event);
            Ok(())
        }
        async fn event_id_for_idempotency(&self, key: &str) -> SFResult<Option<String>> {
            Ok(self.keys.lock().unwrap().get(key).cloned())
        }
    }

    #[tokio::test]
    async fn a_document_declaration_files_one_arrival_triage_and_change_task() {
        let recorder = std::sync::Arc::new(IntentRecorder::default());
        let events: std::sync::Arc<dyn cog_core::EventStore> = recorder.clone();
        let graph_impl = std::sync::Arc::new(FakeGraph::default());
        let graph: std::sync::Arc<dyn OrchestratorControl> = graph_impl.clone();
        let reading = ChangeReading {
            identity: ChangeIdentity::new("grep", "crates/x", "fn gone"),
            title: Some("删掉旧函数".into()),
            assertion: Some("crates/x 里不再有 fn gone".into()),
            source: ChangeSource {
                doc: "specs/x.md".into(),
                verdict: None,
                priority: ChangePriority::Unstated,
                block: ChangeBlock::NONE,
            },
        };
        file_declaration_intents(Some(&events), Some(&graph), std::slice::from_ref(&reading)).await;
        let tasks = graph_impl.handed.lock().unwrap().clone();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].deliverable(), cog_core::Deliverable::Change);
        assert_eq!(tasks[0].input["scope"], "crates/x");
        assert_eq!(tasks[0].input["literal"], "fn gone");
        let kinds: Vec<&str> = recorder
            .rows
            .lock()
            .unwrap()
            .iter()
            .map(|event| event.payload.kind())
            .collect();
        assert!(kinds.contains(&"intent_received"));
        assert!(kinds.contains(&"intent_triaged"));
        // Replaying the same declaration writes no second arrival or task.
        let before = recorder.rows.lock().unwrap().len();
        file_declaration_intents(Some(&events), Some(&graph), std::slice::from_ref(&reading)).await;
        assert_eq!(recorder.rows.lock().unwrap().len(), before);
        assert_eq!(graph_impl.handed.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_debt_row_task_keeps_the_cells_its_builder_stated() {
        let debt = debt_row_task(
            "crates/cogneva/debt/dependency-edges.tsv",
            "crates/cogneva/debt/dependency-edges.tsv:3",
            "crates/cog-a/src/lib.rs\tsomething\telse",
            "欠账行 crates/cogneva/debt/dependency-edges.tsv:3：...",
        );
        assert!(
            !debt.terminal.is_empty(),
            "the debt task dropped its terminal cell"
        );
        assert!(!debt.now.is_empty(), "the debt task dropped its now cell");
        assert!(!debt.gap.is_empty(), "the debt task dropped its gap cell");
    }

    #[test]
    fn a_completed_task_without_a_verdict_is_reopened_not_counted_landed() {
        let mut task = cog_core::Task::new(
            "legacy-complete",
            cog_core::TaskType::Custom("work".into()),
            serde_json::json!({}),
        )
        .with_cells("done", "was not done", "");
        task.status = cog_core::TaskStatus::Completed;
        assert!(reopen_unverified_completed_task(&mut task));
        assert_eq!(task.status, cog_core::TaskStatus::Pending);
        assert!(!task.gap.is_empty());
        task.status = cog_core::TaskStatus::Completed;
        task.result = Some(serde_json::json!({
            "completion_review": {"task_id": "legacy-complete", "ok": true}
        }));
        assert!(!reopen_unverified_completed_task(&mut task));
    }

    #[test]
    fn a_task_projects_to_one_ledger_row_keyed_by_its_task_id() {
        use cog_core::contract::change_ledger::ChangeState;
        let mut task = cog_core::Task::new(
            "task-gap-1",
            cog_core::TaskType::Custom("work".into()),
            serde_json::json!({}),
        )
        .with_cells("done", "not yet", "missing piece");
        let pending = task_projection_measurement(&task).expect("cells produce a projection");
        assert_eq!(pending.identity.task_id.as_deref(), Some("task-gap-1"));
        assert_eq!(pending.state, ChangeState::Pending);
        assert_eq!(pending.observation.as_deref(), Some("missing piece"));

        task.gap.clear();
        task.status = cog_core::TaskStatus::Completed;
        assert_eq!(
            task_projection_measurement(&task).unwrap().state,
            ChangeState::Pending,
            "completed without a passing completion verdict is not landed"
        );
        task.result = Some(serde_json::json!({
            "completion_review": {"task_id": "task-gap-1", "ok": true}
        }));
        assert_eq!(
            task_projection_measurement(&task).unwrap().state,
            ChangeState::Landed
        );
    }

    #[test]
    fn a_baseline_move_marks_only_tasks_whose_surface_it_touched() {
        let surface_task = |id: &str, selector: &str| {
            let mut task = cog_core::Task::new(
                id,
                cog_core::TaskType::Custom("work".into()),
                serde_json::json!({
                    "scope": selector,
                    "observable_surfaces": [{
                        "kind": "code_tree",
                        "selector": selector,
                        "adapter": "git_diff"
                    }]
                }),
            );
            task.result = Some(serde_json::json!({
                "completion_review": {"task_id": id, "verdict": "pass"}
            }));
            task
        };
        let moved = surface_task("a", "crates/x/src/lib.rs");
        let other = surface_task("b", "crates/y/src/lib.rs");
        let mut uncached = surface_task("c", "crates/x/src/lib.rs");
        uncached.result = None;
        let mut done = surface_task("d", "crates/x/src/lib.rs");
        done.status = cog_core::TaskStatus::Completed;
        let invalidated = tasks_invalidated_by_baseline_move(
            vec![moved, other, uncached, done],
            &["crates/x/src/lib.rs".to_string()],
        );
        assert_eq!(invalidated.len(), 1);
        assert_eq!(invalidated[0].id, "a");
        assert_eq!(
            invalidated[0].input["baseline_changed_paths"],
            serde_json::json!(["crates/x/src/lib.rs"])
        );
        assert!(tasks_invalidated_by_baseline_move(
            vec![surface_task("a", "crates/x/src/lib.rs")],
            &[],
        )
        .is_empty());
    }

    #[test]
    fn a_debt_row_files_a_change_task_with_its_registry_scope() {
        let task = debt_row_task(
            "crates/cogneva/debt/dependency-edges.tsv",
            "crates/cogneva/debt/dependency-edges.tsv:3",
            "crates/a\tcrates/b\twhy",
            "欠账行 crates/cogneva/debt/dependency-edges.tsv:3：crates/a\tcrates/b\twhy",
        );
        assert_eq!(task.deliverable(), cog_core::Deliverable::Change);
        assert_eq!(
            task.input["registry_file"],
            "crates/cogneva/debt/dependency-edges.tsv"
        );
        assert_eq!(task.input["scope"], "crates/a");
        assert!(task.terminal.contains("dependency-edges.tsv"));
        assert!(task.gap.contains("crates/a"));
    }
}
