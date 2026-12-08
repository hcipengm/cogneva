#!/usr/bin/env python3
# census-keep: shapes=truncations,file-destroys — 账的 TSV 逐行列数与报告摘要：完整行在账/文件里、行数先按列校验；迁入后删源文件与 withdraw 的 DELETE 是账自身的操作，由各自的测试与 --dry-run 兜住
"""Measure what a cold rebuild would have to reproduce, and account for the rest.

The account (`change_ledger` in the running platform) is append-only: a row is
recorded when a document declares it and nothing takes it back. The seed is a
pure function of today's corpus -- the fold over the documents plus the debt
registries -- so replaying it can never equal an account that accumulated over
weeks. That is not a defect in either one, and it is why "rebuild the account and
compare the row sets" cannot be the criterion: on a fresh database the rebuilt
set *is* today's seed, and comparing that with itself proves nothing.

What the criterion can be, and what this script measures, is the shape of the
difference between the two:

  * the seed must be a subset of the account. A seed row the account does not
    have is work declared and never entered -- the one direction that is a real
    gap, and the reason a plain subset check in the other direction would hide it.
  * every account row the seed does not have must be placed in a closed set of
    reasons, and each one is printed by name. The set is a partition, in a fixed
    order, and every row lands in exactly one: a rendering is not a check
    (`garbled`), probe text was never a change (`fixture`), a check the fold
    refuses to mint is a spelling that stopped working rather than a row that went
    missing (`retired_kind`), a scope outside the tree can only ever be unsettled
    (`out_of_tree`), a declaring document that is not in today's extraction input
    cannot be reproduced by the fold (`doc_not_in_blocks`), the account has already
    retired the row so the demand is carried by whatever replaced it (`retired`),
    the row is one a hand-written re-declaration corrected and the fold was never
    asked for it in that spelling (`declared` -- and a retirement request filed
    beside the declarations is not one, so a request cannot excuse the row it asks
    to retire), and then `fold_lost_it` -- the
    document *is* in the input, the fold did not refuse the check, the account has
    not retired the row, and the row is still missing -- which is the only one that
    is a defect. `fold_lost_it` and `unattributed` (a row whose `sources` names no
    document, so nothing can place it) are what make this exit non-zero; the other
    sizes are readings, and `doc_not_in_blocks` is how far the extraction lags the
    corpus.

The last two arms are the ones a partition by *shape* misses. A retired row and a
row the fold lost have the same three fields; what separates them is that the
account records the first as a tombstone and the corpus records the second as a
correction -- neither of which is in the row. Checking the state and the
declarations costs two reads and removes both false positives, and without them
the defect is unsatisfiable for the same reason `retired_kind` was: no repair to
the fold can produce a row the account has retired.

`retired_kind` earns its place between `fixture` and `out_of_tree` because it is
what makes `fold_lost_it` mean anything. The fold refuses a check when its kind no
longer carries a predicate, and the account -- which is append-only -- keeps every
row the old spelling minted. Those rows are account-only for a reason that has
nothing to do with the fold's work, and counting them as lost rows would make the
defect unsatisfiable: no repair to the fold could ever clear it. The refused
checks are read from the fold's own `--declined` output rather than from a rule
about kinds retyped here, because a second copy of "which kinds are dead" is a
reading that keeps saying a kind is live after the fold stopped minting it.

The partition runs over the rows the fold does not produce, and that is the whole
of what it can say about a scope: a row the fold still declares is in neither side
of it. So where a scope points is a second reading, over the whole account and
beside the partition -- `out_of_scope`, printed with its own count and never
folded into the table above. It needs one thing the partition does not: a
declaration, in `specs/ledger/scope_roots.txt`, of which trees the account measures
beyond the one it measures in. Without that file the reading is a boundary
(`out_of_tree`) and nothing more; with it, a scope under none of the declared
roots is a row no criterion this account runs can ever settle. See the constant.

The `sources` column is what makes the partition a partition rather than a guess:
it names the document that declared each row, so "the fold cannot reproduce this"
becomes checkable against the fold's own input instead of being inferred from the
row's shape.

The comparison is on the identities exactly as both sides spell them. It is not
normalised, and that is a correction: an earlier version stripped double quotes
on the premise that they were the projection's rendering, and the premise is
false. Measured 2026-10-13, the 63 quote-bearing account rows are checks like
`Cargo.toml | version = "0.5.8"` whose quotes are in the tree, 56 of the 63 are
`landed` -- the quoted form is the form a measurement found -- and *no* account
row has an unquoted twin. There is no second spelling to repair, and a comparison
that folded quotes away would have hidden any that appeared later: an identity
transform used as a criterion is a criterion with a blind spot exactly where the
defect would be. So `normalise` survives only as a printed diagnostic, beside the
raw diff; the verdict is the raw one.

Read side: the account is reached through `ledger-declare.py --states --sources`,
the same door the projection reads it by, with the source column on the same
statement. The raw table read through `COPY ... FORMAT csv` re-escapes the quotes
inside fields -- the two doors returned 188 rows one way and 168 the other for
the same table -- so a reading taken through the wrong one cannot be attributed.
And the sources ride in the same query rather than a second one: the declarer runs
between any two reads, so a row in the first snapshot and not the second would
arrive with no documents and be judged `unattributed`, which is a defect. One
door, one statement, one snapshot.
"""

import argparse
import importlib.util
import json
import os
import pathlib
import subprocess
import sys
import tempfile

HERE = pathlib.Path(__file__).resolve().parent


def _project_root() -> pathlib.Path:
    """The tree that holds `internal-docs/` and `specs/`.

    Found by the directory, not by counting `..` from this file. The drill moved
    with the ledger from `projects/cogneva/scripts/` to `scripts/ledger/`, and
    the count was raised by one to compensate -- the assumption survived the
    move, the failure did not show. A count that is off by one produces paths
    that do not exist, and a drill that finds no inputs reports a clean fold.

    `COGNEVA_LEDGER_TREE` names the tree explicitly, same reason as the declare
    reader's: the script and the corpus can live in different checkouts.
    """
    named = os.environ.get("COGNEVA_LEDGER_TREE", "")
    if named:
        return pathlib.Path(named)
    here = pathlib.Path(__file__).resolve().parent
    for candidate in (here, *here.parents):
        if (candidate / "internal-docs").is_dir():
            return candidate
        nested = candidate / "projects" / "cogneva"
        if (nested / "internal-docs").is_dir():
            return nested
    return here.parents[1] / "projects" / "cogneva"


ROOT = _project_root()
LEDGER = ROOT / "specs" / "ledger"

# The fold's inputs, named here rather than reached through `refresh-ledger.sh`
# because the drill needs the declarations alone: the refresh also writes the
# projection files and queues them on the intake, and a drill that wrote to the
# account it is measuring would be measuring itself.
#
# These are *not* the same arguments the refresh passes, and the difference is
# measured rather than assumed: the refresh also passes `--repo`,
# `--direction-rev` and `--states`, and with them the fold expands the direction
# of an old spelling before deciding what to mint. Folding without them is what a
# reader of this drill gets, and the two runs disagree by a lot -- the refused
# list goes from 139 rows to 4, the seed from 1383 identities to 1557, and
# `fold_lost_it` from 5 to 128 -- so the reading is only comparable with another
# reading taken the same way.
BLOCKS = LEDGER / "inputs" / "all_blocks.txt"
VREPORTS = LEDGER / "inputs" / "vreports"
REPAIRS = LEDGER / "repairs.tsv"
CORPUS = "internal-docs"

# Where a row's minting text can still be found when it is not in today's corpus.
# `REPORTS` and `XU` are every extraction output still on disk -- not only the ones
# `collect` folded in -- and `RETIRED` is the registry of readings that were
# withdrawn. Both are read beside the partition, never inside it: they answer a
# question the population cannot (why a row is account-only), and folding them into
# `REASONS` would move rows between arms on evidence the arms do not otherwise use.
REPORTS = LEDGER / "inputs" / "xreports"
XU = LEDGER / "inputs" / "xu"
RETIRED = LEDGER / "inputs" / "superseded" / "RETIRED.tsv"
# The blocks `withdraw` cut out of the reports, kept one file per document. They are
# the only evidence that names an *identity* as withdrawn rather than a document:
# `RETIRED.tsv` answers "this document had a reading taken back", which cannot say
# whether the row in hand was in that reading. Overridable so a fixture can own it.
SUPERSEDED = LEDGER / "inputs" / "superseded"

# Zero-filled and in the order they are tried, so a reason that drops to nothing
# still reports as a zero rather than disappearing from the table. A reading that
# vanishes when it is empty cannot be told from a reading nobody took.
REASONS = (
    "garbled",
    "fixture",
    "retired_kind",
    "out_of_tree",
    "out_of_scope",
    "narrowed",
    "doc_not_in_blocks",
    "retired",
    "declared",
    "twin",
    "fold_lost_it",
    "unattributed",
)

# The two that are defects rather than boundaries, and the reason this script can
# go red. `fold_lost_it` says the declaring document is in today's input and the
# identity is still missing; `unattributed` says the row names no document at
# all, so nothing about it can be checked.
DEFECTS = ("fold_lost_it", "unattributed")

# Two exit codes, because a row the fold declared and the intake has not folded
# yet is not the same finding as a row that was folded and then went missing.
# `seed - account` is one subtraction and the two live in it side by side: the
# intake's own backlog answers the first (`folded_at IS NULL`), and anything
# left over was queued, folded, and dropped -- a defect on the account's side,
# as serious as `fold_lost_it`. Reporting both as exit 1 made the one moment
# the drill is *supposed* to be red (a fold change landing ahead of the refresh
# that folds it in) look exactly like the one moment it must not be, and a
# reader who saw red had no way to tell which. 4 is the window: "not decidable
# yet, N declared and not entered", never green and never a defect.
EXIT_DEFECT = 1
EXIT_WINDOW = 4  # cap: fixed — 退出码约定：4 = 未决窗口（0/1/2/3 各有其义，见本文件头）
# keep: 删掉这个值，演练把「未决」读成别的退出码，与 0/1/2/3 混成同一种结局；由本文件头的退出码约定兜住

# What a probe or a fixture names itself. These reached the account as rows
# because nothing rejects a declaration that no reading can ever settle: a path
# that never existed in the tree is measured `absent` forever, and its state will
# read `landed` or `pending` for as long as the account keeps it.
#
# The list is a proposal with a source -- how the probes on this platform named
# themselves -- not a fact about the tree, so it is an override point rather than a
# constant: when `fixture-markers.txt` sits beside the ledger's other inputs it is
# the list, one marker per line with `#` comments; absent it, these four are. A
# word added there changes both the drill's report and the producer's retirements,
# because both read this one value.
FIXTURE_MARKERS_FILE = LEDGER / "fixture-markers.txt"
FIXTURE_MARKERS_DEFAULT = ("nothing_like_this", "whatever", "probe_", "example_")


def read_rule_lines(path: pathlib.Path) -> tuple:
    """The listed words of a rule file: one per line, `#` starts a comment.

    Shared by both rule files so a change of format is a change in one place, and
    so neither loader can drift into reading the same file two ways.
    """
    lines = (
        line.split("#", 1)[0].strip()
        for line in path.read_text(encoding="utf-8").splitlines()
    )
    return tuple(line for line in lines if line)


def load_fixture_markers() -> tuple:
    if FIXTURE_MARKERS_FILE.exists():
        markers = read_rule_lines(FIXTURE_MARKERS_FILE)
        if markers:
            return markers
    return FIXTURE_MARKERS_DEFAULT


FIXTURE_MARKERS = load_fixture_markers()

# The paths the account means to measure beyond the tree it measures in. A check
# whose scope names another tree -- a sibling repository, the host filesystem --
# never runs here, so it is unsettled for as long as the account holds it: a row
# with no possible reader. The way out is to say which of those trees the account
# actually means to hold, and retire the ones it does not.
#
# That is a decision, not a measurement: the tree it measures in is readable from
# the tree, but "and also this one" is somebody saying so. So the file's
# *existence* is the declaration and its *contents* are the answer, and the two
# cases a reader is most likely to conflate are kept apart: no file reads as
# `None` -- nobody has said which trees the account measures, so a scope outside
# this one stays a boundary reading and nothing is retired on it -- while the file
# with nothing in it reads as `()`, the account having answered that this tree is
# the only one it reads. The difference matters more here than anywhere else in
# this script: taken as a declaration, an empty list retires every row that names
# a sibling repository -- and those rows are real, they are simply measured
# elsewhere. An undeclared root must therefore leave the row where it is, and the
# only safe way to write that is `None`.
#
# "The tree" here means the git tree, not the directory it is checked out into,
# and the difference is visible rows rather than a pedantic one: `CLAUDE.md` is a
# symlink excluded through `.git/info/exclude`, and `demo-out/…` and
# `demo_panorama_60s.mp4` are ignored build artifacts, so all three are in the
# worktree and in no revision. A reader who takes the roots to describe the
# checkout will read those rows as wrongly placed; they are exactly as placed as
# the rule says, because the judge reads revisions and never the directory.
SCOPE_ROOTS_FILE = LEDGER / "scope_roots.txt"


def load_scope_roots() -> "tuple | None":
    """The declared extra measurement roots, or `None` when none are declared.

    The file's *existence* is the declaration and its *contents* are the answer,
    so the two cases a reader is most likely to conflate are kept apart:

      * no file -> `None`: nobody has said which trees the account measures, so
        the reading stays a boundary and nothing is retired on it.
      * the file, with nothing in it -> `()`: the account has answered, and the
        answer is that this tree is the only one it reads. Every row outside the
        tree is then genuinely unreadable here, which is what makes an empty file
        a finding rather than a blank.

    Written as `None` versus `()` rather than as "empty means undeclared" because
    the retirements are not tombstones: if a second tree is ever mounted for the
    judge, the rows come back measurable and the retirement clears itself. A
    declaration that named a tree the judge cannot reach would instead hold those
    rows in the outstanding set indefinitely, on the strength of a claim that is
    not true.
    """
    if SCOPE_ROOTS_FILE.exists():
        return read_rule_lines(SCOPE_ROOTS_FILE)
    return None


SCOPE_ROOTS = load_scope_roots()


def resolve_scope_roots(path: "str | None") -> "tuple | None":
    """The roots in force: the named file's, else the ledger's own, else none.

    A named file that is absent reads as undeclared, and one that is present reads
    as its contents -- empty included, for the reason above. So the override obeys
    the same rule as the ledger's own file instead of quietly meaning "no roots"
    when what it shows is a file nobody filled in.
    """
    if path:
        candidate = pathlib.Path(path)
        if candidate.exists():
            return read_rule_lines(candidate)
        return None
    return SCOPE_ROOTS


# The hand-written re-declarations: one TSV per round, written when a block
# document's check was rendered in a shape no reading can measure and the row had
# to be declared again with the spelling the tree actually has. They are the only
# record of that correction -- the refresh writes its declarations to a temporary
# file that never enters the repository -- so they are also the only thing that can
# tell a row the fold lost from a row the fold was handed a correction for.
#
# The directory holds **two** kinds of request and only one of them is a
# declaration: a retirement request lands there too, with the same first three
# columns and a fourth that names the reason the row is being let go under. See
# `RETIREMENT_REASONS`.
DECLARATIONS_DIR = LEDGER / "declarations"

# The reasons a retirement request carries, as its fourth column spells them.
#
# Defined here rather than in the producer that writes them, because this module is
# the one that has to read those rows back and tell them from a declaration, and
# the producer loads this module. One definition, read from both sides: a reason
# added on the writing side alone would put request rows back into the declaration
# set, and a defect -- a row the corpus lost -- would be quietly excused by the
# very file that asks for it to be retired.
REASON_SUPERSEDED = "superseded"
REASON_OUT_OF_SCOPE = "out_of_scope"
REASON_FIXTURE = "fixture"
REASON_SURFACE_MOVED = "surface_moved"
# The row's question has been answered in the host's own account: a gate exists,
# and it is a carrier in a tree this account's checks cannot search. The word is
# not a statement about where the row's scope is -- that is why it is not
# `out_of_scope` -- but about who answered it.
REASON_ANSWERED_ELSEWHERE = "answered_elsewhere"
RETIREMENT_REASONS = (REASON_SUPERSEDED, REASON_OUT_OF_SCOPE, REASON_FIXTURE,
                      REASON_SURFACE_MOVED, REASON_ANSWERED_ELSEWHERE)


def load_declarations(directory: "pathlib.Path | None" = None) -> dict:
    """The identities the declarations spell, each mapped to the files that spell it.

    Columns 1-3 of every `*.tsv` under the directory, which are the same three the
    fold's own output carries. Comment lines and blank lines are dropped; nothing
    is parsed out of a field, because a `#` inside a document name is part of the
    name.

    A row whose fourth column is one of `RETIREMENT_REASONS` is skipped: that file
    asks for the row to be let go, which is the opposite of declaring it. The fourth
    column is what separates the two -- a re-declaration puts the document the
    demand came from there, a retirement request puts the reason it is being retired
    under -- and it is read as a whole field, so a document whose name happens to
    contain a reason word is still a declaration.

    The skip is by the row's own shape rather than by the file it sits in, because
    neither directory has a written contract about which requests belong in it, and
    a guard that trusted the filing would not catch the next round's request. What
    it guards is not a count: a request excusing its own row turns a `fold_lost_it`
    defect green.

    Keyed on the whole identity rather than on the `(scope, literal)` pair the
    refusal list uses, because the kind is what the correction is *about* here: a
    block still writing `absent X :: Y` gives the row `gone X :: Y` the fold mints
    from the corrected spelling, and the pair holds both.

    The files are kept with each identity rather than counted: a reading whose whole
    value is telling a reader which document to rewrite is not a reading if it
    reports a size.
    """
    directory = DECLARATIONS_DIR if directory is None else directory
    out = {}
    if not directory.is_dir():
        return out
    for path in sorted(directory.glob("*.tsv")):
        for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
            if not line.strip() or line.lstrip().startswith("#"):
                continue
            parts = line.split("\t")
            if len(parts) < 3:
                continue
            if len(parts) > 3 and parts[3] in RETIREMENT_REASONS:
                continue
            out.setdefault(tuple(parts[:3]), set()).add(path.name)
    return out


DECLARATIONS = load_declarations()


def resolve_declarations(path: "str | None") -> dict:
    """The declarations in force: the named directory's, else the ledger's own.

    An override that names a directory which is not there declares nothing, the
    same way a named scope-roots file that is absent does: the reading is taken
    from what is on disk, and a path that does not exist is not a declaration that
    the corpus is empty.
    """
    if path:
        candidate = pathlib.Path(path)
        if candidate.is_dir():
            return load_declarations(candidate)
        return {}
    return DECLARATIONS


def names_a_fixture(text: str, marker: str) -> bool:
    """Whether `marker` stands at the head of an identifier in `text`.

    The markers name fixtures the way a fixture names itself: `probe_tmp_file`,
    `whatever.rs`, `example_foo`. A marker buried inside a longer word says the
    opposite of what it looks like -- `feedback_a_probe_must_carry_its_own_verdict`
    is a principle *about* probes, not a probe -- so position is the whole
    discrimination, and a bare `in` test throws it away. Measured on the account
    this cost 26 real principles their ledger rows: each was retired as a fixture
    while its principle row stayed `unenforced`, and the two accounts then
    disagreed for as long as anyone cared to look.
    """
    start = 0
    while True:
        i = text.find(marker, start)
        if i < 0:
            return False
        if i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_"):
            return True
        start = i + 1


def is_fixture(scope: str, literal: str) -> bool:
    """Whether this identity names a probe rather than an artifact.

    The one definition, so the fixture arm of `classify` and the scope arm read
    the same word list the same way: two recognisers for one list would drift, and
    the drift would show up as a row retired under one reason by one caller and
    left alone by the other.
    """
    return any(names_a_fixture(text, marker)
               for marker in FIXTURE_MARKERS
               for text in (literal, scope))

# The kind the judge answers "is this literal present" for, and the one it answers
# "is this gone" for. Named here as the judge names them; the value is the judge's
# contract's, and the word only has to match it, not be redefined. A change of
# spelling there is a change of spelling here, and one place says so.
GREP_KIND = "grep"
ABSENT_KIND = "absent"

# The state the account records a row it has let go under. The account's own column
# carries `landed`, `pending` and this one, so it is the whole of what a tombstone
# is: nothing else in that column means the row stopped standing. Read from the
# account's spelling rather than translated, because two readers disagreeing about
# which rows are still standing is how a live row gets retired on the strength of a
# dead one.
RETIRED_STATE = "retired"

# The state the account records a row it still stands behind under, and it is the
# same column's other live word. Only these rows answer for each other: a spelling
# that was replaced by a stronger one is replaced by a row the account has read as
# present, and a twin that is `pending` or `retired` carries nothing -- reading it
# as the carrier would excuse a row on the strength of a row nobody can measure.
LANDED_STATE = "landed"

# Every kind whose judge looks at the scope before it answers. `CheckTree::judge`
# dispatches `grep`, `exists`, the three absence kinds and `gone` to the three
# judges that ask `could_hold` whether the scope is a path this tree can hold at
# all; every other kind is answered without the scope being consulted -- `absent`
# and `missing` are refused as kinds with no predicate, and anything else has no
# evaluator, so the verdict is about the kind.
#
# The scope arm may only claim a row whose judge would have asked about the scope,
# and this set is how it knows: without it the arm would put `out_of_scope` on
# rows the platform has already answered `kind_without_predicate`, which is a
# second reason for one row and hides which of the two is the real one. Measured
# on the live account, that is not a hypothetical -- `absent | .git/hooks` and
# `missing | /home/cogneva/work/cogneva-yield` are both outside the tree and both
# read as a missing evaluator rather than as a scope.
#
# The list duplicates a set that lives in the measurement layer, which is a drift
# risk taken deliberately: the alternative is reading each row's reason out of the
# account, and the account's own read door is fixed at four fields. The drill
# already carries two of these names for the kind-change arm for the same reason.
TREE_JUDGED_KINDS = (
    "grep",
    "exists",
    "gone",
    "dependency_edge",
    "dev_dependency_edge",
    "module_relocation",
)

# The projection joins two findings with ` :: `, and that join is the one thing a
# rendering carries and a check does not. The shell tokens below are what each
# spliced half holds, but none of them alone proves a splice: `if current.is_null()
# && head.parse::<usize>().is_err() {` is a `landed` check on the live account and
# holds ` && `, so a rule keyed on a single token would call a check text. Two
# tokens together, or the join, is a rendering; one token is a line of code.
GARBLED_JOIN = " :: "
GARBLED_TOKENS = (" || ", " && ", "2>/dev/null", "| awk", "| grep")


def is_garbled(literal: str) -> bool:
    if GARBLED_JOIN in literal:
        return True
    return sum(1 for token in GARBLED_TOKENS if token in literal) >= 2


def fold_outputs(tmp: pathlib.Path) -> "tuple[list, list]":
    """Both doors of today's fold, from one run: what it produced, what it refused.

    `declined` is what makes `fold_lost_it` mean anything. A check is refused when
    its kind carries no predicate any more, and the fold keeps the *claim* while
    refusing the check -- so the identity is one the account holds and this fold
    will never produce, whether or not the fold did anything wrong. Without the
    two lists side by side a reader cannot tell "the fold lost a row" from "the
    fold was told, correctly, not to mint this one", and the first reading is the
    only one that is a defect.

    Read from the fold's own output rather than from a constant in it (`CHECK_KINDS`
    sits in the same file): a second copy of the mintable-kind set is the drift this
    measurement exists to catch, and the fold's answer is a list of identities
    instead of a rule about kinds. The command runs once and writes both files, so
    the two readings are one fold over one input.

    The arguments are not `refresh-ledger.sh`'s. That script also passes `--repo`,
    `--direction-rev` and `--states`, which makes the fold expand the direction of
    an old spelling before deciding what to mint; this one deliberately does not,
    and the two runs differ by three figures rather than by a rounding (measured
    2026-10-14: refused 139 versus 4, seed 1383 versus 1557, `fold_lost_it` 5 versus
    128). The choice is what the two arms below buy: with them the partition lands
    every row under both readings, so the criterion no longer depends on which of
    the two was run.
    """
    out = tmp / "declarations.tsv"
    declined_out = tmp / "declined.tsv"
    cmd = [
        sys.executable, "-I", str(HERE / "build-change-ledger.py"),
        "--blocks", str(BLOCKS),
        "--verify", str(VREPORTS),
        "--corpus", CORPUS,
        "--repairs", str(REPAIRS),
        "--declarations", str(out),
        "--declined", str(declined_out),
    ]
    subprocess.run(cmd, cwd=ROOT, check=True, stdout=subprocess.DEVNULL)
    rows = []
    for line in out.read_text(encoding="utf-8").splitlines():
        parts = line.split("\t")
        if len(parts) >= 3:
            rows.append(tuple(parts[:3]))
    declined = []
    for line in declined_out.read_text(encoding="utf-8").splitlines():
        parts = line.split("\t")
        if len(parts) >= 4:
            declined.append(tuple(parts[:4]))
    return rows, declined


def fold_declarations(tmp: pathlib.Path) -> list:
    """The identities today's corpus declares, one per change per document."""
    return fold_outputs(tmp)[0]


def _fold_module():
    """The producer's own parser, imported rather than retyped.

    Reading the reports with a second copy of `parse_extraction` would drift the
    moment the protocol changes: the copy would keep minting a shape the fold had
    stopped reading, and the reading would blame the corpus for a mismatch the
    reader invented. The drill already runs this file as a subprocess for the
    fold; importing it here is the same source, reached the other way.
    """
    spec = importlib.util.spec_from_file_location(
        "ledger_fold_for_drill", HERE / "build-change-ledger.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def parse_every_section(fold, text: str) -> list:
    """Every block in a file, even when two blocks carry the same name.

    `parse_extraction` answers "what does this document say now": it keys its
    result by document name, so a file that lists one document twice -- a
    re-read in a later report, or the withdrawn text beside the report that
    replaced it -- keeps only the last block. The questions asked here are about
    identities *any* block on disk mints, and an earlier block that is still
    filed mints its identity whether or not a later block shadows it. Splitting
    on the section heads first keeps the parser, and only the parser, deciding
    what a block says.
    """
    blocks, cur = [], []
    for line in text.splitlines(True):
        if line.startswith("==="):
            if cur:
                blocks.append("".join(cur))
            cur = [line]
        elif cur:
            cur.append(line)
    if cur:
        blocks.append("".join(cur))
    out = []
    for block in blocks:
        out.extend(fold.parse_extraction(block).values())
    return out


def report_minted_keys() -> "set[str]":
    """Every identity any extraction output still on disk mints.

    `fold_lost_it` says the row is missing from the fold; it does not say the row
    was ever in the fold's input *as it is today*. A report that was withdrawn, or
    one whose text was rewritten in place, leaves the account row standing and no
    block that mints it. This set is what separates that from a row no report ever
    spoke for at all -- the first has a witness on disk, the second has none.
    """
    fold = _fold_module()
    keys = set()
    for directory in (REPORTS, XU):
        if not directory.is_dir():
            continue
        for path in sorted(directory.glob("*.txt")):
            text = path.read_text(encoding="utf-8", errors="replace")
            for doc in parse_every_section(fold, text):
                for claim in doc["claims"]:
                    for check in claim["checks"]:
                        keys.add(fold.change_key(check))
    return keys


def withdrawn_minted_keys(directory: pathlib.Path = None) -> "set[str]":
    """Every identity a withdrawn block still mints.

    `superseded/` keeps the text `withdraw` cut out of the reports, and the fold's
    own parser reads it the same way it reads a report -- one parser, so a block
    that would mint an identity live cannot stop minting it the moment it is
    withdrawn. This is the identity-level answer `withdrawn_documents()` cannot
    give: a document can be re-read and come back without the block that spoke for
    the row in hand, so "the document was withdrawn" leaves that row looking
    exactly like one the fold dropped.
    """
    directory = SUPERSEDED if directory is None else directory
    if not directory.is_dir():
        return set()
    fold = _fold_module()
    keys = set()
    for path in sorted(directory.glob("*.md")):
        text = path.read_text(encoding="utf-8", errors="replace")
        for doc in parse_every_section(fold, text):
            for claim in doc["claims"]:
                for check in claim["checks"]:
                    keys.add(fold.change_key(check))
    return keys


def withdrawn_documents() -> "set[str]":
    """Documents with at least one reading the ledger has withdrawn.

    `RETIRED.tsv` is the only record that a document was read and the reading
    taken back. A row whose source document sits here and whose identity no
    current block mints is a row whose declaring text was retired, not one the
    fold dropped; without this read the two are the same three fields.
    """
    if not RETIRED.exists():
        return set()
    out = set()
    for raw in RETIRED.read_text(encoding="utf-8").splitlines():
        if not raw.strip() or raw.startswith("#"):
            continue
        parts = raw.split("\t")
        if len(parts) >= 2 and parts[1].strip():
            out.add(parts[1].strip())
    return out


def account_rows(with_sources: bool = True) -> list:
    """The account's own rows, read through the door the projection uses.

    Returns `(kind, scope, literal, state, docs)`, with `docs` the documents the
    row's `sources` names. Both halves come from one invocation, so a row and its
    documents are one snapshot of one row.
    """
    cmd = [sys.executable, "-I", str(HERE / "ledger-declare.py"), "--states"]
    if with_sources:
        cmd.append("--sources")
    proc = subprocess.run(cmd, cwd=ROOT, check=True, capture_output=True, text=True)
    return parse_account(proc.stdout.splitlines(), with_docs=with_sources)


def pending_identities(path: "str | None" = None):
    """The identities the intake holds and has not folded: `(set, None)` or `(None, why)`.

    Read through `ledger-declare.py --pending --as-tsv` rather than queried here:
    which table the intake is and what `folded` means are the door's to know, and
    a second copy of that SQL beside a reader would go on answering after the
    door stopped -- internally consistent, and agreeing with nobody.

    A read that fails comes back as `(None, why)` and never as an empty set. The
    two are opposite facts: "nothing is waiting to be folded" and "I could not
    ask" would otherwise both let a seed-only row read as a defect, and a
    deployment that predates the intake table would make every fold change look
    like it lost rows.
    """
    if path:
        text = pathlib.Path(path).read_text(encoding="utf-8")
    else:
        cmd = [sys.executable, "-I", str(HERE / "ledger-declare.py"),
               "--pending", "--as-tsv"]
        try:
            proc = subprocess.run(cmd, cwd=ROOT, check=True,
                                  capture_output=True, text=True)
        except (OSError, subprocess.CalledProcessError) as exc:
            detail = getattr(exc, "stderr", "") or str(exc)
            return None, " ".join(str(detail).split())[:240]
        text = proc.stdout
    out = set()
    for line in text.splitlines():
        if not line.strip():
            continue
        parts = line.rstrip("\n").split("\t")
        if len(parts) < 3:
            # A line the door meant as human prose. Treating it as "no rows"
            # would turn a format change into a clean reading.
            return None, "收件台的 TSV 输出里有一行不是身份：" + line[:120]
        out.add((parts[0], parts[1], parts[2]))
    return out, None


def undecided_rows() -> list:
    """The rows the judge could not settle, with the judge's own reason for each.

    Read through `ledger-declare.py --undecided` rather than derived here. Which
    kinds carry no predicate is a property of the judge, and a copy of that set
    kept next to a reader would go on naming a kind after the judge stopped
    answering it -- silently, because both sides would still be internally
    consistent. The door hands back `(kind, scope, literal, reason)`, with the
    reason empty for a NULL.
    """
    cmd = [sys.executable, "-I", str(HERE / "ledger-declare.py"), "--undecided"]
    proc = subprocess.run(cmd, cwd=ROOT, check=True, capture_output=True, text=True)
    rows = []
    for line in proc.stdout.splitlines():
        parts = line.rstrip("\n").split("\t")
        if len(parts) != 4:
            continue
        rows.append(tuple(parts))
    return rows


def parse_account(lines, with_docs: bool) -> list:
    """One door's output as rows, dropping anything that is not a whole row.

    A line with fewer fields than the door promises is not a row: a literal
    holding a tab or a newline splits one row across lines, and taking the pieces
    as rows would invent identities. Such a line is counted and reported rather
    than silently taken, because a dropped row reads as a row the account does
    not have.
    """
    rows = []
    for line in lines:
        if not line.strip():
            continue
        parts = line.rstrip("\n").split("\t")
        width = 5 if with_docs else 4
        if len(parts) != width:
            continue
        kind, scope, literal, state = parts[:4]
        docs = []
        if with_docs:
            try:
                docs = [d for d in json.loads(parts[4]) if d]
            except ValueError:
                docs = []
        rows.append((kind, scope, literal, state, docs))
    return rows


def source_key(row) -> str:
    import hashlib

    return hashlib.md5(
        "\x01".join(row[:3]).encode("utf-8")
    ).hexdigest()


def block_docs() -> set:
    """The documents today's extraction input carries, by name.

    Read from the blocks file's own section headers: what the fold can reproduce
    is bounded by what has been extracted, and that boundary has a name for every
    document that falls outside it.
    """
    if not BLOCKS.exists():
        return set()
    out = set()
    for line in BLOCKS.read_text(encoding="utf-8", errors="replace").splitlines():
        if line.startswith("==="):
            name = line[3:].strip()
            out.add(name)
            out.add(name[:-3] if name.endswith(".md") else name)
    return out


def tree_top_level(repo: pathlib.Path, ref: str) -> set:
    """The tree's top-level entries, for asking whether a scope can hold anything.

    Read from git rather than from the working copy: the working copy carries
    untracked symlinks into the private tree, and a scope is only inside
    the tree if a committed check could ever look there.
    """
    proc = subprocess.run(
        ["git", "-C", str(repo), "ls-tree", "--name-only", ref],
        check=True, capture_output=True, text=True,
    )
    return set(proc.stdout.split())


def reparations() -> set:
    """The old sides of the check-repair table: identities the fold has renamed.

    Only the old spelling is here. A repair rewrites a check before it is
    declared, so a row that a repair produced is in the seed and not in this
    set -- what is in the set is a spelling the account may still be holding.
    """
    if not REPAIRS.exists():
        return set()
    out = set()
    for line in REPAIRS.read_text(encoding="utf-8").splitlines():
        parts = line.split("\t")
        if len(parts) >= 2 and parts[0].strip():
            old = parts[0].strip()
            kind, _, rest = old.partition(":")
            scope, _, literal = rest.partition(":")
            out.add((kind.strip(), scope.strip(), literal.strip()))
    return out


def normalise(row) -> tuple:
    """The identity with the double quotes removed -- a diagnostic, not a rule.

    An earlier version compared through this and it was wrong twice over: the
    quote-bearing identities are real checks (56 of 63 are `landed`, and none has
    an unquoted twin), and folding them away here would hide any future
    spelling difference rather than report it. What is left is a second reading
    printed beside the raw one, so a gap between them is visible at the moment it
    appears and nothing is decided by it.
    """
    return tuple(part.replace('"', "") for part in row[:3])


def scope_is_declared(scope: str, roots) -> bool:
    """Whether this scope names a tree the account has declared it measures.

    Matched on the scope text as the row spells it, segment by segment: the root
    itself, or something under it. A bare prefix match would let `internal-docs-old`
    read as being under `internal-docs`, and a trailing slash on the declared root
    would make it match nothing at all.
    """
    for root in roots:
        root = root.rstrip("/")
        if scope == root or scope.startswith(root + "/"):
            return True
    return False


def scope_is_not_one_path(scope: str) -> bool:
    """Whether the scope field holds something other than a single path.

    Whitespace is the tell: a scope is one path, so a field holding whitespace
    holds something else. The usual way is a line written with two things and
    split on the wrong side of the separator, leaving `crates/ deploy/` in the
    scope column; the other is the separator itself written into the scope, as in
    `crates/cog-collaboration/src :: crew.rs`. Copied from the judge's own test
    rather than re-derived -- `Snapshot::could_hold` refuses both of those, and
    the reason is written beside it there: such a field passes the first-segment
    test by accident (`crates` is a real entry) and would then read as a path that
    has drifted and become answerable again, rather than as what it is, a check
    nothing can run.
    """
    return any(char.isspace() for char in scope)


def scope_placement(scope: str, top_level: set, roots) -> str:
    """Where this scope lives: in the tree, out of it, in a declared tree, or in neither.

    The tree half is the judge's own test, copied rather than re-derived --
    `Snapshot::could_hold` in the measurement layer decides which scopes the tree
    can hold at all, and a second spelling of that rule here would be a second
    answer to one question. Three details come from copying it:

      * `.` and `./x` are the repository root, not a scope outside it. A `grep`
        over `.` is the ordinary whole-tree search, and reading it as a path the
        tree cannot hold would retire most of the account.
      * an absolute scope is never in this tree whatever its first segment spells,
        and it has to be written out rather than left to the first-segment test:
        `"/home/x".split("/")[0]` is the empty string, which the drill's boundary
        test `if first and first not in top_level` reads as "no segment to judge"
        and so never places these rows at all.
      * a scope that is not one path (`out_of_tree`, from `scope_is_not_one_path`)
        is not a path this tree can hold, whatever its first segment spells, and
        the first-segment test below is exactly the one it passes by accident.

    The judge answers `false` for that scope and for the absolute one, and the two
    part company here because a declaration can be asked about one and not the
    other: an absolute path is still a path, and a root this account declared may
    name it, while a field that is not one path is under no root at all. That is
    why `out_of_tree` is placed before `declared` is consulted -- unlike the
    absolute scope, there is no declaration that could claim it.

    `declared` is the override, and it is checked for an absolute scope before the
    tree is consulted, because the only roots that can claim an absolute path are
    absolute ones. `elsewhere` is what a retirement is about: a path no criterion
    this account runs can reach, in a tree it has not declared.
    """
    stripped = scope[2:] if scope.startswith("./") else scope
    if not stripped or stripped == ".":
        return "in_tree"
    if stripped.startswith("/"):
        inside = roots is not None and scope_is_declared(scope, roots)
        return "declared" if inside else "elsewhere"
    if scope_is_not_one_path(stripped):
        return "out_of_tree"
    first = stripped.split("/")[0]
    if first and first in top_level:
        return "in_tree"
    if roots is not None and scope_is_declared(scope, roots):
        return "declared"
    return "elsewhere"


def out_of_scope_rows(account, top_level: set, roots, placed=(), declined=None) -> list:
    """Identities the account holds in a tree it never declared, over every row.

    Runs over the whole account, not the account-only slice the reason partition
    runs over, and that difference is the point: whether a scope names a tree this
    account can read has nothing to do with whether the fold still declares the
    row. A row the fold stopped producing is stranded by definition, but one it
    still declares is stranded too -- the document will go on declaring a check
    that no revision can ever settle -- so the criterion here is the scope alone.

    `placed` is what another arm has already answered for, so a row is never
    returned under two reasons: the caller passes the identities the partition
    already placed, and nothing here re-answers them.

    `declined` is the fold's refused spellings, and it is needed here as well as in
    the partition because a caller may pass `placed` narrower than the whole
    partition -- the retirement producer passes only the rows it is going to
    retire, since that is the list it has. Without this the refused rows are
    answered twice: `retired_kind` in the partition, `out_of_scope` here, and the
    second answer is the one that reaches the intake. Skipped by `(scope,
    literal)` through the same `declined_pairs` the partition uses, so the two
    cannot disagree about which rows the arm covers.

    Undeclared roots (`None`) return nothing rather than everything: an unfilled
    declaration is not the declaration that no tree is measured. An empty
    declaration (`()`) is -- and then every row outside this tree is returned,
    which is what declaring only this tree means.

    A scope that is not one path is not returned, under either declaration:
    `scope_placement` answers `out_of_tree` for it, not `elsewhere`. It belongs
    with the boundary readings, and retiring it would move a row the platform
    leaves unsettled -- it answers `ScopeOutsideTree` for such a scope and never
    retires the row, because there is no other tree it could name either.
    """
    if roots is None:
        return []
    refused = declined_pairs(declined)
    out = []
    for kind, scope, literal, _state, _docs in account:
        if (kind, scope, literal) in placed:
            continue
        if (scope, literal) in refused:
            continue
        if kind not in TREE_JUDGED_KINDS:
            continue
        if is_garbled(literal) or is_fixture(scope, literal):
            continue
        if scope_placement(scope, top_level, roots) == "elsewhere":
            out.append((kind, scope, literal))
    return out


# The surfaces that left the tree by decision: one line per scope, with the
# evidence that it was a decision and not a path that was never written.
#
#   scope <TAB> commit <TAB> date <TAB> doc
#
# A declaration rather than an inference. "Deleted in history" alone does not say
# why, and a path deleted by mistake looks exactly like one deleted on purpose; the
# thing that tells them apart is a record naming the decision, and this file is it.
# The commit travels with the scope for the same reason `out_of_scope` travels with
# `scope_roots.txt`: a word that says "by decision" is worth nothing if the run
# that writes it cannot say which decision, and the evidence is checked rather than
# taken on faith -- the named commit has to be in this repository and has to delete
# the scope.
MOVED_SURFACES_FILE = LEDGER / "moved_surfaces.tsv"


def load_moved_surfaces(path: "pathlib.Path | None" = None) -> list:
    """The declared moved surfaces, as `(scope, commit, date, doc)`.

    An absent file declares none, and nothing is retired on the strength of a file
    nobody wrote -- the same reading an absent `scope_roots.txt` gets.
    """
    candidate = pathlib.Path(path) if path else MOVED_SURFACES_FILE
    if not candidate.exists():
        return []
    out = []
    for number, line in enumerate(
            candidate.read_text(encoding="utf-8").splitlines(), 1):
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        fields = [field.strip() for field in line.split("\t")]
        if len(fields) < 4 or not all(fields[:4]):
            raise ValueError(
                f"{candidate}:{number}: 四列（scope、commit、date、doc）都要有：{line!r}")
        out.append(tuple(fields[:4]))
    return out


def _git(repo, *argv) -> "subprocess.CompletedProcess":
    return subprocess.run(
        ["git", "-C", str(repo), *argv],
        check=False, capture_output=True, text=True,
    )


def verified_moved_scopes(repo, ref: str, declarations) -> dict:
    """The declared scopes whose evidence holds, as `scope -> (commit, date, doc)`.

    Every declaration is checked, and a declaration that does not hold raises
    rather than being skipped: a stale one would retire rows about a surface that
    is still in the tree -- hiding live work behind a word that says the work was
    moved -- while a skipped one just leaves rows retired nowhere, silently.

    Three things are checked, each answerable from the repository:
      * the commit is a commit of this repository and an ancestor of `ref`, so the
        decision came before the tree being classified;
      * the commit deletes the scope, so the record names a deletion that happened;
      * the scope is absent from `ref`, so the surface really has left.
    A scope that comes back fails the third check, which is what tells the
    maintainer to drop the line instead of leaving a declaration that would retire
    the row the moment it became measurable again.
    """
    out = {}
    for scope, commit, date, doc in declarations:
        if not scope.strip() or scope.startswith("/"):
            raise ValueError(f"移出的面必须是树内的一个路径：{scope!r}")
        if _git(repo, "cat-file", "-e", f"{commit}^{{commit}}").returncode != 0:
            raise ValueError(f"{commit} 不是这个仓库里的提交（{scope}）")
        if _git(repo, "merge-base", "--is-ancestor", commit, ref).returncode != 0:
            raise ValueError(f"{commit} 不是 {ref} 的祖先（{scope}）")
        shown = _git(repo, "show", "--diff-filter=D", "--name-only", "--format=",
                     commit, "--", scope)
        if shown.returncode != 0:
            raise ValueError(
                f"读不了 {commit} 对 {scope} 的改动：{shown.stderr.strip()}")
        if not shown.stdout.strip():
            raise ValueError(f"{commit} 没有删掉 {scope}——声明说它被决定移出，证据不成立")
        if _git(repo, "cat-file", "-e", f"{ref}:{scope}").returncode == 0:
            raise ValueError(f"{scope} 在 {ref} 里还在——面没有移出，撤掉这一行")
        out[scope] = (commit, date, doc)
    return out


def needs_its_scope(kind: str, literal: str) -> bool:
    """Whether this row's check can answer only while its scope is in the revision.

    `exists` answers "not there" on its own and a `gone` with no literal answers
    "it is gone" on its own; both settle without the scope, and retiring them would
    throw away an answer the account already has. The same two shapes are the ones
    the landed reading leaves out of its at-risk count, for the same reason.
    """
    if kind == "exists":
        return False
    if kind == "gone" and not literal.strip():
        return False
    return kind in TREE_JUDGED_KINDS


def moved_surface_rows(account, moved: dict, placed=(), declined=None) -> list:
    """Rows held in a scope whose surface a declaration says left the tree.

    `moved` is what `verified_moved_scopes` returned, so absence and evidence are
    settled before this looks at the account. `placed` and `declined` are the same
    two guards the scope arm takes: a row another arm answered is not answered
    again, and a spelling the fold refused is not retired as a moved surface when
    what is wrong with it is the spelling.

    A row already `retired` is left alone: it has a reason, and a second one
    could never be applied. The retirement intake takes the first row per
    identity and keeps it (`ON CONFLICT (kind, scope, literal) DO NOTHING`, and a
    folded row stays in the table), so re-queuing the identity does nothing --
    the candidate would raise a count that says it is about to leave the account
    by a route the platform will silently refuse. Measured on the live account:
    two rows inside these scopes were retired as `superseded` before their
    surface moved, and the arm reported 32 rows instead of 30 until this guard
    was added.
    """
    refused = declined_pairs(declined)
    out = []
    for kind, scope, literal, state, _docs in account:
        if (kind, scope, literal) in placed:
            continue
        if state == "retired":
            continue
        if (scope, literal) in refused:
            continue
        if scope not in moved:
            continue
        if not needs_its_scope(kind, literal):
            continue
        out.append((kind, scope, literal))
    return out


def answered_elsewhere_rows(account, answered, declined=None) -> list:
    """Rows the host's own account says already carry a gate.

    `answered` is the set of identities the other account answered -- read through
    the door that joins the two accounts, not re-derived here -- so this function
    judges nothing about gates. What it adds is the two guards the other arms take
    and one that is its own.

    `declined` is the same guard for the same reason: a spelling the fold refused
    is about the spelling, and retiring it would hide the rewrite it is asking for.
    A row already `retired` is left alone because the intake takes the first
    retirement per identity and a second request would raise a count for a row the
    platform will refuse to move.

    The partition's own placement is deliberately *not* applied. The other arms
    answer from the corpus and this one answers from a second account, so a row
    the partition filed under a reason of its own -- `unattributed` is the common
    one -- is still answered here, and the answer is checkable on any pass. Only
    the rows an arm already turned into a retirement are skipped, which the caller
    does through `seen`.
    """
    refused = declined_pairs(declined)
    out = []
    for kind, scope, literal, state, _docs in account:
        if state == "retired":
            continue
        if (kind, scope, literal) not in answered:
            continue
        if (scope, literal) in refused:
            continue
        out.append((kind, scope, literal))
    return out


def declined_pairs(declined) -> set:
    """The `(scope, literal)` of every check the fold refused, as one set.

    Keyed without the kind because the kind is what a refusal is about: the
    account's row and the block's spelling differ exactly there, and a set keyed
    on the whole identity would find none of them. An account row whose origin
    still spells it the old way is the same demand, written twice.
    """
    return {(scope, literal) for _kind, scope, literal, _doc in declined or ()}


def has_twin_in_seed(kind: str, scope: str, literal: str, landed_by_scope: dict,
                     seed_by_name: dict) -> bool:
    """Whether a stronger spelling of this row is one today's fold still declares.

    A block document spells a demand one way; a later document narrows the same
    demand to the full identifier and the old block is superseded, so the fold mints
    the narrower spelling and the row the account already holds for the old one is
    left alone. The row is not lost -- the corpus rewrote it -- and the only thing
    that says so is the pair: the same `(kind, scope)` still holds the stronger
    literal, the account answered that literal as present, and the fold still
    declares it.

    All three parts are needed, and each one left out gives a false green in a
    direction a reader would not check. Without the account row the carrier is a
    spelling that was itself retired; without `LANDED_STATE` it is one nobody can
    measure; without the seed it is a spelling the corpus has stopped asking for,
    and then both spellings are gone and calling the row a boundary hides it.

    The containment runs one way only: the twin's literal *contains* this row's.
    A presence test on the longer text implies the presence of the shorter one, and
    that is the whole of why the row's demand survives the rewrite. The reverse --
    this row spelled with `fn ` or another prefix in front of the twin -- implies
    nothing about itself from the twin, so a row of that shape stays what it reads
    as, and the declaration file is what excuses it.

    Held to `grep`, because implication by substrings is a property of a presence
    test on text and of nothing else here: `absent` and `gone` do not distribute
    over substrings (a scope can hold a longer literal and not a shorter one), and
    an `exists` literal is a path, where one path containing another says nothing
    about a check. A pair whose two rows are spelled with different kinds is out of
    this arm for the same reason, and the test pins that the crossing is refused
    rather than merely unhandled.
    """
    if kind != GREP_KIND or not landed_by_scope:
        return False
    scopes = seed_by_name or {}
    for twin in landed_by_scope.get((kind, scope), ()):
        if twin == literal or literal not in twin:
            continue
        if scope in scopes.get((kind, twin), ()):
            return True
    return False


def classify(row, top_level: set, seed_by_name: dict, repairs: set, docs, block_docs: set,
             kinds_by_pair: dict = None, states: dict = None, scope_roots=None,
             declined=None, state: str = "?", declared: dict = None,
             landed_by_scope: dict = None) -> str:
    """Which of the closed reasons places this account row, or `unattributed`.

    Tried in the order REASONS lists them, so the partition is deterministic and
    a row is never counted under two reasons.

    `fixture` is tried before `out_of_tree`, not after. A probe identity can sit
    under any scope, including one that happens to name a real top-level
    directory, and the marker is the stronger signal: checking the tree first lets
    `refs/cogneva/landing/whatever` read as a boundary row when it is a fixture.
    The order is part of the answer, which is why it is fixed here and not left to
    whichever check a caller happens to run first.

    `declined` is the fold's own list of the checks it refused, and it stands
    between the two above and the scope arm. A row answering to one of them is not
    something the fold lost: the fold was handed the demand and declined the
    spelling, which is a statement about the corpus rather than about the fold.
    Reading it from the fold rather than from a rule about kinds keeps one source
    for which spellings are dead -- a rule retyped here would go on reporting a
    kind as live after the fold stopped minting it, and nothing would go red.

    `kinds_by_pair` and `states`, when given, add the third `superseded` arm: the
    same `(scope, literal)` held under another kind, where this side is the stale
    one. Callers that do not pass them get the two arms that need only the seed.

    `scope_roots` turns that boundary reading into the retirement one, and the two
    never both answer: with no declaration the scope arm is not run at all and a
    scope outside the tree is `out_of_tree`, a size to read and nothing to act on;
    with one, the same test is asked of the declaration as well and a scope under
    no declared root is `out_of_scope`. Doing it here rather than in a second pass
    is what keeps "every row lands in exactly one reason" true -- two arms over one
    population, each with its own idea of where a scope points, would leave the
    rows they disagree about counted under both.

    The declaration is a second tree to measure, never a different test of this
    one. A scope this tree holds is `in_tree` whatever the declaration says, which
    is why a declared root that happens to name a top-level entry changes nothing.
    A scope that is not one path is `out_of_tree` under a declaration too, and for
    the same reason it is under no declaration: the question a declaration answers
    is where a path points, and this field names no path for it to point.

    `retired` and `declared` are the last two arms that can answer before
    `fold_lost_it`, and both are inside the `docs are in the blocks` test rather
    than beside it. That placement is the reading: both say "this row is missing
    from the fold, and the reason is the row's own history, not the fold's work",
    and a row whose document is not in today's extraction input has a different
    answer that has to keep winning -- `doc_not_in_blocks` is how far the
    extraction lags, and a row the account retired would otherwise be reported
    against the corpus instead.

    `retired` asks the account's own state: a row the platform has already retired
    is a tombstone, and the demand it carried is carried by whatever replaced it.
    `retired_kind` answers the same shape on the fold's side of the question -- the
    old spelling was refused -- and the two are separate arms because a row can be
    a tombstone without the fold ever refusing its spelling: an identity whose
    block line was *rewritten* to a live kind mints a new row, leaves the old one
    standing, and the fold was never asked to refuse anything. Which of the two
    answers a tombstone is then decided by how the old spelling died rather than by
    what the row is, which is not a distinction a criterion should be able to see.

    `declared` asks the declarations directory: a row whose current spelling is one
    a hand-written re-declaration carries is a row the corpus was corrected to
    declare, and the fold not producing it is the correction doing its job -- the
    block document still spells the demand in the unmeasurable shape, and the
    account holds the corrected row it was told to.

    `twin` asks the corpus rather than the row: the same `(kind, scope)` holds a
    stronger literal, that literal is `landed`, and the fold still declares it, so
    what is missing from the fold is the old spelling of a demand the corpus
    rewrote -- not a demand it dropped. `has_twin_in_seed` holds the three parts
    and why each one is load-bearing; the arm sits here, below `declared`, because
    a hand correction is a statement made about this row and outranks a reading
    taken of its neighbours.

    These arms sit here, after the scope and refusal arms, because each of them can
    only be asked once the row is known to be one the corpus is still looking for,
    and none of them says anything about where the row's scope points. Moving
    `retired` above the scope arm would change which reason the retired rows
    outside the measured roots get, and the retirement producer reads that
    partition to decide what to propose; the proposal set would then drift on a
    reading that says nothing new about the row.
    """
    kind, scope, literal = row[:3]
    if is_garbled(literal):
        return "garbled"
    if is_fixture(scope, literal):
        return "fixture"
    if (scope, literal) in declined_pairs(declined):
        # A block document still spells this identity with a check the fold
        # refuses. The row is in the account and can never be in the fold's
        # output, and that is the whole of why it is account-only: not a lost
        # row, a reading that stopped. Matched on `(scope, literal)` and not on
        # the kind, because the kind is exactly what changed: a block still
        # writing `absent X :: Y` gives the identity `gone X :: Y` the fold
        # mints from the rewritten spelling, and both spellings are one demand.
        #
        # This arm sits before the scope arm on purpose. The judge answers a
        # row's kind before it ever consults the scope, so a row whose kind has
        # no predicate never received a scope answer at all -- and asking where
        # its scope points would put a reason on it that the platform, which
        # answered by kind, never gave.
        return "retired_kind"
    if scope_roots is None:
        if scope_is_not_one_path(scope):
            return "out_of_tree"
        first = scope.split("/")[0]
        if first and first not in top_level:
            return "out_of_tree"
    else:
        placement = scope_placement(scope, top_level, scope_roots)
        if placement == "out_of_tree":
            # Not one path, so there is no declaration to ask: the row is named as
            # a boundary reading rather than retired, which is what the platform
            # does with it too -- it answers `ScopeOutsideTree` and leaves the row
            # unsettled, and an unsettled row is never retired.
            return "out_of_tree"
        if placement == "elsewhere":
            return "out_of_scope" if kind in TREE_JUDGED_KINDS else "out_of_tree"
    if (kind, scope, literal) in repairs:
        return "narrowed"
    for other_scope in seed_by_name.get((kind, literal), ()):
        if other_scope != scope and (
            other_scope.startswith(scope + "/") or scope.startswith(other_scope + "/")
        ):
            return "narrowed"
    if kinds_by_pair is not None and superseded_by_kind_change(
        row, kinds_by_pair, states or {}
    ):
        return "narrowed"
    if not docs:
        # Nothing names this row's origin, so nothing about it can be checked --
        # unless the account has already answered it. A retirement is a decision
        # about the row or its scope (a kind with no predicate, a tree this
        # account does not measure, a demand a stronger spelling took over), not
        # something a document had to say; the rows carrying an empty `sources`
        # are the ones whose declaring text the extraction mangled, and they are
        # retired precisely because of that. Reading them as `unattributed` puts a
        # tombstone back on the defect list, where the only repair left is to
        # guess an origin that never existed.
        #
        # Only this arm moves. A row that does name a document keeps the answer
        # below, so `doc_not_in_blocks` still wins over `retired` for a row whose
        # extraction input has not caught up -- the lag is the reading there.
        if state == RETIRED_STATE:
            return "retired"
        return "unattributed"
    if any(doc in block_docs for doc in docs):
        if state == RETIRED_STATE:
            return "retired"
        if declared and (kind, scope, literal) in declared:
            return "declared"
        if has_twin_in_seed(kind, scope, literal, landed_by_scope, seed_by_name):
            return "twin"
        return "fold_lost_it"
    return "doc_not_in_blocks"


def superseded_by_kind_change(row, kinds_by_pair: dict, states: dict) -> bool:
    """The `superseded` arm that turns on a kind change, not a scope narrowing.

    A path can be declared two ways at once: a `grep` check that a literal is
    present, an `absent` check that it is gone. When a change flipped which of them
    is the current identity the account keeps both, and the two contradict -- the
    same `(scope, literal)` cannot both be present and gone. The `absent` side is
    the current identity; the `grep` side is the stale one and it is a `landed`
    `grep` row that says so loudest, because "the literal is present" reading as
    done is exactly what the change was about undoing.

    Held to the `grep`-versus-`absent` pair, which is the direction the rule names:
    `gone` and `missing` are other absence spellings whose pairing is not this
    question, and a row that is neither a `grep` nor beside an `absent` is left to
    the other arms.

    "The `absent` side is the current identity" is a premise of the rule and it is
    checked, not assumed: the absence row has to be standing, which means present
    and not [`RETIRED_STATE`]. A pair whose absence side is a tombstone is a pair
    the account has already resolved, and the `grep` row beside it is the row that
    resolved it -- a live demand, not a stale one. Without the check the arm retires
    the successor on the strength of the predecessor's dead row, which is how a
    demand disappears from the account while the corpus goes on asking for it.
    """
    kind, scope, literal = row[:3]
    if kind != GREP_KIND:
        return False
    absent_state = states.get((ABSENT_KIND, scope, literal))
    if absent_state is None or absent_state == RETIRED_STATE:
        # A tombstone is not an identity, and the sentence above says the `absent`
        # side has to be the *current* one. `kinds_by_pair` is built over the whole
        # account, retirements included, so an `absent` row that has since been let
        # go still counts as "this pair carries an absence spelling" -- and asking
        # only that retires the row that replaced it.
        #
        # Measured on the live account: three `grep ... landed` rows sat beside an
        # `absent` twin retired 40 minutes earlier, and this arm was the only one
        # that could reach them. Every row the arm reached, it reached this way, so
        # the check is what decides whether it fires at all.
        return False
    return states.get((kind, scope, literal)) == "landed"


def pair_indexes(account):
    """The kinds and states an account holds, keyed by `(scope, literal)`.

    The two lookups the kind-change arm needs: which kinds share one
    `(scope, literal)` -- so a contradiction between them is visible -- and what
    state each row is in, because a stale `grep` only says so when it is `landed`.
    Built in one place so `classify_account` and the kind-change scan read the same
    account the same way.
    """
    kinds_by_pair = {}
    states = {}
    for kind, scope, literal, state, _docs in account:
        kinds_by_pair.setdefault((scope, literal), set()).add(kind)
        states[(kind, scope, literal)] = state
    return kinds_by_pair, states


def seeded_kinds_by_pair(seed) -> dict:
    """What kind today's corpus declares each `(scope, literal)` under.

    The key is the pair and not the identity for the same reason the refusal list
    is keyed that way: the kind is the field a spelling change moves, so a map
    keyed on the whole identity would say nothing about the pair whose kinds
    disagree. A pair can hold more than one kind -- the corpus may declare the same
    demand twice -- and the arm wants all of them, because a row under any of them
    is current.
    """
    pairs = {}
    for kind, scope, literal in seed or ():
        pairs.setdefault((scope, literal), set()).add(kind)
    return pairs


def superseded_kind_changes(account) -> list:
    """The identities the kind-change arm retires, over every account row.

    Run over the whole account, not only the account-only rows: the stale side of a
    kind change is usually still being declared today, so it sits in the seed as
    well, and a scan that looked only at rows the fold does not produce would never
    see it. This is the one arm that reaches a row the fold still declares -- and
    it has to, because the contradiction is between two rows, one of which the fold
    still produces.
    """
    kinds_by_pair, states = pair_indexes(account)
    out = []
    for kind, scope, literal, _state, _docs in account:
        if superseded_by_kind_change((kind, scope, literal), kinds_by_pair, states):
            out.append((kind, scope, literal))
    return out


def classify_account(seed, account, top_level: set, repairs: set, block_set: set,
                     scope_roots=None, declined=None, declared=None) -> list:
    """Every account row today's fold does not produce, with the reason it places.

    One place builds the indexes `classify` needs -- the seed by `(kind, literal)`
    so a renamed scope is seen as the same change, the kinds and states by
    `(scope, literal)` so a kind change is seen at all, and the landed literals by
    `(kind, scope)` so a stronger spelling of a row can be looked up beside it --
    and one place runs the classifier over the account-only rows. The drill's own
    report and the retirement producer both call this, so a row cannot be counted a
    boundary here and a stale identity there: two classifiers for one account is the
    drift this exists to prevent.

    Returns `(kind, scope, literal, state, docs, reason)` per account-only row.
    """
    seeds = set(seed)
    ident = [(kind, scope, literal) for kind, scope, literal, _state, _docs in account]
    docs_by_key = {source_key((k, s, l)): docs for k, s, l, _state, docs in account}
    kinds_by_pair, states = pair_indexes(account)
    seed_by_name = {}
    for kind, scope, literal in seeds:
        seed_by_name.setdefault((kind, literal), []).append(scope)
    # The spellings the account has read as present, by the pair the twin arm asks
    # about. Built from the whole account and not from the account-only rows: the
    # stronger spelling is the one the fold still declares, so it is usually *not*
    # in the population this classifier walks, and a map built from that
    # population would never hold a twin at all.
    landed_by_scope = {}
    for kind, scope, literal, state, _docs in account:
        if state == LANDED_STATE:
            landed_by_scope.setdefault((kind, scope), []).append(literal)

    out = []
    for kind, scope, literal in sorted(set(ident) - seeds):
        docs = docs_by_key.get(source_key((kind, scope, literal)), [])
        state = states.get((kind, scope, literal), "?")
        reason = classify(
            (kind, scope, literal), top_level, seed_by_name, repairs, docs, block_set,
            kinds_by_pair=kinds_by_pair, states=states, scope_roots=scope_roots,
            declined=declined, state=state, declared=declared,
            landed_by_scope=landed_by_scope,
        )
        out.append((kind, scope, literal, state, docs, reason))
    return out


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--repo", default=str(pathlib.Path.home() / "work" / "cogneva"))
    ap.add_argument("--tree-ref", default="main")
    ap.add_argument("--seed", help="a fold's declarations TSV, instead of folding")
    ap.add_argument(
        "--account",
        help="a `ledger-declare.py --states [--sources]` dump, instead of reading",
    )
    ap.add_argument(
        "--pending",
        help="a `ledger-declare.py --pending --as-tsv` dump (kind<TAB>scope<TAB>"
             "literal<TAB>doc), for a replay, instead of reading. Without it a "
             "replay cannot say which seed-only rows are waiting to be folded, "
             "so that split reads `不可判` rather than `none`",
    )
    ap.add_argument(
        "--sources",
        help="kind<TAB>scope<TAB>literal<TAB>json-docs, for a replay that must not read "
             "the account",
    )
    ap.add_argument("--json", action="store_true")
    ap.add_argument(
        "--scope-roots",
        help="a file naming the extra trees the account measures, instead of "
             "reading `specs/ledger/scope_roots.txt`. A file that does not exist "
             "declares nothing, so no row reads `out_of_scope`; a file with "
             "nothing in it declares that this tree is the only one measured",
    )
    ap.add_argument(
        "--declarations",
        help="the directory of hand-written re-declarations, instead of "
             "`specs/ledger/declarations`. A directory that does not exist declares "
             "nothing, so no row reads `declared`; the ledger's own directory is the "
             "default because those files are the only record of the corrections",
    )
    ap.add_argument(
        "--declined",
        help="the fold's `--declined` output (kind<TAB>scope<TAB>literal<TAB>doc), for "
             "a replay with --seed. Absent, nothing reads `retired_kind` and the rows "
             "it would have claimed stay in `fold_lost_it` -- which is what a replay "
             "of an older fold is meant to show, not a way to run the live reading",
    )
    ap.add_argument(
        "--superseded",
        help="the directory of blocks withdrawn from the reports, instead of "
             "`specs/ledger/inputs/superseded`. It only feeds the origin reading "
             "beside `fold_lost_it`, so pointing it elsewhere cannot move a row "
             "between arms",
    )
    args = ap.parse_args()

    with tempfile.TemporaryDirectory() as tmpdir:
        tmp = pathlib.Path(tmpdir)
        declined = []
        if args.seed:
            seed = [
                tuple(line.split("\t")[:3])
                for line in pathlib.Path(args.seed).read_text(encoding="utf-8").splitlines()
                if line.strip()
            ]
            if args.declined:
                declined = [
                    tuple(line.split("\t")[:4])
                    for line in pathlib.Path(args.declined)
                    .read_text(encoding="utf-8").splitlines()
                    if line.strip()
                ]
        else:
            seed, declined = fold_outputs(tmp)
        if args.account:
            lines = pathlib.Path(args.account).read_text(encoding="utf-8").splitlines()
            with_docs = any(len(line.rstrip("\n").split("\t")) == 5 for line in lines)
            account = parse_account(lines, with_docs=with_docs)
        else:
            account = account_rows(with_sources=True)
        top_level = tree_top_level(pathlib.Path(args.repo), args.tree_ref)
        scope_roots = resolve_scope_roots(args.scope_roots)
        repairs = reparations()
        block_set = block_docs()
        declared = resolve_declarations(args.declarations)
        if args.sources:
            # A replay from files must stay a replay: reaching the account for
            # the source column would make it read the thing it is comparing to.
            supplied = {}
            for line in pathlib.Path(args.sources).read_text(encoding="utf-8").splitlines():
                if not line.strip():
                    continue
                parts = line.rstrip("\n").split("\t")
                if len(parts) < 4:
                    continue
                try:
                    docs = [d for d in json.loads(parts[3]) if d]
                except ValueError:
                    docs = [d for d in parts[3].split(",") if d]
                supplied[source_key(tuple(parts[:3]))] = docs
            account = [
                (kind, scope, literal, state, supplied.get(source_key((kind, scope, literal)), []))
                for kind, scope, literal, state, _ in account
            ]

    ident = [(kind, scope, literal) for kind, scope, literal, _, _ in account]

    # The verdict runs on the identities as both sides spell them.
    seed_set = set(seed)
    account_set = set(ident)
    missing = sorted(seed_set - account_set)
    extra = sorted(account_set - seed_set)

    # One subtraction, two findings. A seed-only row is either the intake's own
    # backlog (declared, not folded yet) or a row that was folded and then went
    # missing -- and which one it is comes from the intake, not from how long the
    # row has been absent. A failed read is neither: `pending is None` means the
    # question could not be asked, and no row may be called a defect on the
    # strength of a question that was never answered.
    if args.pending:
        pending, pending_error = pending_identities(args.pending)
    elif args.account:
        # A replay from files must stay a replay, for the same reason the source
        # column is supplied rather than read: reaching today's intake would put
        # a fact about now beside a dump taken from another account.
        pending, pending_error = None, "回放（--account）不读收件台：用 --pending 给出那份积压"
    else:
        pending, pending_error = pending_identities()
    awaiting = [r for r in missing if pending is not None and r in pending]
    dropped = [r for r in missing if pending is not None and r not in pending]
    window_undecidable = bool(missing) and pending is None

    # The same comparison with quotes folded away, printed beside the raw one and
    # deciding nothing. A gap between the two counts is the two sides spelling one
    # identity differently, which is worth seeing; it is not worth normalising to.
    norm_seed = {normalise(r) for r in seed}
    norm_account = {normalise(r) for r in account_set}
    norm_missing = len(norm_seed - norm_account)
    norm_extra = len(norm_account - norm_seed)
    quoted = sum(1 for r in account_set if '"' in r[1] or '"' in r[2])

    states = {}
    for kind, scope, literal, state, _docs in account:
        states.setdefault((kind, scope, literal), state)

    reasons = {name: [] for name in REASONS}
    placed = set()
    for kind, scope, literal, _state, _docs, where in classify_account(
        seed, account, top_level, repairs, block_set, scope_roots=scope_roots,
        declined=declined, declared=declared,
    ):
        reasons[where].append((kind, scope, literal))
        placed.add((kind, scope, literal))
    defects = {name: reasons[name] for name in DEFECTS}

    # Beside the partition, never inside it. For every `fold_lost_it` row this
    # asks three questions the arms above cannot: does any extraction output still
    # on disk mint this identity, does a block withdrawn from a report mint it, and
    # did any of its source documents have a reading withdrawn. A row with no
    # report and no withdrawal is one the account took from a hand declaration
    # whose text is not in the tree; a row with a withdrawal is one whose declaring
    # text was retired. Neither is the fold dropping a row, and all three leave the
    # row standing because the account is append-only -- so the answer belongs
    # beside the defect, not in an arm that would let a size move without anything
    # about the fold changing.
    docs_by_ident = {}
    for kind, scope, literal, _state, docs in account:
        docs_by_ident.setdefault((kind, scope, literal), set()).update(docs or ())
    minted_keys = report_minted_keys()
    withdrawn_keys = withdrawn_minted_keys(
        pathlib.Path(args.superseded) if args.superseded else None)
    withdrawn = withdrawn_documents()
    lost_origin = []
    for kind, scope, literal in defects["fold_lost_it"]:
        key = (f"{kind}:{scope}" if kind in ("exists", "missing")
               else f"{kind}:{scope}:{literal}")
        sources = docs_by_ident.get((kind, scope, literal), set())
        lost_origin.append({
            "identity": [kind, scope, literal],
            "minted_by_a_report_on_disk": key in minted_keys,
            "minted_by_a_withdrawn_block": key in withdrawn_keys,
            "source_reading_withdrawn": bool(sources & withdrawn),
            "sources": sorted(sources),
        })

    # The histogram a document quotes is the arm counts, so the arms have to be a
    # partition of the population the document names: every account-only row
    # answered once, no row answered twice. A classifier that merges two rows into
    # one answer, or a filter that drops one, leaves the printed parts summing to
    # something other than the population -- and a document that quotes the parts
    # would read as arithmetically wrong while the defect is here. `placed` is a
    # set, so `len(placed)` counts rows; the arm lengths count answers.
    histogram = {name: len(rows) for name, rows in reasons.items()}
    answers = sum(histogram.values())
    if answers != len(placed) or len(placed) != len(extra):
        raise SystemExit(
            "the arms do not partition the account-only rows: "
            f"answers {answers}, rows answered {len(placed)}, population {len(extra)}. "
            "A document quoting the per-arm counts would be quoting parts that do not "
            "sum to the total it also quotes."
        )

    # The scope reading is reported as one figure over the whole account, and it is
    # built from two passes because it has to be: the rows the fold stopped
    # producing were answered by the partition above, and the rows it still
    # declares are in neither side of it -- a scope names a tree the account can
    # read or it does not, and whether a document still declares the row has no
    # bearing on that. `placed` is what keeps the two passes from both answering
    # for one row, so the figure is a count of rows and not of answers.
    scope_rows = reasons["out_of_scope"] + out_of_scope_rows(
        account, top_level, scope_roots, placed=placed, declined=declined
    )

    bad = bool(dropped) or any(defects.values())
    if bad:
        code = EXIT_DEFECT
    elif awaiting or window_undecidable:
        code = EXIT_WINDOW
    else:
        code = 0

    if args.json:
        print(json.dumps({
            "seed": len(seed_set),
            "account": len(account_set),
            "declared_never_entered": len(missing),
            "awaiting_fold": [list(r) for r in awaiting],
            "dropped_from_account": [list(r) for r in dropped],
            "fold_window": "unread" if pending is None else "read",
            "fold_window_error": pending_error,
            "account_only": len(extra),
            "normalised_declared_never_entered": norm_missing,
            "normalised_account_only": norm_extra,
            "quote_bearing_account_rows": quoted,
            "scope_roots_declared": None if scope_roots is None else list(scope_roots),
            "declined": [list(r) for r in declined],
            "out_of_scope": [list(r) for r in scope_rows],
            "retired": [list(r) for r in reasons["retired"]],
            "declared": [
                list(r) + [", ".join(sorted(declared.get(r, ())))] for r in reasons["declared"]
            ],
            "twin": [list(r) for r in reasons["twin"]],
            "reasons": {k: len(v) for k, v in reasons.items()},
            "histogram_total": answers,
            "defects": {k: [list(r) for r in v] for k, v in defects.items()},
            "fold_lost_it_origin": lost_origin,
        }, ensure_ascii=False, indent=2))
        return code

    print(f"种子身份 {len(seed_set)}，账上身份 {len(account_set)}")
    print(
        f"原样判词：种子独有 {len(missing)}、账上独有 {len(extra)}；"
        f"去引号后 {norm_missing}/{norm_extra}、账上带引号的行 {quoted}"
    )
    if pending is None:
        # Not "0 waiting" and not "all dropped": the question was never answered,
        # and both of those would be answers. Printed with its reason so a reader
        # can tell an unreachable intake from a table that predates the deployment.
        print(f"种子独有 {len(missing)}：窗口不可判（收件台读不到：{pending_error}）")
    else:
        print(f"种子独有 {len(missing)}：待折窗口 {len(awaiting)}、账上掉了 {len(dropped)}"
              "（后者才是缺陷）")
    for kind, scope, literal in missing[:20]:
        waiting = pending is not None and (kind, scope, literal) in pending
        print(f"    {'待折' if waiting else '缺'} {kind} | {scope} | {literal[:70]}")
    if scope_roots is None:
        print(
            "范围根未声明（specs/ledger/scope_roots.txt 不存在）："
            f"树外的 {len(reasons['out_of_tree'])} 条只报边界，不判 out_of_scope"
        )
    else:
        # 这个名字**不能叫 `declared`**：上面那个 `declared`（:1083）是声明字典，
        # 下面归因表（:1229）按字典读它。同名重绑成字符串之后，那条臂一非空就
        # AttributeError——而它崩在归因表里，读者看到的是「已经打出的半份读数」。
        # 这一句只是印给读者的范围根提示，名字取它自己的。
        roots_note = "（声明为空：本树是唯一被测的树）" if not scope_roots else "：" + ", ".join(scope_roots)
        print(f"范围根已声明 {len(scope_roots)} 个{roots_note}")
    print(f"out_of_scope {len(scope_rows)} 条（全账；下表「账上独有」里只含其中"
          f" {len(reasons['out_of_scope'])} 条）")
    for kind, scope, literal in scope_rows[:12]:
        print(f"    {kind} | {scope} | {literal[:60]}")
    if len(scope_rows) > 12:
        print(f"    … 还有 {len(scope_rows) - 12} 条")
    # Named per document, not only counted. This reading's whole value is telling
    # a reader which documents to rewrite -- the spellings are refused because the
    # kind stopped carrying a predicate, and the rewrite is what puts the demand
    # back where a criterion can reach it. A bare number would leave the reader
    # holding a size and no list.
    if declined:
        by_doc = {}
        for kind, scope, literal, doc in declined:
            by_doc.setdefault(doc, set()).add((kind, scope, literal))
        print(
            f"块文档仍以折账拒铸的拼写提要求：{len(declined)} 条，分布在 "
            f"{len(by_doc)} 篇（改写它才进得了行）"
        )
        for doc in sorted(by_doc):
            print(f"    {doc}（{len(by_doc[doc])}）")
            for kind, scope, literal in sorted(by_doc[doc])[:8]:
                print(f"        {kind} | {scope} | {literal[:60]}")
            if len(by_doc[doc]) > 8:
                print(f"        … 还有 {len(by_doc[doc]) - 8} 条")
    else:
        print(
            "块文档仍以折账拒铸的拼写提要求：0 条（若这次是 --seed 回放且没给 "
            "--declined，这一格没有读数，不是「没有」）"
        )
    print(f"账上独有 {len(extra)}，逐条归因：")
    for name in REASONS:
        if name == "out_of_scope":
            # Already listed above, and its population is the whole account rather
            # than the account-only rows this table is about: printing it here too
            # would put rows under a table whose header says they are in it.
            continue
        rows_here = reasons[name]
        mark = "  ← 缺陷" if name in DEFECTS else ""
        print(f"    {name:<16} {len(rows_here)}{mark}")
        for kind, scope, literal in rows_here[:12]:
            state = states.get((kind, scope, literal), "?")
            # The declared rows name their file for the same reason the refused
            # spellings do: the reader's next move is to open that document.
            source = ""
            if name == "declared":
                source = " | " + ", ".join(sorted(declared.get((kind, scope, literal), ())))
            print(f"        {kind} | {scope} | {literal[:60]} | {state}{source}")
        if len(rows_here) > 12:
            print(f"        … 还有 {len(rows_here) - 12} 条")

    if lost_origin:
        # Named per row, because the reader's next move differs by answer: a row
        # whose report is gone needs its declaration brought back on record, a row
        # whose reading was withdrawn needs nothing at all, and a row with neither
        # is the only one still worth reading the fold for.
        print(f"fold_lost_it 的来历（{len(lost_origin)} 条，按磁盘上还留着的抽取输出读）：")
        for item in lost_origin:
            kind, scope, literal = item["identity"]
            if item["minted_by_a_report_on_disk"]:
                why = "报告还在（折账没铸是别的原因）"
            elif item["minted_by_a_withdrawn_block"]:
                why = "铸它的那一块已被撤回（superseded/）"
            elif item["source_reading_withdrawn"]:
                why = "源文档的读数已撤回（RETIRED.tsv）"
            else:
                # The measured half only. Whether it entered by hand or by a report
                # that was never committed is not something these files can say, and
                # a label that guessed would read as a finding.
                why = "没有任何抽取输出铸过它"
            print(f"    {kind} | {scope} | {literal[:60]} | {why}")

    if bad:
        word = "不成立"
    elif window_undecidable:
        word = f"不可判：{len(missing)} 条种子独有，收件台读不到（不是缺陷，也不是 0）"
    elif awaiting:
        word = f"不可判：{len(awaiting)} 条已声明未进账（窗口，不是缺陷）"
    else:
        word = "成立"
    print(
        "判据：种子 ⊆ 账；且账上独有的每一条或落在一个具名的边界里，"
        "或落进 fold_lost_it / unattributed（这两个必须是 0）—— " + word
    )
    return code


if __name__ == "__main__":
    sys.exit(main())
