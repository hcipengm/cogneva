#!/usr/bin/env python3
# census-keep: shapes=truncations,file-destroys — 账的 TSV 逐行列数与报告摘要：完整行在账/文件里、行数先按列校验；迁入后删源文件与 withdraw 的 DELETE 是账自身的操作，由各自的测试与 --dry-run 兜住
# writes: specs/ledger/inputs/doc-digests.tsv generated
# writes: specs/ledger/inputs/superseded/RETIRED.tsv generated
"""Get a newly written document into the ledger, without a human remembering to.

The refresh re-measures every recorded check against today's tree, so a row
whose work got done un-lands itself and a row whose artifact moved gets caught.
What it cannot do is notice a *document* the corpus gained: nothing in the fold
reads internal-docs/ for files it has never seen. A new snapshot dropped in
gets reported in the coverage line as unread and stops there -- it produces no
change row, so it never reaches BACKLOG.md and never reaches the worker. The
loop is open at its intake.

Documents are keyed by *name*, and a name is not a version. A document that was
read and then edited stayed "read" here: the ledger went on holding a reading of
bytes that no longer exist, and nothing in any output said so. So the corpus
carries `inputs/doc-digests.tsv`: per name, the content the batch was handed out
at and, once the report came back, the content the reading landed at. A name
counts as read only while the bytes behind it are still those bytes. `status`
reports the drift; `withdraw` takes the stale reading back out of the live
inputs (archived under `inputs/superseded/`, never deleted) so the document
reads as unread again and the ordinary batch path picks it up. It is not
automatic on purpose: the task-tree tracker is committed dozens of times a day,
and a rule that withdrew and re-read a document the moment it changed would
never converge on that one -- it would re-read the same document every run.
Drift is reported every run; withdrawing it is a decision.

The two hashes exist because one is not enough to say *what went wrong*. A
document edited between being handed out and the reading landing may have been
read either way -- drift, and only a re-read makes it clean. A document edited
after the reading landed voided that reading outright: the corpus reads each
document once and then freezes it, and this is the bucket that says the freeze
was broken. One baseline cannot tell them apart, because it is stamped at
dispatch; the second hash, stamped when the reading lands, can. The gap is known
and printed rather than hidden: that second stamp is taken when `collect` runs,
so an edit between the agent finishing and the report being collected falls into
the in-window bucket and is under-reported -- and being in that bucket is not the
same as being clean.

Three steps close it, and this script is all three:

  status    what is in the corpus that nobody has read, what has been read but
            never independently verified, and what has been read but edited
            since -- split by which side of the reading window the edit fell on
  plan      cut the unread documents into batches and write the batch files --
            a set of documents already sitting in an unread batch file is not
            written a second time under a new number (`handed_out`); `--dry-run`
            prints the same batches and writes none of them
  collect   take the reports back, refuse the ones that would corrupt the
            ledger, file them, and re-assemble the blocks file
  withdraw  pull the stale reading of a drifted document back out of the live
            inputs, so it reads as unread and a batch can pick it up again
  digest    the one-time baseline: record the content every already-read
            document is read at. Without it nothing has a baseline to drift
            from, and the drift above can never be seen. Such a baseline has no
            landing moment -- the reading happened at some unknown time in the
            past -- so it cannot say which of the two edits above happened, and
            says so instead of guessing.

The reading itself is not here and cannot be: it is an agent reading a
document, and this is a script. plan prints the batches, the operator session
hands them out, collect takes them back. What the script does own is every
mechanical check around that -- which documents are already read, whether a
report is really of the kind it is filed as, and whether the assembled input
still reproduces the committed one.

Assembly is not a convention here, it is a checked rule: all_blocks.txt is
mining_blocks.txt, then the extraction reports in name order, then xu/. The
order is not cosmetic (older flat readings first, per-claim decompositions
after, so a per-claim verdict outranks a flat one on the same identity), which
is exactly why it is a function that can be verified byte-for-byte instead of a
sentence in a README that a hand-assembled file can drift away from.
"""
import argparse
import datetime
import difflib
import hashlib
import importlib.util
import pathlib
import re
import shutil
import subprocess
import sys
import time
from typing import NamedTuple

BATCH_SIZE = 6

# The corpus's content baseline: what bytes each name had when its batch went
# out, and what bytes it had when the reading landed. See the module docstring
# -- a name is not a version, and one hash is not enough to say which side of
# the reading window an edit fell on.
DIGESTS = "doc-digests.tsv"

# The second column is not all from one place, and a reader who assumes it is
# gets the freeze wrong in both directions. Read
# `read_digests` past it.
DIGESTS_HEAD = (
    "# 冻结的判据是第一列：文档**派发**过去读的那一刻起就冻结（改它就要新开一篇按日期的\n"
    "# 承接旧篇，不要原地改）。第二列（落地时刻）只回答「改动落在读取窗口的哪一侧」。\n"
    "# 来历两种，别混：2026-10-12 一次性补的行（补的是「派发之后没动过」那批，补出来\n"
    "# 是真的——读的就是那些字节——但它不是 collect 当场盖的；派发之后动过的那些**没有**\n"
    "# 补，它们仍读作「分不出是哪一类」）；此后由 collect 盖的行才是真正的落地时刻。\n"
    "# 第四、五列（2026-10-17 起）是同样两版的 git blob id：哈希只回答「是不是同一份\n"
    "# 字节」，blob id 指向字节本身，于是「哪里变了」是一次 `git diff`。老行没有这两列\n"
    "# （读作空），`diff` 子命令会按内容哈希回溯历史把那一版找回来。\n"
)


class Baseline(NamedTuple):
    """What content a reading of one document is known to have been taken from.

    `dispatched` is the content the batch was handed out at. `read_at` is the
    content when the reading landed, and is None when that moment is not known
    -- a baseline planted after the fact records bytes an unknown-hours-old
    reading was of, and guessing a landing moment for it would turn every later
    edit into a violation it is not.

    Both are kept because the difference between them is the reading: a change
    between the two means the agent may have read either version, a change after
    the second means it certainly read bytes that are gone.
    """

    dispatched: str
    read_at: "str | None"
    # The same two versions, addressed directly. Empty on rows written before
    # 2026-10-17 and wherever git could not answer (a document outside any
    # repository), which is why every reader falls back to the hash.
    dispatched_blob: str = ""
    read_at_blob: str = ""


def short(digest: "str | None") -> str:
    """A hash as it goes into a line an operator reads."""
    return (digest or "-")[:12]

# Where a withdrawn reading goes. It is archived, not deleted: the reading cost
# a model call and it is the only record of what the document said that day.
SUPERSEDED = "superseded"

# A verification report and a reading report are told apart by the fields they
# use, not by the shape of the text: a heuristic on shape mistook one for the
# other once already, and the failure is silent (the fold just counts fewer).
FIELDS = {
    "extraction": ("CLAIM:",),
    "verification": ("独立重述", "判定:"),
}


def root() -> pathlib.Path:
    """The directory that holds `internal-docs/` and `specs/`.

    Resolved by looking for the directory, not by counting `..` from this file:
    the script has lived beside `internal-docs/` and now lives under the private tree
    root's `scripts/`, and a fixed depth silently produces a path that does not
    exist. Every caller reads a missing corpus as "nothing is frozen", so the
    wrong depth unfreezes the gate instead of failing it.
    """
    here = pathlib.Path(__file__).resolve().parent
    for candidate in (here, *here.parents):
        if (candidate / "internal-docs").is_dir():
            return candidate
        nested = candidate / "projects" / "cogneva"
        if (nested / "internal-docs").is_dir():
            return nested
    return here.parent


def self_command() -> str:
    """How to invoke this file, written so that it resolves where it is read.

    Every route below is copied by a reader who stands in *their own* working
    directory -- not the one this command was authored in, and not necessarily
    the one this process ran in. A path relative to the printer's cwd only
    holds for that cwd: the freeze refusal once printed
    `scripts/ledger/ledger-ingest.py`, which resolved only from
    `projects/cogneva/` and 404'd from the private tree root (2026-10-17, another
    session lost a cycle to it). Making it relative to *this* process's cwd
    only moves the assumption -- a reader in a third directory still gets a
    path with a `..` run sized for someone else. So the route is absolute: it
    is still computed at print time (moving the file cannot leave a dead
    command behind), and it is the one form that resolves from every cwd.
    """
    return f"python3 -I {pathlib.Path(__file__).resolve()}"


def inputs() -> pathlib.Path:
    return root() / "specs/ledger/inputs"


# The landing point a reading is written to while it is still only a reading.
#
# The protocol describes what a report must contain and never said where to put
# it, so every reader chose for itself: a sweep of the host's scratch on
# 2026-10-22 found 39 reports under five different subdirectory names, 38 of
# them byte-identical to a report already collected. Collecting was then a
# diff against a pile nobody counted, and the one the diff could not reach -- a
# verification report written to `v320/` -- sat outside the account while its
# batch was dispatched again. The count of what was collected said nothing
# about it, because an uncollected report is not in any denominator.
#
# So the contract is one path per wave, named after the batch: `collect`
# defaults to it, and `status` counts what is sitting there. It lives in the
# inputs tree rather than in scratch because until it is collected a report is
# the only carrier of what was read, and the tree is where another session can
# find it. Everything in it is ignored by git: an uncollected report is an
# unfinished step, and the step's own counter is the reading that has to be
# looked at -- a file that shows up in `git status` would be a second, quieter
# claim about the same thing.
INCOMING = "incoming"


def incoming_dir(base: pathlib.Path, kind: str) -> pathlib.Path:
    return base / INCOMING / kind


def landing(base: pathlib.Path) -> "list[tuple[str, pathlib.Path, bool]]":
    """Reports at the landing point: (wave, path, already collected).

    "Collected" is decided by the bytes, not by the name and not by whether the
    file is still sitting there. A report that was copied into the wave keeps
    its bytes and reads as collected; one that was edited after being collected
    -- or never collected at all -- reads as waiting, which is what makes this
    a reading about the account rather than about the directory.
    """
    out: "list[tuple[str, pathlib.Path, bool]]" = []
    for kind in sorted(FIELDS):
        wave = base / ("xreports" if kind == "extraction" else "vreports")
        for p in sorted(incoming_dir(base, kind).glob("*.txt")):
            dst = wave / p.name
            try:
                same = dst.is_file() and dst.read_bytes() == p.read_bytes()
            except OSError:
                same = False
            out.append((kind, p, same))
    return out


def head_name(line: str) -> str:
    """The document name a `=== <name>` record head carries.

    A head is occasionally written `=== <name>.md ===`. The trailing run is not
    part of the name, and a name that keeps it matches no document -- so the
    report's claims would be filed under a document the corpus does not have,
    silently.
    """
    return line[3:].strip().strip("`").strip().rstrip("= ").strip()


def names_in(text: str) -> "set[str]":
    return {head_name(ln) for ln in text.splitlines() if ln.startswith("===")}


def sections_by_name(text: str) -> "dict[str, str]":
    """Document name -> its whole `=== <name>` block, verbatim.

    A batch report can arrive in parts: a reader writes five documents, the
    collect fails on the sixth, the reader adds the sixth and writes the file
    again under the same batch number. Comparing whole files calls that a
    different report; comparing blocks says which documents are the same
    reading and which one is new. Only the block boundary can tell them apart,
    so it is parsed rather than guessed from the file's bytes.
    """
    out: "dict[str, str]" = {}
    cur: "str | None" = None
    buf: "list[str]" = []
    for line in text.splitlines(keepends=True):
        if line.startswith("==="):
            if cur is not None:
                out.setdefault(cur, "".join(buf))
            cur = head_name(line)
            buf = [line]
        elif cur is not None:
            buf.append(line)
    if cur is not None:
        out.setdefault(cur, "".join(buf))
    return out


UNDECIDABLE = "无法判定"


def every_section_is_undecidable(text: str) -> bool:
    """True when every `=== <name>` section answers `无法判定` and nothing else.

    The extraction protocol lets a document ask nothing of the code tree and
    answer `VERDICT: 无法判定`. A batch made only of such documents yields a
    report with no `CLAIM:` line at all, and that is a reading -- the batch was
    dispatched, so its silence has to be recordable.

    What still separates it from a verification report is the verdict itself,
    not merely the word `VERDICT:`. Accepting any verdict lets a report that
    says `已落` -- a landing claim with no `CLAIM:` line behind it -- take this
    door and be recorded as a wave of documents that asked for nothing, so the
    one tool capable of checking the claim never sees it. Every verdict in
    every section must therefore be the undecidable one, verbatim; a typo in
    that word fails closed, which is what a gate over a claim should do.
    """
    section: "list[str] | None" = None
    seen_any = False
    for line in text.splitlines():
        if line.startswith("==="):
            if section is not None and not _section_is_undecidable(section):
                return False
            section = []
            seen_any = True
        elif section is not None:
            section.append(line)
    return seen_any and section is not None and _section_is_undecidable(section)


VERDICTS = ("已落", "部分落", "未落", UNDECIDABLE)


def _verdict_word(raw: str) -> str:
    """The verdict itself, without the rationale the protocol allows after it.

    Reports routinely write `VERDICT: 无法判定（这篇要求的是镜像与集群…）`, so
    the value is a word followed by a parenthetical, not the whole line.
    """
    for i, ch in enumerate(raw):
        if ch.isspace() or ch in "（(：:":
            return raw[:i]
    return raw


def _section_is_undecidable(lines: "list[str]") -> bool:
    verdicts = [ln.split("VERDICT:", 1)[1].strip()
                for ln in lines if "VERDICT:" in ln]
    if not verdicts:
        return False
    for raw in verdicts:
        word = _verdict_word(raw)
        if word not in VERDICTS or word != UNDECIDABLE:
            return False
    return True


def report_names(path: pathlib.Path) -> "set[str]":
    try:
        return names_in(path.read_text(encoding="utf-8", errors="replace"))
    except OSError:
        return set()


def corpus_paths() -> "dict[str, pathlib.Path]":
    """Document name -> file. Same denominator the fold reports coverage against.

    The name is the path relative to `internal-docs`, so a top-level document
    keeps its bare filename and one under a subdirectory carries the subdirectory
    in its name. A bare filename is not unique -- `README.md` sits at the top
    level and again in `rfcs/` -- and keying on it drops whichever file loses the
    race, leaving the corpus one name short of what the tree holds. The relative
    form is also the form the reports already use, so the two ends agree on the
    name of every document rather than only on those whose filenames happen to be
    unique.
    """
    root_docs = root() / "internal-docs"
    out: "dict[str, pathlib.Path]" = {}
    for p in sorted(root_docs.glob("*.md")):
        out.setdefault(p.name, p)
    for sub in ("drill", "rfcs"):
        d = root_docs / sub
        if d.exists():
            for p in sorted(d.rglob("*.md")):
                out.setdefault(p.relative_to(root_docs).as_posix(), p)
    return out


def corpus() -> "set[str]":
    return set(corpus_paths())


# 抽取报告的每条断言都要落到**代码树**里的一个地址上（`crates/`、`deploy/`…），
# 所以一篇正文里根本没有这种路径的文档，读出来的报告只可能写「判不了」——而读是要花钱的。
# 2026-10-26 实测：38 篇未读里 11 篇正文没有任何代码树路径；另一头有一批四篇手工读下来
# 两篇判不了，两篇都是宿主侧脚本，而那几个脚本住在私有树里、不在这棵。
#
# 这是**标签**，默认不拦：一篇可以只提私有树侧的路径却仍然带着关于代码的断言
# （`门落在crates外` 说的正是「门不在 crates 里」这件事），默认丢掉它们等于让那些断言
# 在没有任何人决定「不值得读」的情况下消失。`--skip-unjudgeable` 是给「这一跳只要代码树
# 判得了的断言」那种派法用的，留下那几篇时它们仍是未读、下一次不带开关还会出现。
TREE_PATH = re.compile(r"(?<![\w/])(?:crates|deploy)/[\w./-]*\w")


def names_tree_path(text: str) -> bool:
    return TREE_PATH.search(text) is not None


def without_tree_path(
    names: "list[str]", paths: "dict[str, pathlib.Path] | None" = None
) -> "list[str]":
    """其中正文里没有任何代码树路径的那几篇（读不出来的不算：没读到就不许下判断）。"""
    if paths is None:
        paths = corpus_paths()
    out: "list[str]" = []
    for n in names:
        p = paths.get(n)
        if p is None:
            continue
        try:
            text = p.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        if not names_tree_path(text):
            out.append(n)
    return out


def unseen_documents() -> "dict[str, pathlib.Path]":
    """Documents on disk that the corpus cannot see -- the dual of the names a
    report carries that the corpus does not hold.

    A document outside the roots `corpus_paths` walks is not in the denominator,
    so it can never be counted unread: coverage reads complete while that
    document was never read. The live specimen is a name that was meant to
    contain a slash -- `... 覆盖 4/6 ...` -- so the filesystem turned the name
    into a directory holding a file, and the glob that walks top level plus two
    subdirectories walks past it. Nothing about the count of anything already
    read says that a document was never counted in the first place, which is why
    this needs its own reading rather than a wider glob: widening the glob would
    make the document vanish from this face without anyone reading it either.
    """
    root_docs = root() / "internal-docs"
    seen = set(corpus_paths().values())
    return {
        p.relative_to(root_docs).as_posix(): p
        for p in sorted(root_docs.rglob("*.md"))
        if p not in seen
    }


def band_coverage(base: pathlib.Path) -> "tuple[int, int, int, int]":
    """How many blocks and claims answered the band question.

    The band is the one field on a change that no measurement can supply: it is
    what the document asking for the change said about how urgent it is. So a
    row reading `unstated` means one of two very different things -- the
    document stated no band, or whoever read it never asked. Both produce the
    same bytes on the account, and they are repaired in opposite places: the
    first by the document, the second by the extraction round.

    The two forms have different cardinality and are counted apart: a block's
    `PRIORITY:` covers every claim behind it, while a `BAND:` covers exactly the
    one claim above it. Adding them would report a number that is neither.

    Returns None when the corpus has not been built yet. A missing corpus and a
    corpus where nobody asked would both print as zero, and those two need
    different repairs -- one waits for the extraction step to run at all, the
    other for it to run with this question. A reading that cannot tell them
    apart is worse than one that says it cannot measure.
    """
    corpus = base / "all_blocks.txt"
    if not corpus.is_file():
        return None
    text = corpus.read_text(encoding="utf-8", errors="replace")
    blocks = claims = whole = per_claim = 0
    for line in text.splitlines():
        if line.startswith("=== "):
            blocks += 1
        elif line.startswith("CLAIM:"):
            claims += 1
        elif line.startswith("PRIORITY:"):
            whole += 1
        elif line.startswith(("BAND:", "B:")):
            per_claim += 1
    return blocks, whole, claims, per_claim


def doc_digest(path: pathlib.Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def blob_oid(path: pathlib.Path) -> str:
    """The git object id of these exact bytes, or "" when there is none.

    `hash-object` addresses the working-tree bytes rather than the committed
    ones, so an edit not yet committed gets the id it *would* have. That id is
    only useful if the object is already in the repository, so the existence
    check is part of the answer: an id pointing at nothing would turn `diff`
    into a command that only ever fails. No repository (the test trees are
    plain directories) is not an error here -- the column stays empty and the
    reader falls back to the hash.
    """
    try:
        oid = _git(root(), "hash-object", "--", str(path)).decode().strip()
        if not oid:
            return ""
        _git(root(), "cat-file", "-e", oid)
    except SystemExit:
        return ""
    return oid


def read_digests(base: pathlib.Path) -> "dict[str, Baseline]":
    """Name -> the content its reading is known to have been taken from.

    Rows written before the landing hash existed have two columns and read as a
    dispatch baseline with no landing moment, which is exactly what they are.
    Rows written before the blob ids existed have three; the two id columns then
    read as empty.
    """
    p = base / DIGESTS
    if not p.exists():
        return {}
    out: "dict[str, Baseline]" = {}
    for raw in p.read_text(encoding="utf-8").splitlines():
        if not raw.strip() or raw.startswith("#"):
            continue
        parts = raw.split("\t")
        if len(parts) == 2:
            dispatched, read_at, name = parts[0].strip(), None, parts[1].strip()
            dispatched_blob = read_at_blob = ""
        elif len(parts) == 3:
            dispatched, read_at, name = (
                parts[0].strip(), parts[1].strip() or None, parts[2].strip())
            dispatched_blob = read_at_blob = ""
        elif len(parts) == 5:
            dispatched, read_at, name = (
                parts[0].strip(), parts[1].strip() or None, parts[2].strip())
            dispatched_blob, read_at_blob = parts[3].strip(), parts[4].strip()
        else:
            raise SystemExit(
                f"{p}: 读不懂的一行（要 <派发sha256>\\t<落地sha256 可空>\\t<名>"
                f"\\t<派发blob 可空>\\t<落地blob 可空>）：{raw!r}")
        out[name] = Baseline(dispatched, read_at, dispatched_blob, read_at_blob)
    return out


def write_digests(base: pathlib.Path, mapping: "dict[str, Baseline]") -> None:
    (base / DIGESTS).write_text(
        DIGESTS_HEAD
        + "".join(f"{mapping[n].dispatched}\t{mapping[n].read_at or ''}\t{n}"
                  f"\t{mapping[n].dispatched_blob}\t{mapping[n].read_at_blob}\n"
                  for n in sorted(mapping)), encoding="utf-8")


def stale(known: Baseline, now: str) -> bool:
    """Is this reading no longer of the bytes the document holds?

    Both recorded versions have to agree with the current one for a reading to
    count as clean, and each alone leaves a different document unwithdrawn.
    Against the dispatch version alone, a document that moved inside the window
    and then moved back exactly reads as clean -- the reading is of the middle
    version, which the corpus no longer has, while today's bytes match what was
    handed out. Against the landing version alone, an edit between the agent
    reading the document and the report being collected reads as clean, and that
    is the direction the landing hash is known to be weak in. Requiring both
    errs toward re-reading rather than toward keeping a reading that may be of
    nothing, which is the only safe side of this question.
    """
    return now != known.dispatched or (known.read_at is not None
                                       and now != known.read_at)


def drifted(base: pathlib.Path) -> "tuple[list[str], list[str]]":
    """(内容已变, 没有基线) among documents that have a reading.

    Split rather than merged because the two want different sentences: the first
    says a reading exists and is of the wrong bytes, the second says there is
    nothing to compare against -- and only the first means anyone should re-read
    anything.

    Kept as the two-bucket answer because it is the one `withdraw` and `plan
    --reread` act on: both only need "is this reading of the bytes that are
    there now". `status` reads the finer split below, which says *which* side of
    the reading window the edit fell on -- and the two agree by construction:
    this set is exactly the union of `status`'s first three buckets, so nothing
    `status` names as a violation or as in-window drift can escape the
    withdrawal path.
    """
    known = read_digests(base)
    paths = corpus_paths()
    read = sorted(set(read_docs(base)) & set(paths))
    changed = [n for n in read
               if known.get(n) and stale(known[n], doc_digest(paths[n]))]
    unrecorded = [n for n in read if not known.get(n)]
    return changed, unrecorded


class Drift(NamedTuple):
    """The four buckets a content baseline can put a read document in.

    `violations` and `in_window` are the two the single 内容已变 count used to
    merge; `unclassifiable` is a baseline with no landing moment, kept apart so
    it is never counted as a violation it cannot be shown to be; `unrecorded` is
    a reading with no baseline at all.
    """

    violations: "list[str]"
    in_window: "list[str]"
    unclassifiable: "list[str]"
    unrecorded: "list[str]"


def drift_classes(base: pathlib.Path) -> Drift:
    """Split read-and-edited documents by which side of the window they moved.

    * 冻结违规 -- `read_at != 现在`: the version that was read is not the one
      the document holds now. That is the freeze being broken, and it is the
      only one of these that voids a reading: the ledger holds a reading of a
      version the corpus no longer has, and it has to be re-read rather than
      quietly kept. A document that also moved inside the window lands here as
      well -- the later edit is the stronger fact, and judging the window first
      would swallow it, leaving an edit that happened after the reading was
      landed reported as nothing but "which version was read is undetermined".
    * 窗口内漂移 -- `派发 != read_at == 现在`: the document changed between being
      handed out and the reading landing, and has not moved since, so which
      version was read is not determined. Not a violation, and not clean
      either: re-reading is what settles it.
    * unclassifiable -- a baseline with no landing moment (planted after the
      fact by `digest`). The two above cannot be told apart, so they are
      reported by the old wording instead of being assigned to one.
    * unrecorded -- read, with no content ever recorded for it.
    """
    known = read_digests(base)
    paths = corpus_paths()
    read = sorted(set(read_docs(base)) & set(paths))
    violations: "list[str]" = []
    in_window: "list[str]" = []
    unclassifiable: "list[str]" = []
    unrecorded: "list[str]" = []
    for n in read:
        base_line = known.get(n)
        if base_line is None:
            unrecorded.append(n)
            continue
        now = doc_digest(paths[n])
        if base_line.read_at is None:
            # Same predicate as everywhere else, reduced by having no landing
            # version to compare: with one hash recorded, "moved since" is all
            # that can be said, and which bucket that is stays undetermined.
            if stale(base_line, now):
                unclassifiable.append(n)
        elif base_line.read_at != now:
            # Judged before the window, on purpose: a document edited after its
            # reading landed is a violation whether or not it was also edited
            # inside the window, and the other order would report only the
            # weaker of the two facts.
            violations.append(n)
        elif base_line.dispatched != base_line.read_at:
            in_window.append(n)
    return Drift(violations, in_window, unclassifiable, unrecorded)


def split_blocks(text: str) -> "tuple[str, list[tuple[str, str]]]":
    """(preamble, [(head_line, body)]). A record starts at a line beginning `===`.

    Splitting rather than matching a whole regex is what makes a withdrawal
    byte-exact: the container file is rebuilt from the parts that were kept, so
    what stays is bit-for-bit what was there.
    """
    pre: "list[str]" = []
    blocks: "list[tuple[str, str]]" = []
    head = ""
    buf: "list[str] | None" = None
    for ln in text.splitlines(keepends=True):
        if ln.startswith("==="):
            if buf is not None:
                blocks.append((head, "".join(buf)))
            head, buf = ln, []
        elif buf is None:
            pre.append(ln)
        else:
            buf.append(ln)
    if buf is not None:
        blocks.append((head, "".join(buf)))
    return "".join(pre), blocks


def containers(base: pathlib.Path) -> "list[pathlib.Path]":
    """Every file a reading can live in -- both waves, all four spans.

    Missing one leaves the name behind in `read_docs` and the withdrawal looks
    like it did nothing.
    """
    out: "list[pathlib.Path]" = []
    p = base / "mining_blocks.txt"
    if p.exists():
        out.append(p)
    for sub in ("xreports", "xu", "vreports"):
        d = base / sub
        if d.is_dir():
            out += sorted(d.glob("*.txt"))
    return out


def drop_handoffs(base: pathlib.Path, names: "set[str]") -> "list[str]":
    """Take the withdrawn documents out of the dropbox copies of their reports.

    A report is read where it was *dropped*, not where it was collected, so a
    leftover hand-off keeps claiming its documents after the reading is
    withdrawn: the next `collect` reads it, finds a name no batch owns, and
    refuses the whole batch as 串批了. The collected copy is stripped by
    `withdraw`; this is the same bytes' other home.
    """
    dropped: "list[str]" = []
    for kind in sorted(FIELDS):
        for f in sorted(incoming_dir(base, kind).glob("*.txt")):
            text = f.read_text(encoding="utf-8", errors="replace")
            pre, blocks = split_blocks(text)
            kept = [b for b in blocks if head_name(b[0]) not in names]
            if len(kept) == len(blocks):
                continue
            if kept:
                f.write_text(pre + "".join(h + b for h, b in kept), encoding="utf-8")
                dropped.append(f.relative_to(base).as_posix())
            else:
                # Nothing left of that batch: an empty report in the dropbox
                # reads as a delivery that arrived and read nothing.
                f.unlink()
                dropped.append(f.relative_to(base).as_posix() + "（已删）")
    return dropped


def withdraw(base: pathlib.Path, names: "list[str]") -> int:
    """Take the readings of `names` out of the live inputs. Returns how many
    documents were actually found and pulled out."""
    known = read_digests(base)
    stamp = datetime.date.today().isoformat()
    arc = base / SUPERSEDED
    arc.mkdir(exist_ok=True)
    log = arc / "RETIRED.tsv"
    paths = corpus_paths()
    pulled = 0
    for name in names:
        pieces: "list[tuple[str, str]]" = []
        for f in containers(base):
            text = f.read_text(encoding="utf-8")
            pre, blocks = split_blocks(text)
            kept = [b for b in blocks if head_name(b[0]) != name]
            if len(kept) == len(blocks):
                continue
            gone = [b for b in blocks if head_name(b[0]) == name]
            pieces += [(f.relative_to(base).as_posix(), h + b) for h, b in gone]
            rest = pre + "".join(h + b for h, b in kept)
            if not kept and not rest.strip():
                # The report held nothing but what is being withdrawn. Writing
                # the empty remainder back would leave a file that still looks
                # like a report: `status` counts it as one container, the batch
                # reader has to open it to learn it says nothing, and a later
                # withdrawal of some other document has no way to tell this
                # shell from a report whose bytes went missing. Retiring the
                # file is the honest record -- the reading itself is already
                # archived under superseded/ and named in RETIRED.tsv.
                f.unlink()
                print(f"    删掉空壳报告 {f.relative_to(base).as_posix()}"
                      "（它只装着刚撤的这几篇，撤完什么都不剩）")
            else:
                f.write_text(rest, encoding="utf-8")
        if not pieces:
            continue
        pulled += 1
        # Appended, never overwritten: the same document can drift, be read, and
        # drift again, and each round is a different reading of different bytes.
        with (arc / name).open("a", encoding="utf-8") as fh:
            for src, body in pieces:
                fh.write(f"--- 撤回 {stamp} 取自 {src}"
                         f"（旧基线 {short(known[name].dispatched) if name in known else '-'}）\n")
                fh.write(body)
                if not body.endswith("\n"):
                    fh.write("\n")
        # The fifth column is the size of the version about to be re-read: the
        # reading costs tokens in proportion to bytes, and the only way to
        # decide whether a cheaper incremental read is worth building is to
        # know how many bytes are actually re-read. Rows written before
        # 2026-10-17 have four columns and cannot answer that; `status` counts
        # them and says so rather than summing a zero.
        size = paths[name].stat().st_size if name in paths else ""
        with log.open("a", encoding="utf-8") as fh:
            fh.write(f"{stamp}\t{name}\t"
                     f"{known[name].dispatched if name in known else '-'}\t"
                     f"{','.join(sorted({s for s, _ in pieces}))}\t{size}\n")
    return pulled


# The two waves read the same document on purpose: a verification is an
# *independent second reading*, not a repeat of the first. So "already read" is
# only a refusal *within* one wave -- the document the extractor read is exactly
# what the verifier is supposed to read next. Unioning the waves makes every
# verification collect refuse its own batch as a re-read.
WAVES = {
    "extraction": ("mining_blocks.txt", "xreports", "xu"),
    "verification": ("vreports",),
}


def source_files(base: pathlib.Path, waves) -> "list[pathlib.Path]":
    out: "list[pathlib.Path]" = []
    for w in waves:
        for name in WAVES[w]:
            p = base / name
            if p.is_dir():
                out += sorted(p.glob("*.txt"))
            elif p.exists():
                out.append(p)
    return out


def read_docs(base: pathlib.Path, waves=("extraction", "verification")) -> "dict[str, str]":
    """Document name -> which input it came from. Default is the union of both
    waves, which is what coverage means: a document is read if either wave read
    it. `collect` passes just its own wave, because there the question is a
    different one -- did *this* wave already read it.

    Scanning the sources rather than the assembled all_blocks.txt means a
    document stays read even if the assembly is wrong.
    """
    where: "dict[str, str]" = {}
    for p in source_files(base, waves):
        for n in report_names(p):
            where.setdefault(n, p.relative_to(base).as_posix())
    return where


def verified_docs(base: pathlib.Path) -> "set[str]":
    out: "set[str]" = set()
    for p in sorted((base / "vreports").glob("*.txt")):
        out |= report_names(p)
    return out


def assemble(base: pathlib.Path) -> bytes:
    """The blocks file, rebuilt from its parts. Checked, not trusted."""
    mining = base / "mining_blocks.txt"
    xu_dir = base / "xu"
    xu_ids = {p.name for p in xu_dir.glob("*.txt")}
    xr = b"".join(p.read_bytes() for p in sorted((base / "xreports").glob("*.txt"))
                  if p.name not in xu_ids)
    xu = b"".join(p.read_bytes() for p in sorted(xu_dir.glob("*.txt")))
    return mining.read_bytes() + xr + xu


def reassemble(base: pathlib.Path, expect_lost) -> None:
    """Rebuild all_blocks.txt after a withdrawal, checking nothing else moved.

    A withdrawal is the one edit that takes records *out*, so the check is the
    mirror of collect's: the only heads allowed to disappear are the documents
    named as withdrawn, and no head may appear.
    """
    cur = base / "all_blocks.txt"
    old = cur.read_bytes() if cur.exists() else b""
    new = assemble(base)
    old_names = names_in(old.decode("utf-8", "replace"))
    new_names = names_in(new.decode("utf-8", "replace"))
    gained = new_names - old_names
    lost = old_names - new_names
    if gained or (lost - set(expect_lost)):
        raise SystemExit(f"重拼后记录头对不上：多 {len(gained)} 个（{sorted(gained)[:3]}）、"
                         f"少 {len(lost - set(expect_lost))} 个不在撤回名单里"
                         f"（{sorted(lost - set(expect_lost))[:3]}）——撤回动了不该动的地方")
    if new != old:
        cur.write_bytes(new)
        print(f"重拼 all_blocks.txt：{len(old)} -> {len(new)} 字节（-{len(lost)} 个记录头）")


def cmd_withdraw(args) -> int:
    base = inputs()
    changed, unrecorded = drifted(base)
    names = changed + unrecorded if args.all else changed
    if args.doc:
        paths = corpus_paths()
        unknown = [n for n in args.doc if n not in paths]
        if unknown:
            raise SystemExit(f"语料里没有这些名字：{unknown}——撤回一个不存在的文档会让人"
                             "以为它重读过，实际什么都没发生")
        missing = [n for n in args.doc if n not in set(read_docs(base))]
        if missing:
            raise SystemExit(f"这些文档本来就没有读法可撤：{missing}（它们是「未读」，"
                             "直接派批即可）")
        names = args.doc
    if not names:
        print("没有要撤的读法——每份读法对应的还是它当初读的那些字节。")
        return 0
    paths = corpus_paths()
    known = read_digests(base)
    for n in names:
        was = short(known[n].dispatched) if n in known else "-"
        now = short(doc_digest(paths[n])) if n in paths else "-"
        print(f"    撤回   {n}（读于 {was}，现 {now}）")
    if args.dry_run:
        print("（--dry-run：没有落盘）")
        return 0
    pulled = withdraw(base, names)
    dropped = drop_handoffs(base, set(names))
    if dropped:
        print(f"    顺带清掉投递残留：{'、'.join(dropped)}"
              "（它们还留在落点上，下一批会因为「串批了」被整批拒收）")
    reassemble(base, names)
    # The withdrawn names are unread now, so their next batch stamps a fresh
    # digest; the stale one is out of the way instead of looking current.
    digests = {n: d for n, d in known.items() if n not in names}
    write_digests(base, digests)
    print(f"撤回 {pulled} 篇的旧读法（存到 inputs/{SUPERSEDED}/，没删），"
          f"它们又是未读了：{self_command()} plan")
    return 0


def _blob_by_digest(path: pathlib.Path, want: str) -> "tuple[pathlib.Path, str]":
    """Find the committed version of `path` whose bytes hash to `want`.

    Rows written before 2026-10-17 carry no blob id, so the version they name
    has to be found by content. Only this one path's history is walked, newest
    first, and the candidates are streamed through one `cat-file --batch` -- a
    document with a few hundred versions otherwise costs a process each.
    """
    top = _repo_top(inputs())
    rel = path.relative_to(top).as_posix()
    commits = _git(top, "log", "--format=%H", "--", rel).decode().split()
    oids: "list[str]" = []
    seen: "set[str]" = set()
    for commit in commits[:400]:
        try:
            oid = _git(top, "rev-parse", f"{commit}:{rel}").decode().strip()
        except SystemExit:
            continue
        if oid and oid not in seen:
            seen.add(oid)
            oids.append(oid)
    if not oids:
        return top, ""
    proc = subprocess.run(["git", "-C", str(top), "cat-file", "--batch"],
                          input=("\n".join(oids) + "\n").encode(),
                          capture_output=True)
    data = proc.stdout
    i = 0
    while i < len(data):
        nl = data.find(b"\n", i)
        if nl < 0:
            break
        header = data[i:nl].split()
        if len(header) < 3:
            break
        oid, kind, size = header[0].decode(), header[1].decode(), int(header[2])
        body = data[nl + 1:nl + 1 + size]
        i = nl + 1 + size + 1
        if kind == "blob" and hashlib.sha256(body).hexdigest() == want:
            return top, oid
    return top, ""


def cmd_diff(args) -> int:
    base = inputs()
    known = read_digests(base)
    paths = corpus_paths()
    rc = 0
    for name in args.doc:
        if name not in paths:
            raise SystemExit(f"语料里没有这个名字：{name}")
        path = paths[name]
        line = known.get(name)
        if line is None:
            print(f"{name}: 台账里没有它（没派发去读过），整篇都是新的——没有可比的一版")
            continue
        # The base is what the reading was of, not what was first handed out: a
        # document read at its second version and edited since needs the diff
        # from that second version, and dispatched-to-now would include edits
        # the reading already saw.
        if line.read_at is not None:
            want, oid, which = line.read_at, line.read_at_blob, "落地"
        else:
            want, oid, which = line.dispatched, line.dispatched_blob, "派发"
        try:
            if not oid:
                top, oid = _blob_by_digest(path, want)
            else:
                top = _repo_top(base)
        except SystemExit as exc:
            print(f"{name}: {exc}——算不出 diff，按整篇重读")
            rc = 1
            continue
        if not oid:
            print(f"{name}: 台账记着{which}那一版是 {short(want)}，但仓库历史里没有"
                  "这份字节（可能从没提交过）——算不出 diff，按整篇重读")
            rc = 1
            continue
        old = _git(top, "cat-file", "blob", oid)
        new = path.read_bytes()
        if old == new:
            print(f"{name}: 与{which}那一版逐字相同，没有改动")
            continue
        diff = list(difflib.unified_diff(
            old.decode("utf-8", "replace").splitlines(),
            new.decode("utf-8", "replace").splitlines(),
            fromfile=f"{name} @{which} {short(want)}",
            tofile=f"{name} @现在", lineterm=""))
        added = sum(1 for x in diff
                    if x.startswith("+") and not x.startswith("+++"))
        removed = sum(1 for x in diff
                      if x.startswith("-") and not x.startswith("---"))
        if args.stat:
            print(f"{name}: +{added} 行 / -{removed} 行（{which} {short(want)} → 现在）")
        else:
            print(f"{name}: +{added} / -{removed}（{which} {short(want)} → 现在）")
            print("\n".join(diff))
    return rc


def cmd_digest(args) -> int:
    base = inputs()
    known = read_digests(base)
    paths = corpus_paths()
    read = sorted(set(read_docs(base)) & set(paths))
    blanks = [n for n in read if not known.get(n)]
    changed = [n for n in read
               if known.get(n) and stale(known[n], doc_digest(paths[n]))]
    print(f"读过 {len(read)} 篇：有基线 {len(read) - len(blanks)} 篇，"
          f"没基线 {len(blanks)} 篇，内容已变 {len(changed)} 篇")
    if not blanks and not changed:
        print("基线齐且都对得上——不用动。")
        return 0
    if not args.write:
        for n in blanks[: args.limit]:
            print(f"    无基线 {n}")
        if len(blanks) > args.limit:
            print(f"    ... 另有 {len(blanks) - args.limit} 篇无基线（--limit 调上限）")
        if changed:
            print(f"    另有 {len(changed)} 篇内容已变——立基线**不会**盖掉它们："
                  "那是真的过期了，要重读得用 withdraw")
        print("加 --write 给没基线的那些登记「读的就是今天的字节」。")
        return 0
    for n in blanks:
        # No landing moment is recorded: this baseline stands for bytes an
        # unknown-hours-old reading was of, so a later edit must not be called a
        # violation of a reading that was already old when it was written down.
        known[n] = Baseline(doc_digest(paths[n]), None, blob_oid(paths[n]), "")
    write_digests(base, known)
    print(f"登记 {len(blanks)} 篇的基线（＝今天的字节）。"
          "这一条只管往后的改动：登记之前改没改过，看不出来；"
          "而且没记落地时刻，事后分不出改动落在读取窗口的哪一侧。")
    return 0


def _git(root_dir: pathlib.Path, *argv: str) -> bytes:
    """Run git in the repository this script's documents live in.

    A failing git raises instead of answering empty, and that is the whole point
    of this wrapper: every caller here reads an empty result as "nothing is
    frozen", so a git that could not run would silently unfreeze the corpus and
    the gate would report a clean commit.
    """
    proc = subprocess.run(["git", "-C", str(root_dir), *argv],
                          capture_output=True)
    if proc.returncode != 0:
        raise SystemExit(
            "freeze-check: git " + " ".join(argv) + " 失败："
            + proc.stderr.decode("utf-8", "replace").strip())
    return proc.stdout


def _repo_top(base: pathlib.Path) -> pathlib.Path:
    return pathlib.Path(
        _git(root() / "internal-docs", "rev-parse", "--show-toplevel")
        .decode().strip())


def staged_corpus_changes() -> "list[tuple[str, str]]":
    """The corpus documents this commit would change, as the index has them.

    Read from the index, not from the working tree. The hook runs before the
    commit exists, and the version that is about to enter history is the staged
    one -- a file edited in the working tree but not staged is not what the
    commit is about, and a staged edit later reverted in the working tree still
    is.
    """
    top = _repo_top(inputs())
    doc_dir = root() / "internal-docs"
    rel = doc_dir.relative_to(top).as_posix()
    fields = _git(top, "diff", "--cached", "--name-status", "-z",
                  "--", rel).decode("utf-8", "surrogateescape").split("\0")
    out: "list[tuple[str, str]]" = []
    i = 0
    while i < len(fields) and fields[i]:
        status, i = fields[i][:1], i + 1
        if status in ("R", "C"):
            i += 1  # the old path; the new one is what the commit will hold
        if i >= len(fields) or not fields[i]:
            break
        out.append((status, fields[i]))
        i += 1
    return out


def cmd_freeze_check(args) -> int:
    """Refuse a change to a document a reading has been taken of.

    A document is frozen from the moment its batch is handed out, not from the
    moment the report comes back: the batch is given over to be read, and an
    edit after that leaves the reading pointing at bytes the corpus no longer
    has. So the marker is the dispatch baseline -- every row in the digest
    table -- and the landing hash, when there is one, only says which of two
    edits the drift was. That distinction belongs in `status`; for a gate it is
    enough that the bytes moved.

    Two remedies, and which one is cheaper depends on why the document is
    being changed. A round that carries on from a frozen document writes a new
    dated one that says 承接. A *correction* -- an attribution, a figure, a
    link that was measured wrong -- edits in place and then withdraws the old
    reading (`withdraw --doc`, `plan --reread`), so the ledger reads the new
    bytes instead of holding a reading of bytes that no longer exist. What is
    forbidden is neither edit nor re-read: it is an edit the extraction face
    never learns about.
    """
    base = inputs()
    known = read_digests(base)
    if args.staged:
        return _freeze_check_staged(base, known, args)
    if args.backfill:
        return _freeze_backfill(base, known, args)

    paths = corpus_paths()
    classes = drift_classes(base)
    landed = [n for n in known if n in paths and known[n].read_at is not None]
    pending = [n for n in known if n in paths and known[n].read_at is None]
    print(f"冻结 {len(landed)} 篇：读数落过地，改它就要新开一篇按日期的承接旧篇。"
          f"另有 {len(pending)} 篇派发过、还没落地——改它们落在「窗口内漂移」那格，"
          "这一版不拦（判据见 freeze_violation）。"
          f"还有 {len(classes.unrecorded)} 篇读过却没有基线——没基线就冻不住，那是个洞，不是清白")
    if classes.unclassifiable:
        # Named, not just counted. A number here says the gate looked and found
        # something; it does not say which documents, and the remedy is per
        # document. The count alone was the state this replaced: two documents
        # whose readings no longer point at a determined version, reported
        # every run as "另有 2 篇" and actionable by nobody.
        #
        # Reported before the violations because it is printed either way: a run
        # that blocks on a violation still leaves these unresolved, and they are
        # the ones that would otherwise be carried forward.
        print(f"派发过、落地时刻定不下来的 {len(classes.unclassifiable)} 篇"
              "——派发那一版和这一版不同，读的到底是哪一版分不出来：")
        for n in classes.unclassifiable[: args.limit]:
            print(f"    未定   {n}：派发于 {short(known[n].dispatched)}，"
                  f"现 {short(doc_digest(paths[n]))}")
        if len(classes.unclassifiable) > args.limit:
            print(f"    ... 另有 {len(classes.unclassifiable) - args.limit} 篇")
        print("    → 不拦这一版（它不一定是违规）。要恢复只有一条路：把现在的这一版"
              "作为新的一批重新读一遍、用 collect 落下落地时刻。")
    if classes.violations:
        print(f"冻结违规 {len(classes.violations)} 篇——读的那一版已经不是现在这一版，"
              "该文档在台账里的读数作废")
        for n in classes.violations[: args.limit]:
            print(f"    违规   {n}（读于 {short(known[n].read_at)}，"
                  f"现 {short(doc_digest(paths[n]))}）")
        if len(classes.violations) > args.limit:
            print(f"    ... 另有 {len(classes.violations) - args.limit} 篇")
        print("    → 两条路：新开一篇承接篇；或者这正是要订正的事实（归属、读数、链接），"
              "就地改完再撤回旧读数重读这一篇——"
              f"`{self_command()} withdraw --doc <文件名>` 然后 "
              "`plan --reread`。不许的是改了不让抽取面知道。")
        return 1
    print("没有已经定下来的冻结违规"
          "（窗口内漂移与无落地时刻那两格不拦——它们没有被判定成违规）")
    return 0


def freeze_violation(line: Baseline, held: "str | None") -> bool:
    """Has a reading been taken of the bytes this change would put there?

    `held` is the content the commit would leave the document at, or None if it
    would delete it.

    Only a landing moment makes this a violation. A document that has been
    handed out but whose report has not come back is inside its reading window,
    and an edit there is drift -- the reading's version comes out undetermined,
    which `status` reports in its own bucket and does not call a violation.
    Refusing those here would stop every commit on the day's documents the
    moment a batch went out, and it would be a stricter gate than the one the
    refresh runs, which is the difference that matters: two interceptions that
    disagree about what is frozen are two definitions, and the looser one is
    what anyone will notice.
    """
    return line.read_at is not None and held != line.read_at


def _freeze_check_staged(base: pathlib.Path, known, args) -> int:
    """The commit-time half: what this commit is about to do to frozen bytes."""
    top = _repo_top(base)
    doc_rel = (root() / "internal-docs").relative_to(top).as_posix()
    broken: "list[str]" = []
    undetermined: "list[str]" = []
    for status, rel in staged_corpus_changes():
        # Look the row up by the path inside internal-docs, the same key the
        # digest table and the corpus both use. A bare filename is not unique:
        # `README.md` sits at the top level and again under `rfcs/`, so keying
        # on the filename compared the nested one against the flat row and read
        # a document no batch had ever handed out as an edit to a frozen one
        # (2026-10-17: this refused a pure directory move five times).
        name = pathlib.PurePosixPath(rel).relative_to(doc_rel).as_posix()
        line = known.get(name)
        if line is None:
            # Never handed out in a batch, so no reading is of it and there is
            # no version to hold it at. A gate that refused these would refuse
            # every new document.
            continue
        held = None if status == "D" else hashlib.sha256(
            _git(top, "show", f":{rel}")).hexdigest()
        if freeze_violation(line, held):
            was = ("被删了" if held is None else f"交上来的是 {short(held)}")
            broken.append(f"{name}：读于 {short(line.dispatched)}、落地 "
                          f"{short(line.read_at)}，这一版{was}")
        elif line.read_at is None and held != line.dispatched:
            # Handed out to be read, the reading never landed, and the bytes
            # have moved since. Filed as its own thing rather than dropped:
            # a document the gate is silent about is indistinguishable from one
            # the gate checked and cleared, and this one was never checked.
            #
            # Not a violation, and refusing it would be a lie with a cost: the
            # reading may well have been of these very bytes -- the document can
            # have reached this version before the reading happened, and nothing
            # in the record says which side of it the edit fell on. Refusing
            # would make every later edit to the document a violation on the
            # strength of a landing moment nobody recorded.
            was = ("这一版被删了" if held is None else f"这一版是 {short(held)}")
            undetermined.append(f"{name}：派发于 {short(line.dispatched)}，{was}")
    if broken:
        print(f"冻结违规 {len(broken)} 篇——下列文档已经派发过去读了，这一版在改它：")
        for line in broken[: args.limit]:
            print(f"    违规   {line}")
        if len(broken) > args.limit:
            print(f"    ... 另有 {len(broken) - args.limit} 篇")
        print("    → 两条路，选成本低的那条："
              "一，新开一篇 YYYY-MM-DD_名称.md，在里面写「承接 <旧文件名>」；"
              "二，这只是事实性订正（归属、读数、链接），就地改完再撤回旧读数重读这一篇——"
              f"`{self_command()} withdraw --doc <文件名>` 然后 `plan --reread`。"
              "两条都不许省略的是同一件事：让抽取面知道读过的字节变了")
        print(f"    订正前先看改了什么：`{self_command()} diff --doc <文件名>`"
              "——只印读过的那一版到现在的逐行差异，不用把整篇重读一遍")
        return 1
    if undetermined:
        print(f"派发过、落地时刻定不下来的 {len(undetermined)} 篇"
              "——派发那一版和这一版不同，读的到底是哪一版分不出来：")
        for line in undetermined[: args.limit]:
            print(f"    未定   {line}")
        if len(undetermined) > args.limit:
            print(f"    ... 另有 {len(undetermined) - args.limit} 篇")
        print("    → 这次提交不拦（它不一定是违规，拦了就是拿一个没人记录过的落地时刻判它）。"
              "但台账里这几篇的读数从此指向不了确定的字节："
              "要恢复只有一条路——把现在的这一版作为新的一批重新读一遍、用 collect 落下落地时刻。")
    return EXIT_OK


def _freeze_backfill(base: pathlib.Path, known, args) -> int:
    """Give the rows that predate the landing hash a landing moment, where one is known.

    Only for the documents whose bytes have not moved since they were handed
    out. For those the reading can only have been of the bytes that are there
    now, so recording them as the landing version says nothing false.

    A document that *has* moved since is left alone, and that is the point.
    Stamping today's bytes as its landing version would record a read of a
    version nobody read, and would do it by blessing the edit that broke the
    freeze -- turning a violation into a clean row. Those keep reading as
    undetermined. The ones that can be settled at all are settled from git,
    where the reading's commit and the edit's commit are both on record.
    """
    paths = corpus_paths()
    stamped: "list[str]" = []
    moved: "list[str]" = []
    gone: "list[str]" = []
    for name in sorted(known):
        line = known[name]
        if line.read_at is not None:
            continue
        if name not in paths:
            gone.append(name)
            continue
        now = doc_digest(paths[name])
        if now == line.dispatched:
            known[name] = Baseline(line.dispatched, now,
                                   line.dispatched_blob, blob_oid(paths[name]))
            stamped.append(name)
        else:
            moved.append(name)
    if not args.dry_run:
        write_digests(base, known)
    print(f"{'（--dry-run，没落盘）' if args.dry_run else ''}"
          f"补落地时刻 {len(stamped)} 篇——派发之后没动过，读的就是这些字节")
    print(f"没补 {len(moved)} 篇——派发之后动过：补成今天的内容＝把那次改动祝福掉，"
          "它们留在「无落地时刻」那格，能从 git 定下来的从 git 定")
    for n in moved[: args.limit]:
        print(f"    已变   {n}（派发 {short(known[n].dispatched)}，"
              f"现 {short(doc_digest(paths[n]))}）")
    if len(moved) > args.limit:
        print(f"    ... 另有 {len(moved) - args.limit} 篇")
    if gone:
        print(f"语料里已经没有 {len(gone)} 篇（基线留着：文件没了不等于读法没发生过）")
    return 0


# 「一份批文件长什么样」写成一处。三处读者——批号（[`next_batch_id`]）、派发过没有
# （[`handed_out`]）、认领（[`claimed_batches`]）——必须认同一个图案：`vc` 之前还有过
# `v*.txt` 与 `vb*.txt` 两代名字（今天仍在盘上，见 [`out_of_pattern`]），三处若各写一份
# 图案，就会出现「这个数把它算进去了、那个数没算」的分家，而**没有谁会把这种分家报出来**。
# 图案之外还有东西这件事本身也是一个读数（[`out_of_pattern`]），它量的必须是**同一根
# 字符串**，否则量的是另一个图案。
BATCH_GLOB = "batches/**/vc*.txt"


def next_batch_id(base: pathlib.Path) -> int:
    """Batch numbers keep counting up; reusing one would erase who read what."""
    seen = []
    for p in base.glob(BATCH_GLOB):
        digits = p.stem[2:]
        if digits.isdigit():
            seen.append(int(digits))
    return (max(seen) + 1) if seen else 1


def handed_out(base: pathlib.Path) -> "dict[frozenset[str], list[pathlib.Path]]":
    """Document set -> the batch files already holding exactly that set.

    A batch number is not a dispatch. `next_batch_id` only keeps counting up, so
    running `plan` twice over the same unread set writes the same documents
    under a second number and the same work waits in the inbox twice. Read on
    2026-10-16: 228 batch files holding 87 distinct contents, the same set under
    up to 6 numbers, and in 53 of the 62 repeated sets every document was still
    unread. Both copies get read and `collect` refuses the second report as a
    re-read -- which it does *after* the money is spent. So the thing to compare
    is which documents, not which number.

    Keyed by the set, so it answers "is this dispatch a repeat" and not "is
    there a plan somewhere". Two limits, both deliberate: a chunk that merely
    *overlaps* a batch file is not a repeat (`plan` slices sorted unread, so
    that only happens after a withdrawal), and a set that became unread again
    because every reading of it was withdrawn is indistinguishable from a set
    nobody has read yet.

    Read two ways now. `dispatch_claims` takes the union of the names to tell
    "reclaimed" (it went out, but its file is past the lease) from "never handed
    out" -- a distinction a single count cannot carry, and one the dispatch
    decision needs. The set key still answers what it always did for anyone
    auditing the inbox by hand: is this dispatch a repeat."""
    out: "dict[frozenset[str], list[pathlib.Path]]" = {}
    for p in sorted(base.glob(BATCH_GLOB)):
        names = frozenset(
            line.strip()
            for line in p.read_text(encoding="utf-8", errors="replace").splitlines()
            if line.strip() and not line.startswith("#")
        )
        if names:
            out.setdefault(names, []).append(p)
    return out


# How long a batch file counts as a claim before it is treated as abandoned.
#
# The source is the round cadence, not a margin over a spot reading: the
# operator's self-drive timer (`deploy/systemd/cogneva-self-drive.timer`,
# OnCalendar 12,42) declares one round every 1800 s, and a claim survives one
# missed round -- the smallest relation that cannot reclaim a batch while its
# reader is still working through it. Change that declaration and this lease
# changes with it; the annotation on the constant names the file.
#
# The cost of the lease being *too short* is what the claim exists to prevent:
# a batch still being read gets reclaimed, its documents go out again, and that
# second report is paid for before `collect` refuses it.
#
# What keeps the number honest in the meantime is that reclaiming is visible: a
# reclaim is counted in `status` and named in `plan`'s output, so a lease that
# never reclaims and one that reclaims every run are both readings rather than
# silent constants.
CLAIM_LEASE_SECONDS = 2 * 30 * 60  # cap: fixed — deploy/systemd/cogneva-self-drive.timer 的 OnCalendar 12,42（1800s 一回合）× 2（漏一回合不回收在飞批次，连漏两回合才算放弃）
# keep: 没有这条租约，仍在读的批次会被下一趟回收、文档再发一遍并在 collect 时被拒——付第二次钱；由 reclaim 计数与 plan 输出兜住（每次回收都可见）


def claimed_batches(
    base: pathlib.Path,
    lease: int = CLAIM_LEASE_SECONDS,
    now: "float | None" = None,
) -> "list[tuple[pathlib.Path, frozenset[str]]]":
    """The batch files still counting as claims: which file, which documents.

    A batch number is not a dispatch (`next_batch_id` only counts up), so "has
    this work gone out" can only be read off the batch files. But a batch file
    is not the same thing as a reading in progress -- it may have gone out a
    round ago, its reader may be stuck, or the report may have been read and
    never collected. So each file carries a lifetime: one untouched for longer
    than `lease` is treated as abandoned and its documents return to the
    dispatchable set.

    The lifetime is not optional. Claiming without one would let a batch that
    was read but never collected hold its documents forever, and re-dispatching
    is exactly how that self-heals today. The lifetime keeps that self-healing
    while blocking the commonest way the same work gets paid for twice: a second
    dispatch within the same round, minutes apart, well inside the lease."""
    if now is None:
        now = time.time()
    out: "list[tuple[pathlib.Path, frozenset[str]]]" = []
    for p in sorted(base.glob(BATCH_GLOB)):
        try:
            age = now - p.stat().st_mtime
        except OSError:
            continue
        if age > lease:
            continue
        names = frozenset(
            line.strip()
            for line in p.read_text(encoding="utf-8", errors="replace").splitlines()
            if line.strip() and not line.startswith("#")
        )
        if names:
            out.append((p, names))
    return out


def age_phrase(seconds: float) -> str:
    """A duration a reader can compare to the lease without doing arithmetic.

    Hours are the unit the lease is stated in, so anything inside a few days
    stays in hours; past that the number stops being comparable to anything and
    days read better. Deliberately not "5.1 d" -- the point of printing this at
    all is that a human checks it against `CLAIM_LEASE_SECONDS`."""
    if seconds < 48 * 3600:
        return f"{seconds / 3600:.1f} 小时"
    return f"{seconds / 86400:.1f} 天"


def out_of_pattern(
    base: pathlib.Path,
    lease: int = CLAIM_LEASE_SECONDS,
    now: "float | None" = None,
) -> "tuple[list[tuple[pathlib.Path, float]], list[tuple[pathlib.Path, float]], list[pathlib.Path]]":
    """`(图案外的全部, 其中还在租约内的, 与某份 vc*.txt 逐字相同的)`。

    认领、批号、重铸三处读的都是 [`BATCH_GLOB`] 那一根图案，所以图案之外的文件对这三处
    是**不存在**的。历史让它今天就有一批：`v*.txt`（`batches/v1/`）、`vb*.txt`
    （`batches/vb2`、`vb3`）两代命名，2026-10-17 读到 **80 份、年龄 123.2–123.7 小时**
    （是 2 小时租约的 61 倍），与任何一份 `vc*.txt` **逐字相同的：0 份**。

    **这一格判的不是那 80 份，是「图案之外还有没有活的东西」**：一份**还在租约内**的
    图案外文件，就是一份**这三处都看不见的认领**——它装着的文档会被当成没派过再派一次，
    两次读的钱都花出去，第二份报告才在 `collect` 被拒。今天这个数是 0，而 0 是**读出来
    的**（每一次 `status` 都重新数一遍），不是「规定图案之外不许有东西」；真出现的时候，
    同一个读数把那几份文件点名，`plan` 那边还有一道硬拦（写批之前逐篇核对认领，见
    [`dispatch_claims`] 与 `cmd_plan`）。

    第三个数是给「要不要把图案放宽」这个问题的证据，不是背景：放宽意味着这 80 份从此算
    「派过」，于是它们装着的文档会从「从没派过」挪进「派过没回音」那格——**挪不挪**要看
    它们是不是真的派过（那是一个需要人看内容的问题），但**会不会造出重复**是一个数得出来
    的问题：与现有 `vc*.txt` 逐字相同的那几份，放宽之后会立刻读成「同内容重铸」。今天
    是 0 份。不在这份读数里回答的两个问题也说清楚：它们装着谁、那些文档今天是读是未读。"""
    if now is None:
        now = time.time()
    covered = set()
    for p in base.glob(BATCH_GLOB):
        try:
            covered.add(p.read_bytes())
        except OSError:
            continue
    rows: "list[tuple[pathlib.Path, float]]" = []
    same: "list[pathlib.Path]" = []
    for p in sorted(base.glob("batches/**/*")):
        if not p.is_file() or p.match(BATCH_GLOB.rsplit("/", 1)[1]):
            continue
        try:
            age = now - p.stat().st_mtime
            if p.read_bytes() in covered:
                same.append(p)
        except OSError:
            continue
        rows.append((p, age))
    return rows, [r for r in rows if r[1] <= lease], same


def batch_kind(path: pathlib.Path) -> str:
    """Which wave a batch file hands out.

    Files written before the second wave had a dispatcher carry no header, and
    they are extraction batches: that was the only wave `plan` could produce
    then. The header exists because the names alone cannot tell a reader which
    prompt to read them with, and because the two waves must not see each
    other's claims -- a verification batch over six documents is the normal
    next step after the extraction batch over the same six, not a repeat of it.
    """
    try:
        with path.open(encoding="utf-8", errors="replace") as fh:
            for line in fh:
                s = line.strip()
                if not s:
                    continue
                if not s.startswith("#"):
                    break
                if s.startswith("# kind:"):
                    return s.split(":", 1)[1].strip() or "extraction"
    except OSError:
        pass
    return "extraction"


def dispatch_claims(
    base: pathlib.Path,
    unread: "list[str]",
    lease: int = CLAIM_LEASE_SECONDS,
    now: "float | None" = None,
    kind: str = "extraction",
) -> "tuple[list[str], list[str], list[str], dict[frozenset[str], list[pathlib.Path]], set[str]]":
    """Split unread documents into what may go out and what is held, by cause.

    Returns `(dispatchable, in_flight, reclaimed, active_by_set, held)`. The
    three lists are the causes, counted apart on purpose: `0 held` has two
    meanings that look identical in a single number -- nothing has been handed
    out, or everything handed out is old enough to have been reclaimed -- and
    only one of them means the pipeline is moving.

    `held` is the claim as a **name** set, alongside it. It is returned because
    the caller that writes must check the thing it writes against this and not
    against `active_by_set`, which is keyed by **set**: a chunk that overlaps a
    live batch file without being identical to it is not in `active_by_set` at
    all, so a check phrased on that key cannot see it -- and that is exactly the
    case where two readers get the same document."""
    # Only this wave's batches can hold this wave's documents: the same six
    # names in the other wave are the other reading, not a second dispatch of
    # this one.
    active = [(p, s) for p, s in claimed_batches(base, lease=lease, now=now)
              if batch_kind(p) == kind]
    active_by_set: "dict[frozenset[str], list[pathlib.Path]]" = {}
    for p, s in active:
        active_by_set.setdefault(s, []).append(p)
    held = {n for _, s in active for n in s}
    ever: "set[str]" = set()
    for s, paths in handed_out(base).items():
        if any(batch_kind(p) == kind for p in paths):
            ever |= s
    in_flight = sorted(n for n in unread if n in held)
    reclaimed = sorted(n for n in unread if n not in held and n in ever)
    dispatchable = [n for n in unread if n not in held]
    return dispatchable, in_flight, reclaimed, active_by_set, held


# ─── 同内容重铸：同一批文档被买了第二次 ─────────────────────────────────────
#
# 与认领那几格的分工：`claimed_batches` 管「没到寿命的批文件＝认领中，不重派」，
# 于是**活批的第二个号**根本写不出来（那是 `waiting`，印出来但恒空）。重铸是另一件事
# ——旧那份**过了寿命**，装着的那几篇因此回到可派集合，而「过了寿命」只说明寿命到了、
# 不说明那几篇读完了，于是同一批语料被重新买了一次，而 `collect` 拒第二份报告是在
# 两边的钱都花掉之后。2026-10-16 实测：230 份批文件里 141 对是这种（89 份不同内容、
# 最大一组 6 份；每一对的旧那份都已过期 6.4～79.8 小时）。
#
# 判据取在**内容**上不取在批号上——批号只往上加，同内容换个号再来一份正是要判的那种。


def retired_names(base: pathlib.Path) -> "set[str]":
    """读了又被撤回的文档，取自 `withdraw` 自己写的那本账。

    撤回只在这一本里：一篇文档「未读」既不说明它从没读过，也不说明读过的那一版是被
    撤掉的。不分开这一种，[`re_emissions`] 就会把「撤回后重发」算成「旧批没回音」，
    于是一个与租约无关的数会一直顶着租约说它太短。

    格式是 `withdraw` 写的四列（日期 / 名字 / 派发时的哈希 / 取自哪些容器），名字在
    第二列；那一列可能是 `-`（撤回发生在立基线之前），空名字照收不误。"""
    p = base / SUPERSEDED / "RETIRED.tsv"
    if not p.exists():
        return set()
    out: "set[str]" = set()
    for raw in p.read_text(encoding="utf-8", errors="replace").splitlines():
        parts = raw.split("\t")
        if len(parts) >= 2 and parts[1].strip():
            out.add(parts[1].strip())
    return out


def expired_copies(
    groups: "dict[frozenset[str], list[pathlib.Path]]",
    names: "list[str]",
    lease: int = CLAIM_LEASE_SECONDS,
    now: "float | None" = None,
) -> "list[tuple[pathlib.Path, float]]":
    """装的就是这几篇、且已过寿命的批文件，按名字（即派发次序）排。

    `groups` 由调用方传进来（就是 [`handed_out`] 那张表），因为两个读者都已经拿着它。
    名字序即派发序：`next_batch_id` 只往上加、零补齐，同一宽度下字典序就是编号序。

    过寿命这件事本身不需要再去核报告在不在：一份被收走的读法会把它的文档带出未读集，
    只有**撤回**才会把它们放回来——所以「这几篇又回到可派集合」就是这份旧批没回音的
    证据（或者是被撤回，那是另一格，见 [`re_emissions`]）。"""
    if now is None:
        now = time.time()
    out: "list[tuple[pathlib.Path, float]]" = []
    for p in sorted(groups.get(frozenset(names), [])):
        try:
            age = now - p.stat().st_mtime
        except OSError:
            continue
        if age > lease:
            out.append((p, age))
    return out


def re_emissions(
    base: pathlib.Path,
    lease: int = CLAIM_LEASE_SECONDS,
    now: "float | None" = None,
) -> "tuple[list[tuple[pathlib.Path, pathlib.Path, float]], list[tuple[pathlib.Path, pathlib.Path, float]]]":
    """`(没有回音, 撤回后重发)`：每一条是一次同内容重铸，元素是（新那份、旧那份、旧那份的年纪）。

    两种成因分开数，因为只有一种在说租约太短：旧批派出去、没人读回来——那一次读的钱
    花了而产出为零；而「读完又被撤回」是**有意**重读（内容变过、或复核发现读法不对），
    重发一次是对的，把它算进租约的判据就会让那个数永远抬不起头。

    存量与增量的分工：这里是**存量**（盘上已经铸出来的每一对），`plan` 在写的那一刻印的
    是**增量**——判「租约该不该抬」看的是后者：存量的大头是认领面落地之前铸下的，它只会
    随历史变多，而每跳新增的那几行才是「真实读者又跨过了一次寿命」。"""
    if now is None:
        now = time.time()
    groups = handed_out(base)
    retired = retired_names(base)
    stalled: "list[tuple[pathlib.Path, pathlib.Path, float]]" = []
    reissued: "list[tuple[pathlib.Path, pathlib.Path, float]]" = []
    for names, files in groups.items():
        # 两波分开数。同样这六篇，抽取批之后紧跟一份复核批是**正常下一步**，不是同一批
        # 语料被买了第二遍：两份报告的读者问的是两个问题（读这六篇／核那六篇的读法）。
        by_kind: "dict[str, list[pathlib.Path]]" = {}
        for p in files:
            by_kind.setdefault(batch_kind(p), []).append(p)
        for one_kind in by_kind.values():
            files = sorted(one_kind)
            expired = {p: age for p, age in
                       expired_copies({frozenset(names): files}, list(names), lease, now)}
            for older, newer in zip(files, files[1:]):
                if older not in expired:
                    continue
                (reissued if names & retired else stalled).append(
                    (newer, older, expired[older]))
    return stalled, reissued


class Reread(NamedTuple):
    rows: int          # withdrawals on record (a document can be withdrawn twice)
    names: int         # distinct documents behind those rows
    sized: int         # ...of the rows, how many carry a byte count
    this_month: int    # withdrawals this calendar month
    total_bytes: int   # over the sized rows
    month_bytes: int   # ...this month
    landed: int        # of `names`: read again and landed since
    dispatched: int    # of `names`: handed out again, reading not in yet
    waiting: int       # of `names`: no new digest row -- never handed out again


def reread_tally(base: pathlib.Path, known: "dict[str, Baseline]") -> Reread:
    """How much has actually been taken back and, of that, how much came back.

    The log is written by the withdrawal itself, so it is the only record that
    a re-read was asked for -- the batch files only say a document went out.

    A withdrawal is an *intention*, and the earlier name for this reading
    ("withdrawn and re-read N") asserted the second half without measuring it:
    `withdraw` deletes the digest row, so a document that was never handed out
    again looks exactly like one that was read and landed, in every file except
    this one. The three states are therefore counted apart against the digest
    table as it stands now: a row with a landing hash is a finished re-read,
    a row without one is in flight, and no row means the name is still unread.

    Bytes are known only for rows written after the fifth column existed
    (2026-10-17); older rows are counted, not guessed, and the two totals are
    reported apart so "N KiB" cannot be read as the size of every withdrawal.
    """
    p = base / SUPERSEDED / "RETIRED.tsv"
    month = datetime.date.today().strftime("%Y-%m")
    rows = sized = this_month = 0
    total_bytes = month_bytes = 0
    names: "set[str]" = set()
    if p.exists():
        for raw in p.read_text(encoding="utf-8").splitlines():
            parts = raw.split("\t")
            if not raw.strip() or not parts[0].strip():
                continue
            rows += 1
            if len(parts) > 1 and parts[1].strip():
                names.add(parts[1].strip())
            this = parts[0].strip().startswith(month)
            this_month += this
            if len(parts) >= 5 and parts[4].strip().isdigit():
                sized += 1
                total_bytes += int(parts[4])
                if this:
                    month_bytes += int(parts[4])
    landed = sum(1 for n in names
                 if n in known and known[n].read_at is not None)
    dispatched = sum(1 for n in names
                     if n in known and known[n].read_at is None)
    waiting = len(names) - landed - dispatched
    return Reread(rows, len(names), sized, this_month, total_bytes, month_bytes,
                  landed, dispatched, waiting)


def cmd_status(args) -> int:
    base = inputs()
    total = corpus()
    where = read_docs(base)
    unread = sorted(total - set(where))
    verified = verified_docs(base)
    read = sorted(set(where) & total)
    unverified = sorted(set(read) - verified)
    print(f"语料 {len(total)} 篇，已读 {len(read)} 篇，未读 {len(unread)} 篇")
    for n in unread[: args.limit]:
        print(f"    未读   {n}")
    if len(unread) > args.limit:
        print(f"    ... 另有 {len(unread) - args.limit} 篇")
    # The dispatch side of the same number, counted by cause. "0 in flight" has
    # two meanings that a single count cannot tell apart -- nothing has been
    # handed out, or everything handed out has outlived its lease and been
    # reclaimed -- and only the second means the pipeline is moving. Printed
    # here because this is where every run looks (step 0 of the refresh); `plan`
    # makes the decision with the same split.
    dispatchable, in_flight, reclaimed, _, _ = dispatch_claims(base, unread)
    if in_flight or reclaimed:
        print(f"    批面   可派 {len(dispatchable)} 篇、认领中 {len(in_flight)} 篇"
              f"（在没到寿命的批文件里）、回收 {len(reclaimed)} 篇"
              f"（批文件过了 {CLAIM_LEASE_SECONDS // 3600} 小时没人动，已放回可派）")
    # 同内容重铸的存量，按成因分开（见 `re_emissions`）。**恒印，包括 0**——这一格的 0
    # 与「盘上根本没有批文件」不同形：它是「一次都没有读了又读」的读数，而恒不印就等于
    # 没有读者。判租约该不该抬看的**不是**这个数（存量大头是认领面落地之前铸下的），
    # 而是 `plan` 每跳印的那几行增量——所以这一句末尾把读者指过去。
    stalled, reissued = re_emissions(base)
    print(f"    重铸   同内容重铸 {len(stalled) + len(reissued)} 份"
          f"（撤回后重发 {len(reissued)} 份、没有回音 {len(stalled)} 份）"
          "——一个批号不是一次派发：同内容的第二份就是同一批文档被读了两次，"
          "而 collect 拒第二份报告是在两边的钱都花掉之后；"
          "判租约够不够看 plan 每跳印的增量，不是这个存量")
    # 上面那一列的同一次读取里，「过期」是拿**现在**这颗钟量的：一对算不算「寿命到了
    # 铸出来的」，只有拿**新那份写下那一刻**去量才答得了。实测（2026-10-17，243 份批
    # 文件、141 对，量法＝两份的 `stat -c %Y` 之差）：按现在这颗钟量，141 对**全部**
    # 过期；按写下的那一刻量，中位 2.9 分钟、其中 112 对≤寿命。所以这一格印成两态，
    # 而不是一句话——「还在寿命内却被铸了第二份」的成因在认领面之外，不是寿命太短。
    cut_ages: "list[float]" = []
    for newer, older, _ in stalled + reissued:
        try:
            cut_ages.append(newer.stat().st_mtime - older.stat().st_mtime)
        except OSError:
            continue
    live_at_cut = sum(1 for a in cut_ages if a <= CLAIM_LEASE_SECONDS)
    print(f"    重铸   同一批的第二个读法：{len(cut_ages)} 对里，"
          f"新那份写下时旧那份**还在寿命内**（≤{CLAIM_LEASE_SECONDS // 3600} 小时）的 "
          f"{live_at_cut} 对、已过寿命的 {len(cut_ages) - live_at_cut} 对"
          "（量法：两份批文件 `stat -c %Y` 之差，取在新那份身上）"
          "——只有「已过寿命」那一族在说租约该不该抬；"
          "还在寿命内却被铸了第二份的，是**没有走认领面**铸下的，与租约无关")
    # 批文件面的第二个读数：**图案之外还有什么**。认得批文件的只有 `vc*.txt` 一处图案
    # （见 [`BATCH_GLOB`]），所以 `batches/` 下不叫这个名字的文件，对认领、批号、重铸
    # 三处都不存在。今天盘上就有一批（`v*.txt`、`vb*.txt` 两代命名，80 份、123 小时上下），
    # 读数是「一份都不构成认领」——但那是**读出来的**，不是规定出来的。
    #
    # 这一格的红色判据是**还在租约内**的那一份：一份图案外的活文件＝一份三处都看不见的
    # 认领，它的文档会被当成没派过再派一次，两边的钱都花出去、第二份报告才在 collect 被拒。
    # 所以恒印（含 0），且印在 --brief 上——刷新第 0 步只看 --brief，只在完整 status 里报
    # 等于让它没有读者。历史那 80 份的年龄只在完整 status 里展开。
    stray, stray_live, stray_same = out_of_pattern(base)
    # 三个数恒印、且**行首形态一致**（份数／租约内／逐字相同）：它们整体就是「要不要把
    # 图案放宽」的输入，少印一个就变成一句话而没有读数。（行首形态固定还有一个用处：
    # 判据长在同一条 sed 上，多一种写法就多一种量错的可能。）
    ages = [a for _, a in stray]
    print(f"图案外 .txt {len(stray)} 份不在 `vc*.txt` 认领图案里（认领、批号、重铸三处"
          f"都看不见它们）：租约内 {len(stray_live)} 份、与某份 `vc*.txt` 逐字相同的"
          f" {len(stray_same)} 份"
          + (f"，最年轻的一份也已经 {age_phrase(min(ages))}没动过"
             f"（最老 {age_phrase(max(ages))}）" if stray
             else "；`batches/` 下的每一份文件都叫 `vc*.txt`"))
    if stray_live:
        print("    ⚠ 租约内那几份是「看不见的认领」——认领、批号、重铸三处都看不见它们，"
              "装着的文档会被当成没派过再派一次：两次读的钱都花出去，"
              "第二份报告才在 collect 被拒")
        for p, age in stray_live[: args.limit]:
            print(f"    看不见 {p.relative_to(root())}（{age_phrase(age)}没动过）")
        print("    → 改名成 `vc*.txt`（认领就看得见它），或把它挪出 batches/")
    # 读的那一半有没有把货交回来。这一格恒印（含 0），因为它是**唯一**能说出
    # 「有人读了、但账里没有」的读数：未读计数只数没派过的，重铸计数只数批文件，
    # 一份落在约定落点却没进账的报告在三处都不出现——2026-10-22 实测 39 份里就有
    # 一份这样躺了一整天，同时它那批被当成没读过又派了一次。
    here = landing(base)
    waiting = [x for x in here if not x[2]]
    print(f"落点 {INCOMING}/ 下 {len(here)} 份报告：已收 {len(here) - len(waiting)} 份、"
          f"未收 {len(waiting)} 份（判据：同名同字节的那份在不在 xreports/vreports 里）")
    for kind, p, _ in waiting[: args.limit]:
        print(f"    未收   {kind}  {p.relative_to(base)}")
    if len(waiting) > args.limit:
        print(f"    ... 另有 {len(waiting) - args.limit} 份")
    if waiting:
        print(f"    → 收下：{self_command()} collect --kind extraction|verification"
              "（不给 --src 时读的就是这个落点）")
    # A name is not a version. This is the line that separates "we read it" from
    # "we read the bytes that are there now", and it sits in --brief because
    # step 0 of the refresh is the only place anyone looks every run. What the
    # edit fell *between* matters as much as that it happened, so the two sides
    # of the reading window are counted apart: one is drift, the other is the
    # freeze broken.
    classes = drift_classes(base)
    known = read_digests(base)
    paths = corpus_paths()
    if classes.violations:
        print(f"冻结违规 {len(classes.violations)} 篇——落地的那一版已经不是现在"
              "这一版：这一版读法确实作废，该文档在台账里的读数不再算数")
        for n in classes.violations[: args.limit]:
            also = ("，派发 " + short(known[n].dispatched)
                    + "——窗口里也改过，读的是哪一版仍不确定"
                    ) if known[n].dispatched != known[n].read_at else ""
            print(f"    违规   {n}（读于 {short(known[n].read_at)}，"
                  f"现 {short(doc_digest(paths[n]))}{also}）")
        if len(classes.violations) > args.limit:
            print(f"    ... 另有 {len(classes.violations) - args.limit} 篇")
        print(f"    → 重读：{self_command()} withdraw --doc <上述名字>"
              "（一篇一篇来：先撤回旧读法，再按未读派批）")
    if classes.in_window:
        print(f"窗口内漂移 {len(classes.in_window)} 篇——派发到落地之间被改过，读的是"
              "哪一版不确定（不是违规，但也不等于干净）")
        for n in classes.in_window[: args.limit]:
            print(f"    漂移   {n}（派发 {short(known[n].dispatched)}，"
                  f"读于 {short(known[n].read_at)}，"
                  f"现 {short(doc_digest(paths[n]))}）")
        if len(classes.in_window) > args.limit:
            print(f"    ... 另有 {len(classes.in_window) - args.limit} 篇")
        print(f"    → 要干净就重读：{self_command()} withdraw"
              "（先撤回旧读法，再按未读派批）")
        # The gap in the reading, printed rather than hidden: a landing moment
        # can only be stamped when collect runs, so an edit between the agent
        # finishing and the report being collected lands in this bucket.
        print("    （口径：落地时刻是 collect 那一刻盖的，所以「agent 读完到 collect"
              " 之间」的改动也算这一格——漏报方向；且这一格不等于清白）")
    if classes.unclassifiable:
        print(f"内容已变 {len(classes.unclassifiable)} 篇（有基线但没有落地时刻，"
              "分不出是窗口内漂移还是冻结违规——基线是事后补的）")
        for n in classes.unclassifiable[: args.limit]:
            print(f"    已变   {n}（读于 {short(known[n].dispatched)}，"
                  f"现 {short(doc_digest(paths[n]))}）")
        if len(classes.unclassifiable) > args.limit:
            print(f"    ... 另有 {len(classes.unclassifiable) - args.limit} 篇")
        print(f"    → 重读：{self_command()} withdraw"
              "（先撤回旧读法，再按未读派批）")
    if classes.unrecorded:
        print(f"没有基线 {len(classes.unrecorded)} 篇——读过，但没记下读的是哪一版，"
              "内容变了也看不出来")
        for n in classes.unrecorded[: args.limit]:
            print(f"    无基线 {n}")
        if len(classes.unrecorded) > args.limit:
            print(f"    ... 另有 {len(classes.unrecorded) - args.limit} 篇")
        print(f"    → 立基线：{self_command()} digest --write"
              "（按今天的字节登记；此前的改动它看不见）")
    if unread:
        # The intake is the one hop the refresh cannot close by itself, so say
        # what closes it instead of leaving a count nobody acts on.
        print(f"    → 派批：{self_command()} plan"
              "（读的 prompt：scripts/one-off/extraction-prompt.txt）")
    # 这一格在 --brief 里也印：没读过的文档与**根本没被数进去**的文档，是摄取这一步
    # 仅有的两种漏法，而刷新第 0 步只看 --brief。只在完整 status 里报，等于让它没有读者。
    unseen = unseen_documents()
    print(f"语料看不见的 .md {len(unseen)} 篇（在盘上、却不在分母里，所以永远不会被报成"
          "「未读」——覆盖率读作完整，而它们一篇都没被数过）")
    for n in sorted(unseen)[: args.limit]:
        print(f"    看不见 {n}")
    if len(unseen) > args.limit:
        print(f"    ... 另有 {len(unseen) - args.limit} 篇")
    if unseen:
        print("    → 多半是名字里带了 `/`：文件系统把名字拆成了目录＋文件，而语料只走"
              "顶层与两个子目录。改成不含 `/` 的名字，它就会重新进分母并被算作未读")
    # 档位是这套账里唯一没有测量面的一格：一行的档位只能来自申报它的文档，所以
    # 「账上全是 unstated」有两种截然不同的来历——文档自己没说，和抽的人没问。两者的
    # 账行长得一模一样，而修法相反：前者要文档写，后者要抽取轮问。这一格把两者分开数，
    # 且印在 --brief 上，因为抽取轮是唯一能补它的地方，只在完整 status 里报就等于没报。
    #
    # 两种写法基数不同，分开数：`PRIORITY:` 每块一格（整篇同一档），`BAND:` 逐条一格。
    # 相加没有意义——一块的 PRIORITY 盖住它后面所有条，而一条 BAND 只盖它自己。
    coverage = band_coverage(base)
    if coverage is None:
        print("档位   语料还没生成（all_blocks.txt 不在），这一格量不了"
              "——它数的是抽取给了几块、几条写了档位，不是盘上有几篇文档")
    else:
        blocks, whole, claims, per_claim = coverage
        print(f"档位   块级 PRIORITY {whole} 篇／逐条 BAND {per_claim} 条"
              f"（语料 {blocks} 块、{claims} 条 CLAIM）"
              "——账行读作 unstated 有两种来历：文档没说，或抽的人没问；"
              "这一格分开数它们，而两种写法都要在抽取轮里补")
    if args.brief:
        return 0
    # The input to "is an incremental re-read worth building?". A whole corpus
    # pass costs the corpus (12 MiB); one document costs about 14 KiB, so the
    # saving per re-read is small and the question only becomes interesting if
    # the count and the bytes grow. Printed every run so the answer is a
    # reading rather than an opinion -- and the unsized remainder is named, so
    # the byte total cannot be mistaken for covering every withdrawal.
    tally = reread_tally(base, known)
    if tally.rows:
        # Two lines on purpose: the first is "how much did we take back and
        # where is it now", the second is "what did it cost". A single line
        # made the byte total read as if it covered every withdrawal.
        print(f"重读   撤回旧读数 {tally.rows} 次／{tally.names} 篇"
              f"（本月 {tally.this_month} 次）——其中已重新读过 {tally.landed} 篇、"
              f"已重新派发未落地 {tally.dispatched} 篇、仍然算未读 {tally.waiting} 篇"
              "（判据：现在的 digest 行有没有落地哈希）")
        print(f"       字节：本月 {tally.month_bytes / 1024:.1f} KiB、"
              f"累计 {tally.total_bytes / 1024:.1f} KiB"
              f"——只有 {tally.sized} 次记了字节（第五列 2026-10-17 起才写），"
              f"另 {tally.rows - tally.sized} 次的字节数读不出来，没算进合计")
    else:
        print("重读   撤回旧读数 0 次（superseded/RETIRED.tsv 里没有一行）")
    # Not a gate: a document read but not verified still yields rows, and the
    # fold's own `unverified N sources` is the real gatekeeper for that. This is
    # the reading that says how far behind the second wave is.
    print(f"已读但未复核 {len(unverified)} 篇（折账的 `unverified` 计数才是门闩）")
    for n in unverified[: args.limit]:
        print(f"    未复核 {n}")
    print(f"来源之外的名字 {len(set(where) - total)} 个（报告点名的文档不在语料里，"
          "多半是命名不齐，也可能是串批）")
    for n in sorted(set(where) - total)[: args.limit]:
        print(f"    ?      {n}")
    return 0


def cmd_plan(args) -> int:
    base = inputs()
    # `plan` is the subcommand an acceptance wants to ask about, and it was the
    # only one without a read-only face: `withdraw`, `freeze-check` and `collect`
    # all take `--dry-run`, so a criterion about what `plan` would write could
    # only be read *after* it had written -- on the live inputs that means the
    # answer costs the write it was asked to predict.
    #
    # A dry run is the same computation with the three writes dropped, not a
    # second code path that estimates them: the batch numbers and the sets come
    # from the same lines, so "what it would write" is byte for byte what the
    # run without the flag writes. `--reread` withdraws before slicing, and the
    # withdrawal is a write too -- so under `--dry-run` the drifted documents are
    # folded into this run's unread set instead of being moved on disk.
    dry = args.dry_run
    kind = getattr(args, "kind", "extraction")
    if kind == "verification" and args.reread:
        raise SystemExit("--reread 属于抽取那一侧：复核读的是抽取读过的那一版字节，"
                         "「内容变了先撤旧读法」是抽取的事。要重读一篇改了内容的文档，"
                         "跑不带 --kind 的 plan --reread，它会把那一篇重新派去抽取。")
    changed: "list[str]" = []
    if args.reread:
        changed, _ = drifted(base)
        if changed and dry:
            print(f"内容已变 {len(changed)} 篇，先撤回旧读法再一起派"
                  "（--dry-run：只报，不撤）：")
            for name in changed:
                print(f"    - {name}")
        elif changed:
            print(f"内容已变 {len(changed)} 篇，先撤回旧读法再一起派：")
            if withdraw(base, changed):
                reassemble(base, changed)
    total = corpus()
    # Two waves, one dispatcher. The second wave had no producer: cutting a
    # verification batch was something a person did by reading `status` and
    # typing names into a file, so "已读但未复核" only ever grew -- the count is
    # in `status` and nothing was driving it down. The claim machinery below is
    # the same for both waves, so the only real difference is which set is
    # handed out and which prompt the batch is read with.
    if kind == "verification":
        read = sorted(set(read_docs(base)) & total)
        unread = sorted(set(read) - verified_docs(base))
        what = "未复核"
    else:
        unread = sorted(total - set(read_docs(base)))
        if dry and changed:
            unread = sorted(set(unread) | set(changed))
        what = "未读"
    if not unread:
        print(f"没有{what}文档——这一跳没有要派的批。")
        if kind == "extraction":
            changed, unrecorded = drifted(base)
            if changed or unrecorded:
                print(f"（注意：另有 内容已变 {len(changed)} 篇、无基线 {len(unrecorded)} 篇，"
                      "它们名义上「已读」但读的是别的字节——要重读就加 --reread）")
        return 0
    # Claim before dispatching. The batch files are the record of what has been
    # handed out, so a document sitting in one that has not outlived its lease
    # already has a reading coming; dispatching it again is two sessions reading
    # the same document, and `collect` refuses the second report only after both
    # readings are paid for. This used to be printed and not acted on, because
    # acting on it without a lifetime would stall the pipeline on a batch nobody
    # was reading -- the lifetime is what makes the claim safe to act on, and the
    # self-healing it replaces was the re-dispatch itself.
    #
    # The three causes are counted apart: "0 dispatchable" has two meanings that
    # look identical in one number -- nothing has gone out, or everything that
    # went out is old enough to have been reclaimed -- and only one of them means
    # the pipeline is moving.
    dispatchable, in_flight, reclaimed, already, held = dispatch_claims(
        base, unread, kind=kind)
    if in_flight:
        files = sorted({p.name for s, ps in already.items() if set(s) & set(in_flight)
                        for p in ps})
        sample = "，".join(files[:5]) + ("…" if len(files) > 5 else "")
        print(f"{what} {len(unread)} 篇：认领中 {len(in_flight)} 篇不派"
              f"（摊在 {len(files)} 份没到寿命的批文件上：{sample}）——再派一次就是两份"
              "报告读同一篇，第二份会在 collect 被拒，而两边的钱都已经花了。")
    else:
        # 没有在飞的时候也要印这一波的人口：`可派 N 篇` 单独一个数在两波之间长得一模一样，
        # 而「未复核 3 篇」与「未读 3 篇」是两件不同的事。
        print(f"{what} {len(unread)} 篇，可派 {len(dispatchable)} 篇"
              "（没有在认领中的）")
    if reclaimed:
        print(f"另有 {len(reclaimed)} 篇所在的批文件过了寿命（"
              f"{CLAIM_LEASE_SECONDS // 3600} 小时没动过），当作回收放回可派集合——"
              "上一轮派出去了但没有人读回来。「读了却没 collect」的半途批靠这条自愈，"
              "否则那几篇会被永久堵在没人读的批文件上。")
    if not dispatchable:
        print(f"可派 0 篇，这一跳没有新批：{what}的 {len(unread)} 篇每一篇都在认领中"
              "（都在没到寿命的批文件里）——要重派就先处理那几份文件。")
        if dry:
            print("（--dry-run：没有落盘。）")
        return 0
    # 派之前先报一件读者/出钱的人需要知道的事：这一批里有几篇**没有代码树可判**。
    # 判据是文档正文里有没有一个 `crates/` 或 `deploy/` 下的地址（见 `TREE_PATH`）。
    # 它不是拦——默认照派，理由与那条注释同一处；`--skip-unjudgeable` 才留下它们。
    if kind == "extraction":
        treeless = without_tree_path(dispatchable)
        if treeless:
            shown = "、".join(treeless[:5]) + ("…" if len(treeless) > 5 else "")
            print(f"其中 {len(treeless)} 篇正文里没有任何代码树路径（`crates/` 或 "
                  f"`deploy/` 下的地址）：判据读的是代码树，它们读出来的报告只可能在"
                  f"每条断言上写「判不了」，而读照样花钱。点名：{shown}")
            if args.skip_unjudgeable:
                drop = set(treeless)
                dispatchable = [n for n in dispatchable if n not in drop]
                print(f"--skip-unjudgeable：这一跳留下 {len(treeless)} 篇不派"
                      "（它们仍是未读，下一次不带这个开关还会出现；哪一篇真有代码侧的"
                      "断言，就在派它之前把它点到树里的那个地址上）")
                if not dispatchable:
                    print("可派 0 篇：留下的正好是全部可派文档。")
                    if dry:
                        print("（--dry-run：没有落盘。）")
                    return 0
    chunk = args.batch_size
    batches = [dispatchable[i:i + chunk] for i in range(0, len(dispatchable), chunk)]
    if args.max_batches and len(batches) > args.max_batches:
        print(f"可派 {len(dispatchable)} 篇 = {len(batches)} 批；--max-batches "
              f"{args.max_batches} 只派前 {args.max_batches} 批，余下 "
              f"{len(batches) - args.max_batches} 批下次再派"
              "（派出去要花钱读，一次别铺满）")
        batches = batches[: args.max_batches]
    out = base / "batches/inbox"
    # Every document in `batches` is unclaimed by construction, so none of these
    # chunks can already be sitting in a live batch file -- the claim excludes any
    # overlap, not just the exact set the way a set comparison has to. `already`
    # (only the live batch files) is still consulted so that a chunk is skipped
    # rather than written twice if a batch file somehow appears between the two
    # reads. `waiting` is therefore empty on every run that reaches the writes;
    # it is kept so a surprise is printed instead of silently duplicating.
    fresh = [b for b in batches if frozenset(b) not in already]
    waiting = [b for b in batches if frozenset(b) in already]
    # 上面那句「按构造不可能」原来是**散文**，散文不是判据。`already` 是按**集合**索引
    # 的，所以它只排除「一模一样的那一批」；认领是按**文档**算的，而这正是 `already`
    # 看不见的那一半：一批只要**部分重叠**一份活批文件，它就不在 `already` 里、会进
    # `fresh`、会被写出去——那几篇于是被第二次读，钱花掉、第二份报告才在 collect 被拒。
    # 所以这里把那个「不可能」过成一个判据，而且取在**名字**上（与认领同一面）：
    # 这一跳要写的每一篇，都不许在认领里。
    #
    # 它今天恒不响（`dispatchable` 的定义就是「不在 `held` 里的」，而切片只从
    # `dispatchable` 取），这正是它该在的位置：它守的是**定义被改**，不是今天的输入。
    # 谁把 `dispatchable` 那一行的筛选换掉（`held` 不变、可派面变宽），或者把 `held`
    # 算窄，都不再有别的东西替这条兜底——`waiting` 只拦得住逐字相同的那一批。
    # 见 `scripts/ledger-ingest.test.sh` 第 11 格里记的那次变异。
    clash = sorted({n for b in fresh for n in b} & held)
    if clash:
        raise SystemExit(
            f"要写的 {len(clash)} 篇正在认领中（例：{clash[0]}）——可派集合与认领已经"
            "分家，而两边都还按旧定义读：这一跳会把它们再派一次，两份报告都要花钱读，"
            "第二份才在 collect 被拒。先查 dispatch_claims 里那两个集合的算法，"
            "别先派。")
    # 最后一道，也是 `status` 那一格（图案外）在**花钱之前**的那一半：图案之外**还在
    # 租约内**的文件，是认领那一套里看不见的一份认领——它装着的文档会被当成没派过再派
    # 一次。挡在这里而不是只印在 `status` 上，理由与认领其余部分一样：钱花在 collect
    # 之前，事后拒第二份报告救不回来。这个工具自己永远写不出这种名字（它只写 `vc*.txt`），
    # 所以出现一份就是有人或别的脚本动过 `batches/`，而修法只有一步（改名或挪走）。
    # **过期的那种不拦**：`batches/` 里躺着 80 份两代旧命名的文件，一份都不构成认领，
    # 拿它们拦住派发就是让历史把流水线堵死。这一道与上面那一道的分工：上面拦的是
    # 「认领算得对、但可派面的定义被换掉」，这一道拦的是「认领算不到的那一部分」。
    stray, stray_live, _ = out_of_pattern(base)
    if stray_live:
        named = "、".join(str(p.relative_to(root())) for p, _ in stray_live[:3])
        more = f" 等 {len(stray_live)} 份" if len(stray_live) > 3 else ""
        raise SystemExit(
            f"{named}{more}还在租约内、却不叫 `vc*.txt`——认领那一侧看不见它们，"
            "装着的文档会被当成没派过再派一次（两份报告都花钱读，第二份才在 collect "
            "被拒）。先把它们改名成 `vc*.txt` 或挪出 batches/，再派。")
    # Stamp the content each batch is handed out at, now, not when the report
    # comes back: if the document is edited in between, the reading is of bytes
    # already gone and the next status must be able to say so. Stamping at
    # collect would bless whatever the file says by then. Any landing moment
    # from an earlier reading is cleared with it: it belongs to bytes this
    # dispatch is not about, and leaving it would date this reading to a moment
    # that has already passed.
    #
    # What this run hands out, and only that. Stamping every unread document
    # would re-date one whose batch is still waiting, and moving its baseline to
    # the bytes on disk now is exactly how the drift this baseline exists to
    # expose gets hidden -- nobody has read those bytes.
    digests = read_digests(base)
    paths = corpus_paths()
    # A verification batch hands out the bytes the extraction already read, and
    # the baseline on disk is the record of *that* dispatch. Stamping it again
    # here would re-date the document to now, and the drift the baseline exists
    # to expose -- the file changing between the two readings -- would be
    # blessed as if nobody had read the older bytes.
    if kind == "extraction":
        for b in fresh:
            for n in b:
                if n in paths:
                    digests[n] = Baseline(doc_digest(paths[n]), None,
                                          blob_oid(paths[n]), "")
    if not dry:
        write_digests(base, digests)
        out.mkdir(parents=True, exist_ok=True)
    n = next_batch_id(base)
    written = []
    for b in fresh:
        p = out / f"vc{n:03d}.txt"
        if p.exists():
            raise SystemExit(f"{p} 已存在——批号算错了，先查 next_batch_id")
        if not dry:
            # The wave is written into the batch file because the file is the
            # only thing the reader gets: the same six names mean "read this
            # document" or "check what was read of it", and the prompt that
            # answers that is not in the file. `collect` skips comment lines, so
            # the header costs the collector nothing.
            p.write_text(f"# kind: {kind}\n" + "\n".join(b) + "\n", encoding="utf-8")
        written.append((p, b))
        n += 1
    print(f"可派 {len(dispatchable)} 篇 → {len(written)} 批（每批 ≤{chunk} 篇），"
          f"批次文件在 {out.relative_to(root())}/")
    for b in waiting:
        copies = already[frozenset(b)]
        more = f"，同内容共 {len(copies)} 份" if len(copies) > 1 else ""
        print(f"    已有 {copies[0].relative_to(root())}{more}：同样这 {len(b)} 篇已经排在批文件里，"
              "不在第二个批号上再写一份（编号不是派发）；要重派就先处理那份文件")
    # 同内容重铸：这一跳要写的批里，内容**逐字等于**一份过了寿命的旧批的那几批。
    #
    # 这不是「同一批的第二个号」——那种（旧批还没到寿命）在上面被逐个跳过、印成
    # `waiting`，而按构造它恒空：切片只从可派集合里取，而活批的成员一个都不在可派集合
    # 里。重铸是另一件事：旧批**已经过期**，装着的文档因此回到可派集合，而「过期」只说
    # 明寿命到了、不说明那几篇读完了，于是同一批语料被重新买了一次。**这一行就是「租约
    # 够不够」的当期判据**：它一旦出现，说明「派发那一跳 5–20 分钟」这个口径对真实的
    # 读者太短。两种成因分开印，因为只有第一种该去抬租约——「旧读已被撤回」是有意重读。
    # 同内容重铸只在**同一波**里算：同一批名字的复核批不是抽取批的第二次购买。
    groups = {s: [p for p in ps if batch_kind(p) == kind]
              for s, ps in handed_out(base).items()}
    groups = {s: ps for s, ps in groups.items() if ps}
    retired = retired_names(base)
    for b in fresh:
        for old, age in expired_copies(groups, b):
            cause = ("旧读已被撤回（重发是对的）" if set(b) & retired
                     else "旧批派出去没有回音——那一次的读花了钱、产出为零")
            print(f"    重铸   {len(b)} 篇与 {old.relative_to(root())} 逐字相同"
                  f"（那份已 {age / 3600:.1f} 小时没人动：{cause}）；"
                  "这一跳是同一批语料的第二次购买")
    if not written:
        print("这一跳没有新批：未读的每一篇都已经在批文件里等着了。")
    for p, b in written:
        print(f"\n  {p.name}  {len(b)} 篇")
        for d in b:
            print(f"      {d}")
    if dry:
        print("\n（--dry-run：没有落盘——上面印的批号与内容，就是不带 --dry-run 那一跑会写的。）")
        return 0
    # 报告写在哪，这里给的是**一条完整路径**，不是一个 `<目录>` 占位符。占位符就是
    # 「同一批被写在五个不同子目录名下」的成因：`--src` 本来就收任意目录，而派批时不点名
    # 落点，读者各自发明一个（`e/`、`e2/`、`vc309-e/`……），于是「收回来了没有」只能靠人
    # 去数那些目录。命令原样可粘，落点就只有一个。
    drop = incoming_dir(base, kind)
    if kind == "verification":
        print("\n读的 prompt：scripts/one-off/verification-prompt.txt（独立第二读，不是复述抽取）。")
    else:
        print("\n读的 prompt：scripts/one-off/extraction-prompt.txt；复核的：scripts/one-off/verification-prompt.txt。")
    print(f"报告落在：{drop}（整批一个文件，文件名＝批号）")
    print(f"收回来：{self_command()} collect --kind {kind} --src {drop} --batch <批次文件>")
    return 0


def _fold_module():
    """The ledger fold, loaded by path so its vocabulary is the only copy.

    `CHECK:` bodies are read by exactly one piece of code -- the fold -- and this
    intake has to judge the same bodies. Restating the closed set here would be
    a second answer to "is this a check", and the two would drift: the intake
    would accept kinds the fold refuses (a row minted to sit undecided) or refuse
    kinds it accepts (a report rewritten to please the door and rejected by the
    judge). Loading the file is the only way to ask the same question, since its
    name has a hyphen and cannot be imported.
    """
    path = pathlib.Path(__file__).resolve().with_name("build-change-ledger.py")
    if not path.is_file():
        raise SystemExit(f"{path} 不在——这一步要和折账一起用，"
                         "判据的闭集只写在它那里，不在这里另抄一份")
    spec = importlib.util.spec_from_file_location("build_change_ledger", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def check_shape_problems(text: str) -> "list[str]":
    """Every `CHECK:` line in a report whose body is not a judgeable shape.

    The refusal names the line, because this is the last place the report and
    its line numbers exist: once collected, the body is keyed into a row and the
    original line is gone. A shape that reaches the fold is either declined
    (dropped with a reason) or keyed into a row that no look at the tree can
    ever move -- both are costly, and neither can be repaired at that end.
    """
    fold = None
    problems = []
    for lineno, line in enumerate(text.splitlines(), 1):
        if not line.startswith("CHECK:"):
            continue
        body = line[len("CHECK:"):].strip()
        if not body:
            problems.append(f"{lineno}: `CHECK:` 后面是空的")
            continue
        if fold is None:
            fold = _fold_module()
        for check in fold._parse_checks(body):
            if fold.is_no_check_mark(check):
                # The fold's own list, not a copy: a report that says "no
                # machine check" in any of the spellings the corpus uses is
                # telling the truth, and a door that only knew one spelling
                # would refuse the others.
                continue
            reason = fold._unmeasured_reason(check)
            if reason:
                problems.append(f"{lineno}: {reason}　｜原文：{body}")
    return problems


def cmd_collect(args) -> int:
    base = inputs()
    src = pathlib.Path(args.src) if args.src else incoming_dir(base, args.kind)
    files = sorted(p for p in src.glob("*.txt"))
    if not files:
        raise SystemExit(f"{src}: 一份报告都没有——空目录读起来和「这批没产出」同形，"
                         "别让它静默通过"
                         + ("" if args.src else
                            "（这是约定的落点；读取者该把报告写到这里，"
                            "别处写的要给 --src）"))
    # A report that is already in this wave is not a second reading of its
    # documents -- it is the same reading, still sitting where it was dropped.
    # The duplicate guard below asks "was this document read in this wave",
    # which cannot tell those two apart, so identical bytes are dropped here:
    # otherwise collecting the next batch fails on the last batch's residue,
    # and the only way out is to delete a report by hand after a successful
    # collect -- a step nobody would do, or do safely.
    wave_dir = base / ("xreports" if args.kind == "extraction" else "vreports")
    collected, pending = [], []
    for p in files:
        dst = wave_dir / p.name
        try:
            same = dst.is_file() and dst.read_bytes() == p.read_bytes()
        except OSError:
            same = False
        (collected if same else pending).append(p)
    if collected:
        print(f"{len(collected)} 份与 {wave_dir.name}/ 里已有的那份逐字相同，已经收过："
              + "、".join(p.name for p in collected))
    files = pending
    if not files:
        print("落点上的报告都已经收过了，这一跳没有新报告。")
        return 0
    total = corpus()
    # Only this wave counts. A document the extractor read is the verifier's
    # next job, not a repeat.
    where = read_docs(base, (args.kind,))
    planned = None
    if args.batch:
        planned = set()
        for raw in pathlib.Path(args.batch).read_text(encoding="utf-8").splitlines():
            line = raw.strip()
            if line and not line.startswith("#"):
                planned.add(line)

    incoming: "dict[str, str]" = {}
    continued: "dict[str, list[str]]" = {}
    for f in files:
        text = f.read_text(encoding="utf-8", errors="replace")
        names = names_in(text)
        if not names:
            raise SystemExit(f"{f.name}: 没有 `=== <名>` 记录头。这不是这门协议的报告，"
                             "而静默收下会让它整篇贡献 0 条且不报错")
        for field in FIELDS[args.kind]:
            if field not in text:
                if (args.kind == "extraction"
                        and every_section_is_undecidable(text)):
                    continue
                other = [k for k, v in FIELDS.items() if k != args.kind
                         and any(x in text for x in v)]
                hint = f"（它看起来像一份 {other[0]} 报告）" if other else ""
                raise SystemExit(f"{f.name}: 按 {args.kind} 收，但没有 {field!r} 字段{hint}。"
                                 "两轮报告混放会让折账少算一整个波次，必须按字段名分开")
        if args.kind == "extraction":
            problems = check_shape_problems(text)
            if problems:
                shown = problems[:20]
                more = (f"\n    …另有 {len(problems) - len(shown)} 条"
                        if len(problems) > len(shown) else "")
                raise SystemExit(
                    f"{f.name}: {len(problems)} 条 `CHECK:` 不是判官问得出口的形状。"
                    "收下它们，折账只能把它们记成 declined 或停成一条永远 undecided 的行，"
                    "而这里已经是唯一还看得见原行号的地方：\n    "
                    + "\n    ".join(shown) + more
                    + "\n    改成 `grep <scope> :: <字面量>`（要它存在）、"
                    "`gone <scope> :: <字面量>`（要它消失）、`exists <path>`；"
                    "这一条确实没有机器判据时整行写 `-`（或 `NOCHECK :: 理由`）。"
                    "改完再收——报告是抽取的产物，不是可以在这里顺手修的原文")
        for n in sorted(names):
            if n not in total:
                raise SystemExit(f"{f.name}: 点名的 `{n}` 不在语料里——文件名对不上，"
                                 "收下就会造出一条没有文档的变更")
            # The gate that matters most. Reading a document twice does not
            # sharpen the ledger; it adds a second verdict on the same document,
            # which the fold records as a conflict, and a conflict is reserved
            # for two readings that genuinely disagree -- not for a repeat.
            if n in where:
                # Same batch number, same block, byte for byte: that is this
                # report being written again with one more document in it, not
                # a second reading. Any difference in the block is a second
                # reading and stays refused -- the conflict slot is for two
                # readings that disagree, and a disagreement has to show up as
                # different text, not merely as a second arrival.
                same_batch = pathlib.PurePosixPath(where[n]).name == f.name
                old = wave_dir / f.name
                same_block = False
                if same_batch and old.is_file():
                    try:
                        same_block = (sections_by_name(
                            old.read_text(encoding="utf-8", errors="replace")
                        ).get(n) == sections_by_name(text).get(n))
                    except OSError:
                        same_block = False
                if same_block:
                    continued.setdefault(f.name, []).append(n)
                    continue
                raise SystemExit(f"{f.name}: `{n}` 这一波已经读过了（读它的是 {where[n]}）。"
                                 "同一波里重读会在台账里多一条 conflict，"
                                 "那是留给两轮读法真的不一致的档；换一波读（复核）则不算重读")
            if planned is not None and n not in planned:
                raise SystemExit(f"{f.name}: `{n}` 不在批次 {args.batch} 里——串批了")
            if n in incoming:
                raise SystemExit(f"{f.name}: `{n}` 在这一批里出现两次（也见 {incoming[n]}）")
            incoming[n] = f.name

    outdir = base / ("xreports" if args.kind == "extraction" else "vreports")
    for f in files:
        dst = outdir / f.name
        if dst.exists():
            # Overwriting is allowed only when the file on disk is contained
            # in the new one block for block: that is the same report, written
            # again with more documents in it. A block that changed underneath
            # is a different reading, and silently replacing the old copy would
            # erase the only evidence of what was read first.
            try:
                held = sections_by_name(dst.read_text(encoding="utf-8", errors="replace"))
                now = sections_by_name(f.read_text(encoding="utf-8", errors="replace"))
            except OSError:
                held, now = {}, {}
            if not held or any(now.get(n) != block for n, block in held.items()):
                raise SystemExit(f"{dst} 已存在，且新报告不是它的续写"
                                 "（旧那份的每一段都得在新报告里逐字找到）——"
                                 "落盘名撞了，改个名再来，别覆盖")
    print(f"收 {len(files)} 份 {args.kind} 报告，覆盖 {len(incoming)} 篇文档：")
    for n in sorted(incoming):
        print(f"    + {n}")
    for name, kept in sorted(continued.items()):
        print(f"    {name}: {len(kept)} 篇与 {wave_dir.name}/ 里那份逐字相同"
              "（同一份报告的续写，不是第二次读），只收新增的那几篇")
    if args.dry_run:
        print("（--dry-run：没有落盘）")
        return 0
    for f in files:
        shutil.copy(f, outdir / f.name)
    # The dispatch baseline was stamped when the batch went out. Now the landing
    # moment can be stamped too -- this is the one place that knows it, because
    # it runs when the reading arrives -- and the two together say which side of
    # the window any later edit fell on. Neither is re-stamped with today's
    # content: that would erase the evidence the next status reports.
    known = read_digests(base)
    paths = corpus_paths()
    landed = {n: doc_digest(paths[n]) for n in sorted(incoming) if n in paths}
    firsts = [n for n in sorted(landed) if not known.get(n)]
    moved = [n for n in sorted(landed)
             if known.get(n) and landed[n] != known[n].dispatched]
    for n, digest in landed.items():
        if n in known:
            known[n] = Baseline(known[n].dispatched, digest,
                                known[n].dispatched_blob, blob_oid(paths[n]))
        else:
            # No dispatch record: this reading's batch was never handed out
            # through `plan`. The landing moment is still this one, so both
            # hashes are stamped now -- the crash baseline is what the reading
            # is of, and there was no earlier content to compare against.
            oid = blob_oid(paths[n])
            known[n] = Baseline(digest, digest, oid, oid)
    if landed:
        write_digests(base, known)
        print(f"给 {len(landed)} 篇记下落地时刻"
              f"（其中 {len(firsts)} 篇连基线一起记，它们本来没有基线）。")
    if moved:
        print(f"⚠ {len(moved)} 篇在派发到落地的窗口里被改过，读的是哪一版不确定"
              "（窗口内漂移，不是违规）：")
        for n in moved:
            print(f"    ! {n}（派发 {short(known[n].dispatched)}，"
                  f"读于 {short(known[n].read_at)}）")
        print("    下一次 status 会把它们单列成「窗口内漂移」；要干净就重读一遍。")

    if args.kind == "extraction":
        new = assemble(base)
        cur = base / "all_blocks.txt"
        old = cur.read_bytes()
        # The check is "nothing lost, exactly this much gained", not "the old
        # bytes are a prefix": a new report lands inside the xreports/ span in
        # name order, so it can be inserted before existing blocks. What must
        # hold is that the assembly neither dropped a record nor picked up one
        # this run did not hand in.
        lost = names_in(old.decode("utf-8", "replace")) - names_in(new.decode("utf-8", "replace"))
        if lost:
            raise SystemExit(f"重拼后有 {len(lost)} 个记录头不见了"
                             f"（{sorted(lost)[:5]}）——拼装漏了一段")
        gained = new.count(b"=== ") - old.count(b"=== ")
        if gained != len(incoming):
            raise SystemExit(f"重拼后多了 {gained} 个记录头，这次收的是 {len(incoming)} 篇"
                             "——对不上，先查是不是有文件没落进 xreports/")
        cur.write_bytes(new)
        print(f"重拼 all_blocks.txt：{len(old)} -> {len(new)} 字节（+{gained} 个记录头）")
        print("接着跑复核（verification-prompt.txt），再 collect --kind verification；"
              "都收齐了才跑 refresh-ledger.sh。")
    return 0


def cmd_assemble(args) -> int:
    base = inputs()
    new = assemble(base)
    cur = base / "all_blocks.txt"
    if not cur.exists():
        if args.check:
            raise SystemExit(f"{cur} 不存在")
        cur.write_bytes(new)
        print(f"写出 {cur}：{len(new)} 字节")
        return 0
    old = cur.read_bytes()
    if new == old:
        print(f"逐字节相同（{len(old)} 字节）——拼装规则与仓内正本一致。")
        return 0
    print(f"不一致：重拼 {len(new)} 字节，仓内 {len(old)} 字节，"
          f"记录头 {new.count(b'=== ')} vs {old.count(b'=== ')}")
    if args.write:
        cur.write_bytes(new)
        print("已按重拼结果覆盖（--write）")
        return 0
    return 1


# What a run exits with. Three answers, kept apart because the commit hook puts
# them in front of whoever is at the keyboard: the gate looked and let it
# through, the gate looked and refused, or the gate could not look at all.
#
# The third one needs its own code and not a shared `1`. A refused commit sends
# a person looking for what they did wrong, and when the gate itself is what
# failed there is nothing there to find -- so the two must not arrive as the
# same number.
EXIT_OK = 0
EXIT_REFUSED = 1
EXIT_GATE_BROKE = 3


def gate_broke(exc: BaseException, command: "str | None" = None) -> None:
    """Say the script failed to run, and which subcommand it was.

    Named, and named before the escape hatch, because the order someone reads
    this in is the order they will act in: "your input is fine, the checker is
    not" has to land before "here is how to get past it", or the second reads as
    permission to skip a check that works.

    The escape hatch belongs to `freeze-check` alone. It is named there at all
    because that one runs before every commit in a shared repository: a gate
    that failed to run and said nothing about how to proceed does not hold
    anyone to a rule, it holds every writer on the machine to a broken script
    with no way to land the fix. `--no-verify` skips the hook for that one
    commit, which is exactly the width of the problem.

    Every other subcommand has no hook to skip, so naming the hatch there would
    only misdirect: the reader would go looking for a commit they never ran.
    That is not hypothetical -- a `--batch` path resolved against the wrong
    directory arrives here as a `FileNotFoundError`, and the freeze-gate wording
    sent the reader to inspect a gate that was working fine.
    """
    script = pathlib.Path(__file__).resolve()
    if command == "freeze-check":
        print(
            "冻结门自己跑不起来了——这跟你的提交没关系，是检查脚本坏了。\n"
            f"    报错：{type(exc).__name__}: {exc}\n"
            "    这次要提交的文档没有被判定成违规，是没有被判定。\n"
            "    要落下对脚本的修复（或别的与冻结无关的改动），这一次用 "
            "`git commit --no-verify` 绕过；\n"
            "    绕过的是 hooks 这一遍，脚本修好之前，下一次提交还是同一句话。\n"
            f"    脚本：{script}",
            file=sys.stderr,
        )
        return
    print(
        "这一步没跑起来——脚本自己抛了异常，不是它判了你的输入有错。\n"
        f"    命令：{command or '（没给子命令）'}\n"
        f"    报错：{type(exc).__name__}: {exc}\n"
        "    退出码 3 说的是「检查没能跑完」，与「输入被拒」的 1 分开："
        "先修脚本（或改对你的参数），再重跑这一条。\n"
        f"    脚本：{script}",
        file=sys.stderr,
    )


def main() -> int:
    """Run one subcommand, and tell a broken gate apart from a refused one.

    Only unexpected failures land here. `SystemExit` is left alone: it is what
    argparse and the `raise SystemExit(...)` calls below raise, and every one of
    those already carries a sentence written for a person.
    """
    command = sys.argv[1] if len(sys.argv) > 1 else None
    try:
        return dispatch()
    except SystemExit:
        raise
    except Exception as exc:  # noqa: BLE001 -- the point is to catch everything
        gate_broke(exc, command)
        return EXIT_GATE_BROKE


def dispatch() -> int:
    ap = argparse.ArgumentParser(
        description="新文档进台账：算未读、组批、收报告、重拼输入。")
    sub = ap.add_subparsers(dest="cmd", required=True)

    p = sub.add_parser("status", help="语料里谁没读过、谁读过没复核")
    p.add_argument("--limit", type=int, default=12)
    p.add_argument("--brief", action="store_true", help="只报未读那一段")
    p.set_defaults(func=cmd_status)

    p = sub.add_parser("plan", help="把未读文档切成批次，写批次文件")
    p.add_argument("--kind", choices=("extraction", "verification"),
                   default="extraction",
                   help="派哪一波：extraction（默认，未读的）或 verification"
                        "（已读但还没复核的，独立第二读）")
    p.add_argument("--batch-size", type=int, default=BATCH_SIZE)
    p.add_argument("--max-batches", type=int, default=0,
                   help="这一次最多派几批（0＝不限）")
    p.add_argument("--skip-unjudgeable", action="store_true",
                   help="留下「正文里没有任何代码树路径」的文档不派：判据读的是代码树，"
                        "它们读出来的报告只可能在每条断言上写「判不了」，而读照样花钱。"
                        "不带这个开关时照派，只把这几篇点名报出来")
    p.add_argument("--reread", action="store_true",
                   help="连同「内容已变」的文档一起派：先撤回它们的旧读法")
    p.add_argument("--dry-run", action="store_true",
                   help="只报会派哪些批，一个字都不落盘")
    p.set_defaults(func=cmd_plan)

    p = sub.add_parser("withdraw", help="撤回「内容已变」文档的旧读法，让它们重新算未读")
    p.add_argument("--doc", action="append",
                   help="指名撤回（可重复）；不给就撤所有内容已变的")
    p.add_argument("--all", action="store_true", help="连「没有基线」的也一起撤")
    p.add_argument("--dry-run", action="store_true")
    p.set_defaults(func=cmd_withdraw)

    p = sub.add_parser("diff",
                       help="读过的那一版与现在的逐行差异（只给改过的部分）")
    p.add_argument("--doc", action="append", required=True,
                   help="文档名（可重复）")
    p.add_argument("--stat", action="store_true",
                   help="只报增删行数，不印 diff 正文")
    p.set_defaults(func=cmd_diff)

    p = sub.add_parser("digest", help="读过文档的内容基线：登记 / 查漂移")
    p.add_argument("--write", action="store_true", help="给没基线的登记今天的内容")
    p.add_argument("--limit", type=int, default=12)
    p.set_defaults(func=cmd_digest)

    p = sub.add_parser("freeze-check",
                       help="冻结门：改一篇已派发去读的文档就非零退出")
    p.add_argument("--staged", action="store_true",
                   help="只看这次提交（索引里）要动的文档——pre-commit 钩子用这个")
    p.add_argument("--backfill", action="store_true",
                   help="一次性：给「派发之后没动过」的老行补落地时刻")
    p.add_argument("--dry-run", action="store_true")
    p.add_argument("--limit", type=int, default=20)
    p.set_defaults(func=cmd_freeze_check)

    p = sub.add_parser("collect", help="收报告：校验、落盘、重拼")
    p.add_argument("--src", help="报告所在目录（不给就读约定的落点 incoming/<kind>）")
    p.add_argument("--kind", required=True, choices=sorted(FIELDS))
    p.add_argument("--batch", help="该批的批次文件，用来挡住串批")
    p.add_argument("--dry-run", action="store_true")
    p.set_defaults(func=cmd_collect)

    p = sub.add_parser("assemble", help="按规则重拼 all_blocks.txt 并核对")
    p.add_argument("--check", action="store_true", help="只核对，不写")
    p.add_argument("--write", action="store_true", help="不一致时用重拼结果覆盖")
    p.set_defaults(func=cmd_assemble)

    args = ap.parse_args()
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
