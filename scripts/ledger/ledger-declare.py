#!/usr/bin/env python3
# census-keep: shapes=truncations,file-destroys — 账的 TSV 逐行列数与报告摘要：完整行在账/文件里、行数先按列校验；迁入后删源文件与 withdraw 的 DELETE 是账自身的操作，由各自的测试与 --dry-run 兜住
"""Tell the change ledger about a change: queue a declaration on its intake.

The ledger's authoritative copy is the platform's `change_ledger` table, and it
has exactly one writer -- the resident loop that is elected for the seat. That is
deliberate, and it is also why a session cannot simply write a row: doing so
would make it a second writer of the one account. So the way to tell the ledger
something is to queue a declaration on `change_ledger_declared`, which the loop
folds in on its next pass through the same reading path a direct write would use.

Queuing *is* telling. There is no second channel: a change handed to a peer in a
private message and never queued is a change the ledger was never told about, and
nothing downstream -- BACKLOG.md, the worker, the day file -- will show it. That
is the whole point of this script existing rather than a convention.

A declaration is not a verdict. It carries what a document asks for and never a
state, so nothing here can mark a change done; the fold honours that by going
through the reading path, which by contract never touches `state`, `measured_at`
or `landed_at`. Only a measurement of the tree moves a state, and nothing on this
platform measures yet.

Idempotent per (change, document): re-running a batch queues nothing twice, so a
failed run can simply be repeated. Correcting a declaration means withdrawing it
and declaring again, not editing it in place -- the same rule the reading path
follows, and for the same reason: what a document asked for is a statement about
one reading of one document, not a value that changes underneath it. `--withdraw`
is that verb, and it takes the same keys, so a batch withdraws by the same shape
it was declared with.

Withdrawing removes a queued declaration from the intake and nothing else. A
declaration already folded into the ledger is *not* taken back by it -- the fold
has no such verb, and a row it once recorded stays recorded. The withdraw reports
how many of the keys it removed had already been folded, so that gap is a
reading at the moment it matters rather than a surprise later.

`--states` is the read side of the same door: the account's own `change_ledger`
rows, one per line. It exists so the host-side projection can read the state
the account holds instead of computing a second answer of its own. It lives
here rather than in a script of its own because reaching the account is this
script's one job, and a second client would be a second place for that to drift.

`--sources` appends a fifth column: the documents a row's `sources` names, as a
JSON array. Opt-in rather than always, because the projection parses this output
as exactly four fields and refuses anything else, and because a reader that only
wants states should not be handed a column it has to ignore. It is a column here
rather than a second query for the same reason the door exists at all: two
queries are two snapshots. The declarer keeps running between them, so a row
present in the first read and absent from the second would arrive with no
documents and be judged as if nothing had declared it.

`--content` appends the words themselves: `title` and `assertion`, in that order,
after whatever `--revs` and `--sources` added. It is the answer to a question the
states cannot carry, and the one a correction runs into: the account keys a row on
`(kind, scope, literal)` alone, so a re-declaration of the same identity does not
add a second row -- it overwrites the first. That the fold upserts is a property of
the fold, and without these two columns a correction can only be assumed to have
landed: the row comes back with the same identity and the same state whether its
wording changed or not, and nothing in the account says which words a reader would
now act on. Opt-in for the same reason the others are, and for one more -- a title
and an assertion are free text, so a reader that wants a state should not have to
skip past them.

`--reopened` is a third door over the same account, and it is the one the
projection cannot compute for itself: a row that landed and then stopped holding
looks, in the tree, exactly like one that never held. Only the account's own
append-only series says it was ever done, and the daily and delta readers split
"landed now" from "landed again" on that distinction. It prints
`kind  scope  literal  cause`, one line per identity, deduplicated -- a reopen is
never taken back, so the set is monotone and a second one is the same finding.
The fourth column is the only place the two stories behind one reopen are still
told apart: a surface removed under a claim that held, and a claim that stopped
holding where it still lives, look the same from the row's state once the pass
has moved it, and nothing later can ask the tree the question again.

`--dispatch` is the executor half of the same account: the newest row of the
dispatch pass's own series, and how long dispatch has stood still. It answers a
different question than `--states` does, and it has to be readable on demand --
a scheduler is not a reading surface, so a reading that lives only in a daily
file is a reading that is absent on every day nobody ran the writer. Nothing is
taken from a constant here: the pass's cadence is read back out of the series
itself, so the command keeps meaning the same thing if the loop's period changes.

Two shapes are refused on the way in rather than queued, because past this door
the account cannot tell them from work somebody did. A `grep` literal no verdict
can be about is the first (`--allow-unjudgeable`). An `exists` row whose path the
tree already holds is the second: `exists` is judged by `has(scope)` alone, so
the row is `landed` the moment it enters and stays there, and it reads exactly
like one that was asked for and then done. The second check asks the tree named
by `--repo`/`--rev` -- a row arriving here has no `first_seen_rev` yet, so the
revision has to be named -- and says so out loud when there is no tree to ask
instead of passing in silence.

Usage:
  ledger-declare.py --pending                 what is queued and not yet folded
  ledger-declare.py --tsv FILE                queue rows from a TSV ('-' = stdin)
  ledger-declare.py --tsv FILE --dry-run      print the SQL, write nothing
  ledger-declare.py --tsv FILE --repo R       check `exists` rows against R's tree
  ledger-declare.py --withdraw --tsv FILE     take those keys back off the intake
  ledger-declare.py --states                  the account's rows, for reading back
  ledger-declare.py --states --sources        the same rows, with their documents
  ledger-declare.py --states --revs           the same rows, each with the
                                              revision it entered on
  ledger-declare.py --states --content        the same rows, each with what a
                                              document asked for (title, assertion)
  ledger-declare.py --reopened                the identities the account has
                                              reopened and why, for the
                                              projection to mark
  ledger-declare.py --dispatch                what the last dispatch pass did, and
                                              how long dispatch has stood still
  ledger-declare.py --retire --tsv FILE       queue retirements for the loop to fold
  ledger-declare.py --retire --withdraw --tsv FILE
                                              take those retirement keys back off
                                              the intake -- the way to correct a
                                              reason, since re-queueing the same
                                              identity with another one is the
                                              only edit the intake allows
  ledger-declare.py --retirements             what is retired but not yet folded
  ledger-declare.py --retired                 the account's retired rows, with
                                              why each went and when
  ledger-declare.py --undecided               the rows no look could settle, each
                                              with the judge's own reason

TSV columns, tab-separated, no header, in this order:
  kind  scope  literal  doc  [title]  [assertion]  [verdict]  [priority]  [block]
kind, scope and doc are required; the rest may be left empty -- except that only
`exists` and `missing` may leave `literal` empty, since they are the kinds whose
identity is a path and nothing else, and that at least one of `title` and
`assertion` must be filled: the identity says where to look, and the words are
what say it is wanted.

`--undecided` is the fourth door over the same table, and the reason it is a door
of its own is that its reader is the retirement producer rather than a person. A
row the judge could not settle carries `unsettled_reason`, and that column is the
*judge's own answer* to "why not" -- the one place where the reply is the
authority's rather than a second reading of the judge's source. A producer that
re-derives it on the host has to copy the judge's dispatch order to do so (which
kind's branch consults the scope, and which returns before it), and a copy drifts
silently the day a seventh kind is added. Reading it here removes the copy.

It dumps four fields, `kind  scope  literal  unsettled_reason`, for rows whose
state is `undecided`. The reason is printed empty when the column is NULL, which
happens for a row the loop has not yet judged: those rows carry no answer yet,
and an empty field says that rather than being folded into a reason it does not
have. `--sources` and `--revs` are not offered here -- a reader of this door
wants the verdict, and the two extra columns would be two more things for a
producer to parse.

`--retire --tsv FILE` takes columns `kind  scope  literal  reason  [source]`, with
`reason` one of the closed set `superseded  fixture  out_of_scope  surface_moved
answered_elsewhere`. A retirement is
a state, so it cannot ride the declaration intake -- that one carries what a
document asks for and never a state -- and it goes on its own intake, folded by the
same loop. The same `literal` exception applies. `--source` names who asserted a
batch whose rows carry none.
"""

import argparse
import importlib.util
import os
import pathlib
import re
import shlex
import subprocess
import sys

NS = "cogneva"
POD = "postgres-0"
CONTAINER = "postgres"

# The table the migrations own. Named once because the absence of it is a
# failure this script has to recognise and report as itself: a raw
# `relation does not exist` from psql reads like this script or these rows are
# wrong, and sends the reader to the wrong half of the problem.
INTAKE = "change_ledger_declared"

# The second intake, for retirements. Same shape, different content: a declaration
# is what a document asks for and carries no state, so it cannot say "this row
# should go"; a retirement is exactly that assertion, with the reason, and so it
# needs its own door. Both are folded by the account's one writer, which is why
# reaching the intake is still this script's single job rather than a second
# client's -- two clients into two intakes would be two places for the same access
# to drift.
RETIRE_INTAKE = "change_ledger_retired"

# The third intake, for asking the account to measure a row again. Not read or
# written here -- the re-measurement producer owns it -- but named here because
# `psql` is the one door every write to the account goes through, and this is the
# one place that turns "the table is not there" into a sentence about a deployment
# instead of a raw `relation does not exist` that reads like the batch is wrong.
REMEASURE_INTAKE = "change_ledger_remeasure"

# The closed set of reasons the retirement intake accepts, mirroring the
# `retire_reason` column and the `RetireReason` contract's `ALL`. Held here so a
# batch with a name outside it fails before the write, naming the row.
#
# A mirror is only safe if it is checked where the copy can drift, and this one
# is not: nothing compares it with the contract, so a reason added on the
# platform side is refused here first, by this tuple, and the platform never
# gets the chance to say it would have been accepted. `answered_elsewhere` was
# added to the contract and deployed, and every batch carrying it failed at this
# door with a message quoting this line -- reading as "the platform cannot parse
# it" when the opposite was true. Kept in the contract's order so the two are
# compared by eye as a list.
RETIRE_REASONS = (
    "superseded",
    "fixture",
    "out_of_scope",
    "surface_moved",
    "answered_elsewhere",
)

# The append-only series of reopens, one row per time a landed row's check
# stopped holding. Read through `--reopened`, and named here for the same reason
# the intakes are: a `relation does not exist` from psql sends the reader to the
# wrong half of the problem, and this table's absence means the deployment
# predates the migration rather than that the question was malformed.
REOPEN_TABLE = "change_reopen"

# The account's own transition log: one row per state change, written by the same
# measurement that moved the row. Read through `--landed`, which is the writeback
# direction -- the row's history, as opposed to its current state. Named here for
# the same reason as the tables above.
EVENT_TABLE = "change_ledger_event"

REQUIRED = ("kind", "scope", "literal", "doc")
OPTIONAL = ("title", "assertion", "verdict", "priority", "block")

# The bands a declaration may ask for, and the one it gets for asking for none.
#
# Closed for the same reason the states and the retire reasons are: a band
# outside the set is a caller error rather than a sixth band, and the column
# refuses it. `unstated` is a member rather than an absence, so a declaration
# that states no band reads back as one a reader can see -- an empty field or a
# NULL would be indistinguishable from a band somebody keeps current, and a
# reader could no longer tell "the document asked for P0" from "nobody asked".
#
# The band is transcribed from the document that asks for the change. Nothing
# measures urgency, so this is the one party that can state it, and the column
# on the intake is where that statement is kept until the fold carries it into
# the row's cited sources.
PRIORITIES = ("unstated", "p0", "p1", "p2", "p3")
DEFAULT_PRIORITY = "unstated"

# The face of the programme a declaration belongs to, and the one it gets for
# naming none. Closed for the same reason the bands are: a face outside the set
# is a caller error, not a seventh heading, and the intake column refuses it.
#
# `none` is a member rather than an absence, and the spelling is fixed to the
# ASCII literals the account folds on. The programme itself names its faces in
# Chinese, so those spellings are accepted as input and folded here -- the
# author transcribes the document, and the document does not spell things the
# way a SQL literal, a JSONB value and a metric label all need them spelled.
#
# A row whose citing documents name more than one face ends up in `none` at fold
# time, not here: the disagreement is between citations, and this door only
# carries one document's claim.
# 这一列存的是面名本身，不是一张名册。账那边（SQL 的折叠函数、两处 CHECK、服务里
# 的类型）已经不认名单了，只认形状；这里也一样——名单会让「账上多了一面」和「申报口
# 认不认这一面」变成两件事，而前者才是应该发生的那件事。
#
# 剩下的是转写：程序用中文说面名，账上那一列要走 SQL、JSONB 和指标标签，需要小写
# ASCII。BLOCK_ALIASES 是这本字典，不是闭集——没登记过的 ASCII 面名直接就是它自己，
# 只有中文名才需要在这里加一行（加一行的成本是转写，不是改代码）。
FACE_SHAPE = re.compile(r"^[a-z][a-z0-9_]{0,63}$")
BLOCK_ALIASES = {
    "": "none", "-": "none", "无": "none",
    "任务": "tasks", "任务管理": "tasks",
    "令牌": "token", "token管理": "token",
    "资源": "resources", "资源管理": "resources",
    "原则": "principles", "原则管理": "principles",
    "变更": "change", "变更管理": "change",
    "持久化": "persistence", "持久化存储": "persistence",
    "通信": "communication",
    "安全": "security", "安全与凭证": "security",
    "安装": "install", "安装/升级/回滚": "install",
    "可观测": "observability", "可观测与告警": "observability",
    "ci": "ci", "CI": "ci", "CI/构建/部署": "ci", "ci/构建/部署": "ci",
    "交付": "delivery", "商用交付": "delivery",
    "评估": "eval", "可评估": "eval",
}
DEFAULT_BLOCK = "none"


def fold_face(raw: str) -> "str | None":
    """申报里写的面名 -> 账上那一列的字面量；折不成返回 None。

    空格不是语义（面册同一个面两种写法），大小写不是语义（`CI` 与 `ci`），中文名走
    转写表。折完之后只判形状：一个还没人登记过的 ASCII 名字就是它自己，账上就多出
    这一面——那正是账该做的事，而不是这里该拦的事。
    """
    face = "".join((raw or "").split())
    face = BLOCK_ALIASES.get(face, BLOCK_ALIASES.get(face.lower(), face.lower()))
    return face if FACE_SHAPE.match(face) else None

# A retirement is keyed on the identity alone -- a row has one retirement at a
# time -- so its required columns are the identity and the reason, with `source`
# the optional trace of who asserted it.
RETIRE_REQUIRED = ("kind", "scope", "literal", "reason")
RETIRE_OPTIONAL = ("source",)

# What a retirement is keyed on, and so what taking one back needs. Three columns
# and not four: the intake holds one retirement per identity, and the reason is
# the thing being corrected rather than part of what is being named.
RETIRE_KEY_COLUMNS = ("kind", "scope", "literal")

# The four the identity is keyed in. All four are written as strings even when
# one of them is empty: `literal` is empty for the two kinds that have none, and
# an empty string is a value while NULL is an absence -- the column is part of
# the primary key and holds no NULLs, so sending one is a rejected row rather
# than a different identity. `kind`, `scope` and `doc` are never empty here, and
# are listed for the same reason: "what the key is" should not depend on which
# of them happens to be able to be empty today.
KEY_COLUMNS = ("kind", "scope", "literal", "doc")

# The kinds that may leave `literal` empty. `exists` and `missing` name a path
# and no literal; `gone` names a path alone when the demand is that the path
# itself be gone, and a path plus a literal when it is a string inside it. The
# third key part is empty for the path-only forms and has to be: the identity
# carries the distinction, and a placeholder literal would give one artifact two
# identities -- one of which no check evaluates. Every other kind must say what
# it looks for, because "look for nothing in this path" is not a check, it is a
# row that can never be measured.
#
# `missing` stays in the set only so a retirement can still name an old row filed
# under it; it is not a kind a declaration may carry (`REFUSED_KINDS` below).
LITERALLESS = ("exists", "missing", "gone")

# Kinds a new declaration may not carry. A row filed under one can never leave
# `undecided`: the judge has no predicate for a check written as an absence,
# because it means both "this must be gone" and "this search found nothing" and
# no look at the tree tells them apart (`change_measure.rs`, `judge()` answers
# both `absent` and `missing` with `KindWithoutPredicate`). The demand has a kind
# whose direction is in its name, `gone`; refusing the two old names here is what
# keeps the door the account is fed through from accepting a shape that can only
# ever read as outstanding. A retirement is a different door and still accepts
# them -- an old row has to be able to be named in order to be retired.
REFUSED_KINDS = ("absent", "missing")

# The kinds a new declaration may carry: exactly the ones the judge has a
# predicate for. The judge dispatches on the kind *before* it reads the scope, so
# a row filed under any other name is answered `KindWithoutPredicate` on its
# first measurement and from then on sits in the account as work no pass can
# settle -- the same shape `REFUSED_KINDS` is about, reached through a name
# nobody wrote down instead of through an old one.
#
# The three debt kinds are judgeable and have to be here. The judge's
# `ABSENCE_KINDS` -- `dependency_edge`, `dev_dependency_edge`,
# `module_relocation` -- answer through the same absence predicate as `gone`
# (`crates/cogneva/contracts/change-kinds.tsv` marks all three `judgeable`), and
# the code-debt producer in this repository mints identities in exactly that
# vocabulary, on purpose: the identity's kind is a field of the identity, so
# translating it into `grep` would give one debt two identities on the account.
#
# Leaving them out read as the safe direction -- refusing a judgeable kind fails
# loudly at the moment somebody declares -- and that was true while the runtime
# read the registries out of the tree and fed the account itself, because a
# refusal stopped the feed. It has not been true since the registries moved into
# the private memory files: the feed is now a host script with no schedule and
# no reader, so its refusal lands in one exit code nobody is watching, and the
# account it was supposed to fill just stops growing. Measured 2026-10-28: two
# edges added to the registry on 10-21 and 10-23 never reached the account, the
# debt-switch reading went red on 10-21 and stayed red for 158 passes, and the
# producer's own `--apply` was refusing all fifteen rows. The sign of the drift
# is therefore a gate, not an argument: `cogneva-debt-declare.test.sh` compares
# the kinds the producer mints against this tuple, and reds with both lists.
#
# The list stays written out rather than imported from the judge because this
# script runs where that crate's source is not on disk. The refusal below names
# every kind it accepts so a mismatch reads as a list to compare.
DECLARED_KINDS = (
    "grep",
    "exists",
    "gone",
    "dependency_edge",
    "dev_dependency_edge",
    "module_relocation",
)

# The separator a finding's scope is split from its literal on, spelled the way
# the extraction renders it. Declarations name the two halves as two columns; a
# `scope` still carrying this string is evidence that nobody split the line, so
# the whole finding landed in `scope` and the literal is empty.
#
# The column widths cannot catch this and neither can the judge: the row's kind
# is one the vocabulary knows, so the judge answers it before it ever reads the
# scope, and the row then sits in the account looking like outstanding work that
# no look ever settles. That is the shape six declarations arrived in.
SEPARATOR = " :: "

# The widths the intake columns hold. Checked here as well as in the store so a
# batch fails before anything is written, naming the row that is too wide --
# MySQL silently shortens an over-long value, and a shortened key lands on a
# different change's row.
WIDTHS = {"kind": 32, "scope": 191, "literal": 512, "doc": 512, "priority": 16,
          "block": 32}

# The retirement intake's widths. The identity columns are the same; `reason` is
# the closed-set name and `source` the trace, matching the columns the migration
# creates.
RETIRE_WIDTHS = {"kind": 32, "scope": 191, "literal": 512, "reason": 32, "source": 512}

# psql prints this statement tag after a DML statement's returned rows even under
# `-t`. It is output, not a returned row, and is named here so the counting that
# has to drop it says what it is dropping rather than matching a bare prefix.
COMMAND_TAG = re.compile(r"^INSERT \d+ \d+$")


# A `grep` row's literal has to be a name the judge can decide on: the answer to
# "does this row hold" has to be about the demand and not about the tree's prose.
# Two shapes are not names.
#
# A literal holding no word character at all is a finding's title taken for a
# name. The judge adds `-w` only when the literal both begins and ends with a
# word character, so such a literal is matched as a plain substring -- and so is
# a single lowercase word, whose `-w` is satisfied by any sentence using it.
# Measured on the corpus' own output: of the 49 rows in this shape, 20 read
# `landed` today -- `:: 委派`, `:: history`, `:: superseded`, `:: alertmanager`
# among them -- closed by a comment, a changelog line or a vendor manifest naming
# the word rather than by the thing existing. The other 29 sit pending, and the
# two are one defect: the row's verdict is decided by prose, so a green says
# nothing and a red says nothing either.
#
# Neither shape is repaired by building the demanded feature, so the door
# refuses them and names every row. Shape alone, and deliberately so: the third
# way a `grep` literal is wrong -- the word living elsewhere in the tree while
# the scope names a place it is not -- costs a `git grep` per row, and the fold
# hands this door more than a thousand rows at a time. The refresh's pending
# split prints that reading instead, over the rows it is actually about.
WORD_CHAR = re.compile(r"[A-Za-z0-9_]")
BARE_WORD = re.compile(r"^[a-z]+$")
# The extractor writes "either of these" as `A\|B`. The judge reads a `grep`
# literal with `-F`, so it looks for a backslash and a pipe as bytes, and no
# revision ever holds them: the row is pending forever, which is exactly what a
# real unpaid debt reads as. Measured on 2026-10-22: 3 pending rows carried it.
ALTERNATION = "\\|"


def unjudgeable_shape(literal: str) -> str:
    """Why a verdict on this literal would be about prose, or "" if it would not.

    Shape alone, no tree: neither answer depends on a revision, so the door gives
    them whether or not the repository is reachable.
    """
    if not WORD_CHAR.search(literal):
        return ("字面量里没有任何词字符（[A-Za-z0-9_]）——判官这时不用词边界，这是"
                "一句散文的**子串**，树上任何一处提到它这一行就绿。把产物写成它在"
                "代码里的名字，或者把这条拆成 ` :: ` 的两半")
    if BARE_WORD.match(literal):
        return ("字面量是单个小写单词——判官给它加的词边界形同虚设，任何一句用到"
                "这个词的散文都会把这一行碰绿。写成树上会出现的那个全名")
    if ALTERNATION in literal:
        return ("字面量里带着抽取器自己的 alternation 分隔符 `\\|`——账上的 `grep` 是"
                "`git grep -F` 逐字节找，这棵树里没有这两个字节，这一行会一直停在 "
                "`pending`，与真欠账在读数面是同一个字。把它拆成两行，各写一个")
    return ""


# The other field that can be born wrong. The scope column holds exactly one
# path, and the measurement layer refuses a field that holds anything else
# before it reads a revision: `could_hold` answers "this tree structurally
# cannot hold it", the row arrives `undecided` with `scope_outside_tree`, and
# there it stays -- the account never retires an unsettled row, by design, since
# an unsettled reason is a property of the row rather than of a look.
#
# Two ways a scope arrives this way, both measured on the account on 2026-10-18:
# a shell line copied whole (`-c crates/cogneva/debt/dependency-edges.tsv`, the
# command's flag travelling with the path), and a finding split on the wrong side
# of the separator (`crates/ deploy/`). Six rows have ever held whitespace in
# their scope: five were retired by hand and the sixth is the undecided one --
# so the shape has no legitimate occupant in this account, which is what makes
# refusing it at the door safe rather than merely plausible.
#
# Shape alone, like the literal check: whether a path exists depends on a
# revision, whether the field could be a path at all does not.
SCOPE_WHITESPACE = re.compile(r"\s")


def unjudgeable_scope(scope: str) -> str:
    """Why no revision of this tree can ever settle this scope, or "" if one can."""
    if SCOPE_WHITESPACE.search(scope):
        return ("scope 里有空白——这一格只装一个路径。两种来路：整条 shell 命令抄进来"
                "（`-c crates/x.tsv`，开关跟着路径一起进了 scope），或者一条发现按分隔符"
                "切错了边（`crates/ deploy/`）。两者都量不了：测量层对这种字段一律答"
                "「这棵树结构上装不下」，行停在 undecided/scope_outside_tree，而账不会"
                "退掉一条 unsettled 的行。scope 只写路径本身")
    return ""


# A literal can be judgeable and still be the wrong string: "下一种陈述" and
# "this process runs the driver" both grep cleanly, and what they match is other
# documents *talking about* the demand rather than the demand being met. The
# shape that names them is "holds a space or a non-ASCII character, and holds no
# identifier punctuation".
#
# It is a warning and not a refusal, and that is a measured call. Of the 104
# `grep` rows live on 2026-10-14 this shape names 8, and 3 of the 8 are real
# spellings: `CREATE TABLE IF NOT EXISTS datasets` and
# `this process runs the driver` are the same shape -- multi-word, no
# punctuation -- and the first closes while the second never will. A refusal on
# the shape would have taken out three real demands to catch five unclosable
# ones. The same rule read the other way -- "the literal appears verbatim in the
# document that asked for it" -- names 61/104, most of them metric names and
# config keys, so it is not a gate either.
PROSE_PUNCT = frozenset("_:/.\"`=()[]#")
NOT_ASCII_OR_SPACE = re.compile(r"[^!-~]")


def prose_like_literal(literal: str) -> bool:
    """Whether the literal reads like the demand's prose rather than a spelling."""
    return bool(NOT_ASCII_OR_SPACE.search(literal)) and not (set(literal) & PROSE_PUNCT)


# The other half of the same defect, and the more precise one: the declarer took
# a name the document already wrote in backticks and changed it on the way in
# (`semantic_search` became `fn semantic_search`). Naming the document's own
# spelling sends the author to the string the tree actually holds.
#
# Both bounds are 缺判据 -- no noise baseline has been measured for either. The
# floor exists because a three-letter token would prefix-match half the batch;
# the ceiling exists because without it `this process runs the driver` matches
# the token `driver`. Both are overridable so the baseline can be measured
# without a code change.
BACKTICK_TOKEN = re.compile(r"`([^`\n]+)`")
DOC_TOKEN_MIN = int(os.environ.get("COGNEVA_LEDGER_DOC_TOKEN_MIN", "6"))
DOC_PREFIX_MAX = int(os.environ.get("COGNEVA_LEDGER_DOC_PREFIX_MAX", "3"))
_TOKEN_CACHE: "dict[str, set | None]" = {}


def docs_root() -> pathlib.Path:
    """Where the documents a `doc` column names are read from.

    Overridable because the host running the door is not always the host holding
    the corpus. Unreadable is not an error here: a warning that cannot run says
    nothing, so the caller counts what it could not read and prints that.
    """
    return pathlib.Path(
        os.environ.get("COGNEVA_DOCS_ROOT", "")
        or _project_root()
    )


def _project_root() -> pathlib.Path:
    """The tree that holds `internal-docs/` and `specs/`.

    Found by the directory, not by counting `..` from this file. The script has
    already moved once (`projects/cogneva/scripts/` -> `scripts/ledger/`), and
    that move was absorbed by raising the count by one -- which is the same
    assumption, one level deeper. A wrong count yields a path that does not
    exist, and a missing corpus reads exactly like an empty one.

    `COGNEVA_LEDGER_TREE` names the tree explicitly. The reader now lives in
    both the public checkout (which has no `internal-docs/`) and the private
    one; on a machine where the corpus and the script are in different
    checkouts, the walk below cannot tell which tree the caller meant.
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


def doc_index() -> "dict[str, pathlib.Path]":
    """Document name -> file, over the two places a `doc` may name."""
    out: "dict[str, pathlib.Path]" = {}
    root = docs_root()
    for base in (root / "internal-docs", root / "specs"):
        if base.exists():
            for p in sorted(base.rglob("*.md")):
                # Two spellings, both reaching this door and both meant: a
                # document under `internal-docs/` is named by its basename, a
                # spec by its path under `specs/` -- and a reader who has the
                # file open writes the path it sees, prefix and all. Keyed on
                # the basename only, a `specs/x.md` cell resolved to nothing and
                # was counted among the documents this host could not read, so
                # the spelling check never ran on exactly the cells that named
                # their file most precisely.
                out.setdefault(p.name, p)
                out.setdefault(p.relative_to(root).as_posix(), p)
    return out


def doc_tokens(path: pathlib.Path) -> "set | None":
    key = str(path)
    if key not in _TOKEN_CACHE:
        try:
            text = path.read_text(encoding="utf-8", errors="replace")
        except OSError:
            _TOKEN_CACHE[key] = None
        else:
            _TOKEN_CACHE[key] = {m.group(1).strip() for m in BACKTICK_TOKEN.finditer(text)}
    return _TOKEN_CACHE[key]


def tight_name(s: str) -> str:
    """A name with its separators dropped.

    `_` counts as a separator alongside whitespace: a document writing
    `batch_flush` and a declaration writing `batch flush` are one name typed two
    ways, and only the document's way is a string the tree can hold.
    """
    return "".join(s.split()).replace("_", "")


def doc_spelling(literal: str, tokens: "set[str]") -> str:
    """The document's own spelling, when it differs only by a separator or a prefix.

    Considered in that order: an exact token is not a difference, a
    separator-only difference is the same spelling typed differently, and a
    short prefix is somebody having added or dropped a word on the way in.
    """
    if literal in tokens:
        return ""
    tight = tight_name(literal)
    for tok in sorted(tokens):
        if tok == literal:
            continue
        other = tight_name(tok)
        if other == tight:
            return tok
        short, long_ = sorted((tight, other), key=len)
        if len(short) < DOC_TOKEN_MIN or long_ == short:
            continue
        if not long_.endswith(short):
            continue
        if len(long_) - len(short) > DOC_PREFIX_MAX:
            continue
        return tok
    return ""


def warn_prose_literals(rows: "list[dict]", refused: "set[int]") -> None:
    """Name the literals that read like a demand's prose rather than a spelling."""
    for n, row in enumerate(rows, 1):
        if n in refused or not row["literal"] or row["kind"] not in ("grep", "gone"):
            continue
        if not prose_like_literal(row["literal"]):
            continue
        print(
            f"     ⚠ 第 {n} 条 {row['kind']} {row['scope']} :: {row['literal']}"
            f"——这个字面量不含任何标识符标点，读起来像一句需求散文。判官会拿它去"
            f"`git grep -F`，命中它的是**别处谈论这件事**的文字，不是这件事做完了。"
            f"它是产物在树里的拼写，还是文档里的说法？（形状分不出这两者，故照收）",
            file=sys.stderr,
        )


def warn_doc_spellings(rows: "list[dict]", refused: "set[int]") -> None:
    """Name the rows whose literal the source document already spells differently."""
    wanted = [
        (n, row)
        for n, row in enumerate(rows, 1)
        if n not in refused
        and row["literal"]
        and row["kind"] in ("grep", "gone")
        and row["doc"]
    ]
    if not wanted:
        return
    index = doc_index()
    unread = set()
    for n, row in wanted:
        path = index.get(row["doc"])
        if path is None:
            unread.add(row["doc"])
            continue
        tokens = doc_tokens(path)
        if tokens is None:
            unread.add(row["doc"])
            continue
        own = doc_spelling(row["literal"], tokens)
        if not own:
            continue
        print(
            f"     ⚠ 第 {n} 条 {row['kind']} {row['scope']} :: {row['literal']}"
            f"——来源文档自己的拼写是 `{own}`。申报时改了一手的话，判官量的是你写的那个"
            f"字符串，不是文档那个（照收）",
            file=sys.stderr,
        )
    if unread:
        # Silence must not read as agreement: a document this host cannot open
        # yields no warning, and the count says so rather than letting "nothing
        # was printed" stand for "the spellings match".
        print(
            f"     ⚠ {len(unread)} 篇来源文档在这台机器上读不到（{docs_root()} 下没有）："
            f"它们名下那些行没比过拼写",
            file=sys.stderr,
        )


def check_row_shapes(rows: "list[dict]", args) -> None:
    """Refuse the rows that no revision can settle, and name them all.

    Renamed from `check_grep_shapes` on 2026-10-18, when the scope rule joined
    the literal rule: several documents still call it by the old name, and the
    name is kept here so searching for it lands on this door rather than on
    nothing.

    Two fields can be born wrong, and the door asks both before anything is
    written: a scope that is not one path (no revision settles it, and the
    account never retires an unsettled row) and a `grep` literal that is not a
    name (its verdict is decided by prose).

    `gone` rows get the literal shape as a warning only: their literal is text
    that has to disappear, and "this punctuation must be gone" is a demand
    somebody can have, so the shape alone is not grounds to refuse it. The scope
    shape is refused for every kind: it is the field the judge consults before
    the kind's own branch, and it fails the same way for all of them.

    `--allow-unjudgeable` queues them anyway and prints every one, because the
    door has a second caller that cannot act on the refusal: the refresh folds
    the corpus and hands over whatever the corpus yields, and a stop here would
    take out the whole projection over rows the run did not mint and cannot
    repair. The flag is what makes that an accepted debt instead of an unread
    one -- the count is printed every time it is used.
    """
    fatal, warn = [], []
    for n, row in enumerate(rows, 1):
        scope_reason = unjudgeable_scope(row["scope"])
        if scope_reason:
            fatal.append((n, row, scope_reason))
            continue
        kind, literal = row["kind"], row["literal"]
        if kind not in ("grep", "gone") or not literal:
            continue
        reason = unjudgeable_shape(literal)
        if reason:
            (fatal if kind == "grep" else warn).append((n, row, reason))
    # Both of these print ahead of the refusal: a batch that is about to be
    # rejected still gets told everything that is wrong with it, so the author
    # fixes it in one pass instead of one refusal at a time.
    refused = {n for n, _, _ in fatal}
    warn_prose_literals(rows, refused)
    warn_doc_spellings(rows, refused)
    for n, row, reason in warn:
        print(f"     ⚠ 第 {n} 条 {row['kind']} {row['scope']} :: {row['literal']}"
              f"——{reason}", file=sys.stderr)
    if not fatal:
        return
    if args.allow_unjudgeable:
        print(f"     ⚠ 这批里有 {len(fatal)} 条的 scope 或字面量判不了，按 --allow-unjudgeable "
              f"照收——它们的红绿由散文或由一棵装不下它的树决定，真做完了也不一定绿。"
              f"要判得出来，把 scope 写成单个路径、把 literal 换成树上会写出来的名字，"
              f"或按 superseded 退场。", file=sys.stderr)
        for n, row, reason in fatal:
            print(f"     ⚠ 第 {n} 条照收：{row['kind']} {row['scope']} :: "
                  f"{row['literal']}——{reason}", file=sys.stderr)
        return
    lines = [f"第 {n} 条 {row['kind']} {row['scope']} :: {row['literal']}——{reason}"
             for n, row, reason in fatal]
    raise SystemExit(
        f"这些行的 scope 或字面量判不了（{len(fatal)} 条）：\n     "
        + "\n     ".join(lines)
        + "\n  这类行进账以后，它的红绿由树上有没有那句散文决定，而不是那件事做完"
          "没有——已经量到 20 条这样的行读作 landed；scope 不是单个路径的那一类更糟，"
          "它连红绿都没有：账上停在 undecided，且不会被退掉。改掉 scope／字面量再声明；"
          "确实要照原样留下，加 --allow-unjudgeable（每一条照收的都会打印出来）"
    )


def resolve_head(repo: str, rev: str = "HEAD"):
    """The commit `repo` is at, or None when it cannot say.

    Split out from the check because the two failures are different readings of
    one empty answer: a repository that cannot name its revision asked no
    question at all, while one that can and holds the path answered yes. Folded
    together, an unreadable repo would read as "no row is born landed".
    """
    proc = subprocess.run(
        ["git", "-C", repo, "rev-parse", "--verify", f"{rev}^{{commit}}"],
        capture_output=True,
        text=True,
    )
    return proc.stdout.strip() if proc.returncode == 0 else None


def path_is_there(repo: str, rev: str, scope: str) -> bool:
    """Is `scope` in `rev`'s tree? A read, and it creates nothing.

    `cat-file -e` rather than a string match against `ls-tree`: the scope is a
    path, and a path spelled with a trailing slash, or naming a directory, is
    the same object as the one `has(scope)` will be asked about.
    """
    return (
        subprocess.run(
            ["git", "-C", repo, "cat-file", "-e", f"{rev}:{scope}"],
            capture_output=True,
        ).returncode
        == 0
    )


def check_born_landed(rows: "list[dict]", args) -> None:
    """Refuse the `exists` rows whose path the tree already holds.

    `exists` is judged by `has(scope)` and by nothing else, so a path that is
    already in the tree is `landed` on the row's first measurement and stays
    there: the account gains nothing from it, and no reader can tell it apart
    from a row somebody really did. The row is rarely wrong about the tree --
    the path is usually there. It is wrong about what it is asking for: the
    demand is wider than the name, and a narrower thing that already exists has
    taken the name. A receipt naming its own landing is the same question
    answered the other way, which is why this is a refusal with a flag and not
    a prohibition.

    Two cells are *unread* rather than empty and are printed as such: no
    repository to ask, and a repository that cannot name its revision. Neither
    is a refusal -- a batch that cannot be asked about is not a batch that
    answered no -- but neither may pass in silence either.

    Asking is at `--rev` (the tree's HEAD by default) rather than at a stored
    `first_seen_rev`: a row arriving here has not entered the account yet, so it
    has no such revision. A caller that measures a pinned commit passes it here
    too, so both halves of one run ask about the same tree.

    The revision a caller names is the whole question, and that is the second
    ceiling: this answers *does the tree you point at hold it now*, and cannot
    tell a row born landed from one that landed later. Re-run an old batch at a
    later tree and every path that arrived in between reads as born landed -- a
    false red, not a defect. Measured 2026-10-15 over 49 historical batches at
    one revision: of the 7 `exists` rows refused, 4 named a file that entered
    the tree *after* the batch was queued (that test file entered 16:47 local
    while its row entered 08:03Z, so at intake the tree genuinely did not hold
    it) and only 3 were born landed. The receipt flag is
    therefore the wrong exit for that class -- the exit is to pass the batch's
    own revision to `--rev` -- which is why the refusal prints both, and why a
    refusal is evidence about the tree a caller named, not a verdict on the row.

    What this cannot say, and it is the larger half: it only answers a caller
    that named a tree. Without `--repo` it prints that the cell was not read and
    lets the batch through, and the fold's two calls pass `--allow-born-landed`
    unconditionally, because the rows it would refuse there are the receipts a
    landing is ordinarily recorded with. So along the fold's path this is a
    reading -- a count printed every run -- and not a gate, and nobody should
    read the batch it let through as one something checked. The path it does
    gate is the hand-run one, `--tsv` typed at a person's own shell, which is
    also where the one known row of this shape was written.
    """
    repo = getattr(args, "repo", None) or os.environ.get("COGNEVA_REPO")
    wanted = [(n, row) for n, row in enumerate(rows, 1) if row["kind"] == "exists"]
    if not wanted:
        return
    rev = getattr(args, "rev", None) or "HEAD"
    if not repo or not pathlib.Path(repo, ".git").exists():
        print(
            f"     ⚠ 这批里有 {len(wanted)} 条 exists 行，而这一次**没有树可问**"
            f"（--repo 没给、COGNEVA_REPO 也没设上）：它们是不是出生即 landed，"
            f"这一格**没读**——不是「都不是」。",
            file=sys.stderr,
        )
        return
    head = resolve_head(repo, rev)
    if head is None:
        print(
            f"     ⚠ {repo} 里读不出 {rev}（空仓，或者不是这个仓的副本）：{len(wanted)} 条 "
            f"exists 行的出生即 landed 判定**没读**——不是「都不是」。",
            file=sys.stderr,
        )
        return
    born = [(n, row) for n, row in wanted if path_is_there(repo, head, row["scope"])]
    if not born:
        return
    short = head[:8]
    if args.allow_born_landed:
        print(
            f"     ⚠ 这批里有 {len(born)} 条 exists 点到的路径在 {short} 上已经有了——"
            f"进账就在 landed 上，账里不会因为这几条多出一件事。按 --allow-born-landed "
            f"照收，逐条点在这里：",
            file=sys.stderr,
        )
        for n, row in born:
            print(
                f"     ⚠ 第 {n} 条照收：exists {row['scope']}——{short} 上已经有它",
                file=sys.stderr,
            )
        return
    lines = [f"第 {n} 条 exists {row['scope']}——{short} 上已经有它" for n, row in born]
    raise SystemExit(
        f"这些 exists 行点到的路径，树里**已经**有了（{len(born)} 条）：\n     "
        + "\n     ".join(lines)
        + "\n  `exists` 的判据就是「这个路径在不在」，所以在的那一刻它就已经 landed，"
          "此后不会再动：账面上它和一条真做出来的行逐字同形，而它买不到任何东西。\n"
          "  先答一句：你要的是**它**，还是一个**更宽的、它只是窄实例**的东西？"
          "后者改用 `grep` ＋ 一个**今天还不满足**的字面量。\n"
          "  如果这一批是**复跑**（排它的时刻早于这个路径进树的时刻），那「现在有」是假红："
          "把**这一批自己的 rev** 给 `--rev` 再跑一次，量的是当时那棵树。\n"
          "  确实要照原样留下（例如一篇回执在点名它自己刚落地的东西），加 "
          "--allow-born-landed（每一条照收的都会打印出来）"
    )


# The judge word-bounds a literal whose first and last characters are both word
# characters (`needs_word_boundaries` in the measurement layer), and `_` counts
# as one. So a literal that the tree only holds as the *prefix* of a longer
# identifier is matched by `git grep -F` and missed by `git grep -F -w`: the row
# can never turn green, no matter what anybody builds, while reading exactly like
# an unpaid demand. That is the worst shape this account has -- not wrong about
# the tree, wrong about being able to ask it.
#
# Measured over the account's pending `grep` rows on 2026-10-31: 7 of 2072 carry
# this shape, and every one of the 7 named a thing that had been renamed under it
# (`chat_turn` -> `chat_turns`, `APPLY_MEASUREMENT_SQL` ->
# `APPLY_MEASUREMENT_SQL_TEMPLATE`, `disk_trend_days_to_full_recent` ->
# `..._margin`, and `project_contract`, which is the common prefix of eight test
# names in a file). Six were re-pointed that day; the seventh (`Dirty_bytes`) is
# a real debt whose naming is not decided yet, and it is why the fold passes the
# flag: a row this run did not mint and cannot repair must not stop the
# projection from being written.
#
# The query is the judge's own two commands, so this answers the question the
# measurement will ask rather than a lookalike. Asked only when a tree is named,
# and only for `grep` rows: `gone` rows are the other direction (their literal
# has to stay out of the tree, so a prefix match cannot make them unclosable).
WORD_CHARS = re.compile(r"[A-Za-z0-9_]")


def word_bounded(literal: str) -> bool:
    """Whether the judge will put word boundaries around this literal."""
    if not literal:
        return False
    return bool(WORD_CHARS.match(literal[0])) and bool(WORD_CHARS.search(literal[-1]))


def grep_tree(repo: str, rev: str, scope: str, literal: str, word: bool):
    """Ask `git grep` the way the judge asks it: (matched, output)."""
    args = ["git", "-C", repo, "grep", "-n", "-F"]
    if word:
        args.append("-w")
    args.extend(["-e", literal, rev, "--", scope])
    proc = subprocess.run(args, capture_output=True, text=True)
    # 0 = hit, 1 = no hit, anything else = the question could not be asked (a
    # scope this revision does not hold, a literal git rejects). The two are
    # different answers and only one of them is about the row.
    return (proc.returncode == 0, proc.stdout)


def check_unmatchable(rows: "list[dict]", args) -> None:
    """Refuse the `grep` rows whose literal the tree can never settle.

    The row is not wrong about the tree; it is wrong about the question. A
    literal the tree holds only as the prefix of a longer identifier is found by
    `git grep -F` and missed by the `-w` the judge runs, so every pass answers
    "absent" and the row stays pending beside demands that are genuinely
    unpaid -- and it stays there after the work is done, which is what makes the
    two unreadable apart.

    Same two unread cells as the born-landed door and for the same reason: no
    repository named, or one that cannot name its revision, is a cell that was
    not read rather than a batch that answered no. Both print.

    Asking is at `--rev` (HEAD by default), the pair the fold's fourth leg
    measures against, so one run asks about one tree.
    """
    repo = getattr(args, "repo", None) or os.environ.get("COGNEVA_REPO")
    wanted = [
        (n, row) for n, row in enumerate(rows, 1)
        if row["kind"] == "grep" and row["literal"] and word_bounded(row["literal"])
    ]
    if not wanted:
        return
    rev = getattr(args, "rev", None) or "HEAD"
    if not repo or not pathlib.Path(repo, ".git").exists():
        print(
            f"     ⚠ 这批里有 {len(wanted)} 条两端都是词字符的 grep 行，而这一次**没有树可问**"
            f"（--repo 没给、COGNEVA_REPO 也没设上）：它们是不是只以更长标识符的前缀存在，"
            f"这一格**没读**——不是「都不是」。",
            file=sys.stderr,
        )
        return
    head = resolve_head(repo, rev)
    if head is None:
        print(
            f"     ⚠ {repo} 里读不出 {rev}（空仓，或者不是这个仓的副本）：{len(wanted)} 条 "
            f"grep 行的「只以前缀存在」判定**没读**——不是「都不是」。",
            file=sys.stderr,
        )
        return
    # The word-bounded question first: a row the judge can already see costs one
    # call and is the common case for a tree that holds what the row names.
    suspects = []
    for n, row in wanted:
        hit, _ = grep_tree(repo, head, row["scope"], row["literal"], word=True)
        if hit:
            continue
        plain, out = grep_tree(repo, head, row["scope"], row["literal"], word=False)
        if not plain:
            continue
        first = out.splitlines()[0] if out.splitlines() else ""
        # `<rev>:<path>:<line>:<the line itself>`; maxsplit keeps colons that
        # belong to the source line where they are.
        where = first.split(":", 3)[-1].strip()[:80]
        suspects.append((n, row, where))
    if not suspects:
        return
    short = head[:8]
    if args.allow_unmatchable:
        print(
            f"     ⚠ 这批里有 {len(suspects)} 条 grep 的字面量在 {short} 上只以更长标识符的"
            f"前缀存在——判官带词边界，这一行在任何一拍都匹配不上。按 --allow-unmatchable "
            f"照收，逐条点在这里：",
            file=sys.stderr,
        )
        for n, row, where in suspects:
            print(
                f"     ⚠ 第 {n} 条照收：grep {row['scope']} :: {row['literal']}"
                f"——树上只有以它开头的更长的名字（{where}）",
                file=sys.stderr,
            )
        return
    lines = [
        f"第 {n} 条 grep {row['scope']} :: {row['literal']}——树上只有以它开头的更长的名字"
        f"（{where}）"
        for n, row, where in suspects
    ]
    raise SystemExit(
        f"这些 grep 行的字面量，树里**只有**以它开头的更长的名字（{len(suspects)} 条）：\n     "
        + "\n     ".join(lines)
        + "\n  判官对两端都是词字符（`[A-Za-z0-9_]`）的字面量加 `-w`，而 `_` 也是词字符："
          "所以它在每一拍都答「没有」，与真欠账在读数面是同一个字——差别是**它永远不会绿**，"
          "哪怕要的东西早就建好了。\n"
          "  谁在承载这条诉求？把字面量写成那个完整标识符（改名了就写现名），或者按 "
          "superseded 退场再用新判据重声明。\n"
          "  确实要照原样留下，加 --allow-unmatchable（每一条照收的都会打印出来）"
    )


def kubectl() -> list:
    # Overridable so a run from inside the cluster, or with a plain kubectl,
    # does not have to go through sudo -- the script reads its access from the
    # environment rather than assuming this host's.
    return shlex.split(os.environ.get("COGNEVA_KUBECTL", "sudo -n kubectl"))


def psql(sql: str) -> str:
    """Run SQL in the platform's Postgres and return its unaligned output.

    The statement goes in on stdin, never as an argument: it is quoted once here
    and would otherwise be quoted a second time by the shell inside the pod, and
    a literal that happens to hold a `$` or a quote would come out as something
    else. `ON_ERROR_STOP` is what makes a rejected statement a non-zero exit --
    without it psql reports the error on stderr and still exits 0, which would
    read here as "the declarations were queued".
    """
    remote = (
        "PGPASSWORD=$POSTGRES_PASSWORD psql "
        "-U ${POSTGRES_USER:-postgres} -d ${POSTGRES_DB:-cogneva} "
        "-At -v ON_ERROR_STOP=1 -f -"
    )
    cmd = [*kubectl(), "-n", NS, "exec", "-i", POD, "-c", CONTAINER, "--", "sh", "-c", remote]
    proc = subprocess.run(cmd, input=sql.encode("utf-8"), capture_output=True)
    if proc.returncode != 0:
        stderr = proc.stderr.decode("utf-8", "replace").strip()
        if f'relation "{INTAKE}" does not exist' in stderr:
            # Not this batch's fault and not this script's: the table is the
            # migration's to create. Said as itself, because the alternative is
            # a reader concluding the declarations are malformed -- and the fix
            # is a deployment, not an edit here.
            raise SystemExit(
                f"收件台不存在：{INTAKE} 还没建起来——这是迁移还没落地，不是这批声明有问题。\n"
                "    这一次的读数没有交出去。迁移落地后把这一段重跑一遍即可：\n"
                "    声明按（变更 + 文档）幂等，重跑不会重复排队，也不会丢掉任何一条。"
            )
        if 'column "first_seen_rev" does not exist' in stderr:
            # Same class as the two intakes: the column is the migration's to
            # add, and its absence means the deployment predates 040, not that
            # the read was malformed. Failing as itself matters here more than
            # usual -- the alternative is a reader taking the columns that DID
            # come back and treating a later one as the revision, which would
            # put a state or a document name in the recompute's rev column and
            # produce an answer that looks like a reading.
            raise SystemExit(
                "进账修订这一列读不到：change_ledger.first_seen_rev 还没建起来——"
                "迁移 040 没落地，不是这批行有问题。\n"
                "    这一次没有交出去任何一行：读不到修订就交不出这份读数。"
                "迁移落地后重跑即可。"
            )
        if f'relation "{RETIRE_INTAKE}" does not exist' in stderr:
            # Same class as the declaration intake: the table is the migration's
            # to create, and its absence means the deployment predates it, not
            # that the batch is wrong.
            raise SystemExit(
                f"退场收件台不存在：{RETIRE_INTAKE} 还没建起来——迁移没落地，"
                "不是这批退场有问题。\n"
                "    迁移落地后重跑即可：退场按身份幂等，重跑不会重复排队。"
            )
        if f'relation "{REMEASURE_INTAKE}" does not exist' in stderr:
            # Same class again. The difference from the intakes above is what a
            # reader would take from silence: this table's absence leaves the
            # rows saying what a corrected rule used to mean, which looks exactly
            # like "no rule was corrected". The caller must be able to tell a
            # deployment lag from that, so the absence is said as itself.
            raise SystemExit(
                f"重测收件台不存在：{REMEASURE_INTAKE} 还没建起来——迁移 091 没落地，"
                "不是这批重问有问题。\n"
                "    迁移落地后重跑即可：请求按身份幂等，重跑不会重复排队。"
            )
        if f'relation "{REOPEN_TABLE}" does not exist' in stderr:
            # Same class again, and it fails rather than returning nothing for a
            # sharper reason than the others: the caller reads this as a set, and
            # "the table is not there" would arrive as "no row was ever reopened".
            # Those two are opposite readings of the same empty output, and the
            # projection stamps a row from it.
            raise SystemExit(
                f"重开留痕读不到：{REOPEN_TABLE} 还没建起来——迁移没落地，"
                "不是「从来没有任何一行被重开过」。\n"
                "    这一次没有交出去任何一行：读不到这份留痕就交不出这份读数，"
                "别把它当成空集。迁移落地后重跑即可。"
            )
        if 'relation "change_dispatch_state" does not exist' in stderr:
            # Same class as the intake: the table is the migration's to create
            # and its absence means the deployment is old, not that the question
            # was malformed. Non-zero on purpose -- "no rows" must not read as
            # "the pool is fine", and neither must "no table".
            raise SystemExit(
                "派活读数不存在：change_dispatch_state 还没建起来——迁移没落地，"
                "不是「一拍也没停过」。\n"
                "    这个部署要么还在旧版本上，要么根本没跑编排器（不派活的部署不写这张表）。"
            )
        raise SystemExit(f"psql failed (exit {proc.returncode}): {stderr}")
    return proc.stdout.decode("utf-8")


def sql_str(value: str) -> str:
    """A SQL string literal.

    Only the quote is doubled. Backslashes are left alone because the server runs
    with `standard_conforming_strings` on, where they are ordinary characters --
    escaping them too would store a different literal than the one handed in.
    """
    if "\x00" in value:
        raise SystemExit("a declaration field holds a NUL byte; the column cannot store it")
    return "'" + value.replace("'", "''") + "'"


def sql_opt(value: str) -> str:
    return "NULL" if value == "" else sql_str(value)


def check_widths(row: dict, widths: dict = None) -> None:
    for column, max_width in (widths or WIDTHS).items():
        width = len(row[column])
        if width > max_width:
            raise SystemExit(
                f"{row.get('doc') or row.get('source') or row['scope']}: {column} is "
                f"{width} characters, over the {max_width} the column holds -- it "
                f"would collide with a different change"
            )


def parse_rows(path: str, require_band: bool = True) -> "list[dict]":
    """Read declaration rows, refusing the ones that state no band.

    An empty priority cell and the word `unstated` used to arrive here as the
    same value, because this function filled the empty one in. That made the
    closed set's own reason false: `unstated` is a member precisely so a reader
    can tell "the document asked for P0" from "nobody asked", and the fill-in was
    the one place where nobody-asked was rewritten as somebody-said-nobody-asked.
    On 2026-10-21 the owed population was 2196 rows with two of them banded, and
    two of those were indistinguishable from the rest at this door.

    So the empty cell is refused with both routes named: write a band, or write
    `unstated` if nobody can say how urgent it is. `--allow-unbanded` queues them
    anyway and prints every one -- for a replay of a batch written before this
    door existed, which is not the same act as writing a new one.
    """
    text = sys.stdin.read() if path == "-" else pathlib.Path(path).read_text(encoding="utf-8")
    rows = []
    unbanded: "list[str]" = []
    prefixed_doc: "list[str]" = []
    for lineno, line in enumerate(text.splitlines(), 1):
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        parts = line.split("\t")
        if len(parts) < len(REQUIRED):
            raise SystemExit(
                f"{path}:{lineno}: a declaration needs at least "
                f"{', '.join(REQUIRED)} -- got {len(parts)} field(s)"
            )
        values = parts[: len(REQUIRED) + len(OPTIONAL)]
        values += [""] * (len(REQUIRED) + len(OPTIONAL) - len(values))
        row = dict(zip(REQUIRED + OPTIONAL, values))
        # The corpus is rooted at `internal-docs/`, so a relative path is what a
        # reader copying the file's location writes -- and the account already
        # spells those documents by basename while it spells specs by path. Two
        # spellings for one document split it into two names wherever a reader
        # groups by `doc`: measured 2026-10-31 on five rows declared that day
        # with the prefix, standing next to every earlier row without it. Both
        # forms stay readable (`doc_index` keys each file twice); only one is
        # stored.
        doc = row["doc"]
        if doc.startswith("internal-docs/"):
            row["doc"] = doc[len("internal-docs/"):]
            prefixed_doc.append(f"{lineno}: {doc} -> {row['doc']}")
        # The shape the six leaked rows had: a finding that was never split, so
        # the whole line went into `scope` and the literal came out empty. Judged
        # on the shape and not on the literal, because the literal is exactly
        # what is missing, and judged *here*, ahead of the empty-field check,
        # because an empty literal is this shape's symptom -- reporting the
        # symptom sends the author off to write a literal they do not have
        # instead of to split the line they do.
        #
        # It has to be refused on the way in: past this point the row is
        # indistinguishable from a well-formed one to every reader downstream.
        # The judge answers it by kind before it ever reads the scope, so the row
        # sits in the account looking like outstanding work that no look settles,
        # and `build-change-ledger.py` can only *report* it as unsettleable.
        #
        # The retirement door below deliberately has no such check: a retirement
        # names a row that already exists, and this shape is one a row can
        # already be in. Refusing to name them would strand them where they are.
        if SEPARATOR in row["scope"]:
            raise SystemExit(
                f"{path}:{lineno}: 这条 finding 没在 ` :: ` 上拆行 —— 整条落进了 "
                f"scope（{row['scope']!r}）、字面量是空的。先把它拆成 "
                "`<kind> <scope> :: <字面量>` 再声明"
            )
        for column in REQUIRED:
            if row[column]:
                continue
            if column == "literal" and row["kind"] in LITERALLESS:
                continue
            raise SystemExit(f"{path}:{lineno}: {column} is empty")
        # A scope that climbs out of the measured tree, or starts at the root of
        # the host's, names a path this account can never read: the judge asks
        # the tree whether it could hold the scope at all, and a top level that
        # is `..` or `/` is one it cannot. Every pass then answers
        # `scope_outside_tree` -- a reason that is a property of the row, so no
        # revision moves it -- and the row sits in the account looking like
        # outstanding work, forever. That is different from a directory the tree
        # has not created yet, which can arrive; this one cannot.
        # Refused on the way in for the reason the kinds below are. The
        # retirement door stays open: a row already in this shape has to be
        # nameable, or it is stranded exactly where it is.
        scope_parts = row["scope"].split("/")
        if row["scope"].startswith("/") or ".." in scope_parts:
            raise SystemExit(
                f"{path}:{lineno}: scope {row['scope']!r} 指着被量的这棵树之外 —— "
                "判定器问「这棵树能不能装下这个 scope」，`..` 与 `/` 开头的都不是它能装的，"
                "于是每次测量都只回 scope_outside_tree，行永远停在 undecided。"
                "这类身份不属于这本账：另找一棵树去量它，或者按 out_of_scope 退场"
            )
        if row["kind"] in REFUSED_KINDS:
            raise SystemExit(
                f"{path}:{lineno}: `{row['kind']}` 在判定器里没有谓词，这么声明出来的行"
                "只会永远停在 undecided —— 想清楚是哪种发现再写：要那东西存在用 `grep`，"
                "要它消失用 `gone`"
            )
        # Everything else the judge has no predicate for. The two names above are
        # refused with their own words because they are old names for a demand
        # that has a kind. A name outside the tuple below is a vocabulary the
        # caller brought with it, and the fix is either to say which of the
        # hand-written kinds the demand actually is, or -- when the producer
        # mints that vocabulary on purpose, as the code-debt registries do -- to
        # add the kind to the tuple once the judge answers it.
        if row["kind"] not in DECLARED_KINDS:
            raise SystemExit(
                f"{path}:{lineno}: kind {row['kind']!r} 在判定器里没有谓词 —— 收下来的行"
                f"会在第一次测量就回 kind_without_predicate，此后永远停在 undecided。"
                f"收的是：{', '.join(DECLARED_KINDS)}。"
                "「某个东西应当不在」用 `gone`；「某个文件/路径应在」用 `exists`；"
                "「某段文字应在」用 `grep`"
            )
        # The identity says where to look and never what is wanted there. With no
        # words at all, the row reads back as `grep:path:literal` -- the artifact
        # named, the demand absent -- which is the goal a reader falls back to only
        # when nothing else exists, and then it hands the generator a place to look
        # instead of a task. Refused rather than queued: such a row could never be
        # acted on, and it would sit in the backlog looking like outstanding work.
        if not row["title"] and not row["assertion"]:
            raise SystemExit(
                f"{path}:{lineno}: 既没有 title 也没有 assertion —— 身份只说「去哪看」，"
                "不说「要什么」。补一句这次要达成什么（assertion 写完整的断言，title 写"
                "一行摘要，至少其一）"
            )
        # Saying nothing is itself a band, and it is written rather than left
        # empty: the column is NOT NULL, so an empty field would arrive as a
        # value the database has no name for. Either case is accepted, because a
        # band is transcribed from a document by hand and refusing `P0` on its
        # case would send the author to fix a spelling instead of the reading.
        band = (row.get("priority") or "").strip().lower()
        if not band:
            band = DEFAULT_PRIORITY
            unbanded.append(f"{lineno}: {row['scope']} :: {row['literal']}"
                            f"  [{row['doc']}]")
        if band not in PRIORITIES:
            raise SystemExit(
                f"{path}:{lineno}: priority is one of {' '.join(PRIORITIES)} "
                f"-- got {row['priority']!r}"
            )
        row["priority"] = band
        # The face is transcribed from the same document into the literal the
        # account can carry. Naming none is itself a statement and is written
        # rather than left empty: the intake column is NOT NULL with `none` as
        # its default, so an empty field would arrive as a value the account has
        # no name for. A name that folds to nothing is refused with the reason
        # rather than with a list of the accepted faces -- there is no such
        # list: an ASCII name nobody has used before is a face the account gains.
        face = fold_face(row.get("block") or DEFAULT_BLOCK)
        if face is None:
            raise SystemExit(
                f"{path}:{lineno}: block {row.get('block')!r} has no literal the account can "
                "carry (lowercase ascii letters, digits, underscores, starting with a letter). "
                "A face named in Chinese needs one line in BLOCK_ALIASES to transcribe it."
            )
        row["block"] = face
        check_widths(row)
        rows.append(row)
    if unbanded and require_band:
        # Named in full up to a limit rather than counted: the repair is per row,
        # and a count sends the author back to the file to find which ones.
        shown = "\n    ".join(unbanded[:20])
        rest = len(unbanded) - 20
        more = f"\n    ……另外 {rest} 条" if rest > 0 else ""
        raise SystemExit(
            f"{path}: {len(unbanded)} 条申报没写档位（第 8 列空）。\n"
            f"    {shown}{more}\n"
            "  档位是账上给这一行排队的唯一输入；空与「有人答了 unstated」在账上是两个读数，"
            "而这一列现在把两者写成同一个。两条路：\n"
            "    - 写一个档位（p0 p1 p2 p3）；\n"
            "    - 写 `unstated` —— 没人说得出它多急，这也是一句回答。\n"
            "  重放一份写在这道门之前的旧批次，加 --allow-unbanded（每一条照收的都会打印出来）。"
        )
    if unbanded:
        print(f"     ⚠ {len(unbanded)} 条申报没写档位，按 --allow-unbanded 照收"
              "（逐条点名——别把它读成「有人答了 unstated」）：", file=sys.stderr)
        for line in unbanded[:20]:
            print(f"       {line}", file=sys.stderr)
        if len(unbanded) > 20:
            print(f"       ……另外 {len(unbanded) - 20} 条", file=sys.stderr)
    if prefixed_doc:
        print(f"     ⚠ {len(prefixed_doc)} 条 doc 带了 `internal-docs/` 前缀，按账上的名字"
              "（不带前缀）存——同一个文档两种拼法，按 doc 分组的人会把它们读成两篇：",
              file=sys.stderr)
        for line in prefixed_doc[:20]:
            print(f"       {line}", file=sys.stderr)
        if len(prefixed_doc) > 20:
            print(f"       ……另外 {len(prefixed_doc) - 20} 条", file=sys.stderr)
    if not rows:
        raise SystemExit(f"{path}: no declarations in it")
    return rows


def insert_sql(rows: "list[dict]") -> str:
    columns = REQUIRED + OPTIONAL
    values = ",\n  ".join(
        "(" + ", ".join(
            sql_str(row[c]) if c in KEY_COLUMNS else sql_opt(row[c])
            for c in columns
        ) + ")"
        for row in rows
    )
    # DO NOTHING, not an update: a declaration already queued is the same
    # declaration. RETURNING makes the queued count the statement's own answer
    # rather than a number this script assumes.
    return (
        f"INSERT INTO {INTAKE} (" + ", ".join(columns) + ")\nVALUES\n  "
        + values
        + "\nON CONFLICT (kind, scope, literal, doc) DO NOTHING\nRETURNING 1;"
    )


def withdraw_sql(rows: "list[dict]") -> str:
    """Take the given keys back off the intake, reporting what was already folded.

    The keys are matched on the same four columns the intake is keyed on, so a
    batch withdraws by the shape it was declared with. The delete returns
    `folded_at` rather than a row count, because the number that matters is not
    how many rows went but how many of them the fold had already recorded: those
    are no longer the intake's to remove, and reporting them as withdrawn would
    be the wrong answer at exactly the moment a reader comes looking for it.
    """
    keys = ",\n  ".join(
        "(" + ", ".join(sql_str(row[c]) for c in KEY_COLUMNS) + ")"
        for row in rows
    )
    return (
        "WITH gone AS (\n"
        f"  DELETE FROM {INTAKE}\n"
        f"  WHERE ({', '.join(KEY_COLUMNS)}) IN (VALUES\n  {keys})\n"
        "  RETURNING folded_at\n"
        ")\n"
        "SELECT count(*) || '|' || count(folded_at) FROM gone;"
    )


def parse_retire_rows(path: str, default_source: str) -> "list[dict]":
    """The retirement rows a `--tsv` holds: an identity, a reason, and who says so.

    The reason is checked against the closed set here, before the write, so a
    batch with a name outside it fails naming the row. The intake would refuse it
    too -- an ENUM or a CHECK -- but a refused INSERT names no row, and this is the
    one place that can. `literal` may be empty for the two kinds whose identity is
    a path and nothing else, the same exception the declaration parser makes.
    """
    text = sys.stdin.read() if path == "-" else pathlib.Path(path).read_text(encoding="utf-8")
    rows = []
    for lineno, line in enumerate(text.splitlines(), 1):
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        parts = line.split("\t")
        if len(parts) < len(RETIRE_REQUIRED):
            raise SystemExit(
                f"{path}:{lineno}: a retirement needs at least "
                f"{', '.join(RETIRE_REQUIRED)} -- got {len(parts)} field(s)"
            )
        values = parts[: len(RETIRE_REQUIRED) + len(RETIRE_OPTIONAL)]
        values += [""] * (len(RETIRE_REQUIRED) + len(RETIRE_OPTIONAL) - len(values))
        row = dict(zip(RETIRE_REQUIRED + RETIRE_OPTIONAL, values))
        for column in ("kind", "scope", "reason"):
            if not row[column]:
                raise SystemExit(f"{path}:{lineno}: {column} is empty")
        if row["literal"] == "" and row["kind"] not in LITERALLESS:
            raise SystemExit(
                f"{path}:{lineno}: literal is empty, and only {', '.join(LITERALLESS)} "
                "may leave it empty"
            )
        if row["reason"] not in RETIRE_REASONS:
            raise SystemExit(
                f"{path}:{lineno}: reason {row['reason']!r} is not one of "
                f"{', '.join(RETIRE_REASONS)}"
            )
        if not row["source"]:
            row["source"] = default_source
        check_widths(row, RETIRE_WIDTHS)
        rows.append(row)
    if not rows:
        raise SystemExit(f"{path}: no retirements in it")
    return rows


def retire_insert_sql(rows: "list[dict]") -> str:
    """Queue the retirements, replacing a stored one the account has since undone.

    `DO NOTHING` on the identity, not the identity plus a declarer: a row has one
    retirement at a time, so a second classification of the same identity is the
    same retirement, not a second one. Changing a live judgement is still
    withdrawing and re-queuing, not editing in place -- the same rule the
    declaration intake follows for the same reason.

    What cannot be `DO NOTHING` is a stored retirement the account has already
    answered, because the intake row outlives its verdict. `surface_moved` is
    re-read every pass: the tree bringing the scope back makes the account row
    measurable again, and the row it was retired for is `pending` once more --
    while the intake keeps the folded row, and `DO NOTHING` therefore drops the
    next judgement on the floor. The caller reads "already queued", the account
    reads `pending`, and the only way out is a withdrawal nobody knows to make.

    So the conflict fires a replacement unless the account already holds this
    exact retirement: `landed` is a fact the tree established after the caller
    wrote their file, and overwriting it with a stale batch would retire a row
    that now holds.
    """
    columns = RETIRE_REQUIRED + RETIRE_OPTIONAL
    values = ",\n  ".join(
        "(" + ", ".join(sql_str(row[c]) for c in columns) + ")" for row in rows
    )
    return (
        f"INSERT INTO {RETIRE_INTAKE} (" + ", ".join(columns) + ")\nVALUES\n  "
        + values
        + "\nON CONFLICT (kind, scope, literal) DO UPDATE\n"
        "  SET reason = EXCLUDED.reason,\n"
        "      source = EXCLUDED.source,\n"
        "      declared_at = EXCLUDED.declared_at,\n"
        "      folded_at = NULL\n"
        "  WHERE NOT EXISTS (\n"
        "    SELECT 1 FROM change_ledger c\n"
        "    WHERE c.kind = EXCLUDED.kind AND c.scope = EXCLUDED.scope\n"
        "      AND c.literal = EXCLUDED.literal\n"
        "      AND ((c.state = 'retired' AND c.retire_reason = EXCLUDED.reason)\n"
        "           OR c.state = 'landed'))\n"
        "RETURNING (xmax = 0);"
    )


def retire_reconcile_sql(rows: "list[dict]") -> str:
    """Ask, for the identities being queued, which of them the account can act on.

    A retirement names an identity and the fold applies it with an update keyed on
    that identity. When the account holds no such row the update touches nothing,
    the fold still stamps the intake row folded, and the backlog reading goes to
    zero -- so an identity that does not exist is the one retirement outcome the
    intake cannot see. The bytes are where this goes wrong: same scope, a literal
    one character off (a separator a dumper split on, an escape an extractor
    kept), and it is a different identity with nothing comparing the two.

    Counted in three because the three have different repairs: `held` is a
    retirement that will move its row; `declared` is only queued on the
    declaration intake, so retiring it is early rather than wrong; `orphan` is an
    identity this account will never hold, and the retirement is about to be
    recorded as done without doing anything.
    """
    values = ",\n  ".join(
        "(" + ", ".join(sql_str(row[c]) for c in ("kind", "scope", "literal", "reason")) + ")"
        for row in rows
    )
    # The CTEs are spelled out in both statements: one statement's WITH block is
    # gone by the next one, and a second statement reading `orphan` fails with
    # "relation does not exist" -- which reads like a missing table, not like a
    # scope that ended.
    #
    # `will_move` is the split that matters after the conflict rule learned to
    # replace: an identity whose account row is `pending` is the one this
    # retirement is about, while `landed` or an earlier retirement for the same
    # identity is a conclusion the account already reached. Both counts are
    # taken against `state` and never against the intake's `folded_at`, which is
    # exactly the column that was wrong every time this family went wrong.
    cte = (
        "WITH named(kind, scope, literal, reason) AS (VALUES\n  " + values + "\n),\n"
        "held AS (\n"
        "  SELECT n.kind, n.scope, n.literal, c.state, c.retire_reason,\n"
        "         (c.state IN ('pending', 'undecided')) AS will_move\n"
        "  FROM named n JOIN change_ledger c USING (kind, scope, literal)\n"
        "),\n"
        "declared AS (\n"
        f"  SELECT 1 FROM named JOIN {INTAKE} d USING (kind, scope, literal)\n"
        "  WHERE d.folded_at IS NULL\n"
        "),\n"
        "orphan AS (\n"
        "  SELECT kind, scope, literal FROM named n\n"
        "  WHERE NOT EXISTS (SELECT 1 FROM change_ledger c\n"
        "                    WHERE c.kind = n.kind AND c.scope = n.scope\n"
        "                      AND c.literal = n.literal)\n"
        f"    AND NOT EXISTS (SELECT 1 FROM {INTAKE} d\n"
        "                    WHERE d.kind = n.kind AND d.scope = n.scope\n"
        "                      AND d.literal = n.literal AND d.folded_at IS NULL)\n"
        ")\n"
    )
    return (
        cte
        + "SELECT (SELECT count(*) FROM held WHERE will_move),"
        " (SELECT count(*) FROM held WHERE NOT will_move),"
        " (SELECT count(*) FROM declared), (SELECT count(*) FROM orphan);\n"
        + cte
        # One column, so the order is by that column's alias: `ORDER BY 3` counts
        # positions in the select list, and this list holds exactly one.
        + "SELECT line FROM (\n"
        "  SELECT 'settled' || E'\\t' || kind || E'\\t' || scope || E'\\t' || literal"
        " || E'\\t' || state || E'\\t' || coalesce(retire_reason, '-') AS line"
        " FROM held WHERE NOT will_move\n"
        "  UNION ALL\n"
        "  SELECT 'orphan' || E'\\t' || kind || E'\\t' || scope || E'\\t' || literal"
        " || E'\\t' || '-' || E'\\t' || '-' AS line FROM orphan\n"
        ") x ORDER BY line;"
    )


def retire_reconcile_report(out: str) -> None:
    """Print the counts, and name every identity the fold will not move.

    The counts alone send the reader back to the table to find which line was
    the one that matched nothing, and "matched nothing" and "already settled"
    have different repairs -- one is a byte to fix, the other is a judgement the
    account has already acted on."""
    lines = [ln for ln in out.splitlines() if ln.strip()]
    if not lines:
        return
    try:
        will_move, settled, declared, orphan = (int(x) for x in lines[0].split("|"))
    except ValueError:
        # A reading that cannot read itself must say so: printing nothing here
        # would read as "every identity matched".
        print("   ⚠ 身份对账读不出来（那一行不是四个数）——这一次照样排了队，"
              "但没有任何东西核对过它们指的行还在不在。")
        return
    print(f"   身份对账：账上还能被这条退场改写的 {will_move} 条、"
          f"账上已有结论的 {settled} 条、只在申报收件台上 {declared} 条、"
          f"两处都没有 {orphan} 条")
    for ln in lines[1:]:
        fields = ln.split("\t")
        if len(fields) < 6:
            continue
        where, kind, scope, literal, state, reason = fields[:6]
        if where == "settled":
            print(f"      账上已有结论（不会改）  {kind} :: {scope} :: {literal}"
                  f"  [{state}{'' if reason == '-' else '/' + reason}]")
    if orphan:
        print("   ⚠ 这 %d 条折账时不会动任何行：退场按身份更新，账上没有这一行就是空更新，"
              "而收件台照样把它们记成已折、积压照样归零。" % orphan)
        print("     逐条核字面量的字节（多个 `|`、尾上多一个反斜杠、截断的序号都会走到这里）：")
        for ln in lines[1:]:
            fields = ln.split("\t")
            if len(fields) >= 4 and fields[0] == "orphan":
                print("       " + " :: ".join(fields[1:4]))


def retire_withdraw_sql(rows: "list[dict]") -> str:
    """Take the given identities' retirements back off the intake.

    Keyed on the identity and not on the reason, because the reason is the part a
    caller comes here to change: withdrawing to re-queue the same reason is a
    no-op, and withdrawing to re-queue a different one is the only correction the
    intake has. The delete returns `folded_at` rather than a row count for the
    same reason the declaration withdraw does -- whether the fold had already
    acted is the number a reader needs, and it is not the number of rows that went.
    """
    keys = ",\n  ".join(
        "(" + ", ".join(sql_str(row[c]) for c in RETIRE_KEY_COLUMNS) + ")"
        for row in rows
    )
    return (
        "WITH gone AS (\n"
        f"  DELETE FROM {RETIRE_INTAKE}\n"
        f"  WHERE ({', '.join(RETIRE_KEY_COLUMNS)}) IN (VALUES\n  {keys}\n)\n"
        "  RETURNING folded_at\n"
        ")\n"
        "SELECT count(*) || '|' || count(folded_at) FROM gone;"
    )


def parse_retire_keys(path: str) -> "list[dict]":
    """The identities a retirement withdrawal names: the first three columns.

    A full retirement row is accepted, so the batch a caller queued can be handed
    straight back, and so can a file with only the three columns. Anything past
    the third is ignored rather than checked: a reason in a withdrawal is the
    caller saying which retirement they meant, and an identity holds one.
    """
    text = sys.stdin.read() if path == "-" else pathlib.Path(path).read_text(encoding="utf-8")
    rows = []
    for lineno, line in enumerate(text.splitlines(), 1):
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        parts = line.split("\t")
        if len(parts) < len(RETIRE_KEY_COLUMNS):
            raise SystemExit(
                f"{path}:{lineno}: a withdrawal needs {', '.join(RETIRE_KEY_COLUMNS)} "
                f"-- got {len(parts)} field(s)"
            )
        rows.append(dict(zip(RETIRE_KEY_COLUMNS, parts)))
    if not rows:
        raise SystemExit(f"{path}: no retirements to withdraw")
    return rows


def cmd_retire_withdraw(args) -> int:
    rows = parse_retire_keys(args.tsv)
    sql = retire_withdraw_sql(rows)
    if args.dry_run:
        print(sql)
        print(f"-- {len(rows)} retirement key(s), nothing withdrawn (--dry-run)",
              file=sys.stderr)
        return 0
    removed_text, _, folded_text = psql(sql).strip().partition("|")
    removed, folded = int(removed_text or 0), int(folded_text or 0)
    missed = len(rows) - removed
    print(f"撤回 {removed} 条退场")
    if missed:
        print(f"   另外 {missed} 条本来就不在收件台上（先前撤过，或者从没排过）")
    if folded:
        # The declaration door says the same thing for the same reason, and here
        # it is the whole point of the verb: a retirement the fold already acted
        # on has already moved its row, and taking the intake row away does not
        # move the row back. What the next fold writes is the repair.
        print(
            f"   ⚠ 其中 {folded} 条已经折进正本——撤收件台推不回那一行原先的状态。\n"
            "     要改的是理由：撤掉重排一条不同的 reason，下一折按新的那条写。"
        )
    return 0


def cmd_retire(args) -> int:
    rows = parse_retire_rows(args.tsv, args.source)
    sql = retire_insert_sql(rows)
    if args.dry_run:
        print(sql)
        print(retire_reconcile_sql(rows))
        print(f"-- {len(rows)} retirement(s), nothing written (--dry-run)", file=sys.stderr)
        return 0
    out = psql(sql)
    # `RETURNING (xmax = 0)` tells the two answers apart: a row the statement
    # inserted, and a row it replaced. The difference is the reading that went
    # missing -- "already on the intake" covered both a retirement still in
    # force and one the account had already undone.
    marks = [ln.strip() for ln in out.splitlines() if ln.strip() in ("t", "f")]
    queued, replaced = marks.count("t"), marks.count("f")
    already = len(rows) - queued - replaced
    print(f"新排队退场 {queued} 条、改判重排 {replaced} 条、未替换 {already} 条")
    if replaced:
        print("   改判重排的那些：收件台上原有的一条已经折过账，而账上那一行又不是这个结论"
              "（`surface_moved` 的 scope 回到树里就是这样被重新量成 pending 的）。"
              "按新的理由重排，下一折按新的那条写。")
    if already:
        print("   未替换的那些，账上已经有结论：landed（树在那之后立住了），"
              "或者已经按同一个理由退过场。")
    try:
        reconcile = psql(retire_reconcile_sql(rows))
    except SystemExit as exc:
        # The retirements are queued by now, so this must not turn a completed
        # hand-over into a failure exit: say the reading did not run and stop.
        print(f"   ⚠ 身份对账没跑成（退场已经排上了，折账不受影响）：{exc}")
        return 0
    retire_reconcile_report(reconcile)
    return 0


def cmd_retirements(args) -> int:
    """Report the retirement intake's backlog: what is queued and not yet folded.

    The same reading `--pending` gives for declarations, and the same reason for
    existing: a retirement handed over and not yet folded appears here and nowhere
    else, so a backlog that stays non-zero across passes is the one reading that
    says the account has not caught up with what was retired.
    """
    sql = (
        f"SELECT count(*) FROM {RETIRE_INTAKE} WHERE folded_at IS NULL;\n"
        "SELECT kind || E'\\t' || scope || E'\\t' || literal || E'\\t' "
        f"|| reason || E'\\t' || source FROM {RETIRE_INTAKE} "
        "WHERE folded_at IS NULL ORDER BY declared_at, kind, scope, literal;"
    )
    out = psql(sql)
    lines = [ln for ln in out.splitlines() if ln != ""]
    total = lines[0] if lines else "0"
    print(f"退场收件台积压 {total} 条（已声明退场、还没折进正本）")
    for line in lines[1:]:
        # Split on the tab the SQL puts there, not on psql's own field separator:
        # a literal can hold a `|` (the extractor writes alternations that way),
        # and splitting on it printed the reason as part of the literal -- a
        # backlog that reads `12d\ [12h]` names the wrong identity, which is the
        # one thing this listing exists to get right.
        fields = line.split("\t")
        if len(fields) < 4:
            continue
        key = ":".join(fields[:3])
        reason = fields[3]
        source = fields[4] if len(fields) > 4 else "?"
        print(f"    待折   {key}   [{reason}]   <- {source}")
    return 0


def cmd_retired(args) -> int:
    """The account's retired rows: identity, why, and when it went.

    The projection reads the account's `state` but not the two columns that
    explain a `retired` row -- `retire_reason` and `retired_at` -- because the
    door the projection reads (`--states`) is fixed at four fields. So the reason
    a row stopped being owed, which is the whole of what a reader wants in order
    to argue with it, is reachable only here. A retirement is an assertion about
    a row, not a measurement of the tree, and an assertion nobody can read back
    is the deletion the `retired` state exists to avoid.

    The columns are joined by the SQL rather than left as a comma-separated
    select list, the same way `--undecided` does it: psql separates its own
    output fields with a pipe, and scope and literal can hold one, so a reader
    splitting on the pipe would file part of one row against another. Joining in
    the SQL also makes the tab the separator whether or not the caller passed a
    `-F`. Both `retire_reason` and `retired_at` are coalesced for the same
    reason `--undecided` coalesces a reason: a bare NULL in a `||` chain makes
    the whole line NULL, and a retired row whose line vanished would read here as
    a retirement that never happened.
    """
    out = psql(
        "SELECT kind || E'\\t' || scope || E'\\t' || literal || E'\\t' "
        "|| coalesce(retire_reason, '') || E'\\t' "
        "|| coalesce(extract(epoch from retired_at)::bigint, 0) "
        "FROM change_ledger "
        "WHERE state = 'retired' ORDER BY retire_reason, kind, scope, literal;"
    )
    rows = [ln for ln in out.splitlines() if ln.strip()]
    if not rows:
        print("账上没有退场的行：change_ledger 里 state = 'retired' 一条也没有。")
        return 0
    by: "dict[str, int]" = {}
    for line in rows:
        by[line.split("\t")[3]] = by.get(line.split("\t")[3], 0) + 1
    if args.as_tsv:
        # 给机器读的那一版：身份三列分开，理由单独一列。人读的那一版把身份用 `:` 连起来，
        # 而 literal 里可以带 `:`，从那一行反解身份是猜。
        for line in rows:
            print(line)
        return 0
    print("退场的行 " + str(len(rows)) + " 条（"
          + "、".join(f"{k} {by[k]}" for k in sorted(by)) + "）")
    for line in rows:
        kind, scope, literal, reason, epoch = line.split("\t")
        print(f"    {':'.join((kind, scope, literal))}   [{reason}]   {utc(int(epoch))}")
    return 0


HOST_ANSWERED_SQL = (
    "SELECT l.kind || E'\\t' || l.scope || E'\\t' || l.literal || E'\\t' "
    "|| p.state || E'\\t' || p.host_gate "
    "FROM change_ledger l JOIN principle_ledger p "
    "ON l.literal = 'principle: ' || p.slug "
    "WHERE l.state = 'pending' AND l.kind = 'grep' "
    "AND coalesce(p.host_gate, '-') <> '-' "
    "ORDER BY l.literal;"
)


def cmd_host_answered(args) -> int:
    """The rows one account has answered while the other is still asking.

    A principle becomes a row here on the platform account's word that nothing
    enforces it. The answer that may arrive later is a gate in the host's own
    tree, and that gate is a fact the platform account cannot read: its identity
    is a search over one scope of one tree, and the host's carriers are in a
    different repository. So the row can be answered and still be pending, and
    nothing in the account says so -- to a reader it is indistinguishable from a
    rule nobody has written a check for.

    This door is the reading that separates them, and the join is the whole of
    it: a row is counted when the host account holds a gate for its slug and the
    platform account still calls it pending. `host_gate` rather than `state`,
    because the state can still be unmeasured while the carrier is already there,
    and the question being asked -- can the platform tree ever settle this row --
    has the same answer either way.

    The rows come out rather than only the count: a reader who is handed a number
    cannot tell a batch of this month's carriers from one old row counted twice,
    and the fix acts per row.

    Prints a zero as a reading, not as an absence: "no row is in this state" is
    the answer this door exists to be able to give.
    """
    if args.dry_run:
        print(HOST_ANSWERED_SQL)
        return 0
    out = psql(HOST_ANSWERED_SQL)
    rows = [ln for ln in out.splitlines() if ln.strip()]
    if args.as_tsv:
        for line in rows:
            print(line)
        return 0
    if not rows:
        print("没有这样的行：pending 的原则行里，主机账本也找不到一条带门的。")
        return 0
    print(f"主机账本已答、平台队列仍在问的原则行 {len(rows)} 条")
    for line in rows:
        kind, scope, literal, state, gate = line.split("\t")
        print(f"    {':'.join((kind, scope, literal))}   [{state}]   {gate}")
    return 0


def cmd_undecided(args) -> int:
    """The rows no look could settle: identity, and the judge's own reason.

    The caller is the retirement producer, not a person, and the column it needs
    is the one the judge wrote. `--states` cannot carry it: the projection parses
    that output as exactly four fields, and the reason is a fifth. A door of its
    own keeps both contracts intact -- the reading the projection depends on
    unchanged, and the judge's answer reachable where a producer can be handed
    it.

    Rows are ordered by reason and then identity, so a run over the output groups
    the rows that share an exit. The empty reason field is left empty rather than
    filled with a placeholder: a row the loop has not judged yet has no reason,
    and a stand-in would read as one that was decided.

    The columns are joined by the SQL as well as ordered by it, for the same
    reason `--states` does it: psql's own output separates fields with a pipe, and
    a pipe can occur inside a scope or a literal, so a reader splitting on it
    would file part of one row against another.
    """
    out = psql(
        "SELECT kind || E'\\t' || scope || E'\\t' || literal || E'\\t' "
        "|| coalesce(unsettled_reason, '') "
        "FROM change_ledger WHERE state = 'undecided' "
        "ORDER BY unsettled_reason NULLS LAST, kind, scope, literal;"
    )
    sys.stdout.write(out)
    return 0


def cmd_pending(args) -> int:
    if args.as_tsv:
        # The machine-readable half, for the same reason `--retired --as-tsv` has
        # one: the human line joins the identity with `:`, and both scope and
        # literal can carry a `:` of their own, so re-splitting it is a guess.
        # Tabs are joined inside the SQL, not by psql's field separator, because a
        # scope can carry the separator too.
        out = psql(
            "SELECT kind || E'\\t' || scope || E'\\t' || literal || E'\\t' || doc "
            f"FROM {INTAKE} WHERE folded_at IS NULL "
            "ORDER BY declared_at, kind, scope, literal, doc;"
        )
        sys.stdout.write(out)
        return 0
    sql = (
        f"SELECT count(*) FROM {INTAKE} WHERE folded_at IS NULL;\n"
        f"SELECT kind, scope, literal, doc, declared_at FROM {INTAKE} "
        "WHERE folded_at IS NULL ORDER BY declared_at, kind, scope, literal, doc;"
    )
    out = psql(sql)
    lines = [ln for ln in out.splitlines() if ln != ""]
    total = lines[0] if lines else "0"
    print(f"收件台积压 {total} 条（已声明、还没折进正本）")
    for line in lines[1:]:
        fields = line.split("|")
        doc = fields[3] if len(fields) > 3 else "?"
        key = ":".join(fields[:3])
        print(f"    待折   {key}   <- {doc}")
    return 0


def default_face_map() -> str:
    """面主表从哪儿读：平台投影（`governance project` 写出的 13 列 faces.tsv）。

    仓里 2026-11-14 起没有手写名册：声明搬进了图，投影是它的机器写副本。显式注入
    （`COGNEVA_FACES_TABLE` / `COGNEVA_FACES_TSV` / `COGNEVA_FACE_PROJECTION_TSV`）
    只替掉「从哪儿读」，不替掉任何判据。
    """
    explicit = os.environ.get("COGNEVA_FACES_TABLE") or os.environ.get("COGNEVA_FACES_TSV")
    if explicit:
        return explicit
    if os.environ.get("COGNEVA_FACE_PROJECTION_TSV"):
        return os.environ["COGNEVA_FACE_PROJECTION_TSV"]
    state = os.environ.get("COGNEVA_GOVERNANCE_STATE") or os.path.join(
        os.environ.get("XDG_STATE_HOME") or os.path.join(os.path.expanduser("~"), ".local", "state"),
        "cogneva", "governance")
    return os.path.join(state, "faces.tsv")

# 账本的 `block` 是 ASCII（070 的注释：它要穿 SQL、JSONB 与指标标签），面主表的第一列是
# 中文面名。对应只写在这里一次。查不到的值**不**回落成空：`none` 的意思是「这份声明没
# 归到任何面」，与「面写了但属主没填」是两件不同的事，读数分开报——前者要回到入账去补，
# 后者要回面主表去补。
BLOCK_FACE = {
    "tasks": "任务管理",
    "token": "token 管理",
    "resources": "资源管理",
    "principles": "原则管理",
    "change": "变更管理",
    "persistence": "持久化存储",
    "communication": "通信",
    "security": "安全与凭证",
    "install": "安装/升级/回滚",
    "observability": "可观测与告警",
    "ci": "CI/构建/部署",
    "delivery": "商用交付",
    "eval": "可评估",
}

# 五条横切线不在这张表里，也不该在：一条变更归**一个**面，横切是同一个行上的
# 第二个问题。把横切线写进来的结果是这张表看起来有 17 个面，而 `block` 这一列
# 只能装一个——读者会以为它们能被归位，实际上没有任何一行能只属于横切线。


def face_owners(path=None) -> dict:
    """面名 -> 属主。读不到就抛，不返回空表——空表会把「读不到」印成「人人无主」。"""
    path = path or default_face_map()
    owners = {}
    with open(path, encoding="utf-8") as fh:
        for line in fh:
            if line.startswith("#") or not line.strip():
                continue
            cells = line.rstrip("\n").split("\t")
            if len(cells) < 3:
                continue
            owners[cells[0]] = cells[2]
    return owners


def cmd_by_owner(args) -> int:
    """每条 pending 变更归谁——「责任人」这一格今天只到面这一层，所以它答的是面主。

    为什么不写成一列：Postgres 的生成列要求表达式 IMMUTABLE，而「面→人」是会变的配置
    （面主表随交接改）；写成普通列就成了第二份副本，面主一换，几千条旧行同时过期，而
    「责任人」正是最不该过期的那一格。所以账本只存 `block`（面，由声明的来源折叠而来），
    属主在读数时 join 面主表。
    """
    groups = [ln for ln in psql(
        "SELECT block, count(*) FROM change_ledger WHERE state = 'pending' "
        "GROUP BY block ORDER BY 2 DESC, 1;").splitlines() if ln]
    try:
        owners = face_owners(getattr(args, "faces", None))
    except OSError as exc:
        # 读不到面主表 ≠ 每个面都没人管：后者是一个结论，前者是这一读法没判。
        print(f"ledger-declare: 面主表读不到：{exc}", file=sys.stderr)
        return 3
    counts = {}
    for ln in groups:
        block, n = ln.split("|", 1)
        counts[block] = counts.get(block, 0) + int(n)
    # 面主表里的每个面都要出现在这张表上，一行都没有的印 0。`GROUP BY` 只印有行的那些，
    # 于是「这一面账上一行都没有」与「这一面没被问过」在读数上长得一模一样——读者会以为
    # 分母里有它，只是不需要印。2026-10-27 两个持红面（可评估／商用交付）就是这样从
    # 这条读数里消失的：它们不是落后，是从来就**没有过格子**。
    for block in BLOCK_FACE:
        counts.setdefault(block, 0)
    total = owned = unnamed = 0
    rows = []
    for block, n in sorted(counts.items(), key=lambda kv: (-kv[1], kv[0])):
        total += n
        face = BLOCK_FACE.get(block)
        who = owners.get(face, "") if face else ""
        if who:
            owned += n
        elif face:
            unnamed += n
        rows.append((block, n, face or "—", who or ("（面主表里没填）" if face else "（没归到任何面）")))
    if total == 0:
        print("账上没有一条 pending——这不是「都有主」，是没读到活。")
        return 0
    print(f"pending {total} 条：能点到面主的 {owned} 条，"
          f"没归到面的 {total - owned - unnamed} 条，归了面但面主空着的 {unnamed} 条")
    for block, n, face, who in rows:
        print(f"    {block:<14} {n:>5}  owner={who}   面={face}")
    empty = sorted(b for b in BLOCK_FACE if counts.get(b, 0) == 0)
    if empty:
        # 单独一句，因为上表里的 0 与「这一面今天没有待办」不是同一件事：一行都没有的面
        # 底下可能压着整片没入账的活儿（可评估就压着 eval 规格），而这句话只说账面，
        # 不替它们回答「活儿去哪了」。
        print(f"    账上一行都没有的面 {len(empty)} 个："
              + "、".join(f"{b}（{BLOCK_FACE[b]}）" for b in empty))
    unowned = [ln for ln in psql(
        "SELECT kind || ' ' || scope FROM change_ledger "
        "WHERE state = 'pending' AND block = 'none' LIMIT 5;").splitlines() if ln]
    if unowned:
        print("    无主样例（block=none，要回到入账把面补上，不是在账上改）：")
        for ln in unowned:
            print(f"        {ln}")
    return 0


# `principle_ledger.state` 与 `change_ledger.state` 是同一件事的两套方言。互译表写在
# 这里一次，读数与门都从它来——两处各写一半，就会出现「门说一致、读数说冲突」。
STATE_TRANSLATION = {
    "unenforced": {"pending"},
    "enforced": {"landed", "retired"},  # retired 要一句解释：门落了、账行是被撤回的
    "retired": {"retired"},
}
# `enforced ↔ retired` 单独成一组：它**可以**是真的（门由另一条身份落地、这一行被撤回），
# 但必须能给出一句理由，所以它不进「一致」也不进「冲突」，进「需解释」。
NEEDS_EXPLANATION = {("enforced", "retired")}


def cmd_cross_check(args) -> int:
    """两本账的状态对账：同一身份（`literal = 'principle: '<slug>`）应互相印证。

    这不是「两本账都有数」，是**能 join 出对齐**。没有这一条，谁被读都不报错，而
    两边的数各自都成立——那正是两条真值。
    """
    pairs = [ln for ln in psql(
        "SELECT coalesce(p.state,''), c.state, count(*) "
        "FROM principle_ledger p "
        "JOIN change_ledger c ON c.literal = 'principle: '||p.slug "
        "GROUP BY 1, 2 ORDER BY 3 DESC;").splitlines() if ln]
    agree = conflict = explain = 0
    bad_pairs = []
    for ln in pairs:
        p_state, c_state, n = ln.split("|")
        n = int(n)
        allowed = STATE_TRANSLATION.get(p_state, set())
        if c_state in allowed:
            if (p_state, c_state) in NEEDS_EXPLANATION:
                explain += n
            else:
                agree += n
        else:
            conflict += n
            bad_pairs.append((p_state, c_state, n))
    total = agree + explain + conflict
    print(f"两本账对账：同一身份 {total} 条——一致 {agree}，需解释 {explain}，"
          f"**冲突 {conflict}**（不一致的两边各自都成立，读哪本都不报错）")
    for p_state, c_state, n in bad_pairs:
        print(f"    冲突  principle_ledger={p_state or '（空）'} ↔ change_ledger={c_state}"
              f"  {n} 条——身份是 'principle: <slug>'，改哪一边都要先说是哪一边错了")
    return 0


def cmd_coverage(args) -> int:
    """账上的 pending 原则行有多少已经交给任务账——「记录」与「动作」之间的那道门。

    对账靠的是任务 goal 里点名的 slug（`Give the principle \\`<slug>\\` …`），不是任务 id：
    id 是身份的 blake3 前缀，这一侧算不出来（宿主没有 blake3 绑定）。所以这个读数的
    诚实边界写在这里——它答的是「slug 对得上」，不是「id 逐条对上」。
    """
    out = psql(
        "WITH g AS ("
        "  SELECT DISTINCT substring(task->'input'->>'goal' from 'Give the principle `([^`]+)`') AS slug,"
        "         status"
        "  FROM cog_dag_tasks WHERE task_id LIKE 'change-ledger-%'"
        "), p AS ("
        "  SELECT replace(literal,'principle: ','') AS slug, state FROM change_ledger"
        "  WHERE literal LIKE 'principle: %'"
        ") SELECT count(*) FILTER (WHERE state='pending'),"
        "  count(*) FILTER (WHERE state='pending' AND slug IN (SELECT slug FROM g WHERE slug IS NOT NULL)),"
        "  count(*) FILTER (WHERE state='pending' AND slug IN (SELECT slug FROM g WHERE slug IS NOT NULL AND status='completed'))"
        "  FROM p;"
    ).strip()
    if not out:
        print("读不到：账上一条原则行都没有，这不是「都派发了」。")
        return 0
    total, with_task, done = (int(x) for x in out.split("|"))
    without = total - with_task
    pct = (100.0 * with_task / total) if total else 0.0
    print(f"pending 原则行 {total} 条：已交给任务账 {with_task} 条（{pct:.1f}%），"
          f"其中任务已完成 {done} 条；**没有任务的 {without} 条**")
    print("    对账口径：任务 goal 里点名的 slug 与账行 literal 对，不是任务 id 逐条对"
          "（id 是 blake3 前缀，这一侧算不出）——这个数是下界，不是全貌")
    return 0


# 档位与账上生成列之间的唯一一份对应。账按 rank 排序、按 rank 存，读数要印回人能读的
# 名字；两处各写一份会在某天分叉，而分叉的那一份仍会印出一个档位，只是印错。
BAND_BY_RANK = {4: "p0", 3: "p1", 2: "p2", 1: "p3", 0: "unstated"}


def cmd_next(args) -> int:
    """按档位排出的下一条可动的活，带它归哪个面、面主是谁。

    与 `--by-owner` 分工：那个回答「每个面各欠多少」，这个回答「下一条做什么」。
    只印无阻塞的行——一条被 `blocked_reason` 挡着的行排在队头会让每一拍都读到它、
    每一拍都不能动，队头就成了一条永远取不出来的行。被挡的有多少单独印一行：它们
    不是不存在，是这一队取不到。

    `owner` 一列印的是面主表里读到的名字，`none` 是「这一行没归到面」——两者都不是
    空，空会让「读不到」和「没人负责」长得一样。
    """
    limit = args.next if isinstance(args.next, int) else 10
    try:
        owners = face_owners(getattr(args, "faces", None))
    except OSError as exc:
        # 读不到面主表 ≠ 每个面都没人管：后者是一个结论，前者是这一读法没判。
        print(f"ledger-declare: 面主表读不到：{exc}", file=sys.stderr)
        return 3
    blocked = [ln for ln in psql(
        "SELECT count(*) FROM change_ledger "
        "WHERE state = 'pending' AND blocked_reason IS NOT NULL;").splitlines() if ln]
    # No SQL-side LIMIT: the owner is read from the face table, so filtering by
    # it can only happen here. A `LIMIT limit * 20` would hand back the first
    # twenty rows of the highest band and then ask who owns them -- for a face
    # whose rows sit lower down that is a short answer that looks like "no
    # work", which is the one reading this command exists to make impossible.
    rows = [ln for ln in psql(
        "SELECT priority_rank, block, kind, scope, literal FROM change_ledger "
        "WHERE state = 'pending' AND blocked_reason IS NULL "
        "ORDER BY priority_rank DESC, first_seen_at;").splitlines()
        if ln]
    out = []
    for ln in rows:
        rank, block, kind, scope, literal = ln.split("|", 4)
        face = BLOCK_FACE.get(block, "")
        who = owners.get(face, "") if face else ""
        owner = who or "none"
        if args.owner and owner != args.owner:
            continue
        out.append((BAND_BY_RANK.get(int(rank), "?"), face or "—", owner,
                    kind, scope, literal))
        if len(out) >= limit:
            break
    blocked_n = int(blocked[0]) if blocked else 0
    if args.owner:
        print(f"-- 面主 {args.owner} 的下一批（{len(out)} 条；另有 {blocked_n} 条被阻塞，不进这一队）")
    else:
        print(f"-- 下一批（{len(out)} 条；另有 {blocked_n} 条被阻塞，不进这一队）")
    print("band\tface\towner\tkind\tscope\tliteral")
    for band, face, owner, kind, scope, literal in out:
        print(f"{band}\t{face}\t{owner}\t{kind}\t{scope}\t{literal}")
    if not out:
        print("-- 这一队空了：不是「做完了」，是这一档没有可动的行——去看被阻塞的那一队。")
    return 0


def literal_counts(kind: str, scope: str, prefix: str) -> "dict | None":
    """一条键指到 literal 上的那一组行：前缀匹配；一行都没有就是 None。

    用前缀而不是整字，因为账上的 literal 常常是整条表达式，抄进表里会随标点漂移；
    前缀是「我认领的这一条」最短、又能被核对一次的写法。
    """
    sql = ("SELECT state, count(*) FROM change_ledger WHERE state <> 'retired' "
           "AND kind = %s AND scope = %s AND left(literal, %d) = %s GROUP BY 1;"
           % (sql_str(kind), sql_str(scope), len(prefix), sql_str(prefix)))
    counts = {}
    for ln in psql(sql).splitlines():
        if not ln:
            continue
        state, n = ln.split("|")
        counts[state] = int(n)
    return counts or None


def cmd_claims(args) -> int:
    """行动表上的每条待办，账上那一组行还在不在。

    闭环的判据不是「这条待办我做完了」，是**账上那一组行不再是 pending**：行还在，
    说明这一条没到关的时候；行没了，这一条就是过期的，该关；账上一条都对不上，说明
    键写错了——三种情形分开报，因为要做的事完全不同。

    键也可以只指一组的一部分：`ledger:grep:<scope>#<literal 前缀>`。组级键在有几十条
    无关行的文件上判不动——`crates` 那一组压着上千条，而「我认领的那一条」早就 landed
    了；于是认领只能永远报「还在」，它退化成一枚不关的印章，而不是一条闭环。
    """
    path = args.claims
    rows = []
    with open(path, encoding="utf-8") as fh:
        for lineno, line in enumerate(fh, 1):
            line = line.rstrip("\n")
            if line.startswith("#") or line.count("\t") != 3:
                continue
            state, title = line.split("\t", 2)[:2]
            # 只读最后一格：正文里举一个键的写法是教人怎么写，不是又认领了一次。
            # 整行搜索会把「解释语法」的那半句当成第二个键，写的人于是只能绕开说明。
            keycell = line.rsplit("\t", 1)[-1]
            m = re.search(r"ledger:(grep|exists|gone):([^\s｜#]+)(?:#([^\s｜]+))?", keycell)
            if m:
                rows.append((lineno, state, m.group(1), m.group(2), m.group(3)))
            elif "ledger:none" in keycell:
                rows.append((lineno, state, None, None, None))
    keyed = [r for r in rows if r[2]]
    if not keyed:
        print(f"{path}：没有一条待办带账上的键——这一拍读不出闭环，读不出不是「都闭环了」。")
        return 0
    # 组级键一次问完；literal 级键各自问自己那一段，免得把同组里别人的行算进来。
    group_keys = sorted({(k, s) for _, _, k, s, lit in keyed if not lit})
    live = {}
    if group_keys:
        sql = ["SELECT kind, scope, state, count(*) FROM change_ledger WHERE state <> 'retired' "
               "AND (kind, scope) IN (" +
               ",".join("('%s','%s')" % (k.replace("'", "''"), s.replace("'", "''"))
                        for k, s in group_keys) +
               ") GROUP BY 1,2,3;"]
        for ln in psql("\n".join(sql)).splitlines():
            if not ln:
                continue
            kind, scope, state, n = ln.split("|")
            live.setdefault((kind, scope), {})[state] = int(n)
    stale = unknown = 0
    for lineno, state, kind, scope, lit in keyed:
        name = "ledger:%s:%s%s" % (kind, scope, "#" + lit if lit else "")
        counts = literal_counts(kind, scope, lit) if lit else live.get((kind, scope))
        if counts is None:
            unknown += 1
            print(f"    行 {lineno:<4} {state:<8} {name}  ⇒ 账上一行都不对——键写错了")
            continue
        pending = counts.get("pending", 0)
        if pending:
            print(f"    行 {lineno:<4} {state:<8} {name}  ⇒ pending {pending} 条（还在）")
        else:
            stale += 1
            landed = counts.get("landed", 0)
            print(f"    行 {lineno:<4} {state:<8} {name}  ⇒ **没有 pending 了**"
                  f"（landed {landed}）——这一条该关，不是该继续等着")
    print(f"    合计：带键 {len(keyed)} 条——还在 {len(keyed) - stale - unknown}，过期该关 {stale}，键对不上 {unknown}；"
          f"另有 {len(rows) - len(keyed)} 条写着 ledger:none（账装不下，键判不了）")
    # 末行是给机器读的：上面那一行是给人读的，判据写在句子里就没人判得动。这四分
    # 各自对应一种修法（没键＝这一条根本没接上账；键错＝名字与账对不上；过期＝这一条
    # 该关），所以分开印而不是合成一个「有几条不对」。
    print(f"claims_rows={len(rows)} claims_keyed={len(keyed)} "
          f"claims_live={len(keyed) - stale - unknown} claims_stale={stale} "
          f"claims_key_mismatch={unknown} claims_unkeyed={len(rows) - len(keyed)}")
    return 0


BLOCK_REASONS = (
    "pool_unavailable",
    "upstream_reading",
    "owner_decision",
    "external_input",
    "dependency",
)


def parse_block_rows(path: str) -> "list[dict]":
    """一份阻塞声明：身份、原因、以及**结束这次等待的条件**。

    条件不是备注，是让后来的人不必回来问当初写下这一行的人：它可以被复读推翻，
    所以不能为空，也不能只有几个字。原因取闭集，因为它要被分组计数——自由文本
    会产出跟行数一样多的类别，读起来像「每一条都不一样」，也就等于没有分类。
    """
    rows = []
    with open(path, encoding="utf-8") as fh:
        for lineno, line in enumerate(fh, 1):
            line = line.rstrip("\n")
            if not line.strip() or line.startswith("#"):
                continue
            parts = line.split("\t")
            if len(parts) != 5:
                raise SystemExit(
                    f"{path}:{lineno}: 一行阻塞声明要五格"
                    "（kind、scope、literal、原因、结束条件），这一行有 %d 格" % len(parts)
                )
            kind, scope, literal, reason, condition = (p.strip() for p in parts)
            if reason not in BLOCK_REASONS:
                raise SystemExit(
                    f"{path}:{lineno}: 原因 {reason!r} 不在闭集里；"
                    f"能用的是 {', '.join(BLOCK_REASONS)}"
                )
            if len(condition) < 8:
                raise SystemExit(
                    f"{path}:{lineno}: 结束条件只有 {len(condition)} 个字——"
                    "它不是备注，是让后来的人不必回来问的条件"
                )
            rows.append({"lineno": lineno, "kind": kind, "scope": scope,
                         "literal": literal, "reason": reason, "condition": condition})
    if not rows:
        raise SystemExit(f"{path}: 一条阻塞声明都没有——空文件不是「没有阻塞」")
    return rows


def block_sql(rows: "list[dict]", clear: bool) -> str:
    values = ",".join(
        "(%s,%s,%s,%s,%s)" % (
            sql_str(r["kind"]), sql_str(r["scope"]), sql_str(r["literal"]),
            "NULL" if clear else sql_str(r["reason"]), "NULL" if clear else sql_str(r["condition"]),
        )
        for r in rows
    )
    if clear:
        assignment = ("blocked_reason = NULL, unblock_condition = NULL, "
                      "blocked_since = NULL")
    else:
        assignment = ("blocked_reason = b.reason, unblock_condition = b.condition, "
                      "blocked_since = COALESCE(c.blocked_since, now())")
    return (
        "WITH b(kind, scope, literal, reason, condition) AS (VALUES " + values + "),"
        " u AS ("
        "  UPDATE change_ledger c SET " + assignment +
        "  FROM b WHERE c.kind = b.kind AND c.scope = b.scope AND c.literal = b.literal"
        "    AND c.state NOT IN ('landed', 'retired')"
        "  RETURNING 1"
        "), miss AS ("
        "  SELECT b.kind, b.scope, b.literal, c.state"
        "  FROM b LEFT JOIN change_ledger c"
        "    ON c.kind = b.kind AND c.scope = b.scope AND c.literal = b.literal"
        "  WHERE c.kind IS NULL OR c.state IN ('landed', 'retired')"
        ") SELECT (SELECT count(*) FROM u),"
        "  (SELECT count(*) FROM miss),"
        "  coalesce((SELECT string_agg(kind||':'||scope||':'||literal"
        "            ||'（'||coalesce(state,'账上没有这一行')||'）', '; ') FROM miss), '')"
    )


def cmd_block(args) -> int:
    """把「在等谁、等到什么结束」写进账上那一行。

    阻塞不是第五种状态：状态由量的人写，阻塞由等的人写，两者正交。所以这条命令
    只动三列，绝不动 `state`——一条被阻塞的变更仍然是 pending，它只是没在动。
    """
    rows = parse_block_rows(args.tsv)
    clear = bool(args.unblock)
    sql = block_sql(rows, clear)
    if args.dry_run:
        print(sql + ";")
        return 0
    out = psql(sql + ";").strip()
    done, missed, names = (out.split("|") + ["", ""])[:3] if out else ("0", "0", "")
    verb = "解除阻塞" if clear else "记为阻塞"
    print(f"{verb}：写进账上 {done} 行")
    if int(missed or 0):
        print(f"    **{missed} 行没写进去**——它们要么账上没有这一行，要么已经落了地：{names}")
        print("    这不是「顺便跳过」：声明里点名的身份在账上不存在，说明身份的写法与账行对不上，"
              "要么改声明，要么先把那一行入账")
        return 1
    return 0


def parse_face_rows(path: str) -> "list[dict]":
    """一份面归位声明：身份、面、以及**凭什么是这个面**。

    `why` 不是备注。面是「引用它的文档都认了哪一面」的折叠，而这里要做的是给
    当时没写面的那一行补上一个答案——补的人必须说出是哪份文档的哪句话把它归到
    这一面，否则这就是一条凭印象分派、后来没人能复核的工作。
    """
    rows = []
    with open(path, encoding="utf-8") as fh:
        for lineno, line in enumerate(fh, 1):
            line = line.rstrip("\n")
            if not line.strip() or line.startswith("#"):
                continue
            parts = line.split("\t")
            if len(parts) != 5:
                raise SystemExit(
                    f"{path}:{lineno}: 一行面归位要五格（kind、scope、literal、面、凭据），"
                    "这一行有 %d 格" % len(parts)
                )
            kind, scope, literal, block, why = (p.strip() for p in parts)
            face = fold_face(block)
            if face is None or face == "none":
                raise SystemExit(
                    f"{path}:{lineno}: 面 {block!r} 折不成账上那一列的字面量"
                    "（小写 ASCII 字母开头，字母/数字/下划线）；中文面名先在 BLOCK_ALIASES 里"
                    "登记一行，空与 none 不是这里要归的面"
                )
            if len(why) < 8:
                raise SystemExit(
                    f"{path}:{lineno}: 凭据只有 {len(why)} 个字——它要说出是哪份文档的"
                    "哪句话把这个变更归到这一面"
                )
            rows.append({"lineno": lineno, "kind": kind, "scope": scope,
                         "literal": literal, "block": face, "why": why})
    if not rows:
        raise SystemExit(f"{path}: 一条面归位都没有——空文件不是「都归好位了」")
    return rows


def face_sql(rows: "list[dict]") -> str:
    """给来源补面，不碰账。

    改的是收件台上那一行，因为 `change_ledger.block` 是 Postgres 的生成列
    （`GENERATED ALWAYS AS (change_ledger_block(sources))`）：直接写账会被数据库
    拒绝，绕过它写 `sources` 又是手改折叠的输入。清掉 `folded_at` 让下一趟折账
    重新读这一行，面就从来源重新折出来——修正走的是同一条路，没有第二条。

    两个不动手的理由分开数：来源里已经有**另一个**具名面时不动（两个文档各认一面
    的折叠结果是 `none` 加一条冲突读数，替它们挑一个是把别人没选的那一面写上去），
    收件台上根本没有这一身份时不动，并且单独点名——那是身份写法与申报对不上。
    """
    values = ",".join(
        "(%s,%s,%s,%s)" % (sql_str(r["kind"]), sql_str(r["scope"]),
                           sql_str(r["literal"]), sql_str(r["block"]))
        for r in rows
    )
    return (
        "WITH b(kind, scope, literal, block) AS (VALUES " + values + "),"
        " hit AS ("
        "  SELECT b.kind, b.scope, b.literal, b.block,"
        "         count(d.kind) AS intake_rows,"
        "         count(*) FILTER (WHERE COALESCE(d.block, 'none') = 'none') AS unnamed,"
        "         array_agg(DISTINCT d.block) FILTER ("
        "           WHERE COALESCE(d.block, 'none') <> 'none'"
        "             AND d.block <> b.block) AS others"
        "  FROM b LEFT JOIN " + INTAKE + " d"
        "    ON d.kind = b.kind AND d.scope = b.scope AND d.literal = b.literal"
        "  GROUP BY 1, 2, 3, 4"
        "), u AS ("
        "  UPDATE " + INTAKE + " d SET block = h.block, folded_at = NULL"
        "  FROM hit h"
        "  WHERE d.kind = h.kind AND d.scope = h.scope AND d.literal = h.literal"
        "    AND COALESCE(d.block, 'none') = 'none'"
        "    AND h.others IS NULL"
        "  RETURNING 1"
        ") SELECT (SELECT count(*) FROM u),"
        "  (SELECT count(*) FROM hit WHERE intake_rows = 0),"
        "  (SELECT count(*) FROM hit WHERE others IS NOT NULL),"
        "  coalesce((SELECT string_agg(literal || '（已具名：'"
        "            || array_to_string(others, ',') || '）', '; ')"
        "            FROM hit WHERE others IS NOT NULL), ''),"
        "  coalesce((SELECT string_agg(literal, '; ')"
        "            FROM hit WHERE intake_rows = 0), '')"
    )


def cmd_set_face(args) -> int:
    """给账上一行的来源补上它当时没写的面。

    面不是一列可以随手改的字段：账上那一列是 `sources` 的生成列，答案由引用这份
    变更的文档共同给出。所以这条命令只写收件台，然后把那一行标成待折——下一次折账
    按来源重算，账上的面跟着变。**它永远不改账。**
    """
    rows = parse_face_rows(args.tsv)
    sql = face_sql(rows)
    if args.dry_run:
        print(sql + ";")
        return 0
    out = psql(sql + ";").strip()
    parts = (out.split("|") + [""] * 5)[:5] if out else [""] * 5
    written, missing, conflicted, conflict_names, missing_names = parts
    print(f"面归位：写进来源 {written} 条（下一趟折账按来源重算，账上的面跟着变）")
    rc = 0
    if int(conflicted or 0):
        print(f"    **{conflicted} 条没动**——来源里已经有另一个具名面：{conflict_names}")
        print("    两个文档各认一面时折叠的答案是 none 加一条冲突读数；替它们挑一个，"
              "就是把另一份文档没选的那一面写上去。要改的是那份文档。")
        rc = 1
    if int(missing or 0):
        print(f"    **{missing} 条没动**——收件台上没有这个身份：{missing_names}")
        print("    这是身份写法与申报对不上，不是「顺便跳过」：改声明，或先把那一行申报进来。")
        rc = 1
    return rc


def cmd_queue(args) -> int:
    """账本自己的排队顺序——以及这个顺序里有多少是**没人定过档**的。

    档不能被派生：`priority_rank` 只从声明带的 citation 折叠，没人为它说过话就是 0。
    所以「89% 是 0 档」不是排序坏了，是**排序退化成先到先做**——这本身是一条可以写下
    来的规则（已交付未关的插队、有档的按档、没档的按年龄），不是随机，但也不是有人
    排过的队。这条读数把两件事分开印：谁在队头，以及队里有多少条根本没人定过档。
    """
    limit = int(getattr(args, "limit", 20) or 20)
    out = psql(
        "SELECT count(*),"
        "  count(*) FILTER (WHERE blocked_reason IS NOT NULL),"
        "  count(*) FILTER (WHERE blocked_reason IS NULL AND priority_rank = 0)"
        " FROM change_ledger WHERE state = 'pending';"
    ).strip()
    if not out:
        print("读不到：账上一条 pending 都没有，这不是「队伍空了」。")
        return 0
    total, blocked, unstated = (int(x) for x in out.split("|"))
    live = total - blocked
    print(f"账上 pending {total} 条：被阻塞的 {blocked} 条不在这条队里（它们在等，不是在排队），"
          f"可排队的 {live} 条，其中 **{unstated} 条没有档**")
    if unstated and live:
        print(f"    没档 = 没有任何声明为它说过「多急」。它们不是「不急」，是**没人判过**；"
              f"队列里它们按先到先做排（占可排队里的 {100.0 * unstated / live:.1f}%）")
    # The columns are joined with a tab here and split on one below, rather than
    # read as psql's default `|` columns: `literal` is free text and a regex or a
    # shell word puts a `|` in it, which shifts every column after it.
    rows = psql(
        "SELECT kind || E'\\t' || scope || E'\\t' || coalesce(literal, '')"
        " || E'\\t' || coalesce(priority_rank::text, '')"
        " || E'\\t' || (delivered_rev IS NOT NULL)::text"
        " || E'\\t' || coalesce(block, '')"
        "  || E'\\t' || to_char(first_seen_at, 'YYYY-MM-DD')"
        " FROM change_ledger WHERE state = 'pending' AND blocked_reason IS NULL"
        " ORDER BY (delivered_rev IS NOT NULL) DESC, priority_rank DESC,"
        "          measured_at ASC NULLS FIRST, first_seen_at ASC"
        f" LIMIT {limit};"
    )
    for ln in rows.splitlines():
        if not ln:
            continue
        kind, scope, literal, rank, delivered, block, seen = ln.split("\t", 6)
        why = "已交付未关" if delivered == "t" else (f"p{4 - int(rank)}" if int(rank) else "没档·最老先做")
        face = BLOCK_FACE.get(block, block)
        what = (literal or scope)[:60]
        print(f"    [{why}] {face}  {kind}:{scope}  — {what}  (入账 {seen})")
    return 0


def cmd_blocked(args) -> int:
    """账上现在被阻塞的变更——以及挡在它们前面的都是什么。"""
    # Joined with a tab, not read as psql's default `|` columns. A literal is
    # free text: on 2026-10-26 one holding `|name|` shifted every column after
    # it, and this reading counted 2067 pool-blocked rows as "2066
    # pool_unavailable, 1 name" -- a wait on a person that never existed.
    #
    # `state = 'pending'` is the same population the block writer writes: it
    # only ever stamps a pending row, and a wait has to be cleared when the row
    # stops being owed. Rows that left the queue before that clearing was in
    # place still carry one, and counting them here would report a change as
    # waiting on the pool that nothing is waiting on any more -- the same
    # invented wait as above, arriving by a different route.
    out = psql(
        "SELECT kind || E'\\t' || scope || E'\\t' || coalesce(literal, '')"
        " || E'\\t' || blocked_reason"
        " || E'\\t' || coalesce(block, '')"
        " || E'\\t' || coalesce(priority_rank::text, '')"
        " || E'\\t' || to_char(blocked_since, 'YYYY-MM-DD\"T\"HH24:MI:SS')"
        " || E'\\t' || coalesce(unblock_condition, '')"
        " FROM change_ledger"
        " WHERE state = 'pending' AND blocked_reason IS NOT NULL"
        " ORDER BY blocked_since, kind, scope, literal;"
    )
    lines = [ln.split("\t", 7) for ln in out.splitlines() if ln]
    if not lines:
        print("账上没有一条被阻塞的变更——这可能是真好，也可能是没人把等待写进来；"
              "区别在于声明面有没有跑过，不在这条读数里")
        return 0
    by_reason: "dict[str, int]" = {}
    for fields in lines:
        reason = fields[3]
        by_reason[reason] = by_reason.get(reason, 0) + 1
    print(f"账上被阻塞的变更 {len(lines)} 条：" +
          "，".join(f"{r} {n}" for r, n in sorted(by_reason.items(), key=lambda kv: -kv[1])))
    for kind, scope, literal, reason, block, rank, since, cond in lines:
        face = BLOCK_FACE.get(block, block)
        print(f"    {since}  [{reason}] {face}  {kind}:{scope}:{literal}")
        print(f"        到这个条件结束：{cond}")
    return 0


def cmd_declare(args) -> int:
    rows = parse_rows(args.tsv, require_band=not getattr(args, "allow_unbanded", False))
    # Shape first, and on `--dry-run` too: the fold is validated through the
    # same door before the platform is involved, so a row that cannot close is
    # named at the step that produced it rather than queued and read as
    # outstanding work for as long as the account lives.
    check_row_shapes(rows, args)
    # The second shape a row can be born wrong in, and the one the account
    # cannot show afterwards: a path the tree already holds makes the row
    # `landed` on its first measurement, and a landed row reads the same
    # whether it was asked for or merely noticed. Both checks run on
    # `--dry-run`, so the refresh meets them at step 1 over the fold it just
    # produced rather than at step 6 over a batch it cannot take back.
    check_born_landed(rows, args)
    # The third shape a row can be born unclosable in: a literal the tree only
    # holds as the prefix of a longer identifier, which the judge's word
    # boundaries can never match. It reads as an unpaid demand forever, so it is
    # refused here rather than discovered years later by reading the bytes.
    check_unmatchable(rows, args)
    sql = insert_sql(rows)
    if args.dry_run:
        print(sql)
        print(f"-- {len(rows)} row(s), nothing written (--dry-run)", file=sys.stderr)
        return 0
    out = psql(sql)
    # psql prints the statement's command tag after the returned rows even under
    # `-t` -- the run's output is the tuples and then `INSERT 0 <n>`. Counting
    # every non-empty line therefore counted the tag as a queued row, so a batch
    # of seven reported eight and a fully idempotent re-run reported one. The
    # number printed here is the one a reader takes away, so the tag is dropped.
    queued = sum(
        1
        for ln in out.splitlines()
        if ln.strip() and not COMMAND_TAG.match(ln.strip())
    )
    already = len(rows) - queued
    print(f"新排队 {queued} 条，已在收件台上 {already} 条（同一个变更+同一篇文档只留一条）")
    if already:
        print("   已在的那些原样留着：改一条声明要撤回它再重声明，不是原地改。")
    return 0


def cmd_states(args) -> int:
    """Dump the account's rows: kind, scope, literal and state, tab-separated.

    The columns, not a joined identity: the account keys a row on the three
    parts and joins them with colons, which for `exists`/`missing` leaves a
    trailing one. A reader that wants the projection's spelling has to re-spell
    from the parts, and it can only do that if the parts are what it is given.
    Tabs come out of the SQL because psql's own `-t` output is pipe-separated
    and this is meant to be read as the TSV a reader can hand to the projection.

    `--sources` adds the declaring documents as a JSON array -- JSON, not a
    delimited list, because a document name could hold any separator chosen, and
    a separator that can occur in the data does not separate it. It rides in the
    same statement as the states, so a row and its documents are one read of one
    row rather than two reads that the declarer can run between.

    `--revs` adds `first_seen_rev` as a fifth column, before `--sources`. It is
    what the entry-verdict recompute reads: that answer is "was this row already
    true at the revision it entered on", so the revision has to ride out with the
    row. Opt-in for the same reason `--sources` is -- the projection parses this
    output as exactly four fields. A row declared before migration 040 landed has
    no revision and the column comes out empty; that is a fact about the row, not
    a reason to drop it, and the recompute counts it as `no_rev_recorded` rather
    than folding an empty string into a revision.

    `--content` adds `title` and `assertion`, after everything the other two add.
    The account keys a row on `(kind, scope, literal)`, so a re-declaration under
    the same identity overwrites the first rather than adding a second -- this is
    the only door that shows which words survived a correction.

    `--priority` adds the row's band: the highest its citing documents asked for,
    or `unstated` when none of them said. It is a column of the row and not of a
    source, so a row several documents asked for at different bands answers with
    the one to act on. Opt-in like the rest, and appended last, so a reader that
    wants only the four fields it has always parsed keeps getting exactly those.

    `--block` adds the row's face, after `--priority`. The fold is asked for
    rather than re-derived here: the answer is "which face did the citing
    documents agree on", and a host that re-implemented the agreement would be
    reading a second copy of it -- the copy that drifts the day a face is added.
    Appended after the band, before the origin, for the same reason as the band.

    `--origin` adds what the same predicate read at the parent revision of the
    row's landing, after everything else. A `landed` state says the artifact is
    in the tree and cannot say whether this landing brought it or found it
    already there -- the two are one population on every column the account
    kept, which is how a pile of recordings reads as a pile of work. The
    values are the measurer's: `absent` (the parent did not hold it, so the
    landing brought it), `satisfied` (the parent held it), `unsettled:<reason>`
    (the predicate could not answer there either), `unreadable` (no parent to
    ask: a root commit, a shallow clone). Empty is "not measured", which is
    every row written before migration 075, and it is not the same answer as
    any of the four.
    """
    columns = ["kind", "scope", "literal", "state"]
    if args.revs:
        # coalesce, not a bare column: a NULL here is "declared before 040", and
        # an empty field says that without turning the whole dump into a failure.
        columns.append("coalesce(first_seen_rev, '')")
    if args.sources:
        columns.append(
            "coalesce((SELECT jsonb_agg(e->>'doc') FROM jsonb_array_elements(sources) e "
            "WHERE e->>'doc' <> ''), '[]'::jsonb)::text"
        )
    if args.content:
        # coalesce, not a bare column: both are nullable, and a row declared with
        # only one of the two says that with an empty field rather than a NULL the
        # reader has to know how to spell. Appended last so the positions the two
        # positional readers depend on -- the fourth field for the projection, the
        # fifth for the recompute -- do not move when a caller opts in.
        columns.append("coalesce(title, '')")
        columns.append("coalesce(assertion, '')")
    if args.priority:
        # The row's band is the highest its citing documents asked for, computed
        # here because the account is the one that holds the sources: a host that
        # re-derived it would need its own copy of the ranking, and the ranking it
        # copied would be the one that drifts the day a band is added. The bands
        # are ranked in the statement rather than compared as text, because `p2`
        # sorts above `p10`-style text but below `p3` only by accident of
        # spelling, and an empty source list has to answer `unstated` rather than
        # fall out of the CASE as NULL.
        columns.append(
            "coalesce(("
            "SELECT CASE max(CASE e->>'priority'"
            " WHEN 'p0' THEN 4 WHEN 'p1' THEN 3 WHEN 'p2' THEN 2 WHEN 'p3' THEN 1"
            " ELSE 0 END)"
            " WHEN 4 THEN 'p0' WHEN 3 THEN 'p1' WHEN 2 THEN 'p2' WHEN 1 THEN 'p3'"
            " ELSE 'unstated' END"
            " FROM jsonb_array_elements(sources) e), 'unstated')"
        )
    if args.block:
        # The face is the fold the account itself computes over the citations,
        # asked for by name so the answer is that function's -- one definition,
        # read from here as well as ordered by in the dispatch pass.
        columns.append("change_ledger_block(sources)")
    if args.origin:
        # coalesce, not a bare column: NULL is "written before the measurer kept
        # a parent reading", which is a fact about the row and must not turn the
        # whole dump into a failure. It is kept distinct from the measurer's own
        # `unreadable`, which is the parent revision being missing for a row
        # this measurer did look at.
        columns.append("coalesce(parent_observation, '')")
    sql = (
        "SELECT " + " || E'\\t' || ".join(columns) + " FROM change_ledger "
        "ORDER BY kind, scope, literal;"
    )
    if args.dry_run:
        # The column order IS the contract -- the projection parses four fields
        # and the recompute reads the fifth, so which expression lands in which
        # position decides what both of them see. Printing the statement without
        # running it is the only way to put a predicate on that order from a host
        # that cannot reach the account.
        print(sql)
        return 0
    sys.stdout.write(psql(sql))
    return 0


def declared_moved_scopes(repo, declarations) -> "dict | None":
    """`scope -> (commit, date, doc)` for the declarations whose evidence holds.

    None means the declarations could not be read *and checked*, which is not the
    same answer as nobody having declared one: a door that said "nothing moved"
    whenever git was missing would file a decision as an accident, and the reader
    has no way to tell those two apart afterwards. Every declaration is verified
    against the tree rather than taken on faith -- the named commit has to exist
    and have to delete the scope -- because a word that says "by decision" is
    worth nothing if it points at the wrong commit.

    The check is the drill's own (`load_moved_surfaces` + `verified_moved_scopes`)
    rather than a second reader of the same file: two readers of one declaration
    drift, and the retire path already answers this question one way.
    """
    drill = pathlib.Path(__file__).with_name("ledger-rebuild-drill.py")
    try:
        spec = importlib.util.spec_from_file_location("ledger_rebuild_drill", drill)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        return module.verified_moved_scopes(
            pathlib.Path(repo), "HEAD", module.load_moved_surfaces(declarations))
    except Exception as exc:     # noqa: BLE001 -- a read door answers, it does not crash
        print(f"reopened: moved-surface declarations not checked: {exc}", file=sys.stderr)
        return None


def label_moved_surfaces(text: str, moved: "dict | None") -> str:
    """Rewrite `surface_gone` to `surface_moved` for the scopes a declaration names.

    `moved is None` is "the declarations could not be checked" and leaves every
    word as the account gave it -- the door keeps answering, and the word it
    answers with is the one that claims nothing.

    Matched on the whole scope, not a prefix: a declaration names the artifact
    that left, and a sibling path that happened to share its first characters is
    a different row. The line's other columns are handed back untouched, empty
    literal included.
    """
    if moved is None:
        return text
    out = []
    for line in text.splitlines():
        parts = line.split("\t")
        if len(parts) >= 4 and parts[3] == "surface_gone" and parts[1] in moved:
            parts[3] = "surface_moved"
        out.append("\t".join(parts))
    return "\n".join(out) + ("\n" if out else "")


def cmd_reopened(args) -> int:
    """Dump the identities the account has reopened: kind, scope, literal, why.

    The three parts, not a joined identity, for the reason `cmd_states` gives:
    the projection spells a key from the parts, and joining them here would make
    a row the reader cannot file.

    Distinct identities, not rows. The table is append-only and a reopen is never
    taken back -- a row that stopped holding and came back is a fact about the
    tree that happened, and nothing later un-happens it -- so the set is monotone
    and the reader wants a boolean per row rather than a count or a moment. A row
    reopened twice is two rows there and one line here, and that is the shape the
    projection has room for.

    The fourth column says which of the stories the reopen tells, because a
    reader who got only the identity has to treat a decision and a regression
    alike: `surface_moved` is a scope that had left the tree **and** is named by
    a declaration whose evidence holds (the commit it names deletes that scope),
    `surface_gone` is a scope that had left the tree with no declaration to
    explain it, `criterion_gone` is a check that stopped holding where it still
    lives, and `unrecorded` is a row whose pass never got the answer -- the look
    failed, or the row was written before the account kept it. Folding the last
    into any of the others would file a git error as a removal, and folding the
    first into the second would file a decision as an accident, which are the
    two readings this column exists to stop.

    One line per identity still, and the newest reopen is the one that answers:
    a row that lost its surface and later regressed inside a restored one tells
    the reader about the regression, because that is the situation it is in.
    """
    columns = ["kind", "scope", "literal"]
    # Tab-joined in the SQL, not left as a comma list: psql hands a comma list
    # back pipe-separated, and the fold that reads this splits on a tab. Built
    # once and printed by --dry-run as the statement that would run -- two
    # spellings of one read is how a dry-run comes to certify a statement the
    # caller never sees.
    # The DISTINCT goes in a subquery rather than on the outer statement. A
    # `SELECT DISTINCT <one concatenated expression>` has only that expression in
    # its select list, so ordering by the three identity columns behind it is a
    # statement Postgres refuses outright -- it ran as `--dry-run` text for as
    # long as nobody executed it. The subquery keeps all three things at once:
    # identities deduplicated, ordered by the identity columns themselves (not by
    # the joined line, which orders by `kind` only by accident of the tab coming
    # first), and joined into the one line the fold reads.
    #
    # The inner select list is spelled from the same `columns`, so a caller that
    # adds a part to the identity gets it on both sides of the DISTINCT instead
    # of an inner query that quietly deduplicates on fewer fields than the line
    # carries.
    #
    # `DISTINCT ON` over `ORDER BY identity, observed_at DESC` rather than a
    # plain DISTINCT: the answer has to come from one row per identity, and the
    # newest is the one whose situation the row is in. A plain DISTINCT over the
    # answer column would print an identity twice the moment its two reopens
    # disagreed, and the fold would file the second line as a row it already had.
    inner = (
        "SELECT DISTINCT ON (" + ", ".join(columns) + ") "
        + ", ".join(columns) + ", scope_present"
        + f" FROM {REOPEN_TABLE} ORDER BY " + ", ".join(columns) + ", observed_at DESC"
    )
    # The closed vocabulary is spelled here rather than left as the column's
    # booleans: `t`/`f`/empty is three shapes a caller has to know the column
    # types to read, and the empty one is exactly the case that must not look
    # like `f`.
    cause = ("CASE WHEN t.scope_present THEN 'criterion_gone' "
             "WHEN t.scope_present IS NULL THEN 'unrecorded' "
             "ELSE 'surface_gone' END")
    sql = (
        "SELECT " + " || E'\\t' || ".join(columns + [cause])
        + f" FROM ({inner}) t ORDER BY " + ", ".join(columns) + ";"
    )
    if args.dry_run:
        # Same reason as the states door: the statement, without running it, is
        # the only way to put a predicate on this shape from a host that cannot
        # reach the account.
        print(sql)
        return 0
    # The account can say a scope is gone; it cannot say whether that was decided.
    # That answer lives in a declaration file, so it is folded in here, on the way
    # out, rather than written into the statement: the door has to keep answering
    # when the declaration cannot be checked, and the word a caller gets then is
    # `surface_gone` -- the one that claims nothing.
    repo = (args.repo or os.environ.get("COGNEVA_REPO")
            or str(_project_root().parent / "cogneva"))
    moved = (declared_moved_scopes(repo, args.moved_surfaces)
             if args.moved_surfaces else None)
    sys.stdout.write(label_moved_surfaces(psql(sql), moved))
    return 0


def cmd_landed(args) -> int:
    """The landings the account recorded inside a window: identity, when, on what.

    This is the writeback half of the loop. A row leaves `pending` only when a
    measurement of the tree says so, and that moment is written down -- in
    `change_ledger_event`, as a `to_state = 'landed'` transition. Nothing about
    it is derivable from the projection: the projection only carries the rows
    some document declared, and the account holds rows whose demand came from
    elsewhere (a principle citation, a debt registration, an alert). Those land
    too, and a reader that diffed the projection alone would report the day as
    having completed nothing while the account recorded dozens.

    Distinct identities, with the number of landings and the last one, because a
    row can land twice in a window: the rotation reopens it, the tree stops
    holding, it holds again. The count is what tells the two apart -- a reader
    that only got one line per row could not say whether the second landing is
    the same row coming back or a second row.

    `measured_rev` is the revision the measurement saw, and `delivered_rev` is
    first sighting of the row in a landing commit. They answer different
    questions -- "what did the tree look like when this was judged" versus "which
    commit first said so" -- and both are carried because a landing with a
    measurement and no commit is exactly the case a reader needs to be able to
    see.
    """
    since = _since_epoch(args.since)
    # The columns are tab-joined here rather than handed to psql as a select
    # list, for the reason `--retired` gives: psql separates with a pipe and any
    # of scope, literal or title can hold one. `coalesce` on every nullable
    # column because a bare NULL in a `||` chain makes the whole line NULL, and a
    # landing that printed as nothing would read as a landing that never
    # happened.
    sql = (
        "SELECT ev.kind || E'\\t' || ev.scope || E'\\t' || ev.literal || E'\\t' "
        "|| ev.n || E'\\t' || ev.at_epoch || E'\\t' "
        "|| coalesce(ev.rev, '') || E'\\t' || coalesce(l.delivered_rev, '') || E'\\t' "
        # The title is free text, and a declared title carries newlines: one
        # unflattened title turns one row into several lines, and a reader that
        # counts lines would count the prose as landings. Flattened in the SQL
        # rather than by the caller, because the caller is not the only one.
        "|| replace(replace(replace(coalesce(l.title, ''), E'\\n', ' '), E'\\r', ' '), "
        "E'\\t', ' ') || E'\\t' "
        "|| coalesce((SELECT jsonb_agg(e->>'doc') FROM jsonb_array_elements(l.sources) e "
        "             WHERE e->>'doc' <> ''), '[]'::jsonb)::text "
        f"FROM (SELECT kind, scope, literal, count(*) AS n, "
        "        (array_agg(coalesce(measured_rev, '') ORDER BY observed_at DESC))[1] AS rev, "
        "        extract(epoch from max(observed_at))::bigint AS at_epoch "
        f"      FROM {EVENT_TABLE} WHERE to_state = 'landed' "
        f"        AND observed_at >= to_timestamp({since}) "
        "      GROUP BY kind, scope, literal) ev "
        "LEFT JOIN change_ledger l "
        "  ON (l.kind, l.scope, l.literal) = (ev.kind, ev.scope, ev.literal) "
        "ORDER BY ev.at_epoch, ev.kind, ev.scope, ev.literal;"
    )
    if args.dry_run:
        print(sql)
        return 0
    rows = [ln for ln in psql(sql).splitlines() if ln.strip()]
    if not rows:
        print(f"这个窗口里账上没有一条落定（since {args.since}）。", file=sys.stderr)
        return 0
    if args.as_tsv:
        # 机器读的那一版：身份三列分开，原子数、时刻、修订、出处文档各占一列。
        for line in rows:
            print(line)
        return 0
    print(f"窗口内落定 {len(rows)} 条（since {args.since}）")
    for line in rows:
        fields = line.split("\t")
        if len(fields) < 9:
            continue
        kind, scope, literal, n, at_epoch, rev, delivered, title, _docs = fields
        times = f"，{n} 次" if n != "1" else ""
        print(f"    {':'.join((kind, scope, literal))}{times}   {utc(int(at_epoch))}"
              f"   测量于 {rev[:12] or '—'}   首次落地于 {delivered[:12] or '—'}")
    return 0


def _since_epoch(text: str) -> int:
    """A window edge as a unix epoch, refusing anything that is not one.

    The value goes into the statement as a number, so it must be one before it
    gets there. `--since` accepts either an epoch or an RFC3339 timestamp; the
    timestamp is parsed here rather than handed to Postgres as a string literal,
    because a value that reaches the SQL as text is a value that can close the
    quote around it.
    """
    from datetime import datetime

    text = (text or "today").strip()
    if text == "today":
        # The day file's own day boundary: the ledger projects on +08:00, and a
        # window that started at UTC midnight would split one working day across
        # two day files.
        text = datetime.now().astimezone().replace(
            hour=0, minute=0, second=0, microsecond=0).isoformat()
    if text.lstrip("-").isdigit():
        return int(text)
    try:
        return int(datetime.fromisoformat(text.replace("Z", "+00:00")).timestamp())
    except ValueError:
        raise SystemExit(
            f"--since 要的是 epoch 秒或 RFC3339 时刻，收到的是 {text!r}："
            "这一句没有执行，也没有任何一行被读出来。"
        )


def cmd_dispatch(args) -> int:
    """Say what the last dispatch pass did, and how long dispatch has stood still.

    The two halves answer different questions and neither is derivable from the
    other. The newest row says what the pass decided this tick; "stood still for
    how long" needs the whole series, because a single row cannot say since when.

    Every number here is read out of the account: the cadence is the median gap
    between consecutive rows, not a period written into this script, so a reader
    can tell "the loop is late" from "the loop stopped" by comparing the newest
    row's age against the cadence the loop itself has been keeping. A hardcoded
    period would silently become wrong the day the loop's interval changed, and
    the reading would go on looking authoritative.
    """
    # The columns are joined in the SQL, not left as a comma list: a comma list
    # comes back pipe-separated from psql, and both readers below split on a tab.
    # Every column of `change_dispatch_state` is NOT NULL, so the `||` chain
    # cannot collapse a row to NULL the way an optional column would.
    columns = (
        "extract(epoch from now())::bigint",
        "extract(epoch from observed_at)::bigint",
        "decision",
        "pool_reading",
        "pending",
        "submitted",
        "already",
        "failed",
        "unmeasurable",
        "resume_at_unix",
        "evidenced_recovery_unix",
        "quota_window_secs",
    )
    latest = psql(
        "SELECT " + " || E'\\t' || ".join(columns)
        + " FROM change_dispatch_state ORDER BY observed_at DESC LIMIT 1;"
    ).strip()
    if not latest:
        print(
            "派活这一拍：正本 change_dispatch_state 里一行都没有。\n"
            "    要么这个部署没有 orchestrator（不派活的部署不写这一行），\n"
            "    要么环还没跑到第一拍。**这一格不是「池是好的」**，是「没人看」。"
        )
        return 1
    (
        now_epoch, at_epoch, decision, pool_reading, pending, submitted, already, failed,
        unmeasurable, resume_at, evidenced, quota_window,
    ) = latest.split("\t")

    # Same join-in-the-SQL rule as `columns` above; each of the four expressions
    # is a closed unit so the commas inside the subqueries stay inside their own
    # expression. Two are `count(*)` (never NULL) and two are coalesced.
    cross_cols = (
        "(SELECT count(*) FROM change_dispatch_state WHERE observed_at > "
        " coalesce((SELECT max(observed_at) FROM change_dispatch_state "
        "           WHERE decision = 'proceed'), '-infinity'::timestamptz))",
        "coalesce((SELECT extract(epoch from max(observed_at))::bigint "
        "          FROM change_dispatch_state WHERE decision = 'proceed'), 0)",
        "(SELECT count(*) FROM change_dispatch_state)",
        "coalesce((SELECT percentile_disc(0.5) WITHIN GROUP (ORDER BY gap)::bigint FROM ("
        "  SELECT extract(epoch from observed_at - lag(observed_at) OVER "
        "         (ORDER BY observed_at)) AS gap FROM change_dispatch_state) g "
        " WHERE gap IS NOT NULL), 0)",
    )
    cross = psql("SELECT " + " || E'\\t' || ".join(cross_cols) + ";").strip()
    paused_run, last_proceed, total_rows, cadence = cross.split("\t")

    now_epoch, at_epoch = int(now_epoch), int(at_epoch)
    print(f"派活这一拍：正本 change_dispatch_state，共 {total_rows} 行")
    print(f"  最近一行   {utc(at_epoch)}（unix {at_epoch}，距今 {now_epoch - at_epoch}s）")
    print(f"    decision           {decision}")
    print(f"    pool_reading       {pool_reading}")
    print(
        f"    欠着 {pending}  交出 {submitted}  已交过 {already}  失败 {failed}  "
        f"量不出 {unmeasurable}"
    )
    print(f"    resume_at          {instant(resume_at)}")
    print(f"    evidenced_recovery {instant(evidenced)}")
    print(f"    quota_window       {quota_window}s")
    print("  停摆多久")
    if int(last_proceed) > 0:
        print(
            f"    最后一次 proceed  {utc(int(last_proceed))}（unix {last_proceed}，"
            f"距今 {now_epoch - int(last_proceed)}s）"
        )
    else:
        print("    最后一次 proceed  **从未有过**——这份记录里没有一拍是 proceed。")
    print(f"    此后连续 paused    {paused_run} 拍")
    print(
        f"    拍长中位数         {cadence}s（相邻两行 observed_at 差值，从账里读，"
        "不写死；最近一行比它老得多＝环本身慢了或停了，不是池的事）"
    )
    return 0


def utc(epoch: int) -> str:
    from datetime import datetime, timezone

    return datetime.fromtimestamp(epoch, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def instant(value: str) -> str:
    """A unix-second column as both the instant and the integer it was written as.

    Both, because the integer is what a comparison is made against and the
    instant is what a person reads; printing only one makes the other a
    conversion the reader has to do in their head, and `0` in particular has to
    stay visible as `0` rather than becoming 1970.
    """
    epoch = int(value)
    if epoch == 0:
        return "0（没有这一格——不是 1970）"
    return f"{utc(epoch)}（unix {epoch}）"


def cmd_withdraw(args) -> int:
    # A withdrawal names rows to take back; it states no urgency and has no band
    # to state, so the band door does not apply on this path.
    rows = parse_rows(args.tsv, require_band=False)
    sql = withdraw_sql(rows)
    if args.dry_run:
        print(sql)
        print(f"-- {len(rows)} key(s), nothing withdrawn (--dry-run)", file=sys.stderr)
        return 0
    # A top-level SELECT, unlike the insert: psql prints no command tag here, so
    # the one line of output is the removed count and the folded count together.
    removed_text, _, folded_text = psql(sql).strip().partition("|")
    removed, folded = int(removed_text or 0), int(folded_text or 0)
    missed = len(rows) - removed
    print(f"撤回 {removed} 条声明")
    if missed:
        print(f"   另外 {missed} 条本来就不在收件台上（先前撤过，或者从没排过）")
    if folded:
        # Said out loud rather than left for later: this is the one outcome a
        # withdrawer is most likely not expecting, and the fold has no verb to
        # undo it. The rows stay in the ledger and keep being measured.
        print(
            f"   ⚠ 其中 {folded} 条已经折进正本——撤收件台移不走它们。\n"
            "     折账没有撤回这条路，那几行仍留在 change_ledger 里、仍会被重测。"
        )
    return 0


def main() -> int:
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--tsv", help="declaration rows, tab-separated ('-' reads stdin)")
    p.add_argument(
        "--allow-unjudgeable",
        action="store_true",
        help="queue `grep` rows whose literal no verdict can be about, "
             "printing each one",
    )
    p.add_argument(
        "--allow-unbanded",
        action="store_true",
        help="queue rows whose priority cell is empty, printing each one "
             "(for replaying a batch written before the band door existed)",
    )
    p.add_argument(
        "--allow-born-landed",
        action="store_true",
        help="queue `exists` rows whose path the tree already holds, printing each one",
    )
    p.add_argument(
        "--allow-unmatchable",
        action="store_true",
        help="queue `grep` rows whose literal the tree holds only as the prefix "
             "of a longer identifier (the judge word-bounds both ends, so the "
             "row can never turn green), printing each one",
    )
    p.add_argument(
        "--repo",
        help="the git repository the declarations are about, for the `exists` "
             "shape check (falls back to $COGNEVA_REPO)",
    )
    p.add_argument(
        "--rev",
        help="with --repo: the revision to ask the `exists` shape check about "
             "(default HEAD)",
    )
    p.add_argument("--pending", action="store_true", help="report the intake backlog")
    p.add_argument(
        "--withdraw",
        action="store_true",
        help="take the --tsv keys back off the intake; with --retire, off the "
        "retirement intake, keyed on identity rather than on the reason",
    )
    p.add_argument(
        "--set-block",
        dest="set_block",
        action="store_true",
        help="with --tsv: declare why each named change is not moving and what "
        "makes the wait end (identity, reason, unblock condition)",
    )
    p.add_argument(
        "--set-face",
        dest="set_face",
        action="store_true",
        help="with --tsv: give each named change the face its documents left "
        "unnamed (identity, face, the document sentence that says so). Writes "
        "the intake and marks it for folding -- the account's block is a "
        "generated column and is never written here",
    )
    p.add_argument(
        "--clear-block",
        dest="unblock",
        action="store_true",
        help="with --tsv: clear the block on each named identity, keyed the same "
        "way a block is declared",
    )
    p.add_argument(
        "--queue",
        action="store_true",
        help="the account's own queue order, and how much of it nobody has "
        "prioritised",
    )
    p.add_argument(
        "--limit",
        default="20",
        help="with --queue: how many rows of the head to print (default 20)",
    )
    p.add_argument(
        "--blocked",
        action="store_true",
        help="report the changes the account records as waiting, and on what",
    )
    p.add_argument(
        "--claims",
        help="read an operator to-do table back against the ledger: every open or "
        "blocked row's ledger:<kind>:<scope> key, and whether that group still has "
        "pending rows (a key with none left means the row is overdue to close)",
    )
    p.add_argument(
        "--coverage",
        action="store_true",
        help="how much of the pending principle backlog has a handover task, "
        "joined on the slug the task's goal names",
    )
    p.add_argument(
        "--cross-check",
        action="store_true",
        help="reconcile the two ledgers by identity: principle_ledger state against "
        "the change row that names the same slug",
    )
    p.add_argument(
        "--by-owner",
        action="store_true",
        help="report the pending backlog by the face that owns it, read from the "
        "face table rather than stored on the row",
    )
    p.add_argument(
        "--faces",
        help="with --by-owner: the face-to-owner table (default the platform projection faces.tsv)",
    )
    p.add_argument(
        "--next",
        nargs="?",
        type=int,
        const=10,
        default=None,
        metavar="N",
        help="the next N rows to work on, highest band first, with each row's face "
        "and that face's owner; blocked rows are counted but kept out of the queue",
    )
    p.add_argument(
        "--owner",
        help="with --next: only the rows whose face owner is this name ('none' = "
        "the rows no face claims)",
    )
    p.add_argument("--states", action="store_true", help="dump the account's rows for reading back")
    p.add_argument(
        "--sources",
        action="store_true",
        help="with --states: append the declaring documents, as a JSON array",
    )
    p.add_argument(
        "--revs",
        action="store_true",
        help="with --states: add each row's first_seen_rev as a fifth column, before --sources",
    )
    p.add_argument(
        "--content",
        action="store_true",
        help="with --states: append each row's title and assertion, after the other columns",
    )
    p.add_argument(
        "--priority",
        action="store_true",
        help="with --states: append each row's band, after everything else",
    )
    p.add_argument(
        "--block",
        action="store_true",
        help="with --states: append each row's face, after the band",
    )
    p.add_argument(
        "--origin",
        action="store_true",
        help="with --states: append what the predicate read at the parent revision "
             "of the row's landing, after the face (empty when never measured)",
    )
    p.add_argument(
        "--dry-run",
        action="store_true",
        help="print the SQL instead of running it (--states, --reopened, a declaration "
             "batch, or --retire)",
    )
    p.add_argument(
        "--reopened",
        action="store_true",
        help="dump the identities the account has reopened, as kind/scope/literal",
    )
    p.add_argument(
        "--moved-surfaces",
        default=str(_project_root() / "specs" / "ledger" / "moved_surfaces.tsv"),
        help="with --reopened: the declarations that separate a scope moved by a "
             "decision (surface_moved) from one that merely disappeared "
             "(surface_gone). Empty string turns the distinction off",
    )
    p.add_argument(
        "--dispatch",
        action="store_true",
        help="read back what the last dispatch pass decided, and how long it has stood still",
    )
    p.add_argument(
        "--landed",
        action="store_true",
        help="dump the landings the account recorded in a window (--since) -- the "
             "writeback side of the ledger, including rows the projection does not carry",
    )
    p.add_argument(
        "--since",
        default="today",
        help="with --landed: window start, as epoch seconds or an RFC3339 instant "
             "(default: local midnight)",
    )
    p.add_argument(
        "--retire",
        action="store_true",
        help="queue retirement rows from --tsv onto the retirement intake",
    )
    p.add_argument(
        "--retirements",
        action="store_true",
        help="report the retirement intake's backlog",
    )
    p.add_argument(
        "--retired",
        action="store_true",
        help="read back the account's retired rows: why each one went, and when",
    )
    p.add_argument(
        "--as-tsv",
        action="store_true",
        help="with --retired: print kind/scope/literal/reason/epoch tab-separated instead of "
        "the human line, so a reader can tell an out-of-scope retirement from a withdrawn "
        "demand without re-splitting a colon-joined identity; with --pending: print "
        "kind/scope/literal/doc for the same reason",
    )
    p.add_argument(
        "--undecided",
        action="store_true",
        help="dump the undecided rows with the judge's own reason for each",
    )
    p.add_argument(
        "--host-answered",
        action="store_true",
        help="the pending principle rows whose slug already carries a gate in the host "
        "ledger: the rows one account has answered while the other is still asking",
    )
    p.add_argument(
        "--source",
        default="ledger-declare.py",
        help="who asserted these retirements, for a --retire batch whose rows name none",
    )
    args = p.parse_args()

    if args.pending:
        return cmd_pending(args)
    if args.blocked:
        return cmd_blocked(args)
    if args.queue:
        return cmd_queue(args)
    if args.set_face:
        if not args.tsv:
            p.error("--set-face needs --tsv: it writes exactly the identities it is given")
        return cmd_set_face(args)
    if args.set_block or args.unblock:
        if not args.tsv:
            p.error("--block/--unblock need --tsv: it writes exactly the identities it is given")
        return cmd_block(args)
    if args.claims:
        return cmd_claims(args)
    if args.coverage:
        return cmd_coverage(args)
    if args.cross_check:
        return cmd_cross_check(args)
    if args.by_owner:
        return cmd_by_owner(args)
    if args.next is not None:
        return cmd_next(args)
    if args.states:
        return cmd_states(args)
    if args.reopened:
        return cmd_reopened(args)
    if args.dispatch:
        return cmd_dispatch(args)
    if args.landed:
        return cmd_landed(args)
    if args.retirements:
        return cmd_retirements(args)
    if args.retired:
        return cmd_retired(args)
    if args.undecided:
        return cmd_undecided(args)
    if args.host_answered:
        return cmd_host_answered(args)
    if args.retire and args.withdraw:
        if not args.tsv:
            p.error("--retire --withdraw needs --tsv: it takes back exactly the keys it is given")
        return cmd_retire_withdraw(args)
    if args.withdraw:
        if not args.tsv:
            p.error("--withdraw needs --tsv: it takes back exactly the keys it is given")
        return cmd_withdraw(args)
    if args.retire:
        if not args.tsv:
            p.error("--retire needs --tsv: it queues exactly the rows it is given")
        return cmd_retire(args)
    if args.tsv:
        return cmd_declare(args)
    p.error(
        "nothing to do: pass --tsv, --pending, --withdraw --tsv, --states, --reopened, "
        "--dispatch, --landed, --retire --tsv, --retirements, --retired, --undecided, "
        "or --host-answered"
    )


if __name__ == "__main__":
    sys.exit(main())
