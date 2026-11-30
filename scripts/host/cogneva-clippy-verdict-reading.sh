#!/usr/bin/env bash
# reading: producer=clippy_verdict
# reading: series=cogneva_clippy_last_green_timestamp_seconds,cogneva_clippy_pending_revs,cogneva_clippy_verdict_observed_timestamp_seconds,cogneva_clippy_verdict_present,cogneva_clippy_verdict_unparsable_lines=verdict
# reading: note=CI/构建面：主线落地的每一笔过没过 clippy、欠几笔、最近一次全量绿是什么时候。判词：cogneva_clippy_verdict_unparsable_lines（CI 日志解析不了时，clippy 那一面的判决是瞎的）
# 读宿主上那份 clippy 判词：主线落地的每一笔过没过 clippy、现在还欠几笔、最近一次全量绿是什么时候。
#
# 为什么要有：CI 是 clippy 独占缺陷的第一道，一笔只挂 clippy 的提交照样进主线，然后再被
# 挡在集群外——挡住它的那条判据，在集群里一条序列都没有。这个脚本就是那条判据的出口。
#
# 这几种状态必须分开，合成一种就等于报一件没人量过的事：
#   - 文件不在（present=0）：这台机器上没人跑过判词生产者；
#   - 生产者停了：读数是旧的，旧不等于绿；
#   - 某一笔的最新一行是 green；
#   - 最新一行是 pending：欠一次跑，也不等于是验证过的；
#   - 最新一行是 red：跑过了、结论是红的，它只能被更晚的一笔绿接过去。
#
# 「生产者停了」这一态在这里只**分开**、不去替它判：`observed_timestamp_seconds` 是这条读数的时刻，判它停没停
# 要与生产者自己的节奏比（它按上一趟结束排下一趟，一趟跑多久取决于有多少笔要判），所以那个
# 比较归告警规则，归这里就会变成第二个拍距正本。退出码 1 说的是「账上欠着」，不是「没人写了」。
#
# `pending_revs` 数的是**还欠着**的 rev：最新一行是 `pending` 的，以及最新一行是 `red` 而
# 后面还没有一笔判成绿的。没有它，「上次全绿是一小时前」分不出「夜里本来就没人提交」与
# 「红了一小时没人管」——前者不该叫，后者必须叫。
#
# 红为什么要分「有没有后来者」：`red` 是一份**跑完了的判词**，它不会自己变成绿，只会被更晚
# 那一笔的绿接过去。把它一律算成欠账，这一格就再也回不到零——2026-10-21 实测：11 笔红留在
# 账上，最后一笔已经是十几个小时前的，而主线此后每一笔都判绿，`pending_revs` 仍恒为 11，
# 「三小时不归零」那条规则于是从 10-20 06:11 起一直响到现在。一个任何正当动作都结不清的
# 账，读起来与生产者停摆是同一条规则，而那正是这条规则要分开的两件事。
#
# 部分跑不算全量：只查了一部分 crate 的那一行记在 `scope="selected"`，全量绿才进
# `scope="all"`。把部分跑读成全量，比漏报更坏——它会把一个从没被全量验证过的主线说成绿的。
#
# 读不出来印 present=0，不印 0 笔欠账：0 在这里是有意义的值（不欠），与「没量到」必须不同形。
#
# 用法：
#   bash scripts/host/cogneva-clippy-verdict-reading.sh                 # key=value
#   bash scripts/host/cogneva-clippy-verdict-reading.sh --prometheus    # 文本暴露格式
# 退出码：0 不欠账 / 1 欠账或文件不在（present=0 是红，不是缺席）/ 3 一个可用读数都没有。
#
# 注入：COGNEVA_CLIPPY_VERDICT_FILE 换掉读哪份文件（测试与离线复跑用，不换任何判据）。
set -uo pipefail

VERDICT="${COGNEVA_CLIPPY_VERDICT_FILE:-/var/lib/cogneva/clippy/clippy-verdict.jsonl}"

PRESENT_METRIC=cogneva_clippy_verdict_present
OBSERVED_METRIC=cogneva_clippy_verdict_observed_timestamp_seconds
UNPARSABLE_METRIC=cogneva_clippy_verdict_unparsable_lines
PENDING_METRIC=cogneva_clippy_pending_revs
LAST_GREEN_METRIC=cogneva_clippy_last_green_timestamp_seconds

# 一份 JSONL 折成五格。逐行解析、坏行只计数不清零：一行坏掉不该让整份读数变成 0。
read_verdict() {
    python3 - "$VERDICT" <<'PY'
import json, sys
path = sys.argv[1]
try:
    text = open(path, encoding="utf-8", errors="replace").read()
except OSError:
    print("present=0")
    print("last_red_failed_crates=absent")
    sys.exit(0)
newest = {}
bad = 0
for raw in text.splitlines():
    line = raw.strip()
    if not line:
        continue                      # 结尾换行不是损坏
    try:
        value = json.loads(line)
    except Exception:
        bad += 1
        continue
    if not isinstance(value, dict):
        bad += 1
        continue
    rev = value.get("rev")
    verdict = value.get("verdict")
    written = value.get("written_at")
    if not isinstance(rev, str) or not rev.strip():
        bad += 1
        continue
    if not isinstance(verdict, str) or verdict.strip().lower() not in ("green", "red", "pending"):
        bad += 1
        continue
    if not isinstance(written, (int, float)) or isinstance(written, bool) or written <= 0:
        bad += 1
        continue
    crates = value.get("crates")
    if isinstance(crates, list):
        checked = len(crates)
    else:
        checked = value.get("crates_checked") if isinstance(value.get("crates_checked"), int) else 0
    total = value.get("workspace_crates")
    scope = "all" if isinstance(total, int) and total > 0 and checked >= total else "selected"
    # 量这一笔用的是哪把尺子。判词只说「绿/红」，不含「按哪个 linter 版本判断」；两个
    # 版本的 linter 不是同一套规则时，同一笔在两本账上可以一绿一红，而读的人看不出为
    # 什么。记下它，是让这种分歧在读数面上有名有姓，而不是变成一句「CI 那边抽风」。
    # 改这条之前写的行没有这个字段：`unrecorded` 说的是「那时没记」，不是「没量」。
    ruler = value.get("toolchain")
    newest[rev.strip()] = {"verdict": verdict.strip().lower(), "at": float(written),
                           "scope": scope,
                           "failed_crates": value.get("failed_crates"),
                           "toolchain": ruler if isinstance(ruler, str) and ruler.strip() else "unrecorded"}
observed = max((v["at"] for v in newest.values()), default=0.0)
# A rev is still owed when its newest line is `pending`, or when it is `red`
# and no later green has taken the question up again. A red that a later green
# follows is a settled fact about an older rev, not an outstanding bill: nothing
# the producer can do turns it green, so counting it keeps the cell off zero for
# good and makes "somebody is not judging" indistinguishable from "somebody
# judged, and the answer was red".
latest_green = max((v["at"] for v in newest.values() if v["verdict"] == "green"), default=0.0)
pending = reds = superseded = 0
for v in newest.values():
    if v["verdict"] == "pending":
        pending += 1
    elif v["verdict"] == "red":
        reds += 1
        if v["at"] < latest_green:
            superseded += 1
        else:
            pending += 1
greens = {s: max((v["at"] for v in newest.values() if v["verdict"] == "green" and v["scope"] == s), default=0.0)
          for s in ("all", "selected")}
print("present=1")
# 最近一次测量用的那把尺子。按时刻取最新的一行，与 `observed` 同一个来源。
last_toolchain = max(newest.values(), key=lambda v: v["at"])["toolchain"] if newest else "unrecorded"
print("last_toolchain=%s" % last_toolchain)
print("observed=%.3f" % observed)
print("unparsable=%d" % bad)
print("pending=%d" % pending)
# 红本身不能因为「不计欠账」就从读数里消失：`red` 是一份跑完的判词，它说过的坏话要留在
# 读数面上。这两格只进 key=value，不印成序列——序列面多一条就要动一次仪表盘与规则的名册。
print("red_revs=%d" % reds)
print("red_superseded=%d" % superseded)
# 「红了」之外还要答「谁没编译过」。只列 `crates` 的那一列答不了：它列的是产出过构建
# 产物的那几个，实测一条 red 上写着五个 crate、五个全编译成功，425 个错误全在没列出来的
# 那一个里。这一格取最新那条红的失败名单，只进 key=value——crate 名是身份，做成标签就是
# 一张随提交变化的基数面。`absent` 与 `-` 要分得开：前者是那一行早于这一格，后者是量过
# 且没人失败。
newest_red = max((v for v in newest.values() if v["verdict"] == "red"),
                 key=lambda v: v["at"], default=None)
if newest_red is not None and isinstance(newest_red.get("failed_crates"), list):
    print("last_red_failed_crates=%s" % (",".join(newest_red["failed_crates"]) or "-"))
else:
    print("last_red_failed_crates=absent")
# No green in a scope is not green at time zero. The first live line here was a
# `pending`, and `last_green_all=0` made the panel compute a 56-year gap -- the
# same shape as the empty-ledger cell, one level down: the scope's green
# population is empty, so the cell has to be absent rather than zero.
for scope in ("all", "selected"):
    value = greens[scope]
    print("last_green_%s=%s" % (scope, ("%.3f" % value) if value > 0 else "absent"))
PY
}

kv="$(read_verdict)"
case "$kv" in
    *present=*) ;;
    *)  # python3 自己没跑成：一条序列都不印，让上层按「读不到」处置。
        exit 3 ;;
esac

field() { printf '%s\n' "$kv" | sed -n "s/^$1=//p" | head -1; }

present="$(field present)"
# 文件不在时其余几格没有意义，但 present 这一格必须印出来：缺席本身是读数。
if [ "$present" = "1" ]; then
    observed="$(field observed)"
    unparsable="$(field unparsable)"
    pending="$(field pending)"
    red_revs="$(field red_revs)"
    red_superseded="$(field red_superseded)"
    last_all="$(field last_green_all)"
    last_sel="$(field last_green_selected)"
    last_toolchain="$(field last_toolchain)"
    [ -n "$last_toolchain" ] || last_toolchain=unrecorded
    last_red_failed="$(field last_red_failed_crates)"
    [ -n "$last_red_failed" ] || last_red_failed=absent
else
    observed=0; unparsable=0; pending=0; red_revs=0; red_superseded=0; last_all=0; last_sel=0
    last_toolchain=absent
    last_red_failed=absent
fi

# 没有任何一行合法时，除 present／unparsable 以外一条都不印。
#
# 不是印 0：0 笔欠账在这里没有人口——一份空的、或者全写坏了的判词，与「账都结清了」
# 会读成同一个数。`observed=0` 更糟：读者会把它当成「1970 年写过一次」，而不是「从没写过」。
# 缺席是这个形状唯一诚实的说法，而它恰好也是读者会去查「为什么没有」的那种形状。
have_lines=0
# 按数判，不按字面判：生产者印的是 `0.000`，而字符串 `!= "0"` 会把「一行都没有」读成
# 「有值」，于是空文件被当成健康的账本——正好是这一格要防的那种读法。
awk -v v="$observed" 'BEGIN { exit !(v + 0 > 0) }' && have_lines=1

print_kv() {
    printf 'present=%s\n' "$present"
    if [ "$present" != "1" ]; then
        # 文件都不在，别的几格没有人口：印 0 笔欠账等于替一份不存在的账结账。
        printf 'observed_timestamp_seconds=absent\nunparsable_lines=absent\npending_revs=absent\nred_revs=absent\nred_superseded=absent\nlast_green_all_timestamp_seconds=absent\nlast_green_selected_timestamp_seconds=absent\nlast_toolchain=absent\nlast_red_failed_crates=absent\n'
    elif [ "$have_lines" = "1" ]; then
        # 两格 green 由生产者自己决定印不印：某个 scope 一次绿都没有时它给的是
        # `absent`——「还没绿过」不能印成 0，那会让读者算出一个 56 年的间隔。
        printf 'observed_timestamp_seconds=%s\nunparsable_lines=%s\npending_revs=%s\nlast_green_all_timestamp_seconds=%s\nlast_green_selected_timestamp_seconds=%s\n' \
            "$observed" "$unparsable" "$pending" "$last_all" "$last_sel"
        # 判词是按哪个 linter 版本量出来的：与这条线上 CI 钉的版本不一致时，「这边绿、
        # CI 红」是一句可以核对的话，而不是一句猜测。
        printf 'last_toolchain=%s\n' "$last_toolchain"
        # 红不是欠账，但也不是没发生：两格单独印，好让「最近一笔绿之前红过」这件事
        # 在面板上看得到，而不是只留在 jsonl 里。
        printf 'red_revs=%s\nred_superseded=%s\n' "$red_revs" "$red_superseded"
        printf 'last_red_failed_crates=%s\n' "$last_red_failed"
    else
        printf 'observed_timestamp_seconds=absent\nunparsable_lines=%s\npending_revs=absent\nred_revs=absent\nred_superseded=absent\nlast_green_all_timestamp_seconds=absent\nlast_green_selected_timestamp_seconds=absent\nlast_toolchain=absent\nlast_red_failed_crates=absent\n' \
            "$unparsable"
    fi
}

print_prom() {
    printf '# HELP %s Whether the clippy verdict log could be read at all (0 = the file is not there).\n' "$PRESENT_METRIC"
    printf '# TYPE %s gauge\n' "$PRESENT_METRIC"
    printf '%s %s\n' "$PRESENT_METRIC" "$present"
    [ "$present" = "1" ] || return 0
    printf '# HELP %s Non-empty lines the reader could not parse.\n' "$UNPARSABLE_METRIC"
    printf '# TYPE %s gauge\n' "$UNPARSABLE_METRIC"
    printf '%s %s\n' "$UNPARSABLE_METRIC" "$unparsable"
    # The rest are about the verdicts themselves, so they need at least one valid
    # line to exist. Absent says "nobody has judged anything here yet"; a zero
    # would say "everything is settled", which is the opposite claim.
    [ "$have_lines" = "1" ] || return 0
    printf '# HELP %s When the producer last appended a line.\n' "$OBSERVED_METRIC"
    printf '# TYPE %s gauge\n' "$OBSERVED_METRIC"
    printf '%s %s\n' "$OBSERVED_METRIC" "$observed"
    printf '# HELP %s Revisions still owed a green: the newest line is pending, or it is red and no later run has come back green.\n' "$PENDING_METRIC"
    printf '# TYPE %s gauge\n' "$PENDING_METRIC"
    printf '%s %s\n' "$PENDING_METRIC" "$pending"
    printf '# HELP %s When a run last came back green, per scope.\n' "$LAST_GREEN_METRIC"
    printf '# TYPE %s gauge\n' "$LAST_GREEN_METRIC"
    # A scope with no green yet prints no series at all. `0` would be read as a
    # timestamp, and every consumer that subtracts it reports a 56-year gap --
    # an alarm about a number nobody measured.
    [ "$last_all" = "absent" ] || printf '%s{scope="all"} %s\n' "$LAST_GREEN_METRIC" "$last_all"
    [ "$last_sel" = "absent" ] || printf '%s{scope="selected"} %s\n' "$LAST_GREEN_METRIC" "$last_sel"
}

case "${1:-}" in
    --prometheus) print_prom ;;
    ""|--key-value) print_kv ;;
    # 暴露给 Prometheus 由聚合器统一个端口做；生产者自己带服务模式，端口就会
    # 每加一面抢一次（这一份原来的默认值正是聚合器的 9464）。
    *) echo "usage: $0 [--key-value|--prometheus]" >&2; exit 2 ;;
esac

# 红绿：文件不在是红（该有读数的时候没有），一行合法判词都没有是红（有一份账，但上面
# 一个字都没有），欠账是红。绿只有一种——文件在、有判词、且没有一笔欠着。
if [ "$present" = "1" ] && [ "$have_lines" = "1" ] && [ "$pending" = "0" ]; then
    exit 0
fi
exit 1
