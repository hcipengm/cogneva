#!/usr/bin/env bash
# census-keep: shapes=truncations — 夹具把判据表的行按列切出前两格做名字与预期，完整行仍在输入文件里；由夹具读的那份输入兜住
# census-keep: shapes=clocks,config,deploy-numbers,json-numbers — Prometheus 测试夹具的求值/采样间隔（每条规则一拍）：它属于 promtool 文件的约定，改它只改夹具怎么喂样本；由 promtool 的测试语义与规则自身的 for 窗口兜住
# principle: feedback_an_instant_probe_must_measure_the_same_failure_with_the_window_removed
# 判据表的第四列：哪些行该带 probe、带的 probe 长什么样。
#
# 为什么要这一份：判据答「此刻在失败」，probe 答「这样多久了」。没写 probe 的行，读面在
# 这一面 hold 时只能印 `first_reading_hold_s=unread` / `first_reading_hold_why=no_probe`——
# 一句「坏了」，说不出刚抖一下还是已经坏了一上午。而这两句话的处置相反：前者等一等，
# 后者要去查。2026-11-02 之前这一列是逐行手工补的，「还欠哪几行」没有人问过：补过的那几行
# 是当时正好有人在看它，缺的那几行缺得无声无息。
#
# 这一份问的就是那一句，判据**从表里派生**，不抄一行名单：
#   1. 每一行要么 2 列（无 probe），要么 4 列（probe + 回看小时）。3 列的行是手误——
#      probe 会落进 `hours` 那一格，取默认半小时，于是长 hold 一律印成 `>=30m`。
#   2. probe 必须是**瞬时形状**：不许出现 `min|max|avg|absent_over_time(`。带窗就还是判据，
#      读出来的是「窗里有没有」而不是「连续了多久」。
#   3. probe 只许引用判据自己引用过的读数：probe 是同一件事的另一种问法，量到别的序列上，
#      印出来的秒数是个错的答案。
#   4. **机械能换的行必须带 probe**：失败腿里没有 `increase(`、`offset`、也没有跨时间的
#      窗口比较（`min|max|avg_over_time` 的阈值比较）的行，把窗拿掉就得到同一个问题，
#      没有理由让它的时长停在 `no_probe`。`通信`／`资源泄漏与长稳`／`读数正确性` 三行换
#      不过来，是这一条放过它们的原因，不是因为它们列在某个名单上。
#
# 另附四条消融，都在**表的一份副本**上只改一处：拿掉一行的 probe / 往 probe 里塞一个窗口
# 函数 / 让 probe 引用判据没有的读数 / 造一行 3 列的。每一处都必须被点名。消融不红，说明
# 这一份在空转——全绿与什么都没判同形。
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
# 判据表是任务图里的一种声明，读者读平台投影（`governance project` 写出）；仓里没有副本。
# 本机没有投影时这一条印 check 并且不判——不拿一份旧表顶替，也不把「没判」印成绿。
CRITERIA="${COGNEVA_FACE_CRITERIA_TSV:-}"
if [ -z "$CRITERIA" ]; then
    # shellcheck source=../governance-declarations.sh
    source "$ROOT/scripts/governance-declarations.sh"
    declarations_table_resolve face-reading-criteria
    if [ "$DECLARATION_TABLE_SOURCE" != projection ]; then
        printf '%s: check 判据表投影读不到（%s）；这一条没判，不是判过\n' \
            "$(basename "$0")" "$DECLARATION_TABLE_PATH"
        exit 0
    fi
    CRITERIA="$DECLARATION_TABLE_PATH"
fi

[ -f "$CRITERIA" ] || { echo "FAIL: 判据表不在：$CRITERIA" >&2; exit 1; }
command -v python3 >/dev/null || { echo "缺少依赖：python3" >&2; exit 2; }

pass=0; fail=0
report() { # 实际 期望 说明
    if [ "$1" = "$2" ]; then printf 'ok    %s\n' "$3"; pass=$((pass + 1))
    else printf 'FAIL  %s\n        want %s\n        got  %s\n' "$3" "$2" "$1"; fail=$((fail + 1)); fi
}

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

cat >"$work/check.py" <<'PY'
import re, sys

FUNCS = set("""max min avg sum count count_values increase rate irate delta idelta abs ceil floor round
clamp_max clamp_min clamp quantile histogram_quantile label_replace label_join scalar vector time timestamp
sort sort_desc topk bottomk group without on ignoring by offset bool and or unless resets changes deriv
predict_linear present_over_time first_over_time last_over_time stddev stdvar stddev_over_time
stdvar_over_time absent min_over_time max_over_time avg_over_time absent_over_time count_over_time
sum_over_time""".split())
WINDOWED = ("min_over_time(", "max_over_time(", "avg_over_time(", "absent_over_time(")
# 判据里出现这些，probe 就换不过来：`increase` 答的是「窗里发生过没有」，`offset` 与
# 跨时间的窗口比较本身就是判据的语义。三行因此被放过——见文件头第 4 条。
NOT_MECHANICAL = ("increase(", "offset", "min_over_time(", "max_over_time(", "avg_over_time(")


def metrics(expr):
    """表达式引用的度量名。字符串字面量与花括号里的标签名不算。"""
    e = re.sub(r'"(?:[^"\\]|\\.)*"', '""', expr)
    out = set()
    for m in re.finditer(r'[A-Za-z_:][A-Za-z0-9_:]*', e):
        w = m.group(0)
        if w in FUNCS:
            continue
        head = e[:m.start()]
        if head.count('{') > head.count('}'):
            continue                      # 选择器里：标签名或标签值
        out.add(w)
    return out


def rows(path):
    for i, line in enumerate(open(path, encoding='utf-8'), 1):
        if line.startswith('#') or '\t' not in line:
            continue
        yield i, line.rstrip('\n').split('\t')


def main(path):
    bad = []
    for ln, f in rows(path):
        if len(f) < 2:
            continue
        face, expr = f[0], f[1]
        if len(f) not in (2, 4):
            bad.append(f"{face}（第 {ln} 行有 {len(f)} 列：2 或 4，3 列会让 probe 落进 hours 那一格）")
            continue
        probe = f[2] if len(f) == 4 else ''
        hours = f[3] if len(f) == 4 else ''
        if probe in ('', '-'):
            if lens_mechanical(expr):
                bad.append(f"{face}（判据里没有 increase/offset/窗口比较，probe 能把窗拿掉换成同一件事，却没有写）")
            continue
        for w in WINDOWED:
            if w in probe:
                bad.append(f"{face}（probe 里带 {w}：这是判据的形状，读不出「连续了多久」）")
                break
        extra = metrics(probe) - metrics(expr)
        if extra:
            bad.append(f"{face}（probe 引用了判据没有的读数：{', '.join(sorted(extra))}）")
        if not re.fullmatch(r'[0-9]+(\.[0-9]+)?', hours or '') or float(hours) <= 0:
            bad.append(f"{face}（probe 带了，回看小时却是 {hours!r}：写坏了会静默取默认半小时）")
    for b in bad:
        print(b)
    return 1 if bad else 0


def lens_mechanical(expr):
    return not any(m in expr for m in NOT_MECHANICAL)


sys.exit(main(sys.argv[1]))
PY

check() { python3 -I "$work/check.py" "$1" 2>&1; }

# ---- 1. 真表：一条都不许点名 ----
out="$(check "$CRITERIA")"
report "$([ -z "${out}" ] && echo clean || echo named)" clean \
    "真表：机械能换的行都带了 probe，带的都满足形状${out:+（点名：${out}）}"

# ---- 2. 消融：每一处改动都必须被点名 ----
# 这些副本只改一处，用来证明上面的判词不是空转。名字写死在这里没关系：fixture 本来就是
# 具体的，被改的那一行是夹具，不是这一份要维护的名单。
copy() { cp "$CRITERIA" "$work/table.tsv"; }

copy
python3 -I - "$work/table.tsv" <<'PY'
import sys
p = sys.argv[1]
lines = open(p, encoding='utf-8').read().split('\n')
for i, line in enumerate(lines):
    if line.startswith('持久化存储\t'):
        f = line.split('\t')
        lines[i] = '\t'.join(f[:2])
        break
else:
    raise SystemExit('副本里没有 持久化存储 这一行，消融失效')
open(p, 'w', encoding='utf-8').write('\n'.join(lines))
PY
out="$(check "$work/table.tsv")"
report "$(grep -c '^持久化存储' <<<"${out}")" 1 \
    "消融 1：拿掉一行的 probe，这一行必须被点名（机械能换却没写）"

copy
python3 -I - "$work/table.tsv" <<'PY'
import sys
p = sys.argv[1]
lines = open(p, encoding='utf-8').read().split('\n')
for i, line in enumerate(lines):
    if line.startswith('端到端演练\t'):
        f = line.split('\t')
        f[2] = f[2] + ' or (max_over_time(e2e_ten_rings_unread[10m]) > 0)'
        lines[i] = '\t'.join(f)
        break
else:
    raise SystemExit('副本里没有 端到端演练 这一行，消融失效')
open(p, 'w', encoding='utf-8').write('\n'.join(lines))
PY
out="$(check "$work/table.tsv")"
report "$(grep -c '^端到端演练.*max_over_time' <<<"${out}")" 1 \
    "消融 2：probe 里带一个窗口函数，必须被点名（带了窗就还是判据）"

copy
python3 -I - "$work/table.tsv" <<'PY'
import sys
p = sys.argv[1]
lines = open(p, encoding='utf-8').read().split('\n')
for i, line in enumerate(lines):
    if line.startswith('变更管理\t'):
        f = line.split('\t')
        f[2] = f[2].replace('cogneva_change_dispatch_readouts', 'cogneva_change_dispatch_written')
        lines[i] = '\t'.join(f)
        break
else:
    raise SystemExit('副本里没有 变更管理 这一行，消融失效')
open(p, 'w', encoding='utf-8').write('\n'.join(lines))
PY
out="$(check "$work/table.tsv")"
report "$(grep -c '^变更管理.*cogneva_change_dispatch_written' <<<"${out}")" 1 \
    "消融 3：probe 引用判据没有的读数，必须被点名（量到别的事上，秒数是错的答案）"

copy
printf '假面\t(up == 0)\t(up == 0)\n' >>"$work/table.tsv"
out="$(check "$work/table.tsv")"
report "$(grep -c '^假面.*3 列' <<<"${out}")" 1 \
    "消融 4：3 列的行必须被点名（probe 会落进 hours 那一格，长 hold 一律印成 >=30m）"

printf '\n%d 格通过，%d 格失败\n' "$pass" "$fail"
[ "$fail" -eq 0 ] || exit 1
