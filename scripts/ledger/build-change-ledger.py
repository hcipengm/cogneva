#!/usr/bin/env python3
# census-keep: shapes=truncations,file-destroys — 账的 TSV 逐行列数与报告摘要：完整行在账/文件里、行数先按列校验；迁入后删源文件与 withdraw 的 DELETE 是账自身的操作，由各自的测试与 --dry-run 兜住
"""Rebuild the landing ledger on the change axis instead of the document axis.

Why the axis had to move
------------------------
The first ledger keyed on documents, so a change written into four documents was
counted four times, and a document that proposed three changes produced one row
that could only be green or red as a whole. Neither is the thing a reader wants
to know. The unit of work here is a *change*, and the unit of evidence is a
*document*, so the ledger is changes, with documents demoted to `sources`.

What identifies a change
------------------------
The artifact a check names. Two documents wait for the same change exactly when
they name the same artifact -- not when they share a topic. The rule is
deliberately asymmetric:

  a missed merge over-counts (visible, annoying, harmless)
  a false merge hides work (invisible, and it is work)

So the key is the check, spelled out byte for byte. Nothing here merges on
similarity, on title wording, or on which subsystem the artifact lives in. A
`grep` and an `exists` for the same symbol are two changes, because they are two
different claims about it; if that turns out to be noise, it is noise a reader
can see.

Where the verdicts come from
----------------------------
  extraction   an LLM read the document and wrote down what it waits for, plus a
               literal to look for. Recorded per document.
  verification an LLM read the document AND the code, and judged. Recorded per
               document. When present it supersedes the extraction verdict.
  measurement  the frozen literals, recomputed against the tree every run.

The document-level verdict attaches to every change that document sources. When
sources of one change disagree, that is reported as a conflict and not resolved
here: two readers disagreeing is exactly the thing a human should look at, and
averaging it away is how a ledger starts lying.

Inputs are plain text so the provenance stays readable:
  --blocks  cat of the extraction reports   (=== doc / VERDICT / PRIORITY / CLAIM / CHECK)
  --verify  cat of the verification reports (=== doc / 独立重述 / 判定 / 依据)
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from collections import OrderedDict
from pathlib import Path

import yaml

# Verdicts, in the vocabulary the reports use and the vocabulary the ledger uses.
EXTRACT_VERDICT = {"已落": "landed", "部分落": "partial", "未落": "unlanded",
                  # A document that asks nothing of the tree is not "unlanded"
                  # -- that word asserts a missing artifact. It is undecided
                  # because there is nothing here to decide.
                  "无法判定": "undecided"}
VERIFY_VERDICT = {
    "已完成": "landed", "未完成": "unlanded",
    "部分完成": "partial", "无法判定": "undecided",
}

# A change's state, in precedence order: the first one any source forces wins.
# `conflict` outranks everything -- it means the evidence does not agree, and no
# amount of it being plentiful makes that go away.
#
# `retired` is last and is not a precedence rank at all: it never comes out of a
# document's verdict, only out of the account (a row the account has retired),
# so `state_for` cannot return it. It is here because this tuple is also what
# the report prints and the counts are keyed on, and a state the projection can
# hold but never names is a state a reader cannot see: before this, a row the
# account had retired dropped out of the backlog (right) and out of every count
# (not right) -- a retirement and a deletion read the same.
STATE_ORDER = ("conflict", "pending", "partial", "undecided", "landed", "retired")

# What the same predicate read at the parent revision of a landing, folded into
# the five answers a reader acts on. The account keeps the measurer's own
# vocabulary (`absent`, `satisfied`, `unsettled:<reason>`, `unreadable`, empty);
# the fold names the two that matter for a count -- `new` is a landing that
# brought the artifact, `pre_existing` is one that found it already there -- and
# keeps the other three apart from both rather than as a sixth kind of yes.
# Empty is `unmeasured`: every row written before the parent reading existed,
# and the largest bucket until the account has been measured once with it.
LANDED_ORIGINS = ("new", "pre_existing", "unsettled", "unreadable", "unmeasured")


def landed_origin(value: str) -> str:
    """The bucket a row's parent reading belongs to, refusing anything else.

    Refused rather than bucketed under a catch-all for the same reason the band
    is: a value this reader does not know would become a bucket of its own and
    read as a category somebody defined, which is the opposite of what a reading
    of "how much of this is new" needs.
    """
    v = (value or "").strip().lower()
    if v == "absent":
        return "new"
    if v == "satisfied":
        return "pre_existing"
    if v.startswith("unsettled:"):
        return "unsettled"
    if v == "unreadable":
        return "unreadable"
    if v == "":
        return "unmeasured"
    raise ValueError(f"parent reading {value!r} is none of absent/satisfied/"
                     "unsettled:<reason>/unreadable/empty")

# The bands a declaring document may state, driest first. `unstated` is a member
# rather than a hole: this ledger's whole trouble is that a change nobody marked
# and a change nobody read look the same, and a default band would put every row
# the reader could not place into the same bucket as the rows a document really
# did place -- one number for two opposite facts. Order matters in one place
# only, the census line, which prints them in this order so two runs of the same
# account are read the same way.
BANDS = ("p0", "p1", "p2", "p3", "unstated")
DEFAULT_BAND = "unstated"

# What a face name has to look like to be carried: the account stores the name
# itself and checks the shape, so a face declared later is a value this reads
# without being edited. `none` is a member and not a hole because "the askers
# agree this is about no single face" and "nobody was read" must not print as
# the same number.
FACE_SHAPE = re.compile(r"^[a-z][a-z0-9_]{0,63}$")

# Why a row left `landed`, as the account could still tell when it recorded the
# reopen. `surface_moved` is a scope the tree no longer carries **and** a
# declaration names the commit that removed it -- a demand taken off the tree by
# a decision, which a reader should not chase as unfinished work.
# `surface_gone` is the same absence with nothing saying why: a surface that left
# without a declaration, so a reader cannot tell a decision from an accident and
# must not read it as either. `criterion_gone` is a check that stopped holding
# inside a scope that is still here: a regression, and the one of the four a
# reader should act on. `unrecorded` is a reopen whose pass never got the answer,
# or one written before the account kept it -- its own value rather than any of
# the others, because "we did not ask" and "the surface is gone" are opposite
# readings of the same absent column.
REOPEN_CAUSES = ("surface_moved", "surface_gone", "criterion_gone", "unrecorded")


def write_if_changed(path: Path, text: str) -> bool:
    """Write `text` only when it differs from what is already at `path`.

    The refresh runs on a shared working tree, and everything downstream reads
    a *write* as an event: `ledger-daily.py` dates a day file from the
    projection's mtime and marks the projection stale by comparing it with
    today. An unconditional `write_text` moves that mtime on every run, so a
    run that changed nothing still dated a new file, still flipped the stale
    mark, and left the shared tree dirty for the next `git add` to sweep up.
    Same bytes, no write -- the reading of "when did this projection last
    change" is then the truth rather than the schedule.
    """
    try:
        if path.read_text(encoding="utf-8") == text:
            return False
    except FileNotFoundError:
        pass
    path.write_text(text, encoding="utf-8")
    return True


def change_key(check: dict) -> str:
    """The identity of a change: the artifact its check names, spelled out.

    This is the whole dedup rule. It is byte-exact on purpose -- see the module
    docstring for why a near-miss is the failure that matters.
    """
    kind = check.get("kind")
    if kind in ("exists", "missing"):
        return f"{kind}:{check.get('path', '')}"
    scope = check.get("path", "") or "."
    return f"{kind}:{scope}:{check.get('pattern', '')}"


def parse_identity(identity: str) -> dict:
    """The inverse of `change_key`: an identity back into a check."""
    kind, _, rest = identity.partition(":")
    if kind in ("exists", "missing"):
        # No literal, but the key is still there: a check that is missing a
        # field the other kinds carry is a trap for whichever reader next takes
        # that key directly instead of asking for it.
        return {"kind": kind, "path": rest, "pattern": ""}
    scope, _, literal = rest.partition(":")
    return {"kind": kind, "path": scope, "pattern": literal}


def load_repairs(path: "Path | None") -> dict:
    """Read the check-repair table, keyed by the identity being replaced.

    A reader's verdict is evidence and does not get edited after the fact. What
    drifts is the *check*: the tree renames a crate, wraps a call in `Ok(...)`,
    turns a literal into a `const` + `format!`, or moves a function to another
    crate, and the byte-exact identity stops measuring the thing it named. The
    repair records the replacement, the kind, and why -- so the ledger says out
    loud that the artifact was re-pointed, rather than quietly reading green.

    `drifted`  the same artifact under a new spelling -> the state still holds.
    `tightened` the old check was too weak to prove anything -> the state must
               be judged again; a repair of this kind alone proves nothing.

    The replacement is checked against the kind vocabulary here, at the door it
    comes in by, and not further downstream. A repair whose target names a kind
    the judge has no predicate for is applied verbatim (this table is read after
    the vocabulary filter, so nothing else looks at it), and the row it mints
    then reaches the account and is refused there -- the intake stops the whole
    refresh, naming a temporary file and a line number, while the file that
    actually carries the bad spelling is neither mentioned nor on screen. That
    is how one line of this table kept the refresh from finishing at all.
    """
    if not path:
        return {}
    out = {}
    for raw in Path(path).read_text(encoding="utf-8").splitlines():
        line = raw.split("#", 1)[0].strip()
        if not line:
            continue
        parts = [p.strip() for p in line.split("\t")]
        if len(parts) < 3:
            raise SystemExit(f"repair line needs old<TAB>new<TAB>kind: {raw!r}")
        old, new, kind = parts[0], parts[1], parts[2]
        reason = parts[3] if len(parts) > 3 else ""
        if kind not in ("drifted", "tightened"):
            raise SystemExit(f"unknown repair kind {kind!r} in {raw!r}")
        target = parse_identity(new)
        if target["kind"] not in CHECK_KINDS:
            raise SystemExit(
                f"{path}: repair target {new!r} is filed as kind "
                f"{target['kind']!r}, which no judge answers -- the row it would "
                f"mint is refused at the intake, so the refresh dies there and "
                f"this line is never named. Read the demand off {old!r} and write "
                f"the kind that carries its direction: {CHECK_KINDS} are the "
                f"kinds that have a predicate, `grep`/`exists` demanding the "
                f"artifact be there and `gone` demanding it be gone."
            )
        out[old] = {"from": old, "to": new, "kind": kind, "reason": reason}
    return out


def load_promotions(path: "Path | None") -> dict:
    """Read the fourth leg's promotions, keyed by the identity promoted.

    The readings in `verify`/`docs` are verdicts about a *document*; this table
    is a judgement of the *artifact* the identity names, taken against today's
    tree. It supersedes the recorded verdict on that one identity.

    The entries are answers, not measurements: the fourth leg only proposes rows
    it measured present (see scripts/ledger/propose-promotions.py), and something has to
    read the document before one of those becomes a promotion, because a check
    can point at the wrong artifact or cover only part of an ask while measuring
    perfectly. So this file is written by a reader, and re-written when the
    reader's answer changes; it is not regenerated from the tree.

    Each line carries its own verdict (`promote` or `hold`) so that answering a
    candidate is one act with one record. Only `promote` lines reach the fold; a
    `hold` places nothing and is kept solely so that "read and judged not
    promotable" stops being indistinguishable from "nobody has read it" -- a held
    candidate otherwise reappears as owed on every refresh and is re-read forever.

    It deliberately does *not* supersede a `conflict`. A conflict is two readers
    disagreeing about what a document asks for; the measurement answers a
    different question (is the named artifact there). Letting it settle those
    would hide the disagreement this ledger exists to keep.
    """
    if not path:
        return {}
    out = {}
    for raw in Path(path).read_text(encoding="utf-8").splitlines():
        line = raw.split("#", 1)[0].strip()
        if not line:
            continue
        parts = [p.strip() for p in line.split("\t")]
        if len(parts) < 4:
            raise SystemExit(
                "promotion line needs id<TAB>promote|hold<TAB>class<TAB>as-of: "
                f"{raw!r}")
        ident, verdict, klass, as_of = parts[0], parts[1], parts[2], parts[3]
        if verdict not in ("promote", "hold"):
            raise SystemExit(
                f"promotion verdict must be promote|hold, got {verdict!r}: {raw!r}")
        if verdict == "hold":
            continue
        out[ident] = {"class": klass, "as_of": as_of,
                      "note": parts[4] if len(parts) > 4 else ""}
    return out


def _merge_reading(newer: dict, older: dict) -> dict:
    """Fold an earlier block of a document into the later block's record.

    The blocks file may carry one document twice -- a re-read filed after the
    first reading, or a per-item decomposition followed by a summary of the same
    file. The order is the account's: a later block outranks a flat earlier one
    *on the same identity*. Replacing the record instead of merging it applies
    that rule to the whole document, and then a later summary that mints two
    identities silently deletes the fifty-seven the decomposition minted. That
    loss is invisible everywhere else: the fold's own output has no row to
    compare, and the account cannot miss a row it was never offered.

    So: later wins per identity, earlier-only identities stay with the claim that
    asked for them. An earlier claim whose checks are all re-minted later is gone
    -- its text describes requirements the later block has already restated -- and
    a no-check claim (an unchecked requirement, or the placeholder a refused
    check rides on) survives unless the later block repeats its text. A refusal
    whose governing claim was superseded goes with it: the later block re-read
    the identity that claim carried.
    """
    def artifact(chk: dict) -> tuple:
        # The kind is not part of what an earlier block can supersede, because
        # a retired kind is re-aimed later (the direction resolver reads the
        # tree at a pinned revision). Deduping on the pre-resolution key would
        # leave `absent path :: literal` and `grep path :: literal` side by
        # side, and the first one resolves onto the second's identity -- two
        # sources for one artifact, one doc-level and one claim-level, which
        # the fold then reports as a conflict the reader never wrote.
        return (chk.get("path", "") or ".", chk.get("pattern", ""))

    kept = {change_key(chk) for claim in newer["claims"] for chk in claim["checks"]}
    kept_artifacts = {artifact(chk)
                      for claim in newer["claims"] for chk in claim["checks"]}
    repeated_text = {claim["text"] for claim in newer["claims"] if not claim["checks"]}
    # A refused check does not sit on its claim: it is moved to a placeholder of
    # its own that points back at the claim it was read under. So an earlier
    # `absent path :: literal` shows up as two records -- the claim (now with no
    # checks) and the placeholder -- and the later block's re-minting of the same
    # artifact has to retire both, or the same requirement is carried twice.
    retired = {id(claim.get("origin")) for claim in older["claims"]
               if claim.get("declined") is not None
               and artifact(claim["declined"]) in kept_artifacts}
    survivors = []
    superseded = set()
    for claim in older["claims"]:
        if claim.get("declined") is not None:
            if artifact(claim["declined"]) in kept_artifacts:
                superseded.add(id(claim.get("origin")))
                continue
            survivors.append(claim)
            continue
        if not claim["checks"]:
            if id(claim) in retired:
                continue
            if claim["text"] not in repeated_text:
                survivors.append(claim)
            continue
        rest = [chk for chk in claim["checks"]
                if change_key(chk) not in kept and artifact(chk) not in kept_artifacts]
        if not rest:
            superseded.add(id(claim))
            continue
        # Mutated in place rather than copied: a refused check's placeholder keeps
        # a pointer to this claim and re-attaches its resolved check here, so a
        # copy would collect that check where nothing reads it.
        claim["checks"] = rest
        survivors.append(claim)
    survivors = [claim for claim in survivors
                 if not (claim.get("declined")
                         and id(claim.get("origin")) in superseded)]
    # Newer claims first: the first claim to mint an identity owns its text, and
    # on an identity both blocks mint the later reading is the current one.
    older["claims"] = newer["claims"] + survivors
    for slot in ("verdict", "nocheck", "priority"):
        if newer.get(slot) is not None:
            older[slot] = newer[slot]
    return older


def parse_extraction(text: str) -> "OrderedDict[str, dict]":
    """One record per document: its claims, their checks, and any NOCHECK note."""
    docs: "OrderedDict[str, dict]" = OrderedDict()
    cur = None
    for raw in text.splitlines():
        line = raw.rstrip()
        if not line.strip():
            continue
        if line.startswith("==="):
            name = line[3:].strip().strip("`").strip()
            previous = docs.get(name)
            cur = {"doc": name, "verdict": None, "claims": [],
                   "nocheck": None, "priority": None}
            if previous is not None:
                # Keep the chain rather than overwrite: same document, another
                # block. Merged after the whole text is read, so a third block
                # can still outrank both.
                cur["_after"] = previous
            docs[name] = cur
            continue
        if cur is None:
            continue
        key, _, body = line.partition(":")
        body = body.strip()
        if key in ("VERDICT", "V"):
            # A verdict written after a CLAIM belongs to that claim. This is the
            # whole point of the change axis: a ledger that lists T1 unlanded and
            # T3 partial is making two statements, and one verdict per document
            # would have to throw one of them away. A verdict before any CLAIM is
            # the document's fallback, for reports that never split.
            state = EXTRACT_VERDICT.get(body)
            if state is None:
                # A verdict usually carries its justification: `已落（按可验证
                # 边界分了三次提交）`, `未落：等配额`. The word is still the
                # verdict, and exact-match sent the claim back to the document's
                # fallback -- a claim-level `已落` then read as a doc-level
                # `部分落` of the same document and surfaced as a conflict the
                # reader never wrote. Only punctuation may follow the word: a
                # character that continues the word ("已落成…") is left to the
                # fallback, because there the prefix is not the whole verdict.
                for word in sorted(EXTRACT_VERDICT, key=len, reverse=True):
                    if body.startswith(word) and (
                            len(body) == len(word)
                            or body[len(word)] in "（(：:。，,、；; "):
                        state = EXTRACT_VERDICT[word]
                        break
            if cur["claims"]:
                cur["claims"][-1]["verdict"] = state
            else:
                cur["verdict"] = state
        elif key == "PRIORITY":
            # The one thing on a block that nothing here can measure. There is no
            # reading that says how urgent a change is, so the account carries
            # only what the document that asked for the change stated, and this
            # field is the whole block's answer: a row's band is the highest of
            # the bands its live sources state. A document that bands its items
            # separately says so per claim, with `BAND:` below -- this field
            # cannot hold several, and filling it with one of them would colour
            # the rest silently.
            #
            # Read here instead of downstream because a value outside the set
            # would travel the whole run and only be refused by the intake at the
            # far end, where the message can no longer name the block that
            # carried it.
            band = body.strip().lower()
            if band not in BANDS:
                raise SystemExit(
                    f"{name}: priority is one of {' '.join(BANDS)} -- "
                    f"got {body!r}")
            cur["priority"] = band
        elif key in ("BAND", "B"):
            # The band one claim asks for. `PRIORITY:` above holds a single value
            # for the whole block, so a document that gives one item p0 and
            # another p3 has no value that field can carry: filling it with
            # either would colour every other row the same, and nothing would
            # report it. Those documents write their bands here, one per claim;
            # the block-level field stays for the documents that ask for one band
            # throughout.
            #
            # Transcription, not judgement, on the same terms as `PRIORITY:`: a
            # reader writes this only where the document itself names the band,
            # and an inferred band is worse than none.
            #
            # Refused when it governs no claim rather than promoted to the block:
            # a `BAND:` at the top means the whole document asked for one band,
            # and that is `PRIORITY:`, whose cardinality says so. Accepting it
            # here would let a per-row field answer a per-document question.
            band = body.strip().lower()
            if band not in BANDS:
                raise SystemExit(
                    f"{name}: band is one of {' '.join(BANDS)} -- "
                    f"got {body!r}")
            claim = next((c for c in reversed(cur["claims"])
                          if "declined" not in c), None)
            if claim is None:
                raise SystemExit(
                    f"{name}: BAND: before any CLAIM -- a band with no claim "
                    "behind it governs the whole block, and that is PRIORITY:")
            claim["priority"] = band
        elif key == "CLAIM":
            cur["claims"].append({"text": body, "checks": []})
        elif key == "CHECK":
            # A dash is how a reader says "I looked and there is no literal to
            # name" -- that is a real finding, not a malformed line, and it must
            # not abort the whole build. It simply contributes no check, which
            # puts the claim in the un-checkable bucket rather than inventing a
            # pattern that would silently measure the wrong thing.
            if body in NO_CHECK_BODIES:
                continue
            # `CHECK: NOCHECK :: reason` is the same statement as `NOCHECK: reason`
            # written on the wrong field. The reader is saying "no literal
            # exists"; reading it as a check of kind NOCHECK would abort the run.
            if body.upper().startswith(NO_CHECK_PREFIX):
                cur["nocheck"] = body.partition("::")[2].strip() or body
                continue
            if not cur["claims"]:
                cur["claims"].append({"text": "", "checks": []})
            # The claim a check belongs to is the last *real* one, never a
            # placeholder a refused check left behind. A refused check appends a
            # placeholder of its own, and reading that placeholder as the current
            # claim would chain the next check under it -- and the placeholder is
            # dropped once its own refusal is re-aimed, so the chained check goes
            # with it, silently. Walking back past the placeholders keeps every
            # check on the claim whose verdict governs it, which is what a block
            # with two refused findings (a delete-list naming two things) needs.
            claim = next((c for c in reversed(cur["claims"])
                          if "declined" not in c), None)
            if claim is None:
                claim = {"text": "", "checks": []}
                cur["claims"].append(claim)
            for chk in _parse_checks(body):
                reason = _unmeasured_reason(chk)
                if reason is None:
                    claim["checks"].append(chk)
                else:
                    # The account has no way to file this as a check: taking the
                    # half we can parse would be a guess about which half was
                    # meant, and a guessed pattern measures the wrong thing
                    # silently; taking the body whole as the predicate measures
                    # nothing at all, forever. So no check is made -- the
                    # requirement is kept as one with no literal, which is the
                    # shape this reader already has for "asked for, cannot be
                    # keyed", and those are counted and printed rather than
                    # dropped. The reason is carried into the text because the
                    # three shapes need different rewrites, and a reader that only
                    # sees "no predicate" cannot tell which one it has.
                    #
                    # The refused check itself rides along under `declined`, not
                    # only the reason in the text. A reader that has to recover
                    # which identity was refused would otherwise parse the
                    # sentence this line just built, and that sentence is prose
                    # written for a person: it will be reworded. The parsed check
                    # is the same three parts every row is keyed on, so a reader
                    # handed it can say which document still spells what.
                    #
                    # It also carries the claim it was read under, because the
                    # verdict that governs it is that claim's and not this
                    # placeholder's: the placeholder is made here, after the
                    # verdict line has already been read, so it has no verdict of
                    # its own to fall back on.
                    cur["claims"].append(
                        {"text": f"〔{reason}〕{body}", "checks": [],
                         "declined": chk, "origin": claim})
        elif key == "NOCHECK":
            cur["nocheck"] = body
    for name, d in list(docs.items()):
        older = d.pop("_after", None)
        while older is not None:
            previous = older.pop("_after", None)
            d = _merge_reading(d, older)
            older = previous
        docs[name] = d
    for d in docs.values():
        d["claims"] = [c for c in d["claims"] if c["checks"] or c["text"]]
    return docs


def verify_verdict(value: str):
    """Map a `判定` line to a state, tolerating the commentary that follows it.

    Verifying agents write things like `部分完成（但落法被更强的东西取代）`. The
    qualifier matters to a reader and is kept in `basis`; it must not stop the
    line from being read as the verdict it starts with. An unrecognised word is
    reported as None -- an unknown judgement is not a pass.
    """
    for word, state in VERIFY_VERDICT.items():
        if value.startswith(word):
            return state
    return None


# The kinds a hand-written check may be filed under. It is the judge's own
# vocabulary, not a second list of its own: a kind accepted here and unknown to
# the judge (`crates/cog-orchestrator/src/change_measure.rs`, `JUDGEABLE_KINDS`)
# is a row minted to sit `undecided` for as long as it lives -- it reports work
# as outstanding and no look at the tree can ever move it. `absent` and
# `missing` used to be written here and are not any more: the judge answers
# them with no predicate on purpose, because a check written as an absence means
# both "this must be gone" and "this search found nothing". The demand has a
# kind whose direction is written on it, `gone`; the two old names are a shape
# to rewrite rather than a check to file.
CHECK_KINDS = ("exists", "grep", "gone")

# The kinds this reader used to mint, kept named so a report still carrying one
# is refused as a criterion to rewrite rather than dying as an unknown kind.
RETIRED_CHECK_KINDS = ("absent", "missing")

# Every kind a `CHECK:` body is read as, the refused ones included. A line
# joining two findings with ` || ` is split only when every part parses as one
# of these, so the refused kinds have to be in here too -- otherwise a body whose
# second half is `absent …` would be handed back unsplit and refused as a whole,
# losing the first half's name to the same bucket.
PARSEABLE_CHECK_KINDS = CHECK_KINDS + RETIRED_CHECK_KINDS

# The separator this reader writes between a scope and its literal. It is the
# same character pair a rendering of a check carries, which is what makes it
# usable as the one mechanical mark of "this predicate is not a literal": a
# predicate containing it could not have been written by a reader naming a
# string to search for, it can only be the rest of a line that held more than
# one finding. `crates/x::y` and `Task::new` are ordinary literal contents and
# are untouched -- the spaces are part of the rule, not decoration.
SEPARATOR = " :: "

# The bodies that are not a check but a reader saying "there is no literal to
# point at". They are not one author's flourish: the corpus is written by many
# readers, and the same sentence came out as a dash, an em dash, or the word
# itself. Every one of them means the same thing, so they are one list rather
# than a shape each caller re-guesses -- the gate that audits the corpus and
# the intake that refuses new reports have to bless exactly the same set.
NO_CHECK_BODIES = ("", "-", "--", "—", "无", "无。")

# The other way it got written: `NOCHECK :: <reason>`, which carries a reason
# the dashes do not. Matched by prefix because the reason is free text.
NO_CHECK_PREFIX = "NOCHECK"


def is_no_check_mark(check: dict) -> bool:
    """Whether this parsed body declares "no machine check" instead of naming one.

    Read off the *kind*, which for a body with no space is the whole body: these
    marks are not checks with an empty literal, they are a sentence standing
    where a check would be. Asking the literal instead read `absent crates/x`
    as a mark too -- its literal is empty by construction, since the separator
    it never carried is what would have filled it -- and that hid a retired kind
    behind the wrong repair.
    """
    kind = check.get("kind", "")
    return (kind.upper().startswith(NO_CHECK_PREFIX)
            or kind.strip() in NO_CHECK_BODIES)


def _parse_check(body: str) -> dict:
    kind, _, rest = body.partition(" ")
    rest = rest.strip()
    if kind in ("exists", "missing"):
        # Written without a literal, kept with the key: a check is one shape
        # whichever kind it is, so no reader has to know which kinds carry the
        # field before it can ask for it.
        return {"kind": kind, "path": rest, "pattern": ""}
    if kind in ("grep", "absent", "gone"):
        scope, sep, literal = rest.partition("::")
        literal = literal.strip().strip("`").strip()
        return {"kind": kind, "pattern": literal,
                "path": scope.strip().strip("`").strip()}
    # A body this reader does not recognize is a *finding it cannot key*, not a
    # reason to take down every reader of the account. The words that land here
    # are shell commands (`bash scripts/x.sh`, `ls deploy/systemd`) and older
    # prose shapes: documents written before the closed set existed. Raising
    # here made one such line stop the whole fold -- and with it the drill, the
    # refresh and every other session's reading -- while naming neither the
    # document nor anything a reader could repair. The rest of the body rides
    # in `pattern` so each one keeps its own identity: two different commands
    # are two different findings, and collapsing them would report one refusal
    # for two documents.
    return {"kind": kind, "path": "", "pattern": body}


def _parse_checks(body: str) -> "list[dict]":
    """One `CHECK:` body into the checks it asks for -- possibly more than one.

    ` || ` is how an extraction report joins two findings on one line. Reading
    only the first separator merges the second finding -- its own
    `grep <path> :: <literal>` rendering included -- into the first one's
    literal, and no file contains that. The row then measures `Absent` for as
    long as it lives while the work it names is done, and a ledger that reports
    done work as outstanding is worse than one that reports nothing.

    The split fires only when *every* part parses as a check on its own, so a
    literal that legitimately contains ` || ` (`a || b` is a line of Rust) is
    left whole, and a body that is a shell command rather than checks is handed
    back unsplit for the caller to refuse -- guessing which half of a command
    was meant as the predicate is the same mistake in the other direction.
    """
    parts = [p.strip() for p in body.split(" || ")]
    if len(parts) > 1 and all(p.partition(" ")[0] in PARSEABLE_CHECK_KINDS for p in parts):
        return [_parse_check(p) for p in parts]
    return [_parse_check(body)]


def _unmeasured_reason(check: dict) -> "str | None":
    """Why a check names nothing the tree could be searched for, or None if it does.

    Four shapes, and the message has to say which one it is, because each needs
    a different rewrite:

    - The scope carries the separator: the finding was never split on ` :: `, so
      the whole line landed in the scope and the literal came out empty. That is
      checked first because the other shapes would otherwise swallow it -- a
      `missing` in this shape would be reported as "a retired kind" and the real
      fix (split the line) would never be named. A scope cannot legitimately hold
      the separator: it is the record's own split point.
    - A kind in `RETIRED_CHECK_KINDS` has no predicate at all -- the judge refuses
      it on purpose, so a row keyed on it could never leave `undecided`. The
      rewrite is to say which finding it was: `grep` when the thing must exist,
      `gone` when it must be gone.
    - The scope climbs out of the tree being measured (`..` as a whole part, or a
      leading `/`). The judge asks the tree whether it could hold the scope at
      all, and answers `scope_outside_tree` -- which is a property of the row, so
      no revision moves it and no pass ever closes it. Checked before `exists`,
      because that shape names a path and the early return below would otherwise
      wave it through as measurable by construction.
    - `exists` names a path, so it is measurable by construction.
    - A `grep`/`gone` whose predicate carries the separator is a rendering -- the
      rest of a line that held two findings -- and `git grep -F` would look for
      that rendering byte-exactly and find nothing.
    """
    kind = check["kind"]
    if SEPARATOR in check.get("path", ""):
        return ("这条 finding 没在 ` :: ` 上拆行 —— 整条落进了 scope、字面量是空的；"
                "先把它拆成 `grep <scope> :: <字面量>` 再声明")
    if kind in RETIRED_CHECK_KINDS:
        return (f"`{kind}` 既写过「这串必须消失」也写过「搜了一圈没有」，"
                "看树分不出是哪一个 —— 改写成 `grep`（要它存在）或 `gone`（要它消失）")
    if kind not in PARSEABLE_CHECK_KINDS and is_no_check_mark(check):
        # Not a forgotten command: this is how a report says "this finding has no
        # machine check". Reading it as an unknown kind put it in the same bucket
        # as a stray shell command, and the repair that bucket asks for ("rewrite
        # it into a check") is the one repair that cannot be made here -- there
        # is nothing to search for. 1411 of the corpus's `CHECK:` lines are
        # written this way, so the old message was telling a fifth of the corpus
        # to rewrite lines that already said exactly what they meant.
        return ("这一条明写了「没有机器判据」（`-`／`NOCHECK :: 理由` 这一族）：它不是"
                "一条写坏的判据，而是一句声明。所以它不会被量，也不会因为「量不出来」"
                "变成「还没落地」——缺判据本身要有人认领（补一条能问树的判据，"
                "或把它记成已知的一格空白）")
    if kind not in PARSEABLE_CHECK_KINDS:
        # The kind itself is the problem: it is a command or a sentence, and the
        # judge's closed set has no way to ask it. Named before the path and
        # literal shapes below because those all describe a check that *is* a
        # check -- this one has to be rewritten into one first, and a message
        # about its (empty) scope would send the reader to the wrong repair.
        return (f"`{kind}` 不是判官认得的检查种类，这一行是一条命令或一句说明，"
                "不是判据 —— 判定器的闭集只有 exists / grep / gone；"
                "改成 `grep <scope> :: <字面量>`（要它存在）、`gone <scope> :: <字面量>`"
                "（要它消失）、`exists <path>`，或确实只能跑一次才答得了时写成 `-`")
    path = check.get("path", "")
    if path.startswith("/") or ".." in path.split("/"):
        return ("scope 指着被量的这棵树之外（以 `/` 起头，或含 `..` 成分）—— "
                "判定器对它永远回 scope_outside_tree，行永远停在 undecided；"
                "这类身份不属于这本账，要量它得另找一棵树（把这行收进来会让"
                "整次刷新停在进料口）")
    if kind == "exists":
        return None
    if kind == "gone" and not check.get("pattern") and not check.get("path"):
        return "`gone` 既没点名路径也没点名字面量，说不清要什么消失"
    if SEPARATOR in check.get("pattern", ""):
        return "字面量里带着检查自己的分隔符，那是一条渲染、不是一个可搜的字面量"
    return None


class Direction:
    """Reads a retired-kind check's direction off the record, not off the file.

    `absent` and `missing` are retired as criteria because one name was written
    both for "this has to go" and for "I searched and found nothing", and no look
    at the tree tells the two apart. But that is a statement about the *name*, not
    about any one row: a row already says which of the two it is, in two things
    that are on record -- the verdict its reading wrote down, and whether the
    literal was in the tree when it was read. A reader who agreed with its own
    verdict stays right; one who demanded absence of something that was never
    there, or presence of something that is already gone, contradicts itself, and
    that contradiction is what picks the reading.

    The tree is asked as of a *fixed* revision, never as of "now", and that is
    the whole reason this is a class with a rev on it. The verdict here is the
    one the reading recorded and never moves again; the tree does. Re-deriving
    against today's tree would flip a row the moment its own work landed -- a
    `grep` for an artifact nobody built becomes a demand that the artifact be
    gone, as soon as somebody builds it -- and the account would then hold two
    identities for one claim, one of which can never be finished. So the
    revision is an input, named by the caller, and it is the revision the
    direction was first decided at.

    The predicates are the judge's, copied rather than re-decided: `could_hold`
    and `holds` are what answers the same question in the platform
    (`crates/cog-orchestrator/src/change_measure.rs`), and a second reading of
    "is this literal in this scope" would be a second answer to the question the
    account already answers. Word boundaries in particular: without them a
    demand for a table that was never created reads as landed because another
    table's name begins with it.
    """

    def __init__(self, repo: str, rev: str):
        self.repo = repo
        self.rev = rev
        self._top: "set[str] | None" = None
        self._present: "dict[tuple[str, str], bool | None]" = {}
        self.unresolved: "list[tuple[str, str]]" = []
        self.disagreements: "list[dict]" = []

    def _git(self, *args: str) -> "subprocess.CompletedProcess":
        return subprocess.run(("git", "-C", self.repo, *args),
                              capture_output=True, text=True, errors="replace",
                              check=False)

    def _top_level(self) -> "set[str]":
        if self._top is None:
            self._top = set(self._git("ls-tree", "--name-only", self.rev).stdout.split())
        return self._top

    def could_hold(self, scope: str) -> bool:
        """Whether this tree could hold a path under `scope` at all.

        A scope naming a location the project does not have at its top level is
        not a check that came back empty; it is a check about some other tree --
        a sibling repository, or a path on somebody's machine. An empty listing
        reads the same for both, and only one of them means "not landed yet".
        """
        s = scope.strip().strip("`").strip()
        if s.startswith("./"):
            s = s[2:]
        if s in ("", "."):
            return True
        if s.startswith("/"):
            return False
        return s.split("/")[0] in self._top_level()

    def present(self, scope: str, literal: str) -> "bool | None":
        """Whether the tree holds `literal` under `scope`; None if it cannot say."""
        key = (scope, literal)
        if key in self._present:
            return self._present[key]
        answer: "bool | None"
        if not self.could_hold(scope):
            answer = None
        elif not literal:
            s = scope.strip().strip("`").strip()
            answer = bool(self._git("ls-tree", "--name-only", self.rev, "--", s).stdout.strip())
        else:
            args = ["grep", "-q", "-F"]
            if _needs_word_boundaries(literal):
                args.append("-w")
            args += ["-e", literal, self.rev]
            s = scope.strip().strip("`").strip()
            if s and s != ".":
                args += ["--", s]
            r = self._git(*args)
            answer = True if r.returncode == 0 else (False if r.returncode == 1 else None)
        self._present[key] = answer
        return answer

    def resolve(self, check: dict, verdict: "str | None", live) -> "dict | None":
        """A retired-kind check on a kind that has a predicate, or None.

        None means this one still cannot be keyed -- the scope is not a place
        this tree can answer for, or the literal is a rendering rather than a
        search string -- and it keeps the refusal it already had. The three
        shapes are handled in the order they have to be: a predicate that is
        still holding the separator is a line that was never split, and the two
        fields have to come apart before either can be looked at.
        """
        if check["kind"] not in RETIRED_CHECK_KINDS:
            # Declined for a reason other than a retired kind -- a finding that
            # never split on the separator, a literal that still carries one, a
            # `gone` naming nothing. Those are refused for a reason this class
            # knows nothing about, and re-aiming one here would mint exactly the
            # unmeasurable row the refusal existed to prevent. Only a retired
            # kind is this class's to fix; everything else keeps its refusal.
            return None
        scope = check.get("path", "")
        if SEPARATOR in scope:
            scope, _, literal = scope.partition(SEPARATOR)
            scope, literal = scope.strip(), literal.strip()
        else:
            literal = check.get("pattern", "")
        if SEPARATOR in literal:
            return None
        # A path with no literal is the other form: the demand is about the path
        # itself, and it is answered by `exists`/`gone` rather than by a search.
        if not literal and not self.could_hold(scope):
            return None
        present = self.present(scope, literal)
        if present is None:
            self.unresolved.append((scope, literal))
            return None
        # The reading agrees with itself exactly when its verdict and the tree
        # say the same thing about presence: landed-and-there, or unfinished-and-
        # not-yet-there.
        wants_present = (verdict == "landed") == present
        if not literal:
            # Same shape as the literal branch below, empty literal included.
            return {"kind": "exists" if wants_present else "gone",
                    "path": scope, "pattern": ""}
        kind = "grep" if wants_present else "gone"
        # A claim's direction is fixed once, and the account is where it is fixed.
        # Deriving a second, opposite kind for an artifact the account already
        # tracks would mint a twin: two identities for one claim, and the twin
        # can never be finished, because the artifact is already the way the
        # first one wanted it. So the account's own kind wins and the row is
        # reported instead of silently re-aimed -- a row whose direction the
        # account got wrong is a real finding, and it would be lost if this
        # quietly overrode it.
        existing = live.get((scope, literal)) if live else None
        if existing and kind not in existing:
            self.disagreements.append({"scope": scope, "literal": literal,
                                       "derived": kind, "account": sorted(existing)})
            return {"kind": sorted(existing)[0], "path": scope, "pattern": literal}
        return {"kind": kind, "path": scope, "pattern": literal}


def _needs_word_boundaries(literal: str) -> bool:
    """Whether a literal is matched at word boundaries at its ends.

    True when both edges are word characters -- the alphabet an identifier is
    written in. The edges decide rather than the whole literal: a declaration is
    often a fragment of source, and it is the trailing identifier running into a
    longer one that turns a check about an artifact nobody built into a landed
    one. A literal whose edge is punctuation stops mid-token on purpose (a call's
    `foo(` is followed by its argument), so it keeps the plain fixed-string
    search.
    """
    def is_word(c: str) -> bool:
        return c.isascii() and (c.isalnum() or c == "_")
    return bool(literal) and is_word(literal[0]) and is_word(literal[-1])


def resolve_directions(doc: dict, doc_verdict, direction, live) -> int:
    """Rewrite one document's refused retired-kind checks onto judgeable kinds.

    The refused check rides its own claim, appended after the claim whose verdict
    governs it, so the verdict is read back off that claim rather than off the
    document: a document that lists T1 landed and T3 unfinished is two statements
    and the document-level verdict cannot hold both. A check whose direction can
    still not be read is left where it is, with the reason it already carries.
    """
    resolved = 0
    kept: "list[dict]" = []
    for i, claim in enumerate(doc["claims"]):
        refused = claim.get("declined")
        if refused is None:
            kept.append(claim)
            continue
        origin = claim.get("origin")
        verdict = (origin.get("verdict") if origin else None) or doc_verdict
        fixed = direction.resolve(refused, verdict, live) if direction else None
        if fixed is None:
            kept.append(claim)
            continue
        if origin is not None:
            origin["checks"].append(fixed)
        else:
            claim["checks"] = [fixed]
            kept.append(claim)
        resolved += 1
    doc["claims"] = kept
    return resolved


def parse_verification(text: str) -> "OrderedDict[str, dict]":
    """One record per document: the independent verdict and the basis for it.

    `依据` and `建议绊线` are free text and may wrap, so a field runs until the
    next known field name starts a line.
    """
    fields = ("独立重述", "判定", "依据", "与上轮冲突", "建议绊线")
    out: "OrderedDict[str, dict]" = OrderedDict()
    cur = None
    key = None
    for raw in text.splitlines():
        line = raw.rstrip()
        if line.startswith("==="):
            name = line[3:].strip().strip("`").strip()
            cur = {"doc": name, "verdict": None, "basis": "", "conflict": "",
                   "tripwire": ""}
            out[name] = cur
            key = None
            continue
        if cur is None:
            continue
        # A writer may qualify the field name before its colon -- `依据（实现已从
        # 文档所述 X 迁到 Y）:`. Requiring the colon immediately after the name
        # used to drop the whole field *and* every continuation line under it, so
        # the document read as never verified. Keep the qualifier: it is part of
        # the basis.
        head = re.match(r"^\s*(?P<k>" + "|".join(fields)
                        + r")\s*(?P<note>[（(][^）)\n]*[）)])?\s*[:：]\s*(?P<v>.*)$",
                        line)
        if head:
            key = head.group("k")
            value = ((head.group("note") or "") + " "
                     + head.group("v")).strip()
            if key == "判定":
                cur["verdict"] = verify_verdict(value)
                cur["verdict_raw"] = value
            elif key == "独立重述":
                cur["restated"] = value
            elif key == "依据":
                cur["basis"] = value
            elif key == "与上轮冲突":
                cur["conflict"] = value
            elif key == "建议绊线":
                cur["tripwire"] = value
            continue
        if key in ("依据", "建议绊线", "与上轮冲突", "独立重述"):
            slot = {"依据": "basis", "建议绊线": "tripwire",
                    "与上轮冲突": "conflict", "独立重述": "restated"}[key]
            cur[slot] = (cur.get(slot, "") + " " + line.strip()).strip()
    return out


def state_for(states: list[str]) -> str:
    for s in STATE_ORDER:
        if s in states:
            return s
    return "undecided"


def load_candidate_ids(path: "Path | None") -> "set[str] | None":
    """The identities the fourth leg currently measures present in the tree.

    A promotion is a judgement made at a moment, and the moment has to still
    hold: if the artifact was rolled back after somebody answered "it is there",
    the answer must stop applying, or the ledger reports work that no longer
    exists. Nothing in the answers file itself can express that, because the file
    does not know what today's tree looks like -- this table does. Re-gating on
    it is what keeps the ledger a reading of the tree rather than a log of
    decisions.

    Returns None when no table was given, meaning "do not re-gate" -- for folding
    an old tree where there is nothing current to re-gate against.
    """
    if not path:
        return None
    out: set[str] = set()
    for raw in Path(path).read_text(encoding="utf-8").splitlines():
        line = raw.split("#", 1)[0].strip()
        if line:
            out.add(line.split("\t")[0].strip())
    return out


def build(changes: "OrderedDict[str, dict]", docs, verify, repairs=None,
          promotions=None, candidates=None, direction=None, live=None) -> dict:
    """Fold per-document records into per-change records.

    `direction` reads the direction of the checks whose kind was retired, and
    `live` is the account's own kind per (scope, literal) -- the account is where
    a direction is fixed once it is fixed, so a derivation that disagrees with it
    is a finding and not an override. With no `direction` there is no revision to
    read the tree at, and those checks keep their refusal.
    """
    repairs = repairs or {}
    promotions = promotions or {}
    used_repairs: set[str] = set()
    used_promotions: set[str] = set()
    promoted: list[dict] = []
    held_by_conflict: list[str] = []
    expired: list[str] = []
    unchecked_claims: list[dict] = []
    declined: list[dict] = []
    for name, d in docs.items():
        v = verify.get(name) or {}
        # A verification report supersedes the extraction verdict: it was made by
        # reading the code as well as the document, and it may contradict the
        # extraction on purpose. That contradiction is kept, not reconciled.
        # `v` present but verdict None means the report was read and its verdict
        # was not in the vocabulary -- that is undecided, not "fall back to the
        # extractor", because the verifier did look and the extractor did not.
        doc_verdict = v.get("verdict") if v else d["verdict"]
        base = {
            "doc": name,
            "priority": d.get("priority") or DEFAULT_BAND,
            "extraction": d["verdict"],
            "basis": v.get("basis", ""),
            "conflict": v.get("conflict", ""),
            "tripwire": v.get("tripwire", ""),
            "restated": v.get("restated", ""),
        }
        # Before the refusals are collected and before the early exit below: a
        # refused check that can be re-keyed becomes an ordinary check of the
        # claim that asked for it, and from here on nothing downstream has to
        # know it was ever spelled otherwise. Doing it later would leave the
        # resolved check out of `checked`, which is the difference between a row
        # and a document that reads as asking for nothing.
        if direction:
            resolve_directions(d, doc_verdict, direction, live)
        # Collected before the early exit below, not after it. A document whose
        # every check is a spelling this reader refuses has no checked claim at
        # all, so it leaves through the same door a document that asks for
        # nothing uses -- taking its identities with it. Those are exactly the
        # documents a replay has to be able to name, because their rows can
        # never appear in this reader's output and are, without this list,
        # indistinguishable from rows the fold lost.
        for claim in d["claims"]:
            refused = claim.get("declined")
            if refused is None:
                continue
            kind, scope, literal = declaration_parts(change_key(refused))
            declined.append(dict(base, kind=kind, scope=scope, literal=literal))
        checked = [c for c in d["claims"] if c["checks"]]
        if not checked:
            changes.setdefault("__no_requirement__", []).append(
                dict(base, verdict=doc_verdict))
            continue
        # A document that asks the tree for several things and can name a
        # literal for only some of them used to lose the rest *here*: the fold
        # walked `checked` and never mentioned the others, so a document making
        # nine requirements could add two rows and read as fully accounted for.
        # An unchecked claim cannot be folded -- a change's identity *is* its
        # check -- but it is still a requirement, so it is recorded apart
        # instead of dropped. New documents are exactly the ones that land in
        # this shape (a requirement that has no artifact yet can have no
        # literal), which is what makes the drop so costly: it eats the thing
        # the intake is for.
        for claim in d["claims"]:
            if not claim["checks"]:
                unchecked_claims.append(
                    dict(base, claim=claim["text"],
                         verdict=claim.get("verdict") or doc_verdict))
        for claim in checked:
            # A claim's own verdict beats the document's. Both readings are of
            # the same document, but only one of them is at the granularity of
            # the thing being tracked: `T1 未落` and `T10 已落` in one file are
            # two changes, and the document-level verdict cannot hold both.
            # Which question the verdict answers. A `V:` written after a CLAIM
            # judges *this* artifact; anything else (the document's `VERDICT:`,
            # and every verification report, which only ever judges the document)
            # is a statement about the whole document that happens to be recorded
            # on each of its rows. The two are not interchangeable evidence: a
            # document-level `partial` says nothing about whether the artifact
            # one row names is present, and reading it as if it did is how a row
            # whose file is plainly in the tree still displays as outstanding.
            # The band follows the same rule as the verdict: a claim's own answer
            # beats the block's. A row's band is the highest of its sources', so
            # a claim that names a band lifts only the rows it minted -- the
            # others keep the block's answer, and a block that said nothing keeps
            # `unstated`, which is a fact about the documents rather than a gap
            # in this reader.
            entry = dict(base, verdict=claim.get("verdict") or doc_verdict,
                         level="claim" if claim.get("verdict") else "doc",
                         priority=claim.get("priority") or base["priority"])
            for check in claim["checks"]:
                key = change_key(check)
                rep = repairs.get(key)
                if rep:
                    used_repairs.add(key)
                    check = parse_identity(rep["to"])
                    key = rep["to"]
                    # Bind the repair to this check only: a second check in the
                    # same claim must not inherit the first one's annotation.
                    src = dict(entry, repair=f"{rep['kind']}: {rep['reason']}")
                    # `tightened` says the old check could prove nothing -- which
                    # also voids a verdict written *against that check*. The
                    # reader looked, but at an artifact the literal could never
                    # name, so that reading is not evidence about this one. Fall
                    # back to the document-level reading; the row is then judged
                    # again by the ordinary path, since only a document-level
                    # verdict is allowed to become a promotion candidate.
                    # `drifted` must NOT do this: there the artifact did exist
                    # under the old spelling when it was read, so the reading
                    # stands and only the pointer moves.
                    if rep["kind"] == "tightened" and entry.get("level") == "claim":
                        src["voided"] = entry["verdict"]
                        src["verdict"] = doc_verdict
                        src["level"] = "doc"
                else:
                    src = entry
                # The claim text is the change's own words, and it is written
                # twice on purpose: whole into `assertion`, truncated into
                # `title`. The two columns are different fields -- the identity
                # says where to look, and these say what is wanted there -- and a
                # row that carries only a truncated title loses the rest of the
                # sentence it was asked to satisfy. The first claim to mint a key
                # owns both, the same rule the title already followed.
                rec = changes.setdefault(key, {
                    "id": key, "check": check, "sources": [],
                    "title": claim["text"][:160],
                    "assertion": claim["text"],
                })
                rec["sources"].append(src)

    # A repair that matched nothing is a silent no-op, and a silent no-op here
    # reads exactly like "the artifact is fine". Fail instead, naming them.
    stale = sorted(set(repairs) - used_repairs)
    if stale:
        raise SystemExit("repairs matched no check (identity moved?):\n  "
                         + "\n  ".join(stale))

    out = []
    for key, rec in changes.items():
        if key == "__no_requirement__":
            continue
        # Prefer the verifier's own restatement over the extractor's claim text:
        # it was written after reading the code, so it is the better title.
        for s in rec["sources"]:
            if s.get("restated"):
                rec["title"] = s["restated"][:240]
                break
        states = [s["verdict"] or "undecided" for s in rec["sources"]]
        state = state_for([{"landed": "landed", "partial": "partial",
                            "pending": "pending", "unlanded": "pending",
                            "undecided": "undecided"}.get(s, "undecided")
                           for s in states])
        distinct = {s for s in states if s != "undecided"}
        if len(distinct) > 1:
            state = "conflict"
        prom = promotions.get(key)
        if prom:
            used_promotions.add(key)
            if candidates is not None and key not in candidates:
                # The row is not among the identities measured present today.
                # Reported, not errored: the answer matched a change, this is a
                # different event from a table built against another ledger.
                expired.append(key)
            elif state == "conflict":
                # Kept as it is, and named below: a measurement is not a vote
                # between two readers.
                held_by_conflict.append(key)
            elif state != "landed":
                rec["promoted"] = {
                    "was": state,
                    "class": prom["class"],
                    "as_of": prom["as_of"],
                    "note": prom["note"],
                    # Every verdict the measurement overrode, so the promotion
                    # can be argued with instead of just believed.
                    "overrode": {s["doc"]: (s["verdict"] or "undecided")
                                 for s in rec["sources"]},
                }
                promoted.append(rec["promoted"] | {"id": key, "was": state})
                state = "landed"
        rec["state"] = state
        rec["sources"] = sorted(rec["sources"], key=lambda s: s["doc"])
        out.append(rec)
    # Same reasoning as the repairs above: a promotion that matched nothing is a
    # silent no-op, and a silent no-op reads exactly like "the measurement was
    # taken". Fail instead, naming them -- it means the promotions table was
    # rebuilt against a different ledger than the one being folded. This check
    # runs *after* the fold: an answer is marked used in the same loop that
    # applies it, so asking earlier measured an always-empty set.
    stale_p = sorted(set(promotions) - used_promotions)
    if stale_p:
        raise SystemExit("promotions matched no change (different ledger?):\n  "
                         + "\n  ".join(stale_p))
    rank = {"conflict": 0, "pending": 1, "partial": 2, "undecided": 3, "landed": 4}
    out.sort(key=lambda r: (rank[r["state"]], -len(r["sources"]), r["id"]))
    return {"changes": out,
            "no_requirement": changes.get("__no_requirement__", []),
            "unchecked_claims": unchecked_claims,
            "declined": declined,
            "promoted": promoted,
            "held_by_conflict": held_by_conflict,
            "expired": expired}


def declaration_parts(identity: str) -> "tuple[str, str, str]":
    """A change's identity as the three parts the intake stores it in.

    Taken back out of the identity with `parse_identity` rather than off the
    `check` dict, so the parts and the key are one spelling: the fold merged
    these rows on `change_key`, and a declaration built by a second reading of
    the same check could file the document against a neighbour of the row the
    fold produced.

    `exists` and `missing` name a path and no literal, so their third part is
    empty -- the identity carries the distinction, and inventing a literal for
    them would give the same artifact two identities, one of which no check
    would ever evaluate. `gone` names a path alone when the demand is that the
    path itself be gone, so its third part is empty in that form and carries the
    literal in the other.
    """
    chk = parse_identity(identity)
    if chk["kind"] in ("exists", "missing"):
        return chk["kind"], chk["path"], ""
    return chk["kind"], chk.get("path", ""), chk.get("pattern", "")


def load_live_kinds(path: "Path | None") -> dict:
    """The account's own kind per (scope, literal), for the rows still in force.

    Read to *ask* rather than to copy. A direction, once the account holds it, is
    the account's: re-deriving an opposite one for the same artifact would store a
    second identity for one claim, and the twin can never be completed because the
    artifact is already the way the first one asked for it. What this gives the
    caller is the ability to notice the disagreement instead of causing it.
    """
    out: "dict[tuple[str, str], set[str]]" = {}
    if not path:
        return out
    for line in path.read_text(encoding="utf-8").splitlines():
        if not line.strip() or line.startswith("#"):
            continue
        parts = line.split("\t")
        # Four columns, or more: the same file carries the band and the citing
        # documents when the caller asked for them, and this reader wants the
        # first four either way. Refusing the wider rows would be the quiet kind
        # of wrong -- the account would come back holding no direction at all,
        # and the fold would then derive directions it cannot see are already
        # taken, which is the one thing this reader exists to prevent. It has
        # happened once already: a six-column read made every row fall out here
        # and nothing said so, because "no direction recorded" and "every row
        # skipped" are the same empty answer.
        if len(parts) < 4:
            continue
        kind, scope, literal, state = parts[:4]
        if state == "retired":
            continue
        out.setdefault((scope, literal), set()).add(kind)
    return out


def apply_account_states(ledger: dict, path: Path, with_priority: bool = False,
                         with_sources: bool = False, with_block: bool = False,
                         with_origin: bool = False) -> dict:
    """Set each change's state from the account, and report both directions.

    The account owns the state -- a measurement writes it and nothing else does
    -- so the projection reads it here instead of computing a second answer of
    its own. Both directions are reported because they mean different things: an
    identity the projection has and the account does not is a change nobody told
    the account about, while one the account has and the projection does not is a
    change the corpus no longer carries. Silent either way, both read as
    agreement, which is the one thing they are not.

    A change with no account row keeps the state the fold computed. That is not a
    quiet fallback to the old behaviour: with no row there is nothing to read.
    But it is exactly the case the counts below exist to make loud, so it cannot
    pass for the new one.

    `with_priority` reads the row's fifth column, the band the declaring document
    states. It is asked for by name rather than inferred from the row's width
    because the fifth column is the first-seen revision under `--revs`: a reader
    that took whatever sat in that position would write a revision number into a
    priority and call it a band. When it is off, no row is marked and the run
    says so -- that is not the same as "no row is high priority", and the whole
    reason the band is carried per row instead of computed is that those two must
    not be able to look alike.
    """
    states: "dict[str, str]" = {}
    bands: "dict[str, str]" = {}
    sources: "dict[str, list[str]]" = {}
    faces: "dict[str, str]" = {}
    origins: "dict[str, str]" = {}
    # Where the optional columns sit is fixed by the reading tool, not by this
    # one: `--sources` is appended before `--priority`, so with both asked for
    # the documents arrive fifth and the band sixth. Reading a position by its
    # meaning rather than by the flag that produced it is how a revision number
    # once landed in a band.
    src_at = 4 if with_sources else None
    pr_at = 4 + (1 if with_sources else 0) if with_priority else None
    # The face follows the band and the origin follows the face, each appended by
    # the reading tool in that order, so a position is the sum of the flags
    # before it rather than a constant.
    blk_at = 4 + (1 if with_sources else 0) + (1 if with_priority else 0) if with_block else None
    org_at = (4 + (1 if with_sources else 0) + (1 if with_priority else 0)
              + (1 if with_block else 0) if with_origin else None)
    width = (4 + (1 if with_sources else 0) + (1 if with_priority else 0)
             + (1 if with_block else 0) + (1 if with_origin else 0))
    for lineno, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        if not line.strip() or line.startswith("#"):
            continue
        parts = line.split("\t")
        if len(parts) != width:
            wanted = "kind/scope/literal/state"
            if with_sources:
                wanted += "/sources"
            if with_priority:
                wanted += "/priority"
            if with_block:
                wanted += "/block"
            if with_origin:
                wanted += "/origin"
            raise SystemExit(
                f"{path}:{lineno}: an account row is {wanted}, "
                f"got {len(parts)} field(s)"
            )
        kind, scope, literal, state = parts[:4]
        if pr_at is not None and parts[pr_at] not in BANDS:
            # Refused rather than carried: a band this reader does not know would
            # land in the yaml as an extra census bucket, and a stray value that
            # counts as itself is indistinguishable from a band someone added on
            # purpose. The rows come from another tool, so this is the one place
            # the closed set can be checked before it is spent.
            raise SystemExit(
                f"{path}:{lineno}: priority is one of {' '.join(BANDS)} -- "
                f"got {parts[pr_at]!r}"
            )
        # Re-spelled through `change_key`, not joined by hand: the account keys a
        # row on the three parts and separators them with colons, which leaves a
        # trailing one for the literalless kinds while this ledger's key does not.
        # Joining them straight would turn that one difference into every
        # `exists` and `missing` change looking like one the account never had.
        key = change_key({"kind": kind, "path": scope, "pattern": literal})
        states[key] = state
        if pr_at is not None:
            bands[key] = parts[pr_at]
        if src_at is not None:
            docs = json.loads(parts[src_at] or "[]")
            sources[key] = [d for d in docs if isinstance(d, str)]
        if blk_at is not None:
            face = (parts[blk_at] or "").strip().lower() or "none"
            if not FACE_SHAPE.match(face):
                # A value the account could not have folded, so this is a
                # column that drifted rather than a face nobody declared. It is
                # refused by shape, not by membership: a name the account has
                # never carried is a face it just gained.
                raise SystemExit(
                    f"{path}:{lineno}: block is a lowercase ascii face name "
                    f"(a-z, 0-9, _) -- got {parts[blk_at]!r}"
                )
            faces[key] = face
        if org_at is not None:
            # Bucketed here rather than carried raw into the yaml: the account
            # spells the measurer's five answers, and a reader asking "how much
            # of this is new" should not have to know that `absent` means new.
            # Refused, not defaulted, on an unknown value.
            try:
                origins[key] = landed_origin(parts[org_at])
            except ValueError as e:
                raise SystemExit(f"{path}:{lineno}: {e}")

    overridden = 0
    missing_from_account: "list[str]" = []
    census = {b: 0 for b in BANDS}
    for c in ledger["changes"]:
        if with_origin:
            # Written for every row, not only the landed ones: a grid where the
            # key is sometimes absent makes "no parent reading" and "not a
            # landing" one shape for a reader that selects by key.
            c["landed_origin"] = origins.get(c["id"], "unmeasured")
        state = states.get(c["id"])
        if state is None:
            missing_from_account.append(c["id"])
            # No account row and no band read is one state of affairs, not two:
            # nothing has said a band for this change, which is what `unstated`
            # spells. Writing it here keeps the yaml a grid -- a reader that
            # selects rows by band would otherwise have to know that a missing
            # key means the same thing as one of the values.
            if with_priority:
                c["priority"] = DEFAULT_BAND
                census[DEFAULT_BAND] += 1
            continue
        c["state"] = state
        if with_priority:
            c["priority"] = bands[c["id"]]
            census[bands[c["id"]]] = census.get(bands[c["id"]], 0) + 1
        overridden += 1
    ledger_ids = {c["id"] for c in ledger["changes"]}
    # The census above counts the rows this projection carries; this one counts
    # the account, which is the population the band question is about. They are
    # not the same number and cannot be made to be: the account holds rows whose
    # declaring document the corpus does not carry (the principle ledger mints
    # one per outstanding principle, the dependency table one per edge), and a
    # fold that only counted its own rows would print a total that reads as
    # "this is the whole backlog" while the platform holds more than twice it.
    # Nothing here decides which is right -- the two are printed side by side.
    account_census = {b: {s: 0 for s in STATE_ORDER} for b in BANDS}
    unknown_states: "list[str]" = []
    for key, state in states.items():
        if state not in STATE_ORDER:
            # Not dropped and not bucketed: an account state this reader does not
            # know would otherwise disappear from a total that still claims to be
            # the whole, and a total short by a few is read as complete.
            unknown_states.append(f"{key} -> {state}")
            continue
        b = bands.get(key, DEFAULT_BAND) if with_priority else DEFAULT_BAND
        account_census[b][state] += 1
    # Who the rows this file does not carry belong to. The count alone answers
    # "how many" and leaves the reader unable to act on it: a gap of two
    # thousand is a different problem when it is one generator minting them than
    # when it is two hundred authors asking. Counted per identity, and an
    # identity that several documents ask for counts under each of them -- so
    # the numbers say "how many rows this document is one of the askers for",
    # which is the question a reader acts on, and they do not sum to the gap.
    absent = sorted(set(states) - ledger_ids)
    absent_sources: "dict[str, int]" = {}
    for key in absent:
        for doc in set(sources.get(key, [])):
            absent_sources[doc] = absent_sources.get(doc, 0) + 1
    # Who asks for work without saying how urgent it is. The band cannot be
    # computed -- nothing in the tree says whether one change matters more than
    # another -- so the only way this population shrinks is the asking document
    # stating one. That makes "which documents never state a band" the actionable
    # question, and it is answerable from the same two columns the band and the
    # sources already occupy. Only rows still owed are counted: a landed row's
    # missing band costs nothing, and counting it would inflate the list of
    # documents to go and ask.
    unstated_sources: "dict[str, list[int]]" = {}
    if with_sources and with_priority:
        for key, state in states.items():
            if state in ("landed", "retired") or state not in STATE_ORDER:
                continue
            stated = bands.get(key, DEFAULT_BAND) != DEFAULT_BAND
            for doc in set(sources.get(key, [])):
                cell = unstated_sources.setdefault(doc, [0, 0])
                cell[1 if stated else 0] += 1
    # Which face the owed rows belong to. Counted over the same population the
    # band leverage is counted over -- the rows still owed -- because a face on a
    # landed row describes where that work was, not what is holding the queue.
    # The set is measured from the rows, not carried here: a face declared after
    # this was written is a bucket the moment its first row arrives. `none` is
    # always printed, because a zero there is a reading -- every row filed under
    # a face -- rather than the absence of one.
    owed_by_face = {}
    if with_block:
        for key, state in states.items():
            if state in ("landed", "retired") or state not in STATE_ORDER:
                continue
            face = faces.get(key, "none")
            owed_by_face[face] = owed_by_face.get(face, 0) + 1
        owed_by_face.setdefault("none", 0)
    # How many of the account's landings brought the artifact and how many found
    # it already there. Counted over the account rather than this file's rows for
    # the same reason the band census is: the question is what the account's
    # `landed` rows are made of, and a fold that only counted its own rows would
    # print a total short by the rows the corpus no longer carries. Only landed
    # rows answer it -- a pending row's parent reading says nothing about a
    # landing that has not happened.
    landed_origins = {k: 0 for k in LANDED_ORIGINS}
    if with_origin:
        for key, state in states.items():
            if state != "landed":
                continue
            landed_origins[origins.get(key, "unmeasured")] += 1
    return {
        "block_read": with_block,
        "owed_by_face": owed_by_face,
        "account_rows": len(states),
        "overridden": overridden,
        "missing_from_account": missing_from_account,
        "absent_from_ledger": absent,
        "sources_read": with_sources,
        "absent_sources": sorted(absent_sources.items(), key=lambda kv: (-kv[1], kv[0])),
        "unstated_sources": sorted(
            ((doc, n_unstated, n_stated) for doc, (n_unstated, n_stated)
             in unstated_sources.items() if n_unstated),
            key=lambda t: (-t[1], t[0])),
        "priority_read": with_priority,
        "origin_read": with_origin,
        "landed_origins": landed_origins,
        "census": census,
        "account_census": account_census,
        "unknown_states": unknown_states,
    }


def face_census(account: dict) -> "str | None":
    """How the owed set splits across the faces, and what that split does not do.

    A face says which part of the program a change belongs to. It is not one of
    the keys the account orders by, so a face holding most of the queue is a
    statement about where the work sits -- not a statement that those rows are
    dealt with first. The line has to say both: printed alone, "principles 1981"
    invites the reading that the queue is being worked face by face, which is the
    same mistake as reading a band count as an order.

    None when the face column was not read: every row would fall into `none`,
    which is a real answer for an account nobody asked about a face and a false
    one for an account that was never opened.
    """
    if not account.get("block_read"):
        return None
    counts = account.get("owed_by_face") or {}
    if not counts:
        return None
    owed = sum(counts.values())
    if not owed:
        return None
    order = sorted(counts, key=lambda b: (b == "none", -counts[b], b))
    shown = "、".join(f"{b} {counts[b]}" for b in order)
    top = order[0]
    return (f"{shown}（合计 {owed}）——取行键不含这一维：它把欠账分组，"
            f"不给欠账排队；最大的那一组是 {top}，占 {counts[top] * 100.0 / owed:.1f}%")


def unbanded_askers(account: dict, top: int = 3) -> "str | None":
    """The documents that ask for owed work without ever stating a band.

    The band is never computed -- a document saying how urgent something is is
    the only thing that can set one -- so a population of unstated rows shrinks
    exactly when the documents asking for them start saying. That makes this
    the actionable form of the census: not "2193 rows have no band", which
    nobody can act on, but "these three documents ask for this many and have
    said nothing".

    None when the sources or the band were not read, for the same reason the
    gap breakdown is empty then: a list of askers invented from an unread
    account would name innocent documents.
    """
    if not account.get("sources_read") or not account.get("priority_read"):
        return None
    named = account.get("unstated_sources") or []
    if not named:
        return None
    shown = "、".join(
        f"`{doc}` {n} 条" + (f"（其中 {s} 条说过档）" if s else "")
        for doc, n, s in named[:top])
    rest = len(named) - top
    if rest > 0:
        shown += f"、其余 {rest} 篇"
    return shown


def band_leverage(account: dict) -> "tuple[str, int, int]":
    """How much of the owed population the band actually orders.

    The order is (something blocking) then band then rotation, so a band only
    does work on the rows that carry one. Reading the census as a whole answers
    "how many rows are in P0", which is a count of declarations and says nothing
    about whether the population is ordered at all: on 2026-10-21 the owed set
    was 2196 rows with two of them banded, and both readings printed the same
    two beside a total that looked sorted.

    So the leverage is owed rows with a stated band over owed rows, and the
    verdict is a closed three-way word rather than a percentage alone, because
    "0%" and "49%" are the same story (nothing is prioritised) while "49%" and
    "51%" are not:

    * `unstated` -- nothing owed carries a band; the band term orders nothing.
    * `thin` -- some do, fewer than half; the band orders a minority and the
      rest fall through to rotation.
    * `banded` -- at least half do.

    Returns (verdict, banded, owed). Callers print all three; a verdict without
    its two counts cannot be told apart from the same verdict on a different
    population.
    """
    if not account.get("priority_read"):
        return ("unstated", 0, 0)
    cen = account["account_census"]
    owed = 0
    banded = 0
    for band in BANDS:
        for state, n in cen[band].items():
            if state in ("landed", "retired"):
                continue
            owed += n
            if band != DEFAULT_BAND:
                banded += n
    if owed == 0:
        return ("banded", 0, 0)
    if banded == 0:
        return ("unstated", 0, owed)
    if banded * 2 < owed:
        return ("thin", banded, owed)
    return ("banded", banded, owed)


def unnamed_population(account: dict, top: int = 3) -> str:
    """Who the rows the projection does not carry belong to, or nothing.

    The gap beside it is a number; a number nobody can act on is read as a
    lump. A generator minting two thousand rows and two hundred documents
    asking for twenty are the same total and different work, and only the
    names tell them apart.

    Empty when the sources were not read, and that is a real answer: printing
    a breakdown of a population nobody looked at would put named askers on a
    gap that has none. It is the same rule the band line follows for a run
    that did not read the band.
    """
    if not account.get("sources_read"):
        return ""
    named = account.get("absent_sources") or []
    if not named:
        return ""
    shown = "、".join(f"`{doc}` {n} 条" for doc, n in named[:top])
    rest = len(named) - top
    if rest > 0:
        shown += f"、其余 {rest} 篇"
    return f"，按来源计：{shown}（一行可被多篇要）"


def apply_reopened(ledger: dict, path: Path) -> dict:
    """Mark each change the account has reopened, and report both directions.

    A boolean per row, monotone. The account's series is append-only and nothing
    later takes a reopen back, so a row that carries the mark keeps it: the
    readers that want this split "landed now" from "landed again" on exactly one
    bit, and a count or a moment would be a second thing for each of them to
    reduce back to that bit.

    The cause is carried beside that bit and not folded into it. A reopen means
    the row had landed and stopped holding, and two situations arrive under it: a
    surface the tree no longer carries, and a check that stopped holding where it
    still lives. Only the first is a decision; only the second is a regression,
    and a reader that cannot tell them apart reads every removed surface as
    unfinished work. The account keeps the answer because its pass asked the tree
    at the one moment the question could be answered.

    Written only where it is true, like `promoted` and for the reason that one
    is: the fold writes keys a row has, not a full grid of keys it does not. The
    absence of the key is then one fact -- this row was not reopened -- in every
    run that read the account, and the runs that did *not* read it are named in
    the report rather than left to look the same.

    Both directions are reported, as with the states: an identity here that the
    projection does not carry is a reopen of a change this corpus no longer
    describes, which is a reading about the account rather than a fault in the
    fold, and counting it without naming it would read as agreement.
    """
    reopened: "set[str]" = set()
    causes: "dict[str, str]" = {}
    for lineno, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        if not line.strip() or line.startswith("#"):
            continue
        parts = line.split("\t")
        if len(parts) != 4:
            raise SystemExit(
                f"{path}:{lineno}: a reopened identity is kind/scope/literal/cause, "
                f"got {len(parts)} field(s)"
            )
        kind, scope, literal, cause = parts
        if cause not in REOPEN_CAUSES:
            raise SystemExit(
                f"{path}:{lineno}: a reopen cause is one of "
                f"{' '.join(REOPEN_CAUSES)} -- got {cause!r}"
            )
        # Re-spelled through `change_key` for the reason `apply_account_states`
        # gives: the reader that wrote this file spelled it from the account's
        # three columns, and joining them here would file a literalless kind
        # against a key no row has.
        key = change_key({"kind": kind, "path": scope, "pattern": literal})
        reopened.add(key)
        causes[key] = cause

    marked = 0
    for c in ledger["changes"]:
        if c["id"] in reopened:
            c["reopened"] = True
            # The key is written beside the flag rather than folded into it: the
            # flag is what the readers that split "landed now" from "landed
            # again" consume, and they must keep reading one bit. The cause is
            # for the reader asking a different question -- is this row a debt to
            # chase, or a demand whose surface the tree no longer carries.
            c["reopen_cause"] = causes[c["id"]]
            marked += 1
    ledger_ids = {c["id"] for c in ledger["changes"]}
    return {
        "identities": len(reopened),
        "marked": marked,
        "absent_from_ledger": sorted(reopened - ledger_ids),
    }


def flatten(value: "str | None") -> str:
    """A field with the line's separators taken out of it.

    The intake is read as tab-separated lines, and the text being written is a
    reader's prose about source code -- tabs and newlines appear in it. Left in,
    a tab shifts every column after it and the row files itself against a
    different document, which the intake cannot detect: the document name it
    then holds is simply a different, plausible one.
    """
    return (value or "").replace("\t", " ").replace("\n", " ").replace("\r", " ")


def write_declarations(ledger: dict, path: Path) -> int:
    """One line per change per source document: what each document asks for.

    The unit is the change *and* the document, because that is the intake's key:
    two documents asking the ledger for the same change are two declarations,
    each of which has to arrive for the change to carry both as provenance. A
    file keyed on the change alone would lose one of them silently.

    The verdict written here is the one the fold recorded for that document --
    the reading, not the change's state. A declaration that carried the state
    could mark work done, and the state is what a measurement against the tree
    decides.

    The words go out twice, as the fold's own two columns: `assertion` holds the
    change's claim whole, `title` the one-line form a reading restated it with
    (or the claim's head when nothing restated it). The intake refuses a row that
    has neither, so a declaration that reached this file without them could not
    be queued and the failure would read as a lost row -- the columns are filled
    here rather than left for a second writer.

    The band is the eighth column and last, because every other reader of this
    file takes a prefix of it: the account read takes four fields, the projection
    five, and a column inserted anywhere but the end would move a field one of
    them parses. A source that stated no band writes `unstated` rather than an
    empty field. That word is a member of the intake's closed set -- "no document
    said" is a finding, and it is not the same one as "nobody read the column" --
    while an empty field is the one spelling the intake refuses, so leaving it
    blank would stop the refresh over a document that simply said nothing.
    """
    rows: "list[str]" = []
    seen: "set[tuple[str, ...]]" = set()
    for c in ledger["changes"]:
        kind, scope, literal = declaration_parts(c["id"])
        # The door the account is fed through, guarded: a literal carrying the
        # separator is a rendering, and a row keyed on it measures `Absent` for
        # as long as it lives. That is what happened to two rows already in the
        # account (they cannot be taken back -- the fold has no such verb), and
        # a second arrival would be the same silent lie. The checks built from
        # `CHECK:` bodies are filtered at parse time; this catches the other
        # ways an identity can be born, a repair's replacement included.
        if SEPARATOR in literal:
            raise SystemExit(
                "a declaration whose literal carries the separator cannot be "
                f"measured -- it is a rendering, not a pattern: {c['id']!r}")
        for s in c["sources"]:
            key = (flatten(kind), flatten(scope), flatten(literal), flatten(s["doc"]))
            # A document that names one change twice -- two claims in it pointing
            # at the same artifact -- is still one document asking for one thing,
            # and the intake keys on the pair. Written twice it would collide on
            # the primary key and the second line would report as nothing queued,
            # so the count printed here would be larger than what the intake
            # holds and the difference would read as a lost row.
            if key in seen:
                continue
            seen.add(key)
            rows.append("\t".join((*key, flatten(c.get("title")),
                                   flatten(c.get("assertion")),
                                   flatten(s.get("verdict")),
                                   flatten(s.get("priority") or DEFAULT_BAND))))
    write_if_changed(path, "".join(r + "\n" for r in rows))
    return len(rows)


def write_declined(ledger: dict, path: Path) -> int:
    """One line per check this reader refused: the identity, the document, why.

    The refusals are not nothing to a reader outside this fold. A check is
    refused because its *kind* no longer has a predicate, and the document that
    spells it is still asking for something -- just in a spelling no criterion
    can read. The identity is therefore in the account and never in the fold's
    own output, which is a difference between the account and the corpus that
    nothing else here can explain: a row missing from the declarations looks like
    a row the fold lost.

    So they are written out, four fields, `kind  scope  literal  doc`: who still
    spells what, in the spelling that no longer works. Named per document rather
    than counted, because the only thing this reading is for is telling a reader
    which documents to rewrite. The order is the identity then the document, so
    two documents spelling the same thing stand next to each other.
    """
    rows: "list[str]" = []
    seen: "set[tuple[str, ...]]" = set()
    for d in ledger["declined"]:
        key = (flatten(d["kind"]), flatten(d["scope"]), flatten(d["literal"]),
               flatten(d["doc"]))
        if key in seen:
            continue
        seen.add(key)
        rows.append("\t".join(key))
    rows.sort(key=lambda r: tuple(r.split("\t")))
    write_if_changed(path, "".join(r + "\n" for r in rows))
    return len(rows)


def declined_shapes(rows: "list[dict]") -> "list[tuple[str, int]]":
    """Group the refused checks by the repair each one needs.

    One total answers "how big is the pile" and nothing else: a retired spelling
    wants its direction written down, a scope pointing outside this tree wants a
    different tree or a different check, and anything left wants a person. Those
    are three different jobs, and a reader without the split has to open the file
    and re-derive it -- which is where a list stops being a reading.
    """
    retired = outside = other = 0
    for d in rows:
        kind = flatten(d.get("kind"))
        scope = flatten(d.get("scope")).strip()
        if kind in RETIRED_CHECK_KINDS:
            retired += 1
        elif (scope.startswith("/") or scope.startswith("../")
              or "/../" in scope):
            outside += 1
        else:
            other += 1
    shapes = [("退休的写法", retired), ("scope 在树外", outside)]
    if other:
        # Named as "someone has to look" rather than left as a silent default:
        # this bucket is where a spelling this function does not recognise ends
        # up, and a bucket called "other" that only ever prints a number is a
        # gap wearing the clothes of a reading.
        shapes.append(("别的（不是这两族，得人看）", other))
    return [s for s in shapes if s[1]]


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--blocks", required=True)
    ap.add_argument("--verify", help="a verification report file, or a directory of them")
    ap.add_argument("--corpus", help="internal-docs dir, to report coverage")
    ap.add_argument("--repairs",
                    help="check-repair table: old<TAB>new<TAB>drifted|tightened<TAB>why")
    ap.add_argument("--promotions",
                    help="answers table: id<TAB>promote|hold<TAB>class<TAB>as-of<TAB>why; "
                         "a `promote` supersedes the recorded verdict on that identity "
                         "(never a conflict), a `hold` places nothing and is only a "
                         "record that the candidate was read")
    ap.add_argument("--candidates",
                    help="the identity table the answers were written against "
                         "(scripts/ledger/propose-promotions.py output); an answer is "
                         "applied only while its row is still in this set")
    ap.add_argument("--out",
                    help="where to write the projection yaml; omitted, nothing is "
                         "written -- a caller that only needs the fold's output "
                         "(the drill, a measurement) must not litter the tree it "
                         "is reading")
    ap.add_argument("--report",
                    help="where to write the projection report; omitted, nothing is "
                         "written, for the same reason as --out")
    ap.add_argument("--declarations",
                    help="also write the rows the intake is told about: one line per "
                         "change per source document, for scripts/ledger/ledger-declare.py")
    ap.add_argument("--declined",
                    help="also write the checks this reader refused (kind/scope/literal/doc, "
                         "tab-separated): the spellings no criterion can read, by the "
                         "document that still carries them")
    ap.add_argument("--states",
                    help="the account's own rows (kind/scope/literal/state, tab-separated, "
                         "from `ledger-declare.py --states`); each change's state is read "
                         "from here rather than computed, and the rows that match in "
                         "neither direction are reported")
    ap.add_argument("--states-priority", action="store_true",
                    help="the rows given to --states carry a fifth field, the band "
                         "the declaring document states (kind/scope/literal/state/"
                         "priority, tab-separated, from `ledger-declare.py --states "
                         "--priority`); each change is marked with its band and the "
                         "run reports the per-band census. Asked for by name rather "
                         "than inferred from the row's width, because the fifth "
                         "column is the first-seen revision under --revs")
    ap.add_argument("--states-sources", action="store_true",
                    help="the rows given to --states also carry the documents "
                         "that asked for them, as a JSON array in the field "
                         "after the state (from `ledger-declare.py --states "
                         "--sources`); the rows this projection does not carry "
                         "are then reported by who asked for them rather than "
                         "by count alone. Omitted, that line says nothing about "
                         "them -- a breakdown of a population nobody read "
                         "would name askers on a gap it invented")
    ap.add_argument("--states-block", action="store_true",
                    help="the rows given to --states also carry the face the "
                         "askers named, in the field after the band (from "
                         "`ledger-declare.py --states --block`); the owed set is "
                         "then reported per face across the closed set. Omitted, "
                         "no face line is printed -- a split over a column "
                         "nobody read would put every row in `none` and read as "
                         "an account whose askers all stayed silent")
    ap.add_argument("--states-origin", action="store_true",
                    help="the rows given to --states also carry what the same "
                         "predicate read at the parent revision of the row's "
                         "landing, in the field after the face (from "
                         "`ledger-declare.py --states --origin`); each change is "
                         "marked with its `landed_origin` and the run reports how "
                         "many landings brought the artifact. Omitted, the report "
                         "says it did not read that column -- which is also what "
                         "an account of recordings alone would look like, and the "
                         "two must not print the same way")
    ap.add_argument("--reopened",
                    help="the identities the account has reopened "
                         "(kind/scope/literal, tab-separated, from "
                         "`ledger-declare.py --reopened`); each matching row is "
                         "marked `reopened: true` and the count is reported. Omitted, "
                         "no row is marked -- which is also what an account that has "
                         "reopened nothing produces, so the report names which one "
                         "this run was")
    ap.add_argument("--repo",
                    help="the git repository the checks are read against; with "
                         "--direction-rev this is what a retired kind's direction is "
                         "read off, and without both of them those checks keep their "
                         "refusal")
    ap.add_argument("--direction-rev",
                    help="the revision the direction of a retired kind is read at. It "
                         "must be the revision the direction was first decided at and "
                         "not today's tree: the verdicts are frozen in the corpus while "
                         "the tree keeps moving, so re-deriving against a moving tree "
                         "flips a row the moment its own work lands")
    args = ap.parse_args()

    if args.states_priority and not args.states:
        # Refused rather than ignored: the flag says how to read a file, and a run
        # that was told to read a band out of nothing has to fail here -- taking
        # it as a no-op would report "no row is high priority" about an account
        # it never opened.
        raise SystemExit("--states-priority reads the band out of --states; "
                         "give --states too")
    if args.states_sources and not args.states:
        raise SystemExit("--states-sources reads the documents out of --states; "
                         "give --states too")
    if args.states_block and not args.states_priority:
        # The face is the field after the band, so asking for it without the band
        # would read whatever sits there -- a document list, an assertion -- as a
        # face name.
        raise SystemExit("--states-block reads the face out of the field after the "
                         "band; give --states-priority too")
    if args.states_origin and not args.states:
        raise SystemExit("--states-origin reads the parent reading out of --states; "
                         "give --states too")

    docs = parse_extraction(Path(args.blocks).read_text(encoding="utf-8"))
    verify: dict[str, dict] = {}
    skipped: list[str] = []
    superseded: list[tuple[str, str, str]] = []
    disagree: list[tuple[str, str, str, str, str]] = []
    if args.verify:
        src = Path(args.verify)
        # A directory is the normal case: one report per verifying agent, so that
        # no single agent's output can quietly shadow another's.
        paths = sorted(src.glob("*.txt")) if src.is_dir() else [src]
        for p in paths:
            text = p.read_text(encoding="utf-8")
            # Fold only reports written in the verification protocol. Anything
            # else -- an extraction report, an earlier wave's prose table -- is
            # not folded, and is *named* below rather than dropped in silence: a
            # skipped wave that says nothing reads exactly like "nobody verified
            # these documents", which is how a whole reading goes missing.
            if "独立重述" not in text and not re.search(r"^判定[:：]", text, re.M):
                skipped.append(p.name)
                continue
            # `manual_<agent>.txt` is a corrected re-issue of that agent's own
            # report. It must beat the report it corrects no matter how the two
            # names sort, so precedence is stated here instead of riding the
            # filename order the loop happens to walk in.
            manual = p.name.startswith("manual_")
            for name, rec in parse_verification(text).items():
                prev = verify.get(name)
                if prev is not None:
                    if prev["verdict"] and rec["verdict"] and prev["verdict"] != rec["verdict"]:
                        # Two independent readings of one document that disagree
                        # are the thing this ledger exists to show. Ordering must
                        # not be allowed to pick a winner quietly.
                        disagree.append((name, prev["file"], prev["verdict"],
                                         p.name, rec["verdict"]))
                    if prev["manual"] and not manual:
                        superseded.append((name, prev["file"], p.name))
                        continue
                    superseded.append((name, p.name, prev["file"]))
                verify[name] = dict(rec, file=p.name, manual=manual)
    repairs = load_repairs(args.repairs)
    promotions = load_promotions(args.promotions)
    candidates = load_candidate_ids(args.candidates)
    # The direction of a retired kind is read, not guessed -- but only when the
    # caller names a repository *and* a revision. Both are required: a revision
    # with no repository is unreadable, and a repository with no revision would
    # have to mean "now", which is the moving target this whole thing exists to
    # avoid. Without the pair the checks keep the refusal they already had, which
    # is the honest answer for a caller reading a plain checkout (`COGNEVA_TREE`),
    # not a quiet fallback.
    direction = Direction(args.repo, args.direction_rev) if (args.repo and args.direction_rev) else None
    # The account's own kinds, read *before* the fold: the fold asks them whether
    # a direction it derives is one the account already holds the other way, and
    # it can only ask if it has them while it folds. The same file is read again
    # below for the states; the two readings answer different questions (which
    # direction, which state) and are kept apart on purpose.
    live = load_live_kinds(Path(args.states)) if args.states else {}
    ledger = build(OrderedDict(), docs, verify, repairs, promotions, candidates,
                   direction=direction, live=live)

    # Before the yaml is written and before the counts are taken: the state a
    # reader sees has to be the account's, not the fold's, in both outputs.
    account = (apply_account_states(ledger, Path(args.states),
                                   with_priority=args.states_priority,
                                   with_sources=args.states_sources,
                                   with_block=args.states_block,
                                   with_origin=args.states_origin)
               if args.states else None)
    # After the states, before the yaml: the mark has to be in the file both the
    # daily and the delta reader open, and it is a fact about the account rather
    # than about the fold, so nothing before this point could have known it.
    reopens = (apply_reopened(ledger, Path(args.reopened))
               if args.reopened else None)

    if args.out:
        write_if_changed(
            Path(args.out),
            yaml.safe_dump(ledger, allow_unicode=True, sort_keys=False, width=100))

    # Written from the ledger this run folded, and from the *same* one the yaml
    # came out of: the declarations are that fold's output, not a second pass
    # over the reports. A caller that folds twice -- once for the baseline the
    # measurement runs against, once with the promotions applied -- has to ask
    # for these on the baseline run, because a promotion is a measurement's
    # answer and a declaration that carried one would let a measurement into the
    # account through the reading door.
    if args.declarations:
        declared = write_declarations(ledger, Path(args.declarations))
    declined = 0
    if args.declined:
        declined = write_declined(ledger, Path(args.declined))

    counts: dict[str, int] = {}
    for c in ledger["changes"]:
        counts[c["state"]] = counts.get(c["state"], 0) + 1

    # Coverage is not decoration: this ledger only covers the documents that have
    # been read. Reporting the change count without the denominator is how a
    # partial census gets mistaken for the whole backlog.
    coverage = ""
    if args.corpus:
        root = Path(args.corpus)
        # The name of a document is its path relative to the corpus root, the same
        # name `ledger-ingest.py` keys on and the same one the reports carry. Keyed
        # on the bare filename instead, a name that exists both at the top level and
        # under a subdirectory collapses into one, and a name that exists only under
        # a subdirectory turns into a file that is not there: measured 2026-10-17 on
        # the same tree in the same minute, this face read 781/785 read/whole against
        # the intake's 783/786, and the extra "unread" entry it printed was
        # `0000-template.md` -- the bare half of `rfcs/0000-template.md` -- which no
        # report can ever satisfy because no such file exists to be read.
        total = {p.relative_to(root).as_posix() for p in root.glob("*.md")}
        for sub in ("drill", "rfcs"):
            if (root / sub).exists():
                total |= {p.relative_to(root).as_posix()
                          for p in (root / sub).rglob("*.md")}
        # The numerator is intersected with the corpus on purpose: `docs` is the
        # extraction *records*, which name documents the corpus may no longer
        # have, while `total` is the files that are here. Counting them straight
        # printed a read count larger than the whole corpus, next to a "missing"
        # count derived by name difference -- two populations in one line, one of
        # them unreadable. Intersecting makes 已读 + 未读 = 全库 hold.
        read = set(docs) & total
        missing = sorted(total - read)
        coverage = (f"- 覆盖：已读 {len(read)} / 全库 {len(total)} 篇"
                    f"（未读 {len(missing)} 篇，本表**不含**它们）")
        # Name a short gap outright. A bare count makes a new snapshot dropped
        # into the corpus look like a whole unread region; a named one shows it
        # is a single known file, so nobody launches a batch at it.
        if 0 < len(missing) <= 8:
            coverage += "\n- 未读（逐篇）：" + "、".join(f"`{m}`" for m in missing)

    lines = ["# 变更台账（生成物，不要手改）", "",
             "> 单元是**变更**不是文档：同一件待办写进几篇文档，这里只有一行，",
             "> 出处收在 sources 里。变更的身份＝它具名的产物（check 逐字节），",
             "> 不做相似度合并——漏合并只是多算，错合并会把活藏起来。", "",
             # 条数不是篇数，且与覆盖行的「已读」不是同一个人口：这里是抽取
             # 记录（含已不在语料的文档），那里是语料里现存的、读过的文件。
             # 两个数换一行印、单位和说法都不一样，读者才不会把它们当成一件事。
             f"- 变更数：{len(ledger['changes'])}　抽取记录 {len(docs)} 条"
             "（含已不在语料的文档）",
             # 人口写在带数字的那一行上。账上的行比本表投射的多得多，所以本表印的
             # `landed` 与账上印的 `landed` 是两个数：2026-10-22 实测同一份文件里
             # 相隔十三行印着 2633 与 2888，没有任何一句话说它们各数的是谁，客户随手
             # 引一个就是错数。标清人口不是加装饰——它是让这两个数**可以被比较**而不是
             # 被当成同一个东西的唯一办法（账侧那个数由下面的「落地来源」印，并在
             # 「口径」那一行把两个人口摆在一起）。
             "- 状态分布（本表 " + f"{len(ledger['changes'])} 行，不是账上全部）："
             + "　".join(f"{k} {counts[k]}" for k in STATE_ORDER
                        if k in counts),
             coverage,
             ""]

    # The account line is printed every run the states were read, and it names
    # its two gaps rather than only counting them. A bare "N unmatched" would
    # leave a reader unable to tell a change nobody declared from a corpus that
    # dropped it -- which are opposite problems with the same number.
    if account is not None:
        lines.append(
            f"- 账：读到 {account['account_rows']} 行，"
            f"{account['overridden']} 条变更的态取自账"
        )
        gaps = (("投影有、账里没有", account["missing_from_account"],
                 "这些行的态是折账算的，还不是账里的"),
                ("账里有、投影没有", account["absent_from_ledger"],
                 "账记着这棵树之外的变更"))
        for label, names, why in gaps:
            if not names:
                continue
            lines.append(f"- {label}：{len(names)} 条（{why}）")
            shown = "、".join(f"`{n}`" for n in names[:8])
            lines.append(f"  - {shown}" + ("…" if len(names) > 8 else ""))
        # The band census, printed as counts rather than as a verdict. What it is
        # for: nothing in this pipeline can measure how urgent a change is -- the
        # band is what a document said about it -- so the honest reading of the
        # whole account is a distribution, and the one number that matters is how
        # many rows nobody has stated a band for. A line that only printed the
        # top band would read as "nothing is urgent here" on the very account
        # where nobody has said anything at all.
        if account["priority_read"]:
            cen = account["census"]
            total_bands = sum(cen.values())
            # `- 分档：`, not `- 档位：`: the per-row line carries the same word, and
            # a census line that began identically would be counted as a row by
            # anything reading this file with `^- 档位：` -- a count one too high,
            # and one too high on a file about counts is how a reading stops
            # being read. Two prefixes, two readers, no overlap.
            lines.append(
                "- 分档：" + "、".join(f"{b.upper()} {cen.get(b, 0)}" for b in BANDS)
                + f"（合计 {total_bands}，即每条变更的档位都取自它自己的账行；"
                  f"`UNSTATED` 是「没有任何文档说过它多急」，不是一个档）"
            )
            # The same question asked of the whole account rather than of this
            # file's rows. Both numbers are needed and neither answers the other:
            # this file lists what the corpus carries, while "how much is
            # outstanding in P0" is a fact about the account. Printed with each
            # band's own state split, because a band total that mixed landed and
            # pending is exactly the reading that lets a full tier look idle.
            acen = account["account_census"]
            a_rows = sum(sum(v.values()) for v in acen.values())
            gap = len(account["absent_from_ledger"])
            lines.append(
                "- 账分档："
                + "、".join(
                    f"{b.upper()} {sum(acen[b].values())}"
                    + (
                        "（"
                        + "＋".join(f"{s} {acen[b][s]}" for s in STATE_ORDER if acen[b][s])
                        + "）"
                        if any(acen[b].values()) else ""
                    )
                    for b in BANDS
                )
                + f"（合计 {a_rows}，含本表未列的 {gap} 条"
                + unnamed_population(account)
                + "——上一条数本表、这一条数账）"
            )
            # Counting the bands answers "what is in P0"; it does not answer
            # "is anything ordered". Those are different questions and the
            # second one is the one a reader of a sorted-looking list assumes.
            verdict, banded, owed = band_leverage(account)
            if owed:
                share = f"{banded * 100.0 / owed:.1f}%"
                if verdict == "unstated":
                    tail = ("档位这一维一行都没有生效——其余欠账先按是否已交付、"
                            "再从没量过的最前、然后按量过的先后排，那是轮转，不是优先级")
                elif verdict == "thin":
                    tail = ("档位只在已述的那几行之间分先后——其余欠账先按是否已交付、"
                            "再从没量过的最前、然后按量过的先后排，那是轮转，不是优先级")
                else:
                    # 排序键照抄两处取行的 SQL（`outstanding` 与它的索引），不写「按阻碍面
                    # 排」这种设计语气：阻碍面不在那两处 ORDER BY 里，是派工那一层另算
                    # 的（扣着线的行提到最前）。混成一句，读者就会把「量过阻碍度」读成
                    # 「账按阻碍度排过队」。
                    tail = ("账自己的取行键：先未交付、再档位、再从没量过的最前"
                            "（派工那一层另把扣着线的行提到最前，那一维不在这两处 SQL 里）")
                lines.append(
                    f"- 排序效力：{verdict}（欠账 {owed} 行里档位已述 {banded} 行，"
                    f"{share}）——{tail}"
                )
            faces_line = face_census(account)
            if faces_line:
                lines.append("- 按面（欠账）：" + faces_line)
            askers = unbanded_askers(account)
            if askers:
                lines.append(
                    "- 未述档按来源（只数欠账行；档位只能由申报文档说，"
                    "推不出来）：" + askers
                )
            for u in account["unknown_states"]:
                lines.append(f"  - 账上这一行态的取值不在这台读账的闭集里：{u}")
        else:
            # Printed for the same reason `--reopened` prints its absent case: a
            # run that did not read the band and a run that read an account where
            # nobody stated one produce the same yaml, and they are opposite
            # facts. Both outcomes are visible; neither is silent.
            lines.append("- 分档：这次**没读**账上的档位（没给 `--states-priority`），"
                         "所以下面没有任何一行带档位——"
                         "这不是「没有一行是高优先级」。")
        # The one line that answers "how much of this pile of landings is work
        # this landing did". `landed` alone cannot: a row recorded after the
        # artifact was already in the tree and a row whose landing built it are
        # identical on every column the account kept, and a count of landings
        # that does not say which is which is a count of the easy half.
        if not account["origin_read"]:
            lines.append("- 落地来源：这次**没读**账上落地行的父版本读数"
                         "（没给 `--states-origin`），所以「多少条落地是这次带进的」"
                         "没有答案——这不是「全部都是新带进的」。")
        else:
            lo = account["landed_origins"]
            total = sum(lo.values())
            judged = lo["new"] + lo["pre_existing"]
            share = f"{lo['new'] * 100.0 / judged:.1f}%" if judged else "无（一条都判不了）"
            lines.append(
                f"- 落地来源（账上 landed 共 {total} 行）："
                f"新带进 {lo['new']}　早就在 {lo['pre_existing']}　"
                f"父版本判不了 {lo['unsettled']}　父版本读不出 {lo['unreadable']}　"
                f"未记 {lo['unmeasured']}（新带进占已判定的 {share}；"
                "「新带进」＝父版本没有、这一笔带来的，「早就在」＝父版本已有、这一笔只是记上）"
            )
            # 两个人口摆在一起，连把它们分开的那两个缺口一起印。这一行是这道
            # 争议的答案：上一行的 `landed` 数是账上的，「状态分布」里的是本表的，
            # 印在一起而不说清关系，读者就会相减（2026-10-22 实测：2888 − 2633 被
            # 当成 255，而真正的缺口是「本表 25 行账里没有」与「账上 2685 行本表
            # 未列」两笔方向相反的数）。同时写死这一句：这两个数都不许当产出报——
            # 能报的只有「新带进」，并且必须带分母。
            own = counts.get("landed", 0)
            only_here = len(account["missing_from_account"])
            only_there = len(account["absent_from_ledger"])
            gaps = ("这次两个人口恰好相等（两个缺口都是 0）"
                    if not only_here and not only_there else
                    f"本表有 {only_here} 行的态是折账算的、账里没有，"
                    f"账上另有 {only_there} 行本表未列")
            lines.append(
                f"- 口径：本表「状态分布」里的 landed {own} 行与上一行的 {total} 行"
                f"**不是同一个集合**——{gaps}。"
                "所以两个数都不许当产出报；能报的只有「新带进」那一格，且必须带分母"
                + (f"（{lo['new']} / {judged}）" if judged else "（这次一条都判不了，"
                   "「新带进」没有分母可报）")
                + "。"
            )
        lines.append("")

    # Printed whether or not the account was read, and that is the whole point:
    # a run with no `--reopened` writes no marks, and so does a run that read an
    # account nobody has reopened. The two are one character apart in the yaml
    # and opposite in meaning, so the run says which of them it was instead of
    # leaving it to be inferred from an absence.
    if reopens is None:
        lines.append("- 重开：这次**没读**账上的重开留痕（没给 `--reopened`），"
                     "所以下面没有任何一行带 `reopened`——"
                     "这不是「没有一行被重开过」。")
    else:
        lines.append(f"- 重开：读到 {reopens['identities']} 个身份被重开过，"
                     f"{reopens['marked']} 条变更带上了 `reopened`")
        if reopens["absent_from_ledger"]:
            gone = reopens["absent_from_ledger"]
            shown = "、".join(f"`{n}`" for n in gone[:8])
            lines.append(f"  - 重开过、投影里没有：{len(gone)} 条"
                         "（账记着这棵树之外的变更）")
            lines.append(f"  - {shown}" + ("…" if len(gone) > 8 else ""))
    lines.append("")

    # The direction readings are reported next to the account, because they are a
    # reading *of* the account: a disagreement is a row whose derived direction
    # the account already holds the other way, and a row left unresolved is one
    # whose scope this tree cannot answer for at all. Both are named, not counted
    # -- a bare "N disagreements" would leave a reader unable to tell a claim the
    # account mis-filed from a literal that entered the tree after the reading,
    # which are opposite problems with the same number.
    if direction is not None:
        lines.append(f"- 定向：按 rev `{direction.rev[:12]}` 判过 {len(direction._present)} 条"
                     f"（未定 {len(direction.unresolved)}，与账相左 {len(direction.disagreements)}）")
        for d in direction.disagreements:
            lines.append(f"  - 与账相左：`{d['scope']} :: {d['literal']}` 折账判 `{d['derived']}`，"
                         f"账上是 `{'、'.join(d['account'])}`（取账）")
        for scope, literal in direction.unresolved[:8]:
            lines.append(f"  - 定不出向：`{scope} :: {literal}`（这棵树答不了这个 scope）")
        lines.append("")

    for c in ledger["changes"]:
        # One document can source a change more than once (two claims in a ledger
        # pointing at the same artifact); the names are listed once, the count
        # stays honest.
        src = "、".join(dict.fromkeys(s["doc"] for s in c["sources"]))
        lines.append(f"## [{c['state']}] {c['title'] or c['id']}")
        lines.append(f"- 身份：`{c['id']}`")
        if c.get("priority"):
            # Printed on every row, `UNSTATED` included. A row that carried the
            # line only when someone had stated a band would make this file's
            # readers reconstruct a value from an absence -- and the absence they
            # would be reconstructing is exactly "nobody has said", which is the
            # one thing this whole column exists to keep distinguishable from
            # "read, and low".
            lines.append(f"- 档位：{c['priority'].upper()}")
        if c.get("reopened"):
            # Worded as what the account recorded, not as what the row's state
            # now is: a reopened row can be `landed` again or back to `pending`,
            # and either way the one fact this line carries is that its check
            # held once and then stopped.
            lines.append("- 重开过：账上留了这一行重开的痕——它的判据曾经成立、"
                         "后来不再成立，现在的态是之后重新量出来的")
            cause = c.get("reopen_cause")
            if cause == "surface_moved":
                lines.append("- 重开之因：那次重开时这一行的 scope 已不在树上，"
                             "且有一份声明点名了撤掉它的那一笔——面是被决定移走的，"
                             "不是判据在还在的地方不成立。**别按回归去追**；"
                             "要不要退场是另一个决定")
            elif cause == "surface_gone":
                lines.append("- 重开之因：那次重开时这一行的 scope 已不在树上，"
                             "而**没有声明说明是谁移走了它**——决定与误删在这一格上同形，"
                             "**别按回归去追，也别当成有人定过**；先补一份声明或查清来路")
            elif cause == "criterion_gone":
                lines.append("- 重开之因：面还在，判据不再成立——按回归处置")
            elif cause == "unrecorded":
                lines.append("- 重开之因：**没记下来**——那一拍问树没问出结果，"
                             "或这一行的重开早于账上留这一列")
        if c.get("promoted"):
            p = c["promoted"]
            over = "、".join(f"`{d}`={v}" for d, v in p["overrode"].items())
            lines.append(f"- 自动翻档（原判词 {p['was']}，判据档 {p['class']}，"
                         f"{p['as_of']} 实测命中）：覆盖了 {over}")
        for s in c["sources"]:
            if s.get("repair"):
                lines.append(f"- 判据修正（{s['repair'].split(':', 1)[0]}）："
                             f"{s['repair'].split(':', 1)[1].strip()}")
                break
        for s in c["sources"]:
            if s.get("voided"):
                lines.append(f"- 该行的条目级判词（{s['voided']}）**已作废**：它是对着一条"
                             "证明不了任何事的判据写的，改按文档级判词重判")
                break
        lines.append(f"- 出处（{len(c['sources'])}）：{src}")
        for s in c["sources"]:
            if s["basis"]:
                lines.append(f"  - {s['doc']}：{s['verdict']} — {s['basis'][:400]}")
            else:
                lines.append(f"  - {s['doc']}：{s['verdict']}（未经复核）")
            if s["conflict"] and s["conflict"] not in ("无", "无。", "None"):
                lines.append(f"    - 与上一轮冲突：{s['conflict'][:300]}")
        lines.append("")
    nr = ledger["no_requirement"]
    lines.append(f"# 读过但不向树提要求的文档（{len(nr)}）")
    lines.append("")
    for s in nr:
        lines.append(f"- `{s['doc']}`：{s['verdict']} — "
                     f"{(s['basis'] or '未复核')[:200]}")
    # Requirements that *do* ask the tree for something, but for which the
    # reader could name no literal. They cannot be rows (a row's identity is its
    # check) and they must not vanish from the totals -- a ledger that keeps
    # only what it can key reports a document as accounted for while most of
    # what it asked for is absent, and the only symptom is a smaller number.
    # Refused checks are the other family that cannot become a row, and the two
    # must not be read as one: here the document *did* name a criterion, in a
    # spelling this reader has no predicate for, so the repair is to rewrite the
    # spelling. The list itself lives next to the projection (`args.declined`),
    # one line per identity and document; what the report carries is the count
    # and the split by repair, because a bare total leaves a reader unable to
    # tell "150 spellings to rewrite" from "150 scopes to re-aim" -- and the
    # file alone leaves them to derive which one this run was.
    if args.declined:
        lines.append(f"# 折账拒收的 check（{declined}）")
        lines.append("")
        lines.append(f"> 这一族进不了变更行：它们的写法在这里没有能问树的判据。逐条"
                     f"（种类／scope／字面量／文档）见 `{args.declined}`——"
                     "那是这一趟对语料的诊断、每轮重写，**不是账**；账上少了这些行，"
                     "与折账丢了这些行同形，这份文件就是用来分开它们的。")
        shapes = declined_shapes(ledger["declined"])
        if shapes:
            lines.append("")
            lines.append("- 按形状：" + "、".join(f"{k} {n}" for k, n in shapes))
        else:
            # Reachable when `--declined` is given and nothing was refused. Said
            # rather than omitted: an absent line would read as "this run did not
            # look", which is the one thing the section exists to distinguish.
            lines.append("")
            lines.append("- 按形状：这一趟一条都没有被拒（文件因此是空的）")
        lines.append("")
    uc = ledger["unchecked_claims"]
    lines.append(f"# 提了要求、但读者拿不出判据的要求（{len(uc)}）")
    lines.append("")
    lines.append("> 这些要求**是要代码树做事的**，只是读者拿不出可指的字面量（产物还没"
                 "存在，指不出一个名字），所以进不了变更行。列出来是不让它们从总数里"
                 "静静消失；落地第一步就是给每条补一条能测的判据。")
    lines.append("")
    for s in uc:
        lines.append(f"- `{s['doc']}`：{s['verdict']} — {s['claim'][:240]}")
    if args.report:
        write_if_changed(Path(args.report), "\n".join(lines) + "\n")

    print(f"changes      {len(ledger['changes'])}")
    for k in STATE_ORDER:
        if k in counts:
            print(f"  {k:10s} {counts[k]}")
    print(f"no-requirement {len(nr)}")
    print(f"unchecked-claims {len(uc)} 条（要做事但没判据，进不了行；见 CHANGES.md 末节）")
    print(f"unverified   {sum(1 for c in ledger['changes'] for s in c['sources'] if not s['basis'])} sources")
    if direction is not None:
        # The three numbers are what tells a reader whether the derivation ran at
        # all: with the pair of inputs the checks are read and the disagreements
        # surface, and without them every retired-kind check stays refused and
        # this line is simply absent. Both outcomes are visible; neither is silent.
        print(f"direction    {len(direction._present)} check(s) read at {direction.rev[:12]}, "
              f"{len(direction.unresolved)} unresolved, "
              f"{len(direction.disagreements)} disagreeing with the account")
        for d in direction.disagreements:
            print(f"  DISAGREE   {d['scope']} :: {d['literal']}: "
                  f"derived {d['derived']}, account {'、'.join(d['account'])}")
    if account is not None and account["priority_read"]:
        # To stdout as well as into the report: refresh-ledger's transcript is
        # what a person reads while it runs, and the band distribution is the one
        # line here that answers "is anything held at the top?" -- a question the
        # state counts cannot answer, since a P0 and a P3 pending look identical.
        cen = account["census"]
        print("bands        " + "  ".join(f"{b}={cen.get(b, 0)}" for b in BANDS))
    if account is not None and account["origin_read"]:
        # The same two-sided reading as the band line: the transcript is where a
        # person sees the run happen, and "how much of this pile of landings is
        # work" is the one number the state counts cannot give -- a landing that
        # brought the artifact and one that recorded what was already there are
        # the same row in every state count.
        lo = account["landed_origins"]
        print("landed_origin " + "  ".join(f"{k}={lo[k]}" for k in LANDED_ORIGINS))
    if args.declarations:
        # Named with its path: this line is the only reading that says the
        # handover was written at all, and the count alone would leave the reader
        # hunting for which run produced it.
        print(f"declarations {declared} rows (change x source document) -> {args.declarations}")
    if args.declined:
        # The split rides on the transcript line as well: this is where a person
        # watches the run, and "191 refused" without "which repair" is a number
        # that starts a file hunt instead of a decision.
        shapes = declined_shapes(ledger["declined"])
        split = ("  (" + " / ".join(f"{k} {n}" for k, n in shapes) + ")") if shapes else ""
        print(f"declined     {declined} check(s) this reader refused, by document "
              f"-> {args.declined}{split}")
    if superseded:
        print(f"superseded   {len(superseded)} doc-records (one document verified twice; "
              f"a `manual_` re-issue wins, otherwise the later filename)")
        for doc, won, lost in superseded[:8]:
            print(f"  {won}  >  {lost}   [{doc}]")
    if disagree:
        # Not resolved, not averaged: named. Two readings that disagree are for a
        # human to adjudicate; a silent winner makes the ledger's own evidence lie.
        print(f"DISAGREE     {len(disagree)} documents carry two verdicts")
        for doc, f1, v1, f2, v2 in disagree:
            print(f"  {doc}: {f1}={v1} vs {f2}={v2}")
    if skipped:
        print(f"skipped      {len(skipped)} report files (not the verification protocol; "
              f"nothing folded from them)")
        for n in (skipped if len(skipped) <= 8 else skipped[:8]):
            print(f"  {n}")
    if repairs:
        print(f"repairs      {len(repairs)} applied")
        for r in repairs.values():
            print(f"  {r['kind']:9s} {r['from']}")
            print(f"            -> {r['to']}")
    if promotions:
        done = ledger["promoted"]
        print(f"promotions   {len(promotions)} offered, {len(done)} flipped to landed")
        for p in done[:12]:
            print(f"  {p['class']:9s} {p['was']:10s} -> landed  {p['id']}")
        if len(done) > 12:
            print(f"  ... and {len(done) - 12} more")
        # Conflict rows keep their state on purpose. Say so rather than let the
        # offered-vs-flipped gap read as rows going missing.
        held = ledger["held_by_conflict"]
        if held:
            print(f"  held        {len(held)} left as conflict (a measurement is "
                  f"not a vote between readers):")
            for k in held[:8]:
                print(f"      {k}")
        # An answer whose artifact is not in today's candidate table. Named every
        # time, because it means the tree moved backwards under a decision, and
        # the answer file is now wrong about that row.
        exp = ledger["expired"]
        if exp:
            print(f"  expired     {len(exp)} answers dropped (not measured present "
                  f"today; the recorded verdict stands):")
            for k in exp[:8]:
                print(f"      {k}")
    if coverage:
        print(coverage.lstrip("- "))
    return 0


if __name__ == "__main__":
    sys.exit(main())
