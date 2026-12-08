#!/usr/bin/env bash
# census-keep: shapes=clocks,config,deploy-numbers,json-numbers — Prometheus 测试夹具的求值/采样间隔（每条规则一拍）：它属于 promtool 文件的约定，改它只改夹具怎么喂样本；由 promtool 的测试语义与规则自身的 for 窗口兜住
# 每一面的判据**真的会红**吗：把判据表（读者读平台投影）里的每一行原样交给
# promtool 的真引擎，一批标准输入各跑一次，判「这一行在至少一种输入下不是空集」。
#
# 为什么需要这一份：判据表是逐面手写的 PromQL，而「这一行永远算不出东西」与「这一面此刻
# 一切正常」在读数上逐字同形——`first_reading_fail=clear` 天天印，没人知道那一行是不是
# 从来没成立过。少数几个面有手写的「会红」证明，那几个证明还顺带做消融（拆掉一条腿看它是否
# 承重）；其余的面一份都没有，而且**没有东西问过缺不缺**。这一份问的就是那句，覆盖的是全表，
# 新加一面当下就进射程，不用谁记得回来补一份证明。
#
# 它证明的是「不是恒空」，不是「每条腿都承重」：后者要按面的语义挑输入、要消融，仍是那几份
# 手写证明的事，这一份顶替不了，也不假装顶替（末尾印出哪几个面有手写证明、哪几个没有）。
#
# 输入是**从判据自己身上取出来的**：把行里的度量名挑出来（跳过函数名、聚合修饰语、区间、
# 字符串字面量），选择器里的 `=~"a|b"` 取第一个备选、`!=`/`!~` 丢掉，于是喂给引擎的序列
# 正好是这一行会去看的那些。输入值的档位是固定的六种（全 0／全 1／全 1e9／开头有后头没了／
# 从头就没有／二十五小时里只有开头三十分钟有），判据要能在其中一种下算出非空集。
#
# 判据是真引擎说的，不是解析器说的：promtool 的 `promql_expr_test` 要求逐条对上，所以分两趟
# ——第一趟一律期望空集，谁在输出里露了脸就记谁；第二趟按第一趟的答案写期望，必须全绿。
# 两趟对不上（第一趟说会红、第二趟说不红）就红：那是这一份自己的解析错了，不许读成面齐。
#
# 跑法（无参数，真表现取）：bash scripts/host/cogneva-face-criteria-can-fire.test.sh
#   PROMTOOL=<路径>  覆盖自动查找；找不到 promtool 时退出码 3（未判，不是绿）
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

pass=0; fail=0
report() { # 实际 期望 说明
    if [ "$1" = "$2" ]; then printf 'ok    %s\n' "$3"; pass=$((pass + 1))
    else printf 'FAIL  %s\n        want %s\n        got  %s\n' "$3" "$2" "$1"; fail=$((fail + 1)); fi
}

work="$(mktemp -d)"; trap 'rm -rf "$work"' EXIT

# ── 1. 从每一行里取出它自己会看的那些序列，并生成六档输入的试探表 ────────────
cat >"$work/gen.py" <<'PY'
import re, sys

KEYWORDS = {"and", "or", "unless", "bool", "offset"}
UNITS = {"s", "m", "h", "d", "w", "y", "ms"}
SKIP_PAREN = {"by", "without", "on", "ignoring", "group_left", "group_right"}
IDENT = re.compile(r"[A-Za-z_:][A-Za-z0-9_:]*")
MATCHER = re.compile(r'([A-Za-z_][A-Za-z0-9_]*)\s*(=~|!~|!=|=)\s*("(?:[^"\\]|\\.)*")')

# 六档输入：(名字, 取值表达式, 求值时刻)
SCENARIOS = [
    ("zero", "0x45", "45m"),
    ("one", "1x45", "45m"),
    ("huge", "1000000000x45", "45m"),
    ("gone", "1x10 _x40", "45m"),
    ("never", None, "45m"),
    ("longgone", "1x30 _x1500", "25h"),
]


def skip_string(s, i):
    q = s[i]; j = i + 1; n = len(s)
    while j < n:
        if q == '"' and s[j] == "\\":
            j += 2
            continue
        if s[j] == q:
            return j + 1
        j += 1
    return n


def skip_balanced(s, i, open_ch, close_ch):
    depth = 1; j = i + 1; n = len(s)
    while j < n and depth:
        if s[j] in ('"', "`"):
            j = skip_string(s, j)
            continue
        if s[j] == open_ch:
            depth += 1
        elif s[j] == close_ch:
            depth -= 1
        j += 1
    return j


def extract(expr):
    found = {};  i = 0; n = len(expr)
    while i < n:
        c = expr[i]
        if c in ('"', "`"):
            i = skip_string(expr, i); continue
        if c == "[":
            i = skip_balanced(expr, i, "[", "]"); continue
        m = IDENT.match(expr, i)
        if not m:
            i += 1; continue
        tok = m.group(0); j = m.end(); k = j
        while k < n and expr[k] in " \t":
            k += 1
        if k < n and expr[k] == "(" and tok in SKIP_PAREN:
            i = skip_balanced(expr, k, "(", ")"); continue
        if k < n and expr[k] == "(":
            i = j; continue                       # 函数：进参数里接着找
        m2 = IDENT.match(expr, k) if k < n else None
        if m2 and m2.group(0) in SKIP_PAREN:
            i = j; continue                       # `max by (...) (...)`：聚合
        if tok in KEYWORDS or tok in UNITS:
            i = j; continue
        if k < n and expr[k] == "{":
            e = skip_balanced(expr, k, "{", "}")
            found.setdefault(tok, set()).add(expr[k:e]); i = e; continue
        found.setdefault(tok, set()).add("")
        i = j
    return found


def series_of(metric, sel):
    if not sel:
        return metric
    labels = []
    for name, op, raw in MATCHER.findall(sel):
        val = raw[1:-1]
        if op in ("!=", "!~"):
            continue                              # 反向匹配：不喂那个标签，序列照样匹配
        if op == "=~":
            alt = val.split("|")[0].strip("^$")
            for ch in ".?*+[](){}\\":
                alt = alt.replace(ch, "")
            if not alt:
                continue
            val = alt
        labels.append('%s="%s"' % (name, val))
    return metric + ("{" + ",".join(labels) + "}" if labels else "")


def yaml_text(rows, expectations, only=None):
    """expectations: {face: {scenario: bool}}，缺项的按「期望空集」写"""
    # 输入序列对整个 test 是一份：两个面看同一个度量时只喂一条，喂两遍会让引擎按重复序列报错。
    all_series = []
    seen = set()
    for face, (expr, series) in rows.items():
        for s in series:
            if s not in seen:
                seen.add(s)
                all_series.append(s)
    out = ["evaluation_interval: 1m", "tests:"]
    for name, values, when in SCENARIOS:
        if only and name != only:
            continue
        out.append("  - name: %s" % name)
        out.append("    interval: 1m")
        out.append("    input_series:")
        if values is not None:
            for s in all_series:
                out.append("      - series: '%s'" % s)
                out.append("        values: '%s'" % values)
        else:
            # 「从头就没有」那一档：只放一条与本表无关的序列，让 input_series 不是空表。
            out.append("      - series: 'cogneva_criteria_probe_no_input'")
            out.append("        values: '0x1'")
        out.append("    promql_expr_test:")
        for face, (expr, series) in rows.items():
            fired = expectations.get(face, {}).get(name, False)
            # `count(...) > 0` 保住的是**计数原值**（有几条就印几），所以过一遍 `* 0 + 1`
            # 把它压成恒等的 1：计数几条是判据内部的事，这一份只问「是不是空集」。
            probe = 'label_replace((count((%s)) > 0) * 0 + 1, "face_probe", "%s", "", "")' % (expr, face)
            out.append("      - expr: %s" % yaml_scalar(probe))
            out.append("        eval_time: %s" % when)
            if fired:
                out.append("        exp_samples:")
                out.append('          - labels: \'{face_probe="%s"}\'' % face)
                out.append("            value: 1")
            else:
                out.append("        exp_samples: []")
    return "\n".join(out) + "\n"


def yaml_scalar(text):
    return "'" + text.replace("'", "''") + "'"


def load(path):
    rows = {}
    with open(path, encoding="utf-8") as fh:
        for line in fh:
            if line.startswith("#") or not line.strip():
                continue
            parts = line.rstrip("\n").split("\t")
            if len(parts) > 1 and parts[1].strip():
                series = set()
                for metric, sels in extract(parts[1]).items():
                    for sel in sels:
                        series.add(series_of(metric, sel))
                rows[parts[0]] = (parts[1], sorted(series))
    return rows


if __name__ == "__main__":
    mode = sys.argv[1]
    rows = load(sys.argv[2])
    if mode == "probe":                       # 写「一律期望空集」的试探表（只写一档）
        sys.stdout.write(yaml_text(rows, {}, sys.argv[3] if len(sys.argv) > 3 else None))
    elif mode == "confirm":                   # 按第一趟的答案写确认表
        fired = {}
        with open(sys.argv[3], encoding="utf-8") as fh:
            for line in fh:
                face, _, scen = line.rstrip("\n").partition("\t")
                if face:
                    fired.setdefault(face, set()).add(scen)
        sys.stdout.write(yaml_text(rows, {f: {s: True for s in v} for f, v in fired.items()}))
    elif mode == "series":                    # 每面自己那些序列，供自检与读数
        for face, (expr, series) in rows.items():
            print("%s\t%s" % (face, ";".join(series)))
PY

python3 -I "$work/gen.py" series "$CRITERIA" >"$work/series.tsv" || { echo "FAIL: 取序列失败" >&2; exit 1; }
faces_total="$(wc -l <"$work/series.tsv" | tr -d ' ')"
report "$([ "$faces_total" -ge 1 ] && echo big || echo small)" big "判据表里有面可判（现取 $faces_total 个）"

fired_lines() {     # $1 = promtool 输出；印出露脸的面（只认 `got:` 那几行，`expr:` 行里是转义过的）
    sed -n 's/^[[:space:]]*got: .*face_probe="\([^"]*\)".*/\1/p' "$1" | sort -u
}

# ── 2. 找引擎 ───────────────────────────────────────────────────────────────
find_promtool() {
    [ -n "${PROMTOOL:-}" ] && { printf '%s' "$PROMTOOL"; return 0; }
    command -v promtool 2>/dev/null && return 0
    # 镜像里的二进制在 root 拥有的快照目录下，cogneva 用户读不到也执行不了：
    # 借 `sudo -n` 拷一份到缓存目录再跑（同一条通道，不往仓里落盘）。
    # 缓存是为了墙钟：`sudo find` 扫 containerd 快照 + 拷 110MB 实测约 10 秒，而这一份的
    # 判据本身只要 1.6 秒——每跑一次都重扫，就把提交槽的时间花在找引擎上。先拷到同目录的
    # 临时名再 `mv` 过去，并发跑时不会读到半份文件。
    local cache="${COGNEVA_PROMTOOL_CACHE:-$HOME/.cache/cogneva}"
    [ -x "$cache/promtool" ] && { printf '%s' "$cache/promtool"; return 0; }
    mkdir -p "$cache" 2>/dev/null || return 1
    local src
    src="$(sudo -n find /var/lib/rancher/k3s/agent/containerd -name promtool -type f 2>/dev/null | head -1)"
    [ -n "$src" ] || return 1
    if sudo -n cp "$src" "$cache/.promtool.$$" 2>/dev/null && sudo -n chmod 755 "$cache/.promtool.$$" 2>/dev/null; then
        mv -f "$cache/.promtool.$$" "$cache/promtool" 2>/dev/null
        [ -x "$cache/promtool" ] && { printf '%s' "$cache/promtool"; return 0; }
    fi
    sudo -n rm -f "$cache/.promtool.$$" 2>/dev/null
    sudo -n cp "$src" "$work/promtool" 2>/dev/null || return 1
    sudo -n chmod 755 "$work/promtool" 2>/dev/null || return 1
    printf '%s' "$work/promtool"
}

# probe <判据表> <前缀>：跑完六档，印出每个面「在哪几档里会红」
probe_table() { # $1 = 表, $2 = 前缀, $3 = 引擎
    local tbl="$1" tag="$2" pt="$3" scen
    local -a scen_names=(zero one huge gone never longgone)
    : >"$work/$tag.fired"
    for scen in "${scen_names[@]}"; do
        python3 -I "$work/gen.py" probe "$tbl" "$scen" >"$work/$tag-$scen.yaml"
        ( cd "$work" && "$pt" test rules "$tag-$scen.yaml" ) >"$work/$tag-$scen.out" 2>&1
        # 探测趟允许「不全是空集」：那正是它要发现的。它只不许别的错（语法、超时）。
        if grep -qE '^ *(FAILED:|Error|FAIL)' "$work/$tag-$scen.out" &&
           ! grep -q 'got:' "$work/$tag-$scen.out"; then
            printf 'FAIL: 试探趟 %s 报的不是「猜错了」，是这份 yaml 自己有问题\n' "$scen" >&2
            sed 's/^/        /' "$work/$tag-$scen.out" >&2
            return 1
        fi
        fired_lines "$work/$tag-$scen.out" | while IFS= read -r f; do
            [ -n "$f" ] && printf '%s\t%s\n' "$f" "$scen"
        done >>"$work/$tag.fired"
    done
    return 0
}

pt="$(find_promtool)" || { echo "未判：找不到 promtool（设 PROMTOOL=… 后再跑）。这一跑没有证明任何东西。" >&2; exit 3; }

# ── 3. 第一趟：发现哪一面在哪种输入下会红 ────────────────────────────────────
probe_table "$CRITERIA" real "$pt" || { echo "FAIL: 试探趟跑不下去" >&2; exit 1; }

# 每一面都要至少红一次
: >"$work/unproven"
while IFS=$'\t' read -r face _series; do
    [ -n "$face" ] || continue
    grep -qxF -- "$face" < <(cut -f1 "$work/real.fired") || printf '%s\n' "$face" >>"$work/unproven"
done <"$work/series.tsv"
unproven="$(paste -sd, "$work/unproven")"
unproven_n="$(wc -l <"$work/unproven" | tr -d ' ')"
report "$unproven_n" 0 "每一面的判据在至少一种标准输入下真的会红（不会红的：${unproven:-无}）"

# 深度读数：只在「样本没了」那几档才红的面，说明它的判据里只有缺席那条腿在使力——序列还在、
# 值坏了的时候它不会红。这不一定错（有面的判据本来就是「这条读数发没发」：`任务管理`、
# `可评估`），但读的人要能看见是哪几个面，而不是把「能红」一律当成一样深。
absent_only="$(awk -F'\t' '$2 ~ /^(gone|never|longgone)$/ {absent[$1]=1; next} {live[$1]=1}
    END {for (f in absent) if (!(f in live)) print f}' "$work/real.fired" | sort | paste -sd, -)"
printf 'reading: can_fire_only_when_absent=%s\n' "${absent_only:-none}"

# ── 4. 第二趟：按第一趟的答案写期望，必须全绿 ────────────────────────────────
python3 -I "$work/gen.py" confirm "$CRITERIA" "$work/real.fired" >"$work/confirm.yaml"
( cd "$work" && "$pt" test rules confirm.yaml ) >"$work/confirm.out" 2>&1; rc=$?
report "$rc" 0 "确认趟全绿（期望与真引擎逐条对上）"
[ "$rc" -eq 0 ] || sed 's/^/        /' "$work/confirm.out"

# ── 5. 这扇门自己会红：把一行的判据换成永远算不出东西的，必须点名 ─────────────
# 换的是**真表里的一行**（第一条），只改它的 expr，其余不动：恒等假（`vector(0) > 1`）
# 在任何输入下都是空集，所以它必须出现在「不会红的」名单里。
mutant="$work/criteria-mutant.tsv"
awk -F'\t' 'BEGIN{OFS="\t"} /^#/ || NF<2 {print; next} !done {print $1, "vector(0) > 1"; done=1; next} {print}' \
    "$CRITERIA" >"$mutant"
mutant_face="$(awk -F'\t' '!/^#/ && NF>1 {print $1; exit}' "$CRITERIA")"
# 两格都要：光判「被改的那一面不在名单里」不够——探测趟若整个空转（一份输出都没读出来），
# 每张脸都不在名单里，那一格照样绿。所以还要判「其余的面原样都在」，缺一个就说明变的是
# 这一份的读取，不是那一行的判据。
probe_table "$mutant" mutant "$pt" || report "probe-failed" "ok" "变异那一趟跑得下去"
mutant_listed="$(cut -f1 "$work/mutant.fired" 2>/dev/null | sort -u)"
mutant_n="$(printf '%s\n' "$mutant_listed" | sed '/^$/d' | wc -l | tr -d ' ')"
if grep -qxF -- "$mutant_face" <<<"$mutant_listed"; then
    report "listed" "missing" "判据恒空的那一面会被点名（$mutant_face）"
else
    report missing missing "判据恒空的那一面会被点名（$mutant_face）"
fi
report "$mutant_n" "$((faces_total - 1))" \
    "只少了被改的那一面，其余 $((faces_total - 1)) 面照样在名单里（少了谁就是读取坏了）"

# ── 6. 手写「会红」证明的覆盖（读数，不是门） ────────────────────────────────
hand="$(grep -l '^FACE=' "$HERE"/cogneva-face-criteria-red-proof*.test.sh 2>/dev/null | xargs -r sed -n 's/^FACE=//p' | tr -d '"' | sort -u)"
missing_hand="$(comm -23 <(cut -f1 "$work/series.tsv" | sort -u) <(printf '%s\n' "$hand" | sed '/^$/d' | sort -u) | paste -sd, -)"
printf 'reading: hand_proof_faces=%s hand_proof_missing=%s\n' \
    "$(printf '%s\n' "$hand" | sed '/^$/d' | wc -l | tr -d ' ')" "${missing_hand:-none}"

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ] || exit 1
exit 0
