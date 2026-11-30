#!/usr/bin/env bash
# reading: producer=mainline_behind_verdict
# reading: series=cogneva_mainline_behind_verdict_judged,cogneva_mainline_behind_verdict_stalled,cogneva_mainline_behind_verdict_state
# reading: note=CI/构建面：现网在不在往前走（连续两拍现网 rev 没换过＝停滞），判不了时明说判不了。判词：cogneva_mainline_behind_verdict_state（现网在不在往前走；停滞时它不红，别的读数看起来全正常）**不标判词**（理由：指不出修法（同一个界的另一个写法））：`cogneva_mainline_behind_verdict_state` 与同一行的 `_stalled` 是同一个界的两种写法（2026-10-22 实测 `_judged=1 / _stalled=0 / _state{state="progressing"}=1`），给它立规则等于给 `_stalled` 再立一条
# 判一件事：现网到底在不在往前走。
#
# 只读 mainline-behind.tsv（`cogneva-mainline-behind-beat.sh` 每 15 分钟追加的一行，
# 现在是六列：时刻／现网 rev／tip／落后笔数／现网年龄／在飞的版本），不自己跑 kubectl、
# 不自己数 git——同一个事实只能有一个生产者、一个时刻，判词脚本自己去量一遍就变成两个
# 时刻，冲突时没人知道该信哪份。
#
# 退出码只有三种：
#   0  现网在前进、已与主线齐平、有构建在飞（且现网这一版装上之后没有被顶掉的构建），
#      或还判不出来
#   1  停滞：落后是正数、连续两拍现网 rev 没换过、且两拍都没有构建在飞；或者现网装上
#      之后有两个以上在飞的版本没走到 `Dispatched` 就被换掉（有构建在飞，但一个也没等
#      到落地）；或者最后一行已经超过 2×拍距没更新（读数停了——停住的心跳与一直绿的
#      读数形状相同，这里必须判红而不是判绿）
#   3  判不了：文件不在、空文件、列数不对、落后那一列是 `<not-read>`/`<unjudgeable> (...)`/
#      `<reading-failed rc=N>` 之类的原文。判不了带着原因，绝不按 0 处理
#
# 退出码 0 底下有四种判词，别把它们读成同一件事：`healthy`（现网即 tip）、`progressing`
# （落后，但现网那一版换过）、`in-flight`（有构建在跑，落后本来就该不动）、`not-judged`
# （只有一拍、上一拍判不了、或这一拍不知道在不在滚）。都不算停滞，但 `not-judged` 不是
# 「没问题」——它恰好是「还不知道」。`progressing` 也不是「快好了」：它只说现网换过一版。
#
# 不造第四种退出码：`systemctl --user --failed`、看护者单元与别的判据读的都是退出码，只印在
# journal 里的判词等于没人读。
#
# 用法：
#   bash scripts/host/cogneva-mainline-behind-verdict.sh                # key=value
#   bash scripts/host/cogneva-mainline-behind-verdict.sh --prometheus   # 统一端口用
#
# `--prometheus` 印三格：`judged`（这一拍判没判出来）、`stalled`（停没停）、
# `state{state="…"}`。判不了时三格都不印（聚合器按 unreadable 记）；`not-judged` 是
# 「判了，但还不够判断」——`judged 0`，`stalled` 与 `state` 缺席，不用 0 冒充「没停滞」。
#
# 阈值只有这一份正本：拍距来自 COGNEVA_MAINLINE_BEHIND_BEAT_SECONDS（默认 900，与
# cogneva-mainline-behind.timer 的 15 分钟一拍同源），静默线是它的两倍。告警规则引用
# 这个数，不另写一个——同一个阈值出现在两处，改一处就会静默分叉。
set -uo pipefail

TSV="${COGNEVA_MAINLINE_BEHIND_TSV:-${XDG_STATE_HOME:-$HOME/.local/state}/cogneva/mainline-behind.tsv}"
BEAT_SECONDS="${COGNEVA_MAINLINE_BEHIND_BEAT_SECONDS:-900}"
STALE_AFTER=$((BEAT_SECONDS * 2))
NOW="${COGNEVA_NOW:-$(date +%s)}"

# 两种出口：key=value（给人和 journal 看）与 --prometheus（给统一端口的聚合器看）。
# 这条判词原来只有 journal 与退出码，也就是说它红了只有主动去 `systemctl --failed` 的人
# 才知道——与「判据在、但没有读者」同一种缺口。序列名与统一端口写在这份脚本头里的
# 那一行自声明上。
MODE=kv
case "${1:-}" in
    ""|--key-value) ;;
    --prometheus) MODE=prom ;;
    *) echo "usage: $0 [--key-value|--prometheus]" >&2; exit 2 ;;
esac

P=cogneva_mainline_behind_verdict

say() { [ "$MODE" = prom ] && return 0; printf '%s=%s\n' "$1" "$2"; }
emit_prom() { # $1 = verdict
    case "$1" in
        unjudgeable)
            # 判不了就是读不到：一条序列都不印，聚合器按 unreadable 记。印一组 0 会说
            # 「判过了，没问题」——那正是这一步要防的读法。
            return 0 ;;
    esac
    printf '# HELP %s Whether this beat reached a verdict at all (0 = it could not judge).\n' "${P}_judged"
    printf '# TYPE %s gauge\n' "${P}_judged"
    if [ "$1" = not-judged ]; then
        # 「还不知道」不是「没停滞」：这一格判 0，而下面两格缺席。空人口不印 0。
        printf '%s 0\n' "${P}_judged"
        return 0
    fi
    printf '%s 1\n' "${P}_judged"
    printf '# HELP %s Whether the live revision has stopped advancing.\n' "${P}_stalled"
    printf '# TYPE %s gauge\n' "${P}_stalled"
    if [ "$1" = stalled ]; then printf '%s 1\n' "${P}_stalled"; else printf '%s 0\n' "${P}_stalled"; fi
    printf '# HELP %s Which verdict this beat reached, as a one-hot series.\n' "${P}_state"
    printf '# TYPE %s gauge\n' "${P}_state"
    printf '%s{state="%s"} 1\n' "${P}_state" "$1"
}
judge() { # $1 = verdict, $2 = 退出码, $3 = 原因
    say verdict "$1"
    say reason "$3"
    say threshold_s "$STALE_AFTER"
    emit_prom "$1"
    exit "$2"
}

# 落后那一列只有一种合法的 0：现网就是 tip。其它非负整数是「落后多少笔」。
# 尖括号原文是读数自己的三态，原样带进判词，不折算。
is_count() { case "$1" in '' | *[!0-9]*) return 1 ;; *) return 0 ;; esac; }

say source "$TSV"

if [ ! -r "$TSV" ]; then
    say rows 0
    judge unjudgeable 3 "读数文件不在：$TSV（没人跑过生产者，不等于一切正常）"
fi

# 空行不算一拍：生产者不写空行，而空行出现在这里只可能是截断留下的。它既不是样本，
# 也不该让「文件在、但没有一拍」被读成「有一拍是空的」。
total="$(awk 'NF { n++ } END { print n + 0 }' "$TSV" 2>/dev/null)"
say rows "${total:-0}"
if [ "${total:-0}" -eq 0 ] 2>/dev/null || [ -z "${total:-}" ]; then
    judge unjudgeable 3 "读数文件是空的：还没有任何一拍落进来"
fi

# 最后两拍用同一次读取拿：判停滞要的是「相邻两拍」，不是「文件里的最后两行」以外的东西；
# 也顺手绕开末行没有换行符时 `wc -l`／`tail` 会少数一行的形状。
last="$(awk 'NF { last = $0 } END { print last }' "$TSV")"
prev="$(awk 'NF { a = b; b = $0 } END { print a }' "$TSV")"

field() { printf '%s' "$1" | awk -F'\t' -v n="$2" '{print $n}'; }
cols="$(printf '%s' "$last" | awk -F'\t' '{print NF}')"
# 五列是加「在飞的版本」之前的历史行，六列是现在。两种都认，但缺的那一列读作
# `<unknown>`，**不读作 `<none>`**：那等于把「不知道在不在滚」读成「没在滚」，
# 而这正是要防的那种把坏事读成没事。
if [ "$cols" != 5 ] && [ "$cols" != 6 ]; then
    judge unjudgeable 3 "最后一行不是五列或六列（读到 $cols 列）：$last"
fi

ts="$(field "$last" 1)"
deployed="$(field "$last" 2)"
tip="$(field "$last" 3)"
behind="$(field "$last" 4)"
age="$(field "$last" 5)"
inflight="<unknown>"
[ "$cols" = 6 ] && inflight="$(field "$last" 6)"
say behind "$behind"
say deployed_rev "$deployed"
say main_tip "$tip"
say last_good_age_s "$age"
say in_flight "$inflight"
say sample_at "$ts"

# 判不了的原文是最重要的一格：它说明为什么没有数，而且这个原因只有生产者知道。
if ! is_count "$behind"; then
    judge unjudgeable 3 "落后笔数这一格不是数，是读数自己的判不了：$behind"
fi
if ! is_count "$ts"; then
    judge unjudgeable 3 "这一行没有可用的时刻（第一列=$ts），算不出多久没更新"
fi

staleness=$((NOW - ts))
say sample_age_s "$staleness"

# 静默优先于一切：一拍的旧值仍然是「落后 N 笔」，但没有人再量过了。先判它，
# 否则一条停住的读数会一直以它上一次的形状通过。
if [ "$staleness" -gt "$STALE_AFTER" ]; then
    judge stalled 1 "读数停了：最后一行是 ${staleness}s 前的，超过 ${STALE_AFTER}s（2×${BEAT_SECONDS}s 拍距）；停住的读数不判绿"
fi
if [ "$staleness" -lt 0 ]; then
    judge unjudgeable 3 "最后一行的时刻在未来（${ts} > ${NOW}）：时钟对不上，判不了"
fi

if [ "$behind" -eq 0 ]; then
    judge healthy 0 "现网就是主线 tip"
fi

# 落后是正数：要么在前进，要么停住了。停住的判据是连续两拍现网那一版没换过——单拍可能是正在滚。
if [ -z "$prev" ]; then
    say stagnation "unjudged (只有一拍，判不出停不停)"
    judge not-judged 0 "落后 ${behind} 笔，但只有一拍样本，判不出是否停住"
fi
prev_deployed="$(field "$prev" 2)"
prev_behind="$(field "$prev" 4)"
prev_cols="$(printf '%s' "$prev" | awk -F'\t' '{print NF}')"
prev_inflight="<unknown>"
[ "$prev_cols" = 6 ] && prev_inflight="$(field "$prev" 6)"
if ! is_count "$prev_behind"; then
    say stagnation "unjudged (上一拍的落后笔数是 $prev_behind)"
    judge not-judged 0 "落后 ${behind} 笔；上一拍判不了（$prev_behind），判不出是否停住"
fi
# 前进的唯一判据是「现网那一版换了」。
#
# 落后笔数变了**不算**前进：主线往前跑同样会让它变大，那是掉得更远，不是往前走。判据取
# 落后笔数，就会把「部署停了、主线在跑」读成正在推进——恰好是这一格最该报警的形状。
# 2026-10-20 现网实测咬到过：四拍现网 rev 都是 d08777ef592f，tip 从 8c90ec2 走到 108d516，
# 落后 22→26→28，旧判据读成 progressing，而现网已经 8933s 没换过版。
if [ "$prev_deployed" != "$deployed" ]; then
    say stagnation "no: 现网 rev 从 ${prev_deployed} 换成了 ${deployed}"
    judge progressing 0 "现网从 ${prev_deployed} 换到了 ${deployed}，仍落后 ${behind} 笔"
fi

# 「有构建在飞」只是「这一拍现网本来就该不动」的证据，它没有期限：一直有构建在飞，
# 一直不动也一直绿。2026-10-26 实测咬到：现网 rev 15:31Z 换过之后 3.4 小时没再换，
# 落后从 17 笔涨到 24 笔，其间在飞的版本换了三代（`8a671c8a6439:SourceReady`、
# `052492e665fa:Dispatched`、`16d8e1cd46c8:SourceReady→Pushed`），而这条判词整个
# 窗口逐拍读 in-flight——每一拍都有构建在飞，每一次都没落地。
#
# 要问的不是「这一刻有没有构建在飞」（有），是**结局**：现网这一版装上之后，有多少个
# 在飞的版本连「派出去滚」都没走到就被换掉了。走到 `Dispatched` 说明它真去滚了，
# 没滚成是另一件事（容量、环境），由别的判词管；停在 `SourceReady`/`Pushed` 就被
# 下一个 rev 顶掉，是构建产出来不及落地——两个以上，就是「这一版在这段时间里一次
# 也没等到它的构建」。上限取 1：主线在构建期间往前走一次是正常的，两次以上不是。
abandoned="$(awk -F'\t' -v dep="$deployed" '
    NF == 0 { next }
    $2 != dep { since = $1 + 0 }
    { ts[n] = $1 + 0; nf[n] = NF; infl[n] = $6; n++ }
    END {
        for (i = 0; i < n; i++) {
            if (since != "" && ts[i] <= since) continue
            if (nf[i] < 6) continue
            v = infl[i]
            if (v == "" || v == "<none>" || v == "<unknown>") continue
            p = index(v, ":")
            if (p == 0) continue
            rev = substr(v, 1, p - 1); st = substr(v, p + 1)
            if (st == "Dispatched") dispatched[rev] = 1
            seen[rev] = 1
        }
        k = 0; list = ""
        for (r in seen) if (!(r in dispatched)) { k++; list = list (list == "" ? "" : "、") r }
        print k "\t" list
    }' "$TSV" 2>/dev/null)"
abandoned_n="${abandoned%%	*}"
abandoned_revs="${abandoned#*	}"
case "$abandoned_n" in '' | *[!0-9]*) abandoned_n=0 ;; esac
say abandoned_builds "$abandoned_n"
if [ "$abandoned_n" -ge 2 ]; then
    say stagnation "yes: 现网装上之后有 ${abandoned_n} 个在飞的版本没走到 Dispatched 就被换掉（${abandoned_revs}）"
    judge stalled 1 "现网 ${deployed} 装上之后一直没换过，其间有 ${abandoned_n} 个在飞的版本连派出去滚都没走到就被下一个 rev 顶掉（${abandoned_revs}）：构建产出来不及落地，有构建在飞不等于在前进"
fi

# 两拍现网那一版都是同一个，还差最后一格：构建一次要十几分钟，那段时间现网 rev 本来就
# 不动。没有「在飞的版本」这一格，「正在滚」与「卡住了」逐字同形，这条判词会在每一次
# 正常构建时叫。
case "$inflight" in
    '<none>') ;;
    '<unknown>')
        say stagnation "unjudged (这一拍不知道在不在滚)"
        judge not-judged 0 "连续两拍现网都是 ${deployed}，但这一拍没有「在飞的版本」这一列，不知道是不是有构建在跑"
        ;;
    *)
        say stagnation "no: 有构建在飞（${inflight}）"
        judge in-flight 0 "连续两拍现网都是 ${deployed}，但有构建在飞（${inflight}），不判停滞"
        ;;
esac
case "$prev_inflight" in
    '<none>') ;;
    '<unknown>')
        # 上一拍没有这一列：不知道它当时在不在滚。这与「知道它在滚」是两件事。
        say stagnation "unjudged (上一拍不知道在不在滚)"
        judge not-judged 0 "连续两拍现网都是 ${deployed}，但上一拍没有「在飞的版本」这一列，判不出停不停"
        ;;
    *)
        # 上一拍有构建在飞：那一拍现网本来就该不动，两拍不构成「没动」的证据。别把这句
        # 写成「读不出来」——数据是全的，读出来的正是「在滚」，原因要指名真正的那一侧。
        say stagnation "unjudged (上一拍有构建在飞：${prev_inflight})"
        judge not-judged 0 "连续两拍现网都是 ${deployed}，但上一拍有构建在飞（${prev_inflight}），那一拍本来就该不动"
        ;;
esac
judge stalled 1 "现网没前进：连续两拍都是 ${deployed}、两拍都没有构建在飞（落后 ${behind} 笔，tip ${tip}）"
