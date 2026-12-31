//! principle: feedback_a_word_boundary_only_applies_where_both_ends_are_word_characters
//! principle: feedback_the_pending_split_reads_only_two_kinds_so_the_absence_rows_are_never_measured
//! Measuring a change's own check against the project's tree.
//!
//! A ledger row names an artifact as a kind, a scope and a literal, and the state
//! it carries is where a look at the tree found that artifact. This module is the
//! look. Nothing here decides what a change wants -- the identity arrived through
//! the intake and is data -- and nothing here writes a row: it answers one
//! question per identity and hands the answer back to the loop that owns the
//! account.
//!
//! The tree is read out of the project's git repository, not out of a working
//! copy. A running deployment has no checkout of its own source: the image it
//! runs carries the binary and the migrations, not `crates/`. What it does have
//! is the repository the platform builds from, mounted read-only, and git answers
//! both questions this needs against a commit in it -- whether a path is present,
//! and whether a literal occurs under a path -- without a worktree and without
//! writing anything.
//!
//! Three outcomes, and the third one is the point. A check can find the artifact,
//! find it missing, or not be able to speak at all. That last case is not
//! "missing". A check whose literal is written both as "this must be gone" and as
//! "I searched and found nothing" does not distinguish the two; a scope naming a
//! directory this project does not have at all is a check about some other tree;
//! and a check whose literal is empty names nothing to look for. Reporting any of
//! them as "not there" would be inventing a verdict, so they come back as
//! [`CheckOutcome::Unsettled`], carrying both a reason from a closed set and the
//! detail, and the caller leaves those rows' states alone.

use std::collections::HashSet;
use std::path::PathBuf;

use cog_core::{ChangeIdentity, ChangeState};

/// Where the platform's own deployment mounts the repository it builds from.
///
/// A default rather than a constant: the mount point is a fact about a
/// deployment's filesystem, so a deployment that puts it elsewhere says so
/// through [`TREE_REPO_ENV`] instead of living with the wrong one.
pub const DEFAULT_TREE_REPO: &str = cog_core::paths::TREE_REPO;

/// The revision a check is measured against when the deployment names none.
///
/// The mainline, because a change is landed when the project's own line of
/// development carries it; whether that revision is also the one running is a
/// different question, with a different reading.
pub const DEFAULT_TREE_REF: &str = "main";

/// Environment key naming the repository the tree is read out of.
pub const TREE_REPO_ENV: &str = "COGNEVA_CHANGE_LEDGER_TREE_REPO";

/// Environment key naming the revision checks are measured against.
pub const TREE_REF_ENV: &str = "COGNEVA_CHANGE_LEDGER_TREE_REF";

/// The kinds whose check is a demand that something be gone.
///
/// Three names and one predicate: what each of them asks for is the absence of
/// an artifact, so all three are judged by the same mirror of `grep` (see
/// [`CheckTree::judge_absence`]). They are kept as three kinds rather than merged
/// into one because the work behind them is different -- a production
/// dependency, a test-time one, and a core module owed a move -- and a census
/// that merged them could not say which of the three stopped moving.
///
/// The names are the reading's. The project's own debt registries carry them as
/// a column, so a kind renamed there is a kind renamed here, and rows already in
/// the account under the old name would be a second population nothing measures.
pub const DEPENDENCY_EDGE_KIND: &str = "dependency_edge";

/// The test-time edge of the pair above: a dependency reachable from a crate's
/// tests rather than from the crate itself.
pub const DEV_DEPENDENCY_EDGE_KIND: &str = "dev_dependency_edge";

/// A module of the core's source root owed a move out of it.
pub const MODULE_RELOCATION_KIND: &str = "module_relocation";

/// The three absence kinds, for a reader that has to enumerate them.
///
/// Built from the three above rather than written out again: a list that
/// repeated the names would be a second place to change one and a way for the
/// judge to stop covering a kind the registries still carry.
pub const ABSENCE_KINDS: [&str; 3] = [
    DEPENDENCY_EDGE_KIND,
    DEV_DEPENDENCY_EDGE_KIND,
    MODULE_RELOCATION_KIND,
];

/// The check written by hand to demand that a literal be present.
pub const GREP_KIND: &str = "grep";

/// The check written by hand to demand that a path be present.
pub const EXISTS_KIND: &str = "exists";

/// The check written by hand to demand that something be gone.
///
/// The free-standing mirror of [`GREP_KIND`] and [`EXISTS_KIND`], and a name of
/// its own rather than a reuse of `absent`/`missing`: those two were written by
/// hand to mean both this demand and the evidence of an empty search, and no look
/// at the tree can tell the two apart. Splitting the demand out under its own
/// name is what keeps the evidence from reading as a demand -- a line recording
/// "I searched and found nothing" would otherwise land the row the moment the
/// artifact was gone, which is the opposite of what such a line records, and it
/// would land the whole backlog of things not yet built in one pass.
///
/// An empty literal degrades to the path itself (see [`CheckTree::judge_absence`]),
/// so this one kind carries both the inverse of [`GREP_KIND`] and the inverse of
/// [`EXISTS_KIND`].
pub const GONE_KIND: &str = "gone";

/// Every kind the judge can answer, for a reader that has to enumerate them.
///
/// The vocabulary is this list, [`RETIRED_KINDS`] and [`kind_direction`] and
/// nothing else: a kind's membership here is what makes a declaration under it
/// measurable, and the direction beside it is what makes the name mean one
/// thing. Those three are written down once, next to the dispatch arms that
/// answer them, so "which kinds exist" and "what does this kind ask for" cannot
/// drift from the code that runs.
///
/// The intake is the other side and is not tied to this mechanically -- it lives
/// in the private repository that feeds this account and cannot read it. A kind
/// the intake accepts but this does not name is a row nothing will ever measure:
/// it reads as outstanding for good. That gap is real and is not papered over by
/// a list kept in a file both sides could edit.
pub const JUDGEABLE_KINDS: [&str; 6] = [
    GREP_KIND,
    EXISTS_KIND,
    GONE_KIND,
    ABSENCE_KINDS[0],
    ABSENCE_KINDS[1],
    ABSENCE_KINDS[2],
];

/// The kinds no predicate answers, kept as names so a gate can compare them.
///
/// Retired, not deleted: a row already in the account under one of these names
/// still has to be nameable in order to be retired, so the name is still part of
/// the vocabulary even though no declaration may carry it. Written once here
/// because the judge's dispatch arm and the vocabulary gate both have to agree
/// on which names those are, and a literal spelled out at each would be two
/// places to change one thing.
pub const RETIRED_KINDS: [&str; 2] = ["absent", "missing"];

/// Which way a kind's check points.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KindDirection {
    /// The criterion demands the thing be there: this literal, this path.
    Present,
    /// The criterion demands the thing be gone.
    Absent,
    /// The name reads both ways, which is exactly why it cannot be a criterion.
    Ambiguous,
}

/// What a kind asks for, by name.
///
/// This used to be implied by the kind's spelling, and two names wrote two
/// directions into one word: `absent`/`missing` mean both "make it disappear"
/// and "I searched and found nothing". A row carrying one of them cannot be
/// told apart in the tree -- so it may take an *evidence* line for a criterion
/// and land a whole backlog of things not yet built in one pass, or it may sit
/// at `undecided` for good. Splitting the demand out under [`GONE_KIND`] is what
/// keeps the evidence from reading as a demand; these two names stay nameable
/// only so rows already in the account can be retired, which is why they answer
/// [`KindDirection::Ambiguous`] and why the answer is the reason rather than a
/// leftover.
///
/// `None` means the name is not in the vocabulary at all -- the judge has no
/// predicate for it and no retirement either, so a declaration under it would be
/// stored and never settled.
pub fn kind_direction(kind: &str) -> Option<KindDirection> {
    match kind {
        GREP_KIND | EXISTS_KIND => Some(KindDirection::Present),
        GONE_KIND => Some(KindDirection::Absent),
        named if ABSENCE_KINDS.contains(&named) => Some(KindDirection::Absent),
        named if RETIRED_KINDS.contains(&named) => Some(KindDirection::Ambiguous),
        _ => None,
    }
}

/// Why a declaration names something no look at the tree can settle.
///
/// Each arm is a way a row would be filed and then sit at `undecided` for good.
/// The judge already answers most of these shapes by saying it could not
/// measure; refusing them at the write point is what keeps that answer from
/// being written down as a debt in the first place -- where the author is still
/// there to be told which line refused it, and where the row would otherwise
/// read to every later reader as outstanding work nobody can do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeclarationRefusal {
    /// A kind outside the vocabulary: no predicate and no retirement either.
    UnknownKind(String),
    /// A name the judge retires: it meant two opposite demands at once, so no
    /// look at the tree can tell them apart. `gone` is the demand it was split
    /// into.
    RetiredKind(String),
    /// An absolute path, a path with whitespace in it, or one carrying `..`:
    /// this tree cannot hold it, so the check would name a place nothing
    /// measures.
    ScopeNotInTree(String),
    /// A `grep` with nothing to look for.
    LiteralBlank,
    /// A literal carrying the separator a finding is split on: it is a finding
    /// written out, not a fragment of this tree.
    LiteralIsARendering(String),
}

impl DeclarationRefusal {
    /// The machine-readable name, for the answer the author gets back.
    pub fn code(&self) -> &'static str {
        match self {
            Self::UnknownKind(_) => "unknown_kind",
            Self::RetiredKind(_) => "retired_kind",
            Self::ScopeNotInTree(_) => "scope_outside_tree",
            Self::LiteralBlank => "literal_blank",
            Self::LiteralIsARendering(_) => "literal_is_a_rendering",
        }
    }

    /// What to tell the author, naming the line that refused it.
    ///
    /// A refusal that only says "no" is one the author retries around; each arm
    /// here says which line it is and what to write instead, because the person
    /// reading it is the one who can still fix the declaration.
    pub fn reason(&self) -> String {
        match self {
            Self::UnknownKind(kind) => format!(
                "账上没有 {kind:?} 这一种判据：能判的是 {}。换一个，或者先让它成为一种判据——\
                 一种判不了的判据进账，只会是一条永远量不出来的欠债。",
                JUDGEABLE_KINDS.join("、")
            ),
            Self::RetiredKind(kind) => format!(
                "{kind:?} 不再是一种判据：它同时写着「让它消失」和「我搜了，没有」，\
                 看树分不出是哪一句。要它消失用 {GONE_KIND:?}。"
            ),
            Self::ScopeNotInTree(scope) => format!(
                "{scope:?} 不是这棵树能有的路径：绝对路径、带空白的路径、带 `..` 的路径\
                 都在树外，而账查的是树，树外的东西没人量得到。写相对树根的路径。"
            ),
            Self::LiteralBlank => format!(
                "{GREP_KIND:?} 没有说要找什么。一条不指向任何文字的检查，\
                 谁也判不了它落没落地。"
            ),
            Self::LiteralIsARendering(literal) => format!(
                "{literal:?} 是一句判词，不是树上的片段：它带着判词的分隔符。\
                 把要在文件里找到的那段原文写进 literal。"
            ),
        }
    }
}

/// The identity a declaration earns, once the judge can answer it.
///
/// Pure, so every write point can call it before anything is stored: the
/// conversation tools, a self-change proposal, and any later intake share this
/// one rule instead of each keeping a copy that would drift from the vocabulary
/// above it. It checks what can be answered without a revision -- the kind, the
/// shape of the scope, the literal -- and leaves whether a path exists at a
/// given revision to the judge, which is the only side that reads the tree.
pub fn measurable_identity(
    kind: &str,
    scope: &str,
    literal: &str,
) -> Result<ChangeIdentity, DeclarationRefusal> {
    match kind_direction(kind) {
        None => return Err(DeclarationRefusal::UnknownKind(kind.to_string())),
        Some(KindDirection::Ambiguous) => {
            return Err(DeclarationRefusal::RetiredKind(kind.to_string()))
        }
        Some(_) => {}
    }
    // The same shapes [`Snapshot::could_hold`] refuses, minus the top-level
    // segment: whether a revision has that directory is a question only the tree
    // can answer, and it stays with the judge.
    let path = scope.strip_prefix("./").unwrap_or(scope);
    if path.starts_with('/')
        || path.contains(char::is_whitespace)
        || path.split('/').any(|part| part == "..")
    {
        return Err(DeclarationRefusal::ScopeNotInTree(scope.to_string()));
    }
    if kind == GREP_KIND && literal.is_empty() {
        return Err(DeclarationRefusal::LiteralBlank);
    }
    if predicate_is_a_rendering(literal) {
        return Err(DeclarationRefusal::LiteralIsARendering(literal.to_string()));
    }
    Ok(ChangeIdentity::new(kind, scope, literal))
}

/// The tree this deployment measures against.
///
/// Read from the environment rather than from the configuration document because
/// what it names is a mount -- which path of the host is visible inside this
/// process -- and that is how the other mount-shaped settings arrive: the
/// puller's repository and the branch it follows. The document is for the
/// platform's own behaviour; where the project's source is nailed into the
/// container is a property of the container. The defaults are the arrangement the
/// platform's own deployment already has, so a deployment that says nothing gets
/// the right tree rather than an unread one.
pub fn tree_from_environment() -> CheckTree {
    CheckTree::new(
        std::env::var(TREE_REPO_ENV).unwrap_or_else(|_| DEFAULT_TREE_REPO.to_string()),
        std::env::var(TREE_REF_ENV).unwrap_or_else(|_| DEFAULT_TREE_REF.to_string()),
    )
}

/// Why a check could not be settled, as a closed set.
///
/// Closed because these are read as counts, and a count keyed by free text makes
/// every distinct wording its own series. The six are six different owners and
/// six different actions -- the tree could not be opened, the check has no
/// predicate, the predicate is a finding written out rather than a fragment, the
/// check is about something this tree cannot hold, the path the check names is
/// simply not in this revision, git itself failed -- and a number covering all
/// six would name none of them.
///
/// The line the set is drawn along is not which part of the judge failed but
/// whether **a re-run of the same measurement could answer differently**. A look
/// that failed ([`Self::GitFailed`], [`Self::RevisionUnreadable`]) and a path a
/// later revision may have added ([`Self::ScopeAbsentInRevision`]) sit on the
/// re-runnable side: the row keeps whatever a document said about it and is
/// asked again. The rest name the row itself -- no evaluator for its kind, a
/// predicate no line can hold, a path this tree structurally cannot hold -- and
/// no later pass will ever move them, so they belong to the row instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnsettledReason {
    /// No revision to judge against could be resolved.
    RevisionUnreadable,
    /// There is no predicate for this kind of check.
    KindWithoutPredicate,
    /// The predicate is a whole finding written out, so it names no fragment of
    /// this tree and no search for it can match.
    PredicateIsARendering,
    /// The check names a path this tree structurally cannot hold -- a host
    /// absolute path, another repository's path, a field holding several paths
    /// where one belongs -- so it never ran and no revision will change that.
    ScopeOutsideTree,
    /// The check's scope is a path this revision does not have, but the tree
    /// could hold it -- a directory not yet created. Unlike
    /// [`Self::ScopeOutsideTree`] a later revision can answer differently, so
    /// this leaves the row where it was rather than retracting it.
    ScopeAbsentInRevision,
    /// git was asked and did not answer.
    GitFailed,
}

impl UnsettledReason {
    /// Every reason, for a reader that has to enumerate them.
    pub const ALL: [UnsettledReason; 6] = [
        UnsettledReason::RevisionUnreadable,
        UnsettledReason::KindWithoutPredicate,
        UnsettledReason::PredicateIsARendering,
        UnsettledReason::ScopeOutsideTree,
        UnsettledReason::ScopeAbsentInRevision,
        UnsettledReason::GitFailed,
    ];

    /// Whether this reason is a property of the row rather than of the look.
    ///
    /// The test is whether re-running the same measurement could answer
    /// differently. A look that failed -- git did not answer, the revision could
    /// not be read -- can be run again, and a path this revision happens not to
    /// have may be there next hour; until something changes those rows keep
    /// whatever a document said about them. The rest cannot be moved by any
    /// re-run: a check whose kind has no evaluator, a predicate that is a whole
    /// finding, a path this tree structurally cannot hold. Running those again
    /// measures the same nothing forever, so the reason has to reach the row
    /// rather than only the pass's summary -- otherwise the row freezes in a
    /// retry window that will never resolve it.
    pub fn is_about_the_row(self) -> bool {
        matches!(
            self,
            UnsettledReason::KindWithoutPredicate
                | UnsettledReason::PredicateIsARendering
                | UnsettledReason::ScopeOutsideTree
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            UnsettledReason::RevisionUnreadable => "revision_unreadable",
            UnsettledReason::KindWithoutPredicate => "kind_without_predicate",
            UnsettledReason::PredicateIsARendering => "predicate_is_a_rendering",
            UnsettledReason::ScopeOutsideTree => "scope_outside_tree",
            UnsettledReason::ScopeAbsentInRevision => "scope_absent_in_revision",
            UnsettledReason::GitFailed => "git_failed",
        }
    }
}

/// What one look at the tree found.
///
/// Named for the *change* rather than for the artifact, because both are read
/// here and they answer in opposite directions: an ordinary check asks that
/// something be there, and a debt check asks that something be gone. `Landed` is
/// the state the caller moves a row to; the two variants below are the two
/// answers that move one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckOutcome {
    /// The tree satisfies what the check asks for: it holds the artifact, or --
    /// for a check written as a demand that something be gone -- it is gone.
    Landed,
    /// The check ran, and the tree does not satisfy it. The mirror of `Landed`.
    Absent,
    /// The check could not be run, or running it cannot settle the question.
    Unsettled {
        reason: UnsettledReason,
        why: String,
    },
}

impl CheckOutcome {
    /// An unsettled outcome, built from its reason and its own words.
    fn unsettled(reason: UnsettledReason, why: impl Into<String>) -> Self {
        CheckOutcome::Unsettled {
            reason,
            why: why.into(),
        }
    }

    /// The state this outcome moves the row to, or `None` when it moves nothing.
    ///
    /// `None` does not mean the check passed. It means this *look* does not speak
    /// to the row: writing a state anyway would replace what a document said with
    /// a verdict no look ever reached, and the row would read as answered.
    ///
    /// One unsettled reason is not about the look, and it does move the row. A
    /// predicate that is a finding written out is a property of the row itself:
    /// no revision will ever make it measurable, so the state the row carries
    /// cannot have come from measuring it. The row is still **pending** -- no
    /// artifact has closed it and the ask is still owed -- and what changes is the
    /// reason beside it: the caller writes an [`ChangeState::Pending`] measurement
    /// carrying [`UnsettledReason::as_str`], so "nobody can measure this row" is
    /// readable as a named defect instead of being mistaken for a pass that has
    /// not run yet. [`Self::is_unmeasurable`] is the predicate the caller branches
    /// on; it is not a state, because "could not measure" is not an answer about
    /// the tree.
    pub fn state(&self) -> Option<ChangeState> {
        match self {
            CheckOutcome::Landed => Some(ChangeState::Landed),
            CheckOutcome::Absent => Some(ChangeState::Pending),
            CheckOutcome::Unsettled { reason, .. } if reason.is_about_the_row() => {
                Some(ChangeState::Pending)
            }
            CheckOutcome::Unsettled { .. } => None,
        }
    }

    /// Whether this outcome is a look that could not speak to the row at all,
    /// for a reason that is a property of the row rather than of this revision.
    ///
    /// True is the case that writes a reason instead of an observation: the row
    /// stays owed, and the reason is what the account reads to find out that the
    /// check itself needs rewriting rather than re-running.
    pub fn is_unmeasurable(&self) -> bool {
        matches!(self, CheckOutcome::Unsettled { reason, .. } if reason.is_about_the_row())
    }

    /// Why the look could not settle the row, for the one outcome that has one.
    pub fn why(&self) -> Option<&str> {
        match self {
            CheckOutcome::Unsettled { why, .. } => Some(why),
            _ => None,
        }
    }

    /// The reason class, for the one outcome that has one.
    pub fn reason(&self) -> Option<UnsettledReason> {
        match self {
            CheckOutcome::Unsettled { reason, .. } => Some(*reason),
            _ => None,
        }
    }
}

/// One revision of the tree, and the shape of its root.
///
/// Resolved once per pass so every check in it answers for the same revision: a
/// ref resolved per check would let a push land in the middle and leave half the
/// pass describing one tree and half another, which reads as a burst of
/// disagreements rather than as a tree that moved. The root's own entries come
/// along because whether this tree could hold a check at all is the same answer
/// for every check in the pass, and asking it per row would be one more git call
/// per row to learn the same thing.
#[derive(Debug, Clone)]
pub struct Snapshot {
    rev: String,
    top_level: Vec<String>,
}

impl Snapshot {
    /// The commit every check in this pass is judged against.
    pub fn rev(&self) -> &str {
        &self.rev
    }

    /// Whether this tree could hold a path under `scope` at all.
    ///
    /// A scope naming a location the project does not have at its top level is
    /// not a check that came back empty; it is a check about some other tree -- a
    /// sibling repository, a filesystem path on somebody's machine, or a field
    /// that is not a single path at all. From a single `ls-tree` all of those are
    /// the same empty answer, and only one of them means "not landed yet", so
    /// they are separated here, before the check runs.
    ///
    /// The test is the top-level entry and not the whole path on purpose. A path
    /// that is missing deeper down is what a change which has not landed looks
    /// like, and it has to stay answerable; a top-level entry the project does
    /// not have says the check is not about this tree.
    fn could_hold(&self, scope: &str) -> bool {
        let scope = scope.strip_prefix("./").unwrap_or(scope);
        if scope.is_empty() || scope == "." {
            return true;
        }
        // An absolute path names a place on a filesystem. This tree is not a
        // filesystem, so nothing here can confirm or deny it, and the project's
        // own deployment has no business answering for somebody's home
        // directory.
        if scope.starts_with('/') {
            return false;
        }
        // A scope is one path, so a field holding whitespace holds something
        // other than a path: the usual way this happens is a line written with
        // two things and split on the wrong side of the separator, leaving
        // `crates/ deploy/` in the scope column. Such a field is not a path this
        // tree has or could ever have -- no revision joins the halves -- so it
        // belongs with the foreign paths above rather than with the paths below.
        //
        // It has to be refused here rather than left to the top-level test,
        // because that test reads the first segment only and this field passes
        // it by accident: `crates` is a real entry. The row would then read as a
        // path that has drifted and become answerable again in some later
        // revision, and it would be measured again every retry window forever
        // without ever reaching the row as the thing it actually is -- a check
        // nothing can run. Refusing it says that once, and the row is retracted
        // with the reason written on it.
        if scope.contains(char::is_whitespace) {
            return false;
        }
        match scope.split('/').next() {
            Some(root) => self.top_level.iter().any(|entry| entry == root),
            None => true,
        }
    }
}

/// The line of development one revision sits on: that commit and every commit it
/// descends from.
///
/// Asked once per pass rather than once per revision. `git merge-base
/// --is-ancestor` answers exactly this, one process per question, and the
/// question is asked about every landed row; a pass that swept the account would
/// spend a few hundred processes learning one set. The set is that set.
///
/// Membership is the whole interface, and a revision outside it means one of
/// three things to a caller -- another branch, a history that was rewritten, or a
/// revision this repository was never given -- which are the same thing here:
/// whatever named it is not part of what this line carries. Callers that have to
/// tell those apart do it where they can, from the naming side, not from this
/// set.
#[derive(Debug, Clone)]
pub struct Reach {
    head: String,
    ancestors: HashSet<String>,
}

impl Reach {
    /// The commit the set was read from.
    pub fn head(&self) -> &str {
        &self.head
    }

    /// Whether `rev` is this commit or one of the commits it descends from.
    pub fn contains(&self, rev: &str) -> bool {
        self.ancestors.contains(rev)
    }
}

/// The project's source, read at one commit out of a git repository.
///
/// Cheap to clone (a path and a ref) so that every check in a pass reads the same
/// snapshot.
#[derive(Debug, Clone)]
pub struct CheckTree {
    repo: PathBuf,
    reference: String,
}

impl CheckTree {
    pub fn new(repo: impl Into<PathBuf>, reference: impl Into<String>) -> Self {
        Self {
            repo: repo.into(),
            reference: reference.into(),
        }
    }

    /// The commit this pass reads, or why the repository cannot answer for the
    /// reference at all.
    ///
    /// Resolving the revision is a separate step from asking about a path on
    /// purpose: `ls-tree` and `grep` report "no such revision" and "no such path"
    /// the same way, so a revision that could not be resolved would otherwise be
    /// read as every change being unlanded.
    pub async fn rev(&self) -> Result<String, String> {
        let spec = format!("{}^{{commit}}", self.reference);
        let out = self
            .git(&["rev-parse", "--verify", spec.as_str()])
            .await
            .map_err(|e| {
                format!(
                    "the tree at {}:{} cannot be read, so no check can answer for it: {e}",
                    self.repo.display(),
                    self.reference
                )
            })?;
        Ok(out.trim().to_string())
    }

    /// The commit this pass reads together with the shape of its root.
    ///
    /// Asked once per pass, and its failure is the whole pass's: a check cannot
    /// answer for a tree nobody could open, and the caller names that once rather
    /// than once per row.
    pub async fn snapshot(&self) -> Result<Snapshot, String> {
        let rev = self.rev().await?;
        let listing = self
            .git(&["ls-tree", "--name-only", rev.as_str()])
            .await
            .map_err(|e| {
                format!(
                    "the root of {}:{} could not be listed, so no check can answer for it: {e}",
                    self.repo.display(),
                    self.reference
                )
            })?;
        let top_level = listing
            .lines()
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .map(str::to_string)
            .collect();
        Ok(Snapshot { rev, top_level })
    }

    /// The same reading as [`Self::snapshot`], of a revision the caller names
    /// rather than of the reference this tree tracks.
    ///
    /// A row's parent reading is about the revision the row landed at, which is
    /// history: the reference has moved past it, and a pass that read the
    /// landing's own revision through that reference would ask today's question
    /// of every row and call the answer old. The revision has to exist in this
    /// repository; one it does not carry is the caller's to report, not to
    /// substitute.
    pub async fn snapshot_at(&self, rev: &str) -> Result<Snapshot, String> {
        let listing = self
            .git(&["ls-tree", "--name-only", rev])
            .await
            .map_err(|e| {
                format!(
                    "the root of {}:{rev} could not be listed, so no check can answer for it: {e}",
                    self.repo.display()
                )
            })?;
        let top_level = listing
            .lines()
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .map(str::to_string)
            .collect();
        Ok(Snapshot {
            rev: rev.to_string(),
            top_level,
        })
    }

    /// The paths that differ between two revisions, as the tree spells them.
    ///
    /// This is what lets a landed row be asked again because the bytes its check
    /// reads moved, rather than because a quota happened to reach it: a check's
    /// answer depends only on what its scope holds, so a revision that touched
    /// no path under that scope cannot have changed the answer. A caller that
    /// keeps the last pass's revision gets one diff per pass and re-asks exactly
    /// the rows the tree has a reason to disagree with.
    ///
    /// Rename detection is off on purpose: a rename changes both paths, and
    /// reporting only the new one would leave a row scoped to the old name
    /// looking untouched until the slower sweep reached it.
    pub async fn changed_paths(&self, since: &str, until: &str) -> Result<Vec<String>, String> {
        let out = self
            .git(&["diff", "--name-only", "--no-renames", since, until])
            .await
            .map_err(|e| format!("the paths between {since} and {until} cannot be read: {e}"))?;
        Ok(out
            .lines()
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(str::to_string)
            .collect())
    }

    /// The revision at which this check's scope last left the tree, when the
    /// history under the reference carries its deletion.
    ///
    /// A scope absent from a revision answers two different questions and only
    /// the history tells them apart. A scope that was deleted here is a surface
    /// moved out on purpose: the work it carried was real, was measured, and the
    /// thing that was measured is now gone, so the row has nowhere left to
    /// settle and no rewording will bring it back. A scope that never appeared
    /// in this line is a misplaced check: the criterion is about some other
    /// tree, and retiring it would file a mistake under the same name.
    ///
    /// Rename detection is off, matching [`Self::changed_paths`]: a rename takes
    /// the old name out of the tree too, and the row scoped to the old name is
    /// exactly the row that can no longer settle.
    ///
    /// `None` is an answer rather than an error: a path this history never held
    /// has no commit to name.
    pub async fn scope_left_at(&self, identity: &ChangeIdentity) -> Result<Option<String>, String> {
        let scope = scope_of(identity);
        if scope.is_empty() || scope == "." {
            return Ok(None);
        }
        let out = self
            .git(&[
                "log",
                "-1",
                "--format=%H",
                "--no-renames",
                "--diff-filter=D",
                self.reference.as_str(),
                "--",
                scope,
            ])
            .await
            .map_err(|e| format!("the history of {scope} cannot be read: {e}"))?;
        let rev = out.trim();
        Ok((!rev.is_empty()).then(|| rev.to_string()))
    }

    /// Whether this check's scope is in the tree at the snapshot's revision.
    ///
    /// The counterpart of [`Self::scope_left_at`]: retirement says a surface
    /// left, and a surface can come back. A row retired at the exit revision
    /// has nothing left to measure *at that revision* — the ground of its
    /// retirement is still true — but the tree moves, and a row whose scope is
    /// back is answerable again. This is the read that lets the reopen pass ask
    /// that, and it asks the snapshot the pass is already measuring rather than
    /// the history, because the question is "is it here now", not "did it ever
    /// leave".
    ///
    /// An empty scope or `.` names the whole tree, which never leaves, so the
    /// answer is `true` without a `git` call — the same shortcut the judge takes.
    pub async fn scope_present(
        &self,
        snapshot: &Snapshot,
        identity: &ChangeIdentity,
    ) -> Result<bool, String> {
        let scope = scope_of(identity);
        if scope.is_empty() || scope == "." {
            return Ok(true);
        }
        self.has(snapshot.rev(), scope).await
    }

    /// The most recent `limit` commits on the reference, one record per commit:
    /// the revision, a unit separator, the body, and a record separator.
    ///
    /// The caller parses it rather than this returning a shape, because what is
    /// in a body is the landing machine's vocabulary and not the tree's: this
    /// method's whole job is to read bytes out of a repository, and a parser here
    /// would be a second copy of a format defined elsewhere.
    ///
    /// Bounded by a count rather than by a revision range, because the range a
    /// caller holds is the one since *its* last pass, and a delivery that arrived
    /// while the process was down is still a delivery. The count is what keeps a
    /// repository with years of history from turning one pass into a full walk.
    pub async fn landing_log(&self, limit: usize) -> Result<String, String> {
        let bound = format!("-{limit}");
        let format = "--format=%H%x1f%B%x1f%x1e";
        self.git(&["log", bound.as_str(), format, self.reference.as_str()])
            .await
            .map_err(|e| format!("the commit log at {} cannot be read: {e}", self.reference))
    }

    /// The most recent `limit` commits on the reference that touched `path`,
    /// newest first, as `(revision, commit time in unix seconds)`.
    ///
    /// Reads the same stretch of history [`Self::landing_log`] does, and takes
    /// the same bound, so the two readings describe one window: one says what
    /// the commits claim, this says which of them touched a part of the tree.
    /// A count read off a different window could not be compared with the other
    /// -- the difference would move whenever either window slid, and nothing in
    /// the number would say which one it was. The commit time travels with the
    /// revision because how long ago the newest of them landed is the difference
    /// between old history and a path in use right now.
    pub async fn landing_log_touching(
        &self,
        limit: usize,
        path: &str,
    ) -> Result<Vec<(String, i64)>, String> {
        let bound = format!("-{limit}");
        let listing = self
            .git(&[
                "log",
                bound.as_str(),
                "--format=%H %ct",
                self.reference.as_str(),
                "--",
                path,
            ])
            .await
            .map_err(|e| format!("the commit log for {path} cannot be read: {e}"))?;
        listing
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                let (rev, at) = line
                    .trim()
                    .split_once(' ')
                    .ok_or_else(|| format!("a commit line from {path} has no time: {line}"))?;
                let at = at
                    .trim()
                    .parse::<i64>()
                    .map_err(|e| format!("a commit time from {path} is not a number: {e}"))?;
                Ok((rev.to_owned(), at))
            })
            .collect()
    }

    /// The paths one commit added and the paths it removed, as `(added, gone)`.
    ///
    /// A rename is read as both -- `--no-renames` asks git to spell it as a
    /// deletion beside an addition -- because a producer that took the rename
    /// as an edit to an existing path would file a row pointing at a path the
    /// tree no longer has.
    ///
    /// The listing is NUL-separated and read as such: a path with a space in it
    /// is ordinary in this tree, and a line-oriented read splits those into two
    /// paths that each name nothing.
    pub async fn commit_paths(&self, rev: &str) -> Result<(Vec<String>, Vec<String>), String> {
        let out = self
            .git(&[
                "show",
                "--format=",
                "--name-status",
                "-z",
                "--no-renames",
                rev,
            ])
            .await
            .map_err(|e| format!("the paths of commit {rev} cannot be read: {e}"))?;
        let mut fields = out.split('\u{0}');
        let mut added = Vec::new();
        let mut gone = Vec::new();
        while let Some(status) = fields.next() {
            if status.is_empty() {
                continue;
            }
            let Some(path) = fields.next() else {
                break;
            };
            match status.chars().next() {
                Some('A') => added.push(path.to_owned()),
                Some('D') => gone.push(path.to_owned()),
                _ => {}
            }
        }
        Ok((added, gone))
    }

    /// What one commit wrote, as unified diff with no context lines.
    ///
    /// Zero context on purpose: every `+` line in the answer is then a line the
    /// commit wrote, and a reader that had to tell context from additions by
    /// eye would count the surrounding code as the commit's own.
    pub async fn commit_diff(&self, rev: &str) -> Result<String, String> {
        self.git(&["show", "--format=", "--unified=0", "--no-renames", rev])
            .await
            .map_err(|e| format!("the diff of commit {rev} cannot be read: {e}"))
    }

    /// The subject line of one commit.
    pub async fn commit_subject(&self, rev: &str) -> Result<String, String> {
        self.git(&["show", "--format=%s", "-s", rev])
            .await
            .map(|out| out.trim().to_owned())
            .map_err(|e| format!("the subject of commit {rev} cannot be read: {e}"))
    }

    /// Whether `path` exists at `rev`.
    ///
    /// Asked with `ls-tree` rather than `cat-file`, because this is a yes/no
    /// question and `ls-tree` answers it with output rather than an exit code:
    /// success-with-nothing is absent, and a failure to run git stays a failure
    /// instead of reading as an absence.
    pub async fn path_present(&self, rev: &str, path: &str) -> Result<bool, String> {
        let out = self
            .git(&["ls-tree", "--name-only", rev, "--", path])
            .await
            .map_err(|e| format!("whether {path} exists at {rev} cannot be read: {e}"))?;
        Ok(out.lines().any(|line| !line.trim().is_empty()))
    }

    /// Every file at `rev` under `prefix`, in tree order.
    pub async fn files_under(&self, rev: &str, prefix: &str) -> Result<Vec<String>, String> {
        let out = self
            .git(&["ls-tree", "-r", "--name-only", rev, "--", prefix])
            .await
            .map_err(|e| format!("the files under {prefix} at {rev} cannot be read: {e}"))?;
        Ok(out
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect())
    }

    /// The bytes of one file at `rev` as text.
    pub async fn read_file(&self, rev: &str, path: &str) -> Result<String, String> {
        self.git(&["show", &format!("{rev}:{path}")])
            .await
            .map_err(|e| format!("{path} at {rev} cannot be read: {e}"))
    }

    /// How many files at `rev` hold `literal`, judged the way [`Self::holds`]
    /// judges it.
    ///
    /// The same flags, not merely similar ones: "rare" is only a usable proxy for
    /// "identifying" if the rareness and the later check look for the same
    /// string in the same way. A literal bounded by word characters gets `-w`
    /// here for the reason it gets it there -- `principle` must not be counted
    /// as held by `principle_ledger`.
    pub async fn files_holding(&self, rev: &str, literal: &str) -> Result<usize, String> {
        let mut args = vec!["grep", "-l", "-F"];
        if needs_word_boundaries(literal) {
            args.push("-w");
        }
        args.extend(["-e", literal, rev]);
        match self.git(&args).await {
            Ok(out) => Ok(out.lines().filter(|line| !line.trim().is_empty()).count()),
            Err(e) if e.starts_with(NO_MATCH) => Ok(0),
            Err(e) => Err(e),
        }
    }

    /// The line of development `revision` sits on, or why it could not be read.
    ///
    /// The revision is resolved rather than compared as written, because the two
    /// sides of a revision comparison are not the same string: an image tag
    /// carries as many characters of the commit as fit in it, a measurement
    /// carries all of them, and comparing the two as text would report every row
    /// as foreign. Resolving is also what separates the two failures this can
    /// have -- a revision the repository cannot resolve at all, and one that
    /// resolves to a commit this line does not carry -- and those reach a caller
    /// differently, as an error here and a `false` from [`Reach::contains`].
    pub async fn reach(&self, revision: &str) -> Result<Reach, String> {
        let spec = format!("{revision}^{{commit}}");
        let head = self
            .git(&["rev-parse", "--verify", spec.as_str()])
            .await
            .map_err(|e| {
                format!("the revision {revision} does not name a commit in this repository: {e}")
            })?
            .trim()
            .to_string();
        let listing = self
            .git(&["rev-list", head.as_str()])
            .await
            .map_err(|e| format!("no line of development could be read from {head}: {e}"))?;
        let ancestors = listing
            .split_whitespace()
            .filter(|entry| !entry.is_empty())
            .map(str::to_string)
            .collect();
        Ok(Reach { head, ancestors })
    }

    /// When the commit `revision` names was written, in unix seconds.
    ///
    /// This is the clock a "landed but not running" reading is taken on: how
    /// long a change has been on the line without being in the image is the
    /// distance from the commit that carries it, not from the pass that first
    /// noticed it. A process that started late would otherwise report a lag of
    /// its own uptime.
    ///
    /// A revision this repository cannot place is an error rather than a zero:
    /// a zero age reads as "landed just now", which is the opposite of what an
    /// unplaceable row actually says.
    pub async fn commit_unix(&self, revision: &str) -> Result<i64, String> {
        let spec = format!("{revision}^{{commit}}");
        let out = self
            .git(&["show", "-s", "--format=%ct", spec.as_str()])
            .await
            .map_err(|e| format!("the commit time of {revision} cannot be read: {e}"))?;
        out.trim()
            .parse::<i64>()
            .map_err(|e| format!("the commit time of {revision} is not a number: {e}"))
    }

    /// One check, against the snapshot [`Self::snapshot`] returned.
    pub async fn judge(&self, snapshot: &Snapshot, identity: &ChangeIdentity) -> CheckOutcome {
        let scope = scope_of(identity);
        match identity.kind.as_str() {
            GREP_KIND => self.judge_grep(snapshot, scope, &identity.literal).await,
            EXISTS_KIND => self.judge_exists(snapshot, scope).await,
            // The mirror of the two above, and one predicate for several names:
            // the registry kinds below ask for an artifact's absence, which is
            // what the registry row itself stops saying once it is, and `gone`
            // asks for it under a direction written on the name.
            kind if ABSENCE_KINDS.contains(&kind) || kind == GONE_KIND => {
                self.judge_absence(snapshot, scope, &identity.literal).await
            }
            // Both of these name a literal's absence, and both are written by
            // hand to mean two opposite things: the demand that it be gone, and
            // the evidence that a search came back empty. The identity holds the
            // same three parts either way, so a look at the tree cannot tell
            // which one it is looking at. The demand has [`GONE_KIND`] now; these
            // two stay unsettled so that the rows already written under them keep
            // reading as a criterion to rewrite rather than settling as a verdict
            // no look reached.
            kind if RETIRED_KINDS.contains(&kind) => CheckOutcome::unsettled(
                UnsettledReason::KindWithoutPredicate,
                "a check written as an absence is written both for `this must be gone` \
                 and for `a search of this path found nothing`, and the check itself \
                 does not say which one it is",
            ),
            other => CheckOutcome::unsettled(
                UnsettledReason::KindWithoutPredicate,
                format!("there is no evaluator for a `{other}` check"),
            ),
        }
    }

    /// What this same check answered one revision before `snapshot`'s, in words
    /// the account keeps.
    ///
    /// A landed row says the artifact is in this tree. It cannot say whether the
    /// artifact arrived now or was already there when the demand was written
    /// down, and those two stories are one population on every column the
    /// account keeps -- which is what makes "recorded after the fact" and
    /// "built" indistinguishable in a count of landings. Asking the identical
    /// predicate at the parent separates them without a new vocabulary:
    /// `satisfied` means the artifact predates this landing, `absent` means the
    /// landing brought it.
    ///
    /// `unreadable` is the parent revision being unavailable (a root commit, a
    /// shallow clone) and says nothing about the row; it is kept apart from
    /// `unsettled:<reason>` because that one is the predicate speaking.
    pub async fn parent_observation(
        &self,
        snapshot: &Snapshot,
        identity: &ChangeIdentity,
    ) -> String {
        // `^` and not `^{commit}`: the latter asks for the commit object a name
        // points at, which for a commit is the commit itself -- the first
        // version of this read asked the landing's own revision and every row
        // came back `satisfied`. The parent is one commit back.
        let spec = format!("{}^", snapshot.rev());
        let parent = match self.git(&["rev-parse", "--verify", spec.as_str()]).await {
            Ok(rev) if !rev.trim().is_empty() => rev.trim().to_string(),
            _ => return "unreadable".to_string(),
        };
        let listing = match self.git(&["ls-tree", "--name-only", parent.as_str()]).await {
            Ok(listing) => listing,
            Err(_) => return "unreadable".to_string(),
        };
        let top_level = listing
            .lines()
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .map(str::to_string)
            .collect();
        let parent_snapshot = Snapshot {
            rev: parent,
            top_level,
        };
        match self.judge(&parent_snapshot, identity).await {
            CheckOutcome::Landed => "satisfied".to_string(),
            CheckOutcome::Absent => "absent".to_string(),
            CheckOutcome::Unsettled { reason, .. } => format!("unsettled:{}", reason.as_str()),
        }
    }

    /// The whole predicate for an `exists` check, and the one place the tree
    /// cannot speak for itself.
    ///
    /// A path this project has never had and a path that is not there yet are one
    /// answer from `ls-tree`, which is why [`Snapshot::could_hold`] runs first: a
    /// check whose top level this project does not have is not a check that
    /// missed, it is a check about another tree.
    async fn judge_exists(&self, snapshot: &Snapshot, scope: &str) -> CheckOutcome {
        // The whole tree is the artifact, and it is there by construction.
        if scope.is_empty() || scope == "." {
            return CheckOutcome::Landed;
        }
        if !snapshot.could_hold(scope) {
            return CheckOutcome::unsettled(
                UnsettledReason::ScopeOutsideTree,
                format!("`{scope}` is not a path this tree can hold"),
            );
        }
        match self.has(snapshot.rev(), scope).await {
            Ok(true) => CheckOutcome::Landed,
            Ok(false) => CheckOutcome::Absent,
            Err(why) => CheckOutcome::unsettled(UnsettledReason::GitFailed, why),
        }
    }

    async fn judge_grep(&self, snapshot: &Snapshot, scope: &str, literal: &str) -> CheckOutcome {
        if literal.is_empty() {
            return CheckOutcome::unsettled(
                UnsettledReason::KindWithoutPredicate,
                "a `grep` check with no literal names nothing to look for",
            );
        }
        if predicate_is_a_rendering(literal) {
            return CheckOutcome::unsettled(
                UnsettledReason::PredicateIsARendering,
                format!(
                    "`{literal}` is a finding written out rather than a fragment of this \
                     tree: it carries the separator a finding is split on"
                ),
            );
        }
        let scoped = !scope.is_empty() && scope != ".";
        if scoped && !snapshot.could_hold(scope) {
            return CheckOutcome::unsettled(
                UnsettledReason::ScopeOutsideTree,
                format!("`{scope}` is not a path this tree can hold"),
            );
        }
        // A scope the tree does not have cannot hold the literal, and this check
        // asks that it be held: absent is the whole answer, not a look that
        // failed. Reading it as unsettleable instead costs the row every later
        // pass -- a path that was renamed or deleted once keeps the check
        // unasked for as long as no revision puts that exact path back, and for a
        // path that moved it never does.
        //
        // The absence-check arm below keeps its unsettled reading, and the
        // difference is the direction a drifted declaration moves the debt. Here
        // a path that never existed pays nothing off and the row stays visible
        // as work still owed; read with the answer flipped, it would mark a debt
        // paid that nothing was ever searched for.
        if scoped {
            match self.has(snapshot.rev(), scope).await {
                Ok(true) => {}
                Ok(false) => return CheckOutcome::Absent,
                Err(why) => return CheckOutcome::unsettled(UnsettledReason::GitFailed, why),
            }
        }
        match self.holds(snapshot.rev(), scope, literal).await {
            Ok(true) => CheckOutcome::Landed,
            Ok(false) => CheckOutcome::Absent,
            Err(why) => CheckOutcome::unsettled(UnsettledReason::GitFailed, why),
        }
    }

    /// The predicate for a check written as a demand that something be gone.
    ///
    /// The same two questions [`Self::judge_exists`] and [`Self::judge_grep`] ask
    /// -- is this path here, does this path hold this literal -- with the answer
    /// read the other way round. That inversion is the whole of the predicate, and
    /// it is the reason these kinds need an arm of their own: an absence check
    /// measured by the ordinary one would read as landed the moment the artifact
    /// appeared and as outstanding forever once it was removed -- the exact
    /// backwards of what it asks.
    ///
    /// The two unsettled cases are kept, and neither is written as an `Absent` on
    /// the way to being flipped. A scope this tree cannot hold is not an artifact
    /// that is gone: read as one, a single mistyped path would close an account
    /// nobody paid, silently, which is what [`Snapshot::could_hold`] is for. And a
    /// literal carrying the separator a finding is split on names no fragment of
    /// this tree, so searching for it would answer "gone" for text that was never
    /// a spelling of anything.
    ///
    /// An empty literal degrades to the path itself: the check then reads "this
    /// file must not be here", the inverse of `exists`. That is the whole reason
    /// the two cases are branches rather than one: with nothing to search for,
    /// the scope is the artifact.
    async fn judge_absence(&self, snapshot: &Snapshot, scope: &str, literal: &str) -> CheckOutcome {
        if literal.is_empty() {
            // The whole tree cannot be gone, so a check naming no path and no
            // literal asks for nothing this tree could ever satisfy.
            if scope.is_empty() || scope == "." {
                return CheckOutcome::unsettled(
                    UnsettledReason::KindWithoutPredicate,
                    "a check asking for something to be gone names neither a path nor a literal",
                );
            }
            if !snapshot.could_hold(scope) {
                return CheckOutcome::unsettled(
                    UnsettledReason::ScopeOutsideTree,
                    format!("`{scope}` is not a path this tree can hold"),
                );
            }
            // `Ok(true)` is the path being there, which for this check is the
            // change *not* done. The inversion is stated here rather than left to
            // a reader of the outcome's name, because the name is the other way
            // round.
            return match self.has(snapshot.rev(), scope).await {
                Ok(true) => CheckOutcome::Absent,
                Ok(false) => CheckOutcome::Landed,
                Err(why) => CheckOutcome::unsettled(UnsettledReason::GitFailed, why),
            };
        }
        if predicate_is_a_rendering(literal) {
            return CheckOutcome::unsettled(
                UnsettledReason::PredicateIsARendering,
                format!(
                    "`{literal}` is a finding written out rather than a fragment of this \
                     tree: it carries the separator a finding is split on"
                ),
            );
        }
        let scoped = !scope.is_empty() && scope != ".";
        if scoped && !snapshot.could_hold(scope) {
            return CheckOutcome::unsettled(
                UnsettledReason::ScopeOutsideTree,
                format!("`{scope}` is not a path this tree can hold"),
            );
        }
        // A scope that is not in the tree leaves the question unasked: the search
        // never happened, and an empty search cannot be told from the artifact
        // having been found and removed. Reading it as gone would let a drifted
        // path pay a debt off.
        if scoped {
            match self.has(snapshot.rev(), scope).await {
                Ok(true) => {}
                Ok(false) => {
                    return CheckOutcome::unsettled(
                        UnsettledReason::ScopeAbsentInRevision,
                        format!("this revision has no `{scope}`, so the check cannot be run"),
                    )
                }
                Err(why) => return CheckOutcome::unsettled(UnsettledReason::GitFailed, why),
            }
        }
        match self.holds(snapshot.rev(), scope, literal).await {
            Ok(true) => CheckOutcome::Absent,
            Ok(false) => CheckOutcome::Landed,
            Err(why) => CheckOutcome::unsettled(UnsettledReason::GitFailed, why),
        }
    }

    /// Whether a path is in the tree at this commit.
    ///
    /// Asked with `ls-tree`, which answers by listing: an empty listing is the
    /// path not being there. `cat-file -e` exits non-zero for a missing path and
    /// for an unreadable repository alike, so telling those apart would mean
    /// reading git's error text, and the two are different answers.
    async fn has(&self, rev: &str, path: &str) -> Result<bool, String> {
        let out = self.git(&["ls-tree", rev, "--", path]).await?;
        Ok(!out.trim().is_empty())
    }

    /// Whether any file under `scope` holds `literal`, byte for byte.
    ///
    /// `-F` because the literal is the artifact's spelling and not a pattern: a
    /// literal containing a `.` or a `[` is not a wildcard, and matching it as
    /// one would land changes the tree never had.
    ///
    /// A literal bounded by word characters at both ends is matched with word
    /// boundaries, and that is what keeps a prefix from reading as the artifact.
    /// A bare substring search lets `principle` match `principle_ledger`, so a
    /// declaration for a table that was never created reads as landed because a
    /// *different* table's name begins with it -- and the whole difference the
    /// account is meant to state, between "there" and "not there", is erased for
    /// exactly the family of names that share a stem. A literal that starts or
    /// ends on a non-word character is a fragment that stops mid-token on purpose
    /// (a call's `foo(` is followed by its argument), and anchoring it would make
    /// a fragment the tree does hold read as missing, so it keeps the plain
    /// fixed-string search.
    pub async fn holds(&self, rev: &str, scope: &str, literal: &str) -> Result<bool, String> {
        let mut args = vec!["grep", "-q", "-F"];
        if needs_word_boundaries(literal) {
            args.push("-w");
        }
        args.extend(["-e", literal, rev]);
        if !scope.is_empty() && scope != "." {
            args.push("--");
            args.push(scope);
        }
        match self.git(&args).await {
            Ok(_) => Ok(true),
            // `git grep` exits 1 for "no match", which is the answer and not a
            // failure. Everything else it reports as itself.
            Err(e) if e.starts_with(NO_MATCH) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Every line under `pathspec` at `rev` matching an extended `pattern`, as
    /// the file it is in and its text.
    ///
    /// A general read of the tree rather than a check about one change: what the
    /// platform's own source declares about itself is read the same way, out of
    /// the same commit, with the same timeout -- a second git wrapper would be a
    /// second place for the revision discipline and the timeout to drift from
    /// this one.
    ///
    /// The expression is extended because the shape a declaration is written in
    /// is what is being looked for; a caller wanting its argument treated as
    /// text has [`Self::holds`], which anchors it with `-F`.
    ///
    /// A repository with no match is an empty list, not a failure: `git grep`
    /// reports the two differently and only one of them is news.
    pub async fn matching_lines(
        &self,
        rev: &str,
        pathspec: &str,
        pattern: &str,
    ) -> Result<Vec<(String, String)>, String> {
        let mut args = vec!["grep", "-n", "-E", "-e", pattern, rev];
        if !pathspec.is_empty() {
            args.push("--");
            args.push(pathspec);
        }
        match self.git(&args).await {
            Ok(out) => Ok(out
                .lines()
                .filter_map(|line| parse_grep_line(line, rev))
                .collect()),
            Err(e) if e.starts_with(NO_MATCH) => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    /// One git invocation against this repository. `Ok` is its stdout; `Err` is
    /// what went wrong, as a line fit to put in a log.
    async fn git(&self, args: &[&str]) -> Result<String, String> {
        let mut cmd = tokio::process::Command::new("git");
        cmd.arg("--git-dir")
            .arg(&self.repo)
            .args(args)
            // The repository's own directory, so a scope is read relative to the
            // tree and not to wherever this process happens to have been started.
            .current_dir(&self.repo)
            .kill_on_drop(true);
        // 判据是它还在不在动，不是它跑了多久：一次要走几百个提交的 `git log`
        // 与一次卡死的 git 在钟面上同形，而前者不该被砍在中间。
        let cmdline = format!("git {}", args.join(" "));
        let out = match cog_core::progress::run_child_watched(cmd, &cmdline).await {
            Ok(cog_core::progress::ChildOutcome::Exited(out)) => out,
            Err(e) => {
                return Err(format!(
                    "git could not be run against {}: {e}",
                    self.repo.display()
                ))
            }
        };
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
        }
        let stderr = String::from_utf8_lossy(&out.stderr);
        // A refusal with nothing on stderr is `git grep` saying "no match"; it
        // carries a sentinel so the one caller that reads it can tell that from a
        // failure without matching on exit codes.
        if stderr.trim().is_empty() {
            return Err(NO_MATCH.to_string());
        }
        Err(format!(
            "git {} answered {}: {}",
            args.join(" "),
            out.status,
            stderr.trim()
        ))
    }
}

/// Leading marker for a refusal that carries no message, so that "no match" and
/// "could not run" stay apart without reading exit codes at the call site.
const NO_MATCH: &str = "no match";

/// One line of `git grep -n` output, as the file it is in and its text.
///
/// Two formats reach here and the difference is not cosmetic. Asked to read a
/// tree, `git grep` writes the revision in front of every line --
/// `<rev>:<path>:<line>:<text>` -- and asked about the working directory it does
/// not; a parser that took the first colon-separated field for the path would
/// name the revision as the file, keep the path as a line number, and hand its
/// caller text with a line number glued to the front. That misreading is silent:
/// every line still parses, the count is even right, and only the answers are
/// wrong.
///
/// The revision is dropped by its own value rather than by field position. It is
/// the string this call asked for, so a path that happens to hold a colon cannot
/// be mistaken for it, and a revision that git spells differently from the way it
/// was asked for -- a shortened one, say -- shows up as a path that will not
/// resolve rather than as a silently wrong one. The rest is split from the left
/// so that the text stays whole: it is the last field and holds anything, colons
/// included.
fn parse_grep_line(line: &str, rev: &str) -> Option<(String, String)> {
    let line = match line.strip_prefix(rev) {
        Some(rest) => rest.strip_prefix(':').unwrap_or(line),
        None => line,
    };
    let mut fields = line.splitn(3, ':');
    let path = fields.next()?;
    let lineno = fields.next()?;
    let text = fields.next()?;
    // A refusal line rather than a match: `git grep -n` prints a trailing
    // summary for a match with no line number on it, which is not a line of the
    // tree.
    (!lineno.is_empty()).then(|| (path.to_string(), text.to_string()))
}

/// The scope as a path inside the tree.
///
/// A check written by hand carries whatever quoting the document around it used;
/// backticks and padding belong to the document, not to the path.
fn scope_of(identity: &ChangeIdentity) -> &str {
    identity.scope.trim().trim_matches('`').trim()
}

/// Whether a literal should be matched with word boundaries at its ends.
///
/// True when the first and last characters are both word characters -- the
/// alphabet an identifier is written in. The edges are what decide, not the whole
/// literal: a declaration is often a fragment of source (`CREATE TABLE IF NOT
/// EXISTS principle`), and it is the trailing `principle` running into
/// `principle_ledger` that turns a check about a table nobody created into a
/// landed one. Requiring the *entire* literal to be one identifier would exempt
/// exactly that fragment. A literal whose edge is punctuation (`foo(`) is not
/// anchored, because in source it is followed by the call's argument and a
/// boundary there would refuse a fragment the tree holds.
fn needs_word_boundaries(literal: &str) -> bool {
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    matches!(
        (literal.chars().next(), literal.chars().last()),
        (Some(first), Some(last)) if is_word(first) && is_word(last)
    )
}

/// The separator a finding is written with, between its scope and its predicate.
///
/// A check is recorded as `grep <scope> :: <literal>`, and the intake splits the
/// line on this. So the separator belongs to the record, and finding it inside a
/// predicate means the split went somewhere the record did not intend -- two
/// findings joined into one line, say, in which case everything after the first
/// separator lands in the predicate field, second rendering included.
const SCOPE_PREDICATE_SEPARATOR: &str = " :: ";

/// Whether the predicate field holds a finding written out rather than a
/// fragment of the tree.
///
/// Deliberately the separator alone, and not the other things a mis-assembled
/// line carries. `||`, `&&` and backticks are ordinary contents of a literal --
/// `a || b` is what a line of this tree's own source looks like -- and a rule
/// that read those as evidence of a rendering would take real checks out of the
/// measurable set, which is the opposite of the point. A padded ` :: ` is not
/// something a fragment of source holds.
///
/// Without this the check is not unanswerable, it is *wrong*: `git grep -F` for
/// a whole finding cannot match a line of source, so the check answers "absent"
/// on every pass forever, the row keeps reading as work still owed, and a change
/// that has landed is indistinguishable from one that has not.
fn predicate_is_a_rendering(literal: &str) -> bool {
    literal.contains(SCOPE_PREDICATE_SEPARATOR)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(kind: &str, scope: &str, literal: &str) -> ChangeIdentity {
        ChangeIdentity::new(kind, scope, literal)
    }

    /// A tree with a known root, so the "could this tree hold it" rule is
    /// exercised against a shape rather than against a live repository.
    fn snapshot() -> Snapshot {
        Snapshot {
            rev: "0".repeat(40),
            top_level: ["crates", "deploy", "scripts"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
        }
    }

    /// A settled look is what moves a row to a verdict about the tree, and a
    /// look that failed moves nothing: the row keeps whatever a document gave it
    /// rather than gaining a verdict no look reached.
    #[test]
    fn only_a_settled_look_carries_a_state() {
        assert_eq!(CheckOutcome::Landed.state(), Some(ChangeState::Landed));
        assert_eq!(CheckOutcome::Absent.state(), Some(ChangeState::Pending));
        assert_eq!(
            CheckOutcome::unsettled(UnsettledReason::GitFailed, "whatever").state(),
            None
        );
    }

    /// Every reason that is not about the row leaves it alone. Enumerated over
    /// the closed set rather than listed, so a reason added later is either
    /// classified or fails here -- the two ways it can go are "a later pass can
    /// still answer this" and "no pass ever can", and only the second may
    /// overwrite what the row says.
    #[test]
    fn a_reason_about_the_look_leaves_the_row_where_it_was() {
        for reason in UnsettledReason::ALL {
            if reason.is_about_the_row() {
                continue;
            }
            assert_eq!(
                CheckOutcome::unsettled(reason, "whatever").state(),
                None,
                "{reason:?} is about a look that can be re-run, so it must move nothing"
            );
        }
    }

    /// A row measured as not there is `pending` -- wanted, not there yet -- and
    /// not `undecided`: something did look, and it settled the question.
    #[test]
    fn a_check_that_ran_and_missed_moves_the_row_to_pending() {
        assert_eq!(CheckOutcome::Absent.state(), Some(ChangeState::Pending));
    }

    /// The reason travels with the outcome that has one, and only with it.
    #[test]
    fn the_reason_belongs_to_the_unsettled_outcome_alone() {
        let unsettled =
            CheckOutcome::unsettled(UnsettledReason::ScopeOutsideTree, "the tree has no `x`");
        assert_eq!(unsettled.why(), Some("the tree has no `x`"));
        assert_eq!(unsettled.reason(), Some(UnsettledReason::ScopeOutsideTree));
        assert_eq!(CheckOutcome::Landed.why(), None);
        assert_eq!(CheckOutcome::Absent.why(), None);
        assert_eq!(CheckOutcome::Landed.reason(), None);
    }

    /// The reasons are a closed set a reader can enumerate, and every one of them
    /// has its own name: two sharing a name would be one count covering two
    /// faults.
    ///
    /// The names are pinned, not just counted: this set is the key a reader groups
    /// by, and a rename on one side is a series that silently starts over at zero.
    #[test]
    fn every_reason_has_its_own_name() {
        assert_eq!(
            UnsettledReason::ALL.map(UnsettledReason::as_str),
            [
                "revision_unreadable",
                "kind_without_predicate",
                "predicate_is_a_rendering",
                "scope_outside_tree",
                "scope_absent_in_revision",
                "git_failed",
            ]
        );
    }

    /// The scope is the tree's path; the quoting around it is the document's.
    /// Falling to strip it would look for a directory named `` `crates/x` `` and
    /// report every such check as unrunnable.
    #[test]
    fn the_scope_is_read_without_the_documents_quoting() {
        assert_eq!(
            scope_of(&identity("grep", "  `crates/cog-core/src`  ", "fn main")),
            "crates/cog-core/src"
        );
        assert_eq!(scope_of(&identity("grep", "crates/x", "y")), "crates/x");
    }

    /// A literal is anchored when its ends are word characters, whatever is in
    /// between -- `principle` must not match `principle_ledger`, and neither must
    /// the multi-word fragment `CREATE TABLE IF NOT EXISTS principle`, whose
    /// trailing word runs into the same stem. A literal that stops on punctuation
    /// is left unanchored so a fragment the tree holds still reads as held.
    #[test]
    fn a_literal_bounded_by_word_characters_is_matched_by_word() {
        assert!(needs_word_boundaries("principle"));
        assert!(needs_word_boundaries("principle_shapes"));
        assert!(needs_word_boundaries("check_kind"));
        assert!(needs_word_boundaries(
            "CREATE TABLE IF NOT EXISTS principle"
        ));
        assert!(needs_word_boundaries(
            "crates/cog-storage/migrations/postgres"
        ));

        assert!(!needs_word_boundaries("foo("));
        assert!(!needs_word_boundaries("(principle"));
        assert!(!needs_word_boundaries("-> principle"));
        assert!(!needs_word_boundaries(""));
    }

    /// A check about some other tree is not a check that missed. The project has
    /// no `specs/` at its top level, so a row pointing there belongs to a sibling
    /// repository: answering "not landed" would report a document repository's
    /// file as this project's outstanding work.
    #[test]
    fn a_scope_the_project_does_not_have_at_its_root_is_not_this_trees_check() {
        let snapshot = snapshot();
        assert!(snapshot.could_hold("crates/cog-core/src/lib.rs"));
        assert!(snapshot.could_hold("crates"));
        assert!(snapshot.could_hold("."));
        assert!(snapshot.could_hold(""));
        assert!(!snapshot.could_hold("specs/protocol-constants.md"));
        assert!(!snapshot.could_hold("projects/cogneva/scripts/tracker-census.py"));
        assert!(!snapshot.could_hold("/home/cogneva/.local/bin/claude-tmux-host.sh"));
        assert!(!snapshot.could_hold("./specs/x"));
    }

    /// A path missing deeper down must stay answerable: that is exactly what a
    /// change which has not landed looks like, and widening the rule to the whole
    /// path would make every unlanded change unmeasurable.
    #[test]
    fn a_path_missing_below_a_real_root_stays_answerable() {
        assert!(snapshot().could_hold("crates/cog-nothing/src/lib.rs"));
        assert!(snapshot().could_hold("deploy/helm/cogneva/gone.yaml"));
    }

    /// A field holding more than one path is not a path, and it must be refused
    /// as one even though it starts with an entry this root really has. Left to
    /// the top-level test, `crates/ deploy-nowhere/` passes on `crates` and reads
    /// as a path that has drifted -- a row measured every retry window forever,
    /// never reaching the row as the thing it is. A check about a path this tree
    /// cannot hold is retracted with its reason written on it instead.
    ///
    /// The samples below are deliberately spelled as nothing real. A sample that
    /// repeats a row's `(scope, literal)` becomes that row's whole-tree carrier:
    /// the judge greps the tree for the literal, this file is in the tree, and a
    /// row whose scope is `.` carries no pathspec to exclude it -- so the row
    /// reads as done on the strength of the test written about it. Keep these
    /// names nonsense, and never lift them from the ledger.
    #[tokio::test]
    async fn a_scope_holding_two_paths_is_not_a_path_this_tree_can_hold() {
        let snapshot = snapshot();
        assert!(!snapshot.could_hold("crates/ deploy-nowhere/"));
        assert!(!snapshot.could_hold("crates/cog-nothing/src :: not_a_real_file.rs"));

        let tree = CheckTree::new("/nonexistent", "main");
        let outcome = tree
            .judge(
                &snapshot,
                &identity(
                    "grep",
                    "crates/ deploy-nowhere/",
                    "zzz-not-a-ledger-literal",
                ),
            )
            .await;
        assert_eq!(outcome.reason(), Some(UnsettledReason::ScopeOutsideTree));
        assert_eq!(outcome.state(), Some(ChangeState::Pending));
        assert!(
            outcome.is_unmeasurable(),
            "the state alone cannot say this row needs its check rewritten: {outcome:?}"
        );
    }

    /// The two absence kinds never settle to a verdict, and say so in their own
    /// words: the same three parts are written for both directions of the
    /// demand. The row is retracted to `undecided` rather than left as it was --
    /// no evaluator will ever read them, so the row would otherwise sit in a
    /// retry window that never resolves, re-asked every hour for good.
    #[tokio::test]
    async fn an_absence_check_retracts_its_row_rather_than_landing_it() {
        let tree = CheckTree::new("/nonexistent", "main");
        for kind in RETIRED_KINDS {
            let outcome = tree
                .judge(&snapshot(), &identity(kind, "crates/x", "y"))
                .await;
            assert_eq!(
                outcome.state(),
                Some(ChangeState::Pending),
                "{kind} is unmeasurable and must read as a criterion to rewrite"
            );
            assert_eq!(
                outcome.reason(),
                Some(UnsettledReason::KindWithoutPredicate)
            );
            assert!(
                outcome.why().is_some_and(|why| why.contains("absence")),
                "{kind} must say why it could not settle: {outcome:?}"
            );
        }
    }

    /// Every kind published as judgeable actually reaches a predicate. The list
    /// is the intake's, and a name on it that this judge can only refuse is a row
    /// that never settles, so the two sets have to be one set.
    #[tokio::test]
    async fn every_published_kind_reaches_a_predicate() {
        let tree = CheckTree::new("/nonexistent", "main");
        for kind in JUDGEABLE_KINDS {
            // A scope no tree could hold, so the predicate is reached without a
            // repository: the answer is "another tree", not "no evaluator".
            let outcome = tree
                .judge(&snapshot(), &identity(kind, "no_such_root/x", "y"))
                .await;
            assert_ne!(
                outcome.reason(),
                Some(UnsettledReason::KindWithoutPredicate),
                "`{kind}` is published as judgeable but the judge has no predicate for it"
            );
        }
    }

    /// The two kinds written for both directions are not among the judgeable
    /// ones: their absence from the list is what keeps a line recording an empty
    /// search from landing the row it was evidence against.
    #[test]
    fn the_ambiguous_kinds_are_not_published_as_judgeable() {
        for kind in RETIRED_KINDS {
            assert!(
                !JUDGEABLE_KINDS.contains(&kind),
                "`{kind}` means two opposite things and has no predicate"
            );
        }
    }

    /// An unknown kind is refused by name rather than treated as a miss: a check
    /// this platform cannot evaluate is not a check that came back empty. It is a
    /// property of the row, so the row is retracted to `undecided`.
    #[tokio::test]
    async fn an_unknown_kind_is_named_rather_than_missed() {
        let tree = CheckTree::new("/nonexistent", "main");
        let outcome = tree
            .judge(&snapshot(), &identity("resembles", "crates/x", "y"))
            .await;
        assert_eq!(outcome.state(), Some(ChangeState::Pending));
        assert!(
            outcome.is_unmeasurable(),
            "the state alone cannot say this row needs its check rewritten: {outcome:?}"
        );
        assert_eq!(
            outcome.reason(),
            Some(UnsettledReason::KindWithoutPredicate)
        );
        assert_eq!(
            outcome.why(),
            Some("there is no evaluator for a `resembles` check")
        );
    }

    /// A `grep` with no literal names nothing, so it cannot be run. Reading it as
    /// a miss would land the row on an empty search; it is a property of the row,
    /// so the row is retracted to `undecided`.
    #[tokio::test]
    async fn a_grep_with_no_literal_does_not_run() {
        let tree = CheckTree::new("/nonexistent", "main");
        let outcome = tree
            .judge(&snapshot(), &identity("grep", "crates/x", ""))
            .await;
        assert_eq!(outcome.state(), Some(ChangeState::Pending));
        assert!(
            outcome.is_unmeasurable(),
            "the state alone cannot say this row needs its check rewritten: {outcome:?}"
        );
        assert_eq!(
            outcome.reason(),
            Some(UnsettledReason::KindWithoutPredicate)
        );
        assert!(
            outcome.why().is_some_and(|why| why.contains("no literal")),
            "{outcome:?}"
        );
    }

    /// A check about another tree is refused before any git call, and refused as
    /// its own reason rather than as a miss -- this is the whole difference
    /// between a row about a sibling repository and an outstanding one. No
    /// revision can ever make this tree hold the path, so it is a property of the
    /// row and the row is retracted to `undecided`.
    #[tokio::test]
    async fn a_cross_repository_scope_is_unsettled_not_missed() {
        let tree = CheckTree::new("/nonexistent", "main");
        for kind in ["exists", "grep"] {
            let outcome = tree
                .judge(
                    &snapshot(),
                    &identity(kind, "specs/protocol-constants.md", "x"),
                )
                .await;
            assert_eq!(
                outcome.state(),
                Some(ChangeState::Pending),
                "{kind} must not answer for another tree"
            );
            assert_eq!(outcome.reason(), Some(UnsettledReason::ScopeOutsideTree));
        }
    }

    /// A repository that is not there is a reading, not a panic and not a pass:
    /// every answer it gives is "could not run", with the path in the reason.
    #[tokio::test]
    async fn a_repository_that_cannot_be_read_settles_nothing() {
        let tree = CheckTree::new("/nonexistent/tree", "main");
        let why = tree
            .snapshot()
            .await
            .expect_err("a repository that is not there has no snapshot");
        assert!(why.contains("/nonexistent/tree"), "{why}");
    }

    /// A predicate that is a finding written out whole answers `absent` on every
    /// pass, because no line of the tree can contain it. Read as a miss, the row
    /// stays in the outstanding set for good and a change that landed reads
    /// exactly like one that did not; it has to read as unattemptable instead.
    ///
    /// The row below is the shape the intake produces when one line carried two
    /// findings: the line is split at the first separator, and everything after
    /// it -- the second finding's own rendering included -- lands in the
    /// predicate field.
    #[tokio::test]
    async fn a_predicate_that_is_a_written_out_finding_retracts_the_row() {
        let tree = CheckTree::new("/nonexistent", "main");
        let outcome = tree
            .judge(
                &snapshot(),
                &identity(
                    "grep",
                    "crates/cog-agent/src/agent_kernel/runtime.rs",
                    "await_an_unscoped_read || grep \
                     crates/cog-agent/src/agent_kernel/runtime.rs \
                     :: an_unscoped_run_writes_no_census_row",
                ),
            )
            .await;
        // `pending` with a reason, not a state of its own: the row is still owed
        // -- nothing can measure it, which is the defect the reason names. The
        // state an earlier evaluator wrote is retracted rather than kept -- see
        // `CheckOutcome::state`.
        assert_eq!(outcome.state(), Some(ChangeState::Pending), "{outcome:?}");
        assert!(outcome.is_unmeasurable(), "{outcome:?}");
        assert_eq!(
            outcome.reason(),
            Some(UnsettledReason::PredicateIsARendering)
        );
        assert!(outcome.reason().is_some_and(|r| r.is_about_the_row()));
    }

    /// The separator and nothing else. `||`, `&&` and backticks are all ordinary
    /// contents of a literal -- `a || b` is a line of Rust -- so a rule that read
    /// them as evidence of a rendering would take real checks out of the
    /// measurable set, which is the opposite of what this is for.
    #[test]
    fn a_literal_is_a_rendering_only_when_it_carries_the_separator() {
        assert!(!predicate_is_a_rendering("a || b"));
        assert!(!predicate_is_a_rendering("a && b"));
        assert!(!predicate_is_a_rendering("`fn main`"));
        assert!(!predicate_is_a_rendering("cog_core::Task"));
        assert!(!predicate_is_a_rendering("crates/x::y"));
        assert!(predicate_is_a_rendering("crates/x :: fn thing"));
    }

    /// Reading a tree, `git grep` puts the revision in front of every line. Both
    /// shapes are parsed, because both reach this function and the wrong one
    /// parses cleanly into a path nobody has.
    #[test]
    fn a_grep_line_is_read_with_the_revision_off_and_the_text_whole() {
        let rev = "0".repeat(40);
        assert_eq!(
            parse_grep_line(
                &format!("{rev}:crates/x/tests/a.rs:41://! principle: feedback_x"),
                &rev
            ),
            Some((
                "crates/x/tests/a.rs".to_string(),
                "//! principle: feedback_x".to_string()
            ))
        );
        // The working directory's format, with no revision in front.
        assert_eq!(
            parse_grep_line("crates/x/tests/a.rs:41://! principle: feedback_x", &rev),
            Some((
                "crates/x/tests/a.rs".to_string(),
                "//! principle: feedback_x".to_string()
            ))
        );
    }

    /// The text is whatever follows the second colon, colons included: a line of
    /// source is the thing being read, and one holding `::` must not come back
    /// cut in half.
    #[test]
    fn a_grep_line_keeps_the_colons_in_the_text() {
        let rev = "0".repeat(40);
        assert_eq!(
            parse_grep_line(
                &format!("{rev}:crates/x/src/a.rs:7:let t = cog_core::Task;"),
                &rev
            ),
            Some((
                "crates/x/src/a.rs".to_string(),
                "let t = cog_core::Task;".to_string()
            ))
        );
    }

    /// A prefix that looks like the revision but is not one -- a path that merely
    /// starts with the same characters -- is left alone, and a line carrying no
    /// line number is not a line of the tree.
    #[test]
    fn a_path_that_merely_starts_like_the_revision_is_not_one() {
        let rev = "abc";
        assert_eq!(
            parse_grep_line("abcdef.rs:3:text", rev),
            Some(("abcdef.rs".to_string(), "text".to_string()))
        );
        assert_eq!(parse_grep_line("abcdef.rs::text", rev), None);
    }

    /// A repository holding exactly these files, at one commit on `main`.
    ///
    /// The repository it returns is a *bare* one, under `<dir>/bare`, because
    /// that is what a deployment mounts: the tree a running process measures is a
    /// git directory with no worktree beside it. The files are written into a
    /// scratch worktree and committed through that, which is how the same content
    /// would reach the real one.
    ///
    /// A real repository and not a stub, because what these tests ask -- whether
    /// a fixed string occurs in a file, and whether the line it occurs on is the
    /// dependency or a comment about it -- is answered by git. A stub would
    /// answer whatever the test had already assumed, which is nothing.
    ///
    /// The caller keeps the returned directory alive; [`CheckTree`] is built from
    /// `dir.path().join("bare")`.
    fn repo(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let bare = dir.path().join("bare");
        let work = dir.path().join("work");
        std::fs::create_dir_all(&work).expect("the scratch worktree");
        let bare = bare.to_str().expect("a path this host can spell");
        let work = work.to_str().expect("a path this host can spell");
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
        };
        git(&["init", "-q", "--bare", "-b", "main", bare]);
        for (relative, text) in files {
            let path = std::path::Path::new(work).join(relative);
            std::fs::create_dir_all(path.parent().expect("a file has a parent"))
                .expect("the directories the file goes in");
            std::fs::write(&path, text).expect("the fixture file");
        }
        git(&[
            "--git-dir",
            bare,
            "config",
            "user.email",
            "tree@cogneva.invalid",
        ]);
        git(&["--git-dir", bare, "config", "user.name", "tree"]);
        git(&["--git-dir", bare, "--work-tree", work, "add", "--all"]);
        git(&[
            "--git-dir",
            bare,
            "--work-tree",
            work,
            "commit",
            "-q",
            "-m",
            "fixture",
        ]);
        dir
    }

    /// The one revision every check in a fixture test is judged against.
    async fn fixture_snapshot(tree: &CheckTree) -> Snapshot {
        tree.snapshot()
            .await
            .expect("the fixture repository is readable")
    }

    /// Commit whatever the fixture's scratch worktree holds as the next revision.
    fn commit_all(dir: &tempfile::TempDir, message: &str) {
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
        };
        let bare = dir.path().join("bare");
        let bare = bare.to_str().expect("a spellable path");
        let work = dir.path().join("work");
        let work = work.to_str().expect("a spellable path");
        git(&["--git-dir", bare, "--work-tree", work, "add", "--all"]);
        git(&[
            "--git-dir",
            bare,
            "--work-tree",
            work,
            "commit",
            "-q",
            "-m",
            message,
        ]);
    }

    /// A landed row says the artifact is in this tree; it says nothing about
    /// whether this landing brought it. Asking the same predicate at the parent
    /// separates a landing that built something from one that recorded what was
    /// already there, and a root commit has no parent to ask.
    #[tokio::test]
    async fn a_landing_says_whether_the_artifact_arrived_with_it() {
        let dir = repo(&[("crates/a/src/lib.rs", "pub fn a() {}\n")]);
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        std::fs::write(
            dir.path().join("work").join("crates/a/src/lib.rs"),
            "pub fn a() {}\npub fn b() {}\n",
        )
        .expect("the second revision's file");
        commit_all(&dir, "second");
        let snapshot = fixture_snapshot(&tree).await;

        let arrived = identity(GREP_KIND, "crates/a/src/lib.rs", "pub fn b()");
        assert_eq!(tree.judge(&snapshot, &arrived).await, CheckOutcome::Landed);
        assert_eq!(
            tree.parent_observation(&snapshot, &arrived).await,
            "absent",
            "the parent does not hold the literal, so this landing brought it"
        );

        let early = identity(GREP_KIND, "crates/a/src/lib.rs", "pub fn a()");
        assert_eq!(tree.judge(&snapshot, &early).await, CheckOutcome::Landed);
        assert_eq!(
            tree.parent_observation(&snapshot, &early).await,
            "satisfied",
            "the parent already held the literal, so the landing recorded it rather than built it"
        );

        let root_only = repo(&[("crates/a/src/lib.rs", "pub fn a() {}\n")]);
        let root_tree = CheckTree::new(root_only.path().join("bare"), "main");
        let root = fixture_snapshot(&root_tree).await;
        assert_eq!(
            root_tree
                .parent_observation(
                    &root,
                    &identity(GREP_KIND, "crates/a/src/lib.rs", "pub fn a()")
                )
                .await,
            "unreadable",
            "a root commit has no parent, and that says nothing about the row"
        );
    }

    /// What moved between two revisions, and the two sides a rename has: a row
    /// scoped to the old name is as affected as one scoped to the new one, and a
    /// diff that named only the destination would leave the first reading as
    /// untouched until the slower sweep reached it.
    #[tokio::test]
    async fn the_paths_between_two_revisions_name_both_sides_of_a_rename() {
        let dir = repo(&[
            ("crates/a/src/lib.rs", "pub fn a() {}\n"),
            ("crates/b/src/lib.rs", "pub fn b() {}\n"),
        ]);
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let first = tree.rev().await.expect("the fixture head resolves");

        let work = dir.path().join("work");
        std::fs::rename(
            work.join("crates/b/src/lib.rs"),
            work.join("crates/b/src/moved.rs"),
        )
        .expect("a file the second revision renames");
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
        };
        let bare = dir.path().join("bare");
        let bare = bare.to_str().expect("a spellable path");
        let work = work.to_str().expect("a spellable path");
        git(&["--git-dir", bare, "--work-tree", work, "add", "--all"]);
        git(&[
            "--git-dir",
            bare,
            "--work-tree",
            work,
            "commit",
            "-q",
            "-m",
            "second",
        ]);

        let head = tree.rev().await.expect("the second head resolves");
        let changed = tree
            .changed_paths(&first, &head)
            .await
            .expect("two commits this repository carries");

        assert!(
            changed.contains(&"crates/b/src/lib.rs".to_string()),
            "the name the file left is changed too: {changed:?}"
        );
        assert!(
            changed.contains(&"crates/b/src/moved.rs".to_string()),
            "the name the file took is named: {changed:?}"
        );
        assert!(
            !changed.contains(&"crates/a/src/lib.rs".to_string()),
            "a file neither side of the rename names is not changed: {changed:?}"
        );
    }

    /// The line a revision sits on is read once, and three things about it are
    /// what the live-revision reading rests on: a commit is on its own line, the
    /// commits before it are too, and the prefix an image tag carries names the
    /// same commit as the full hash a measurement carries.
    ///
    /// The last one is the whole reason the revision is resolved instead of
    /// compared: the two sides of that comparison are written by different
    /// producers, and a reading that compared them as text would report every
    /// row as foreign.
    #[tokio::test]
    async fn a_revision_is_read_into_the_line_it_sits_on() {
        let dir = repo(&[("crates/a/src/lib.rs", "pub fn a() {}\n")]);
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let first = tree.rev().await.expect("the fixture head resolves");

        let work = dir.path().join("work");
        std::fs::write(
            work.join("crates/a/src/lib.rs"),
            "pub fn a() {}\npub fn b() {}\n",
        )
        .expect("a second revision to commit");
        let out = std::process::Command::new("git")
            .args([
                "--git-dir",
                dir.path().join("bare").to_str().expect("a spellable path"),
                "--work-tree",
                work.to_str().expect("a spellable path"),
                "commit",
                "-q",
                "-a",
                "-m",
                "second",
            ])
            .output()
            .expect("git on the test host");
        assert!(
            out.status.success(),
            "the second fixture commit: {}",
            String::from_utf8_lossy(&out.stderr)
        );

        let head = tree.rev().await.expect("the second head resolves");
        let reach = tree
            .reach("main")
            .await
            .expect("main is a line of development");
        assert_eq!(reach.head(), head.as_str());
        assert!(reach.contains(&head), "a commit is on its own line");
        assert!(
            reach.contains(&first),
            "a commit the head descends from is on the same line"
        );

        let tag = &head[..12];
        let from_tag = tree
            .reach(tag)
            .await
            .expect("a tag's prefix names the commit");
        assert_eq!(from_tag.head(), head.as_str());
        assert!(from_tag.contains(&first));

        assert!(
            !reach.contains(&"0".repeat(40)),
            "a commit this repository does not carry is not on the line"
        );
        assert!(
            tree.reach("no-such-revision").await.is_err(),
            "a revision nothing can resolve is a failure, not an empty line"
        );
    }

    /// The literal of a debt check is the dependency's own assignment, not its
    /// name.
    ///
    /// A manifest that mentions a crate in a comment -- which the project's own
    /// gateway does, a few lines above the dependency it is about -- would
    /// otherwise keep a paid dependency reading as owed forever. What a
    /// dependency declaration is, is the assignment; a comment is not one.
    #[tokio::test]
    async fn a_dependency_left_only_in_a_comment_is_a_dependency_that_is_gone() {
        let dir = repo(&[(
            "crates/cog-gateway/Cargo.toml",
            "# the gateway serves cog-llm's table from its own copy\n[dependencies]\n",
        )]);
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let snapshot = fixture_snapshot(&tree).await;
        assert_eq!(
            tree.judge(
                &snapshot,
                &identity(
                    DEPENDENCY_EDGE_KIND,
                    "crates/cog-gateway/Cargo.toml",
                    "cog-llm ="
                )
            )
            .await,
            CheckOutcome::Landed
        );
    }

    /// And the same check against a manifest that still declares it reads as a
    /// debt still owed -- including when what it declares is a *different* crate
    /// whose name merely begins the same way.
    #[tokio::test]
    async fn a_declared_dependency_is_still_owed_and_a_longer_name_is_not_it() {
        let dir = repo(&[(
            "crates/cog-gateway/Cargo.toml",
            "[dependencies]\ncog-llm-extra = { workspace = true }\n",
        )]);
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let snapshot = fixture_snapshot(&tree).await;
        let scope = "crates/cog-gateway/Cargo.toml";
        assert_eq!(
            tree.judge(
                &snapshot,
                &identity(DEPENDENCY_EDGE_KIND, scope, "cog-llm =")
            )
            .await,
            CheckOutcome::Landed,
            "a longer crate's name is not the dependency this check names"
        );
        assert_eq!(
            tree.judge(
                &snapshot,
                &identity(DEPENDENCY_EDGE_KIND, scope, "cog-llm-extra =")
            )
            .await,
            CheckOutcome::Absent
        );
    }

    /// `gone` is the mirror of `grep` under a name whose direction is written on
    /// it: a literal the tree still holds reads as owed, and one it no longer
    /// holds reads as landed -- the opposite of what `grep` answers for the same
    /// line, which is the whole reason the demand needs a name of its own.
    #[tokio::test]
    async fn a_gone_check_is_a_grep_read_the_other_way() {
        let dir = repo(&[("crates/x/src/lib.rs", "pub struct ProjectKind;\n")]);
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let snapshot = fixture_snapshot(&tree).await;
        let scope = "crates/x/src/lib.rs";
        assert_eq!(
            tree.judge(&snapshot, &identity(GONE_KIND, scope, "ProjectKind"))
                .await,
            CheckOutcome::Absent,
            "the tree still holds it, so the demand to be gone is not met"
        );
        assert_eq!(
            tree.judge(&snapshot, &identity(GONE_KIND, scope, "SomeOtherName"))
                .await,
            CheckOutcome::Landed,
            "the tree does not hold it, so the demand is met"
        );
        // The ordinary check reads the same line the other way round.
        assert_eq!(
            tree.judge(&snapshot, &identity(GREP_KIND, scope, "ProjectKind"))
                .await,
            CheckOutcome::Landed
        );
    }

    /// The same two kinds over a path the tree no longer has, which is where
    /// they stop being mirrors of one another.
    ///
    /// A check that asks for something to be present is answered by the tree not
    /// having the path: the literal is not there. Left unsettled instead, the row
    /// settles only if that exact path comes back, so a path that moved leaves it
    /// re-asked forever and the retry window resolves nothing. The demand to be gone
    /// keeps its unsettled reading over the same path, because there the answer
    /// would be the debt paid, and a declaration whose path merely drifted would
    /// have collected on a search nobody ran.
    #[tokio::test]
    async fn a_grep_over_a_path_the_tree_lost_is_owed_and_a_gone_check_is_left_unsettled() {
        let dir = repo(&[("crates/x/src/lib.rs", "pub struct ProjectKind;\n")]);
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let snapshot = fixture_snapshot(&tree).await;
        let scope = "crates/x/src/gone.rs";
        assert_eq!(
            tree.judge(&snapshot, &identity(GREP_KIND, scope, "ProjectKind"))
                .await,
            CheckOutcome::Absent,
            "a path the tree does not have holds nothing this check asks for"
        );
        let demand = tree
            .judge(&snapshot, &identity(GONE_KIND, scope, "ProjectKind"))
            .await;
        assert_eq!(
            demand.reason(),
            Some(UnsettledReason::ScopeAbsentInRevision),
            "{demand:?}"
        );
        assert_eq!(
            demand.state(),
            None,
            "a debt must not be paid off by a search that never ran"
        );
    }

    /// A module is named the way its own file declares it, so the declaration
    /// still in the core's module list is the move still owed -- and that a
    /// declaration is a substring search is what lets `pub mod X;` answer for
    /// `mod X;`.
    #[tokio::test]
    async fn a_module_still_declared_by_the_core_is_still_owed() {
        let dir = repo(&[(
            "crates/cog-core/src/lib.rs",
            "pub mod admission;\npub mod build_gate;\n",
        )]);
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let snapshot = fixture_snapshot(&tree).await;
        let list = "crates/cog-core/src/lib.rs";
        assert_eq!(
            tree.judge(
                &snapshot,
                &identity(MODULE_RELOCATION_KIND, list, "mod admission;")
            )
            .await,
            CheckOutcome::Absent
        );
        assert_eq!(
            tree.judge(
                &snapshot,
                &identity(MODULE_RELOCATION_KIND, list, "mod audit;")
            )
            .await,
            CheckOutcome::Landed
        );
    }

    /// A debt check with no literal names the path itself, which is the arm
    /// covering `exists`'s inverse as well as `grep`'s.
    #[tokio::test]
    async fn a_debt_check_with_no_literal_asks_for_the_path_to_be_gone() {
        let dir = repo(&[("crates/gone/old.rs", "fn x() {}\n")]);
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let snapshot = fixture_snapshot(&tree).await;
        assert_eq!(
            tree.judge(
                &snapshot,
                &identity(DEPENDENCY_EDGE_KIND, "crates/gone/old.rs", "")
            )
            .await,
            CheckOutcome::Absent
        );
        assert_eq!(
            tree.judge(
                &snapshot,
                &identity(DEPENDENCY_EDGE_KIND, "crates/gone/new.rs", "")
            )
            .await,
            CheckOutcome::Landed
        );
    }

    /// A debt check about a path this tree does not hold is left unsettled, and
    /// never read as paid: a mistyped scope would otherwise close an account
    /// nobody paid, silently and for good.
    ///
    /// Both ways a scope can fail to answer are exercised -- a top-level entry
    /// the project does not have at all, and a directory that is there but does
    /// not hold the file -- because they arrive by different routes and only the
    /// first is caught by the root check. The two are different reasons, and the
    /// difference is the whole point: the first is structural and no revision
    /// will change it, so it is a property of the row and the row is retracted;
    /// the second may be answered by a later revision, so the row is left where a
    /// document put it. Sharing one reason froze the second kind in a retry
    /// window that could never resolve them.
    #[tokio::test]
    async fn a_debt_check_about_a_path_outside_the_tree_is_left_unsettled() {
        let dir = repo(&[("crates/other/src/lib.rs", "pub fn x() {}\n")]);
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let snapshot = fixture_snapshot(&tree).await;
        // `elsewhere` is not a top-level entry this project has, so the tree can
        // never hold the path -- a row property.
        let outside = tree
            .judge(
                &snapshot,
                &identity(DEPENDENCY_EDGE_KIND, "elsewhere/Cargo.toml", "cog-llm ="),
            )
            .await;
        assert_eq!(
            outside.reason(),
            Some(UnsettledReason::ScopeOutsideTree),
            "{outside:?}"
        );
        assert!(outside.reason().is_some_and(|r| r.is_about_the_row()));
        assert_eq!(outside.state(), Some(ChangeState::Pending), "{outside:?}");
        assert!(outside.is_unmeasurable(), "{outside:?}");
        // `crates` exists but `crates/gone` does not: a later revision can add it,
        // so this is about the look and the row is not touched.
        let absent = tree
            .judge(
                &snapshot,
                &identity(DEPENDENCY_EDGE_KIND, "crates/gone/Cargo.toml", "cog-llm ="),
            )
            .await;
        assert_eq!(
            absent.reason(),
            Some(UnsettledReason::ScopeAbsentInRevision),
            "{absent:?}"
        );
        assert!(!absent.reason().is_some_and(|r| r.is_about_the_row()));
        assert_eq!(absent.state(), None, "a re-runnable scope must move no row");
    }

    /// The expression the principle registry is read with, through the reader
    /// that actually uses it.
    ///
    /// Two things ride on that expression and neither is visible to a test that
    /// hands the parser its lines itself -- which is every other test of it. The
    /// first is that it carries the prefix the stripper carries, because the two
    /// are read as one shape from two directions. The second is the anchor: an
    /// unanchored pattern is a hit anywhere on the line, and this tree is full of
    /// prose that names the convention, so a file saying so in a sentence would
    /// be read as declaring a gate in the account that is keyed by slug.
    #[tokio::test]
    async fn the_registry_read_selects_a_header_and_not_prose_about_the_convention() {
        use crate::principle_measure::{platform_declaration_pattern, Declarations};
        use cog_core::contract::principle_ledger::PLATFORM_REGISTRY_FILES;

        let dir = repo(&[
            ("crates/x/tests/a.rs", "//! principle: feedback_x\n"),
            (
                "crates/x/src/lib.rs",
                "// the //! principle: marker belongs on the test module\n",
            ),
        ]);
        let tree = CheckTree::new(dir.path().join("bare"), "main");
        let rev = tree.rev().await.expect("the fixture head resolves");
        let lines = tree
            .matching_lines(
                &rev,
                PLATFORM_REGISTRY_FILES,
                &platform_declaration_pattern(),
            )
            .await
            .expect("git answers for the fixture tree");

        assert_eq!(
            lines.len(),
            1,
            "the expression selected {lines:?}: it is not the prefix at the start of a line"
        );
        let registry = Declarations::parse(&lines);
        assert_eq!(registry.gate_for("feedback_x"), Some("crates/x/tests/a.rs"));
    }

    /// A declaration the judge could never settle is refused where it is
    /// written, and each refusal names the line it is.
    ///
    /// The shapes below all used to reach the account: the tool's own schema
    /// suggested `absent`, which is retired; a scope with an absolute path or a
    /// space in it named a place this tree does not have; a literal that was a
    /// whole finding carried the separator findings are split on. Every one of
    /// them answers `unsettled` on every pass, so the row reads as work still
    /// owed and nothing can ever pay it off. Read from the vocabulary rather
    /// than from this test's own list, so a kind retired later is refused here
    /// the day it retires.
    #[test]
    fn a_declaration_no_look_could_settle_is_refused_at_the_write_point() {
        let cases = [
            ("absent", "crates/", "fn a()", "retired_kind"),
            ("missing", "crates/", "fn a()", "retired_kind"),
            ("contains", "crates/", "fn a()", "unknown_kind"),
            ("", "crates/", "fn a()", "unknown_kind"),
            ("grep", "/root/cogneva", "fn a()", "scope_outside_tree"),
            ("grep", "crates/ deploy/", "fn a()", "scope_outside_tree"),
            ("grep", "../cogneva", "fn a()", "scope_outside_tree"),
            ("grep", "crates/", "", "literal_blank"),
            (
                "grep",
                "crates/",
                "grep crates/ :: fn a()",
                "literal_is_a_rendering",
            ),
        ];
        for (kind, scope, literal, expected) in cases {
            let refused = measurable_identity(kind, scope, literal).expect_err(&format!(
                "{kind:?}/{scope:?}/{literal:?} 被判据面答得了，而它答不了"
            ));
            assert_eq!(
                refused.code(),
                expected,
                "{kind:?}/{scope:?}/{literal:?} 拒错了理由：{refused:?}"
            );
            assert!(
                !refused.reason().is_empty(),
                "拒了却没说清是哪一条线：{refused:?}"
            );
        }

        // 阳性对照：判据面答得了的形状原样通过，身份逐字节保留（多看一格空白
        // 或大小写就是把这一条改成了另一条变更）。
        let accepted = [
            ("grep", "crates/", "fn a()"),
            ("grep", ".", "fn a()"),
            ("exists", "docs/x.md", ""),
            ("gone", "deploy/old.yaml", ""),
            ("dependency_edge", "crates/cog-core", "tokio"),
        ];
        for (kind, scope, literal) in accepted {
            let identity = measurable_identity(kind, scope, literal)
                .unwrap_or_else(|refused| panic!("{kind:?}/{scope:?} 被误拒：{refused:?}"));
            assert_eq!(identity.kind, kind);
            assert_eq!(identity.scope, scope);
            assert_eq!(identity.literal, literal);
        }
    }
}
