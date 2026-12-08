#!/usr/bin/env bash
# census-keep: shapes=clocks,config,deploy-numbers,json-numbers — Prometheus 测试夹具的求值/采样间隔（每条规则一拍）：它属于 promtool 文件的约定，改它只改夹具怎么喂样本；由 promtool 的测试语义与规则自身的 for 窗口兜住
# 资源管理面那格判据自己的「会红」证明：把**真表**里这一面的 expr 交给读面，两种形状各跑一次，
# 并让假 Prometheus 的回答**由 expr 的腿决定**——去掉那条腿，缺席那一拍就回到 clear。
#
# 为什么另立一份：`cogneva-governance-face-reading.test.sh` 钉的是 hold/clear 的通用机制，
# 它喂给判据的是夹具自己写的 expr；那只能证明读面分得清空与非空，证明不了这一面那一行
# 真的会红。这一面欠的读数是 `buildgate_refused_by_what`（构建槽按 asker×墙 的窗口内拒绝
# 增量，由 cogneva 的 `16-recordingrules-face-first-readings.yaml` 发布），它只有一种坏法：
# **没了**——记录规则没被 apply、上游计数器没在发、Prometheus 那条规则算不出来。此刻没有
# 任何拒绝是正常的（构建槽就该少拒绝），所以「值为 0」不是失败，「一条序列都没有」才是。
# 于是这一行只有一条腿，而它必须带 26 小时守卫：集群刚起来、记录规则还没算出第一拍时，
# 缺席是预期的，不该第一天就红。
#
# 跑法（无参数，真表那一行现取）：
#   bash scripts/host/cogneva-face-criteria-red-proof-resources.test.sh
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
SCRIPT="$HERE/cogneva-governance-face-reading.sh"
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
FACE=资源管理

[ -f "$SCRIPT" ] || { echo "FAIL: 读面不在：$SCRIPT" >&2; exit 1; }
[ -f "$CRITERIA" ] || { echo "FAIL: 判据表不在：$CRITERIA" >&2; exit 1; }

pass=0; fail=0
report() { # 实际 期望 说明
    if [ "$1" = "$2" ]; then printf 'ok    %s\n' "$3"; pass=$((pass + 1))
    else printf 'FAIL  %s\n        want %s\n        got  %s\n' "$3" "$2" "$1"; fail=$((fail + 1)); fi
}

row="$(awk -F'\t' -v f="$FACE" '$1 == f { print $2; exit }' "$CRITERIA")"
[ -n "$row" ] || { printf 'FAIL: 判据表里没有 %s 这一行（这一面今天就该读成「还没人写判据」）\n' "$FACE" >&2; exit 1; }
probe="$(awk -F'\t' -v f="$FACE" '$1 == f { print $3; exit }' "$CRITERIA")"

# —— 这一行的结构：去掉任何一段，下面两种形状里就有一种证明不了 ——
case "$row" in
    *'buildgate_refused_by_what'*) report yes yes "判据点名的是这一面欠的那条读数" ;;
    *) report no yes "判据点名的是这一面欠的那条读数" ;;
esac
case "$row" in
    *'absent_over_time(buildgate_refused_by_what'*) report yes yes "有「一条序列都没有」那条腿（缺席不等于 0）" ;;
    *) report no yes "有「一条序列都没有」那条腿（缺席不等于 0）" ;;
esac
case "$row" in
    *'count_over_time(buildgate_refused_by_what[26h]'*) report yes yes "缺席腿有 26 小时守卫（集群刚起来时不红）" ;;
    *) report no yes "缺席腿有 26 小时守卫（集群刚起来时不红）" ;;
esac
case "$row" in
    *'== 0'*|*'< 0'*|*'> 0'*|*'== 1'*) report no no "不把「拒绝数为 0」当失败（构建槽少拒绝是正常的）" ;;
    *) report no no "不把「拒绝数为 0」当失败（构建槽少拒绝是正常的）" ;;
esac
case "$probe" in
    absent*buildgate_refused_by_what*) report yes yes "probe 是判据的瞬时形状（答「没了多久」）" ;;
    *) report no yes "probe 是判据的瞬时形状（答「没了多久」）" ;;
esac

tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
FIX="$tmp/fix"; mkdir -p "$FIX/bin"
printf '%s\t%s\t%s\t0.5\n' "$FACE" "$row" "$probe" >"$FIX/criteria.tsv"
# 面主表：只放这一面，第一列面名、第三列面主、第十列读数名，其余占位。
printf '%s\tface\toperator\t-\t-\t-\t-\t-\t-\tbuildgate_refused_by_what\t-\t2026-10-22T20:40:00+08:00\toperator/-\n' "$FACE" >"$FIX/faces.tsv"
now=$(date +%s)
printf '{"metric":{"face":"%s","state":"on_target"},"value":[%s,"%s"]}\n' "$FACE" "$now" "$now" >"$FIX/rows"
{ printf '{"status":"success","data":{"resultType":"vector","result":['; cat "$FIX/rows"; printf ']}}\n'; } >"$FIX/result.json"
# 这条读数带的是 asker×reason 两维，值可以有好几条；读面把它们全印出来。
printf '{"status":"success","data":{"resultType":"vector","result":[{"metric":{"asker":"worker","reason":"cpu"},"value":[%s,"0"]},{"metric":{"asker":"operator","reason":"io"},"value":[%s,"1.0077"]}]}}\n' \
    "$now" "$now" >"$FIX/label-buildgate_refused_by_what.json"

# 假 kubectl：面序列照 result.json 吐；读数按裸名字或 readout 标签取；判据那条查询按 MODE
# 回答——回答**由 MODE 与 expr 的腿共同决定**，不由 expr 文本单方面决定，否则夹具会拿 expr
# 给自己作证。缺席那一拍只有当 expr 里真有 `absent_over_time(...)` 那条腿时才会返回一行。
cat >"$FIX/bin/kubectl" <<EOF
#!/usr/bin/env bash
mode="\$(cat "$FIX/mode" 2>/dev/null || echo healthy)"
case "\$*" in
  *query_range*) printf '{"status":"success","data":{"resultType":"matrix","result":[]}}\n'; exit 0 ;;
  *'query=timestamp('*) cat "$FIX/result.json"; exit 0 ;;
  *'query='*)
    q="\${*##*query=}"
    q="\$(python3 -I -c 'import sys, urllib.parse
print(urllib.parse.unquote(sys.argv[1]))' "\$q")"
    # 判据那条查询（含 absent_over_time 或 count_over_time）先判，别被下面的裸名字分支截走。
    case "\$q" in
      *absent_over_time*|*count_over_time*)
        if [ "\$mode" = absent ] && case "\$q" in *absent_over_time*buildgate_refused_by_what*) true ;; *) false ;; esac; then
          printf '%s\n' '{"status":"success","data":{"resultType":"vector","result":[{"metric":{},"value":['$now',"1"]}]}}'
        else
          printf '{"status":"success","data":{"resultType":"vector","result":[]}}\n'
        fi
        exit 0 ;;
      '{readout="'*)
        label="\$(printf '%s' "\$q" | sed -n 's/.*readout="\([^"]*\)".*/\1/p')"
        if [ -f "$FIX/label-\$label.json" ]; then cat "$FIX/label-\$label.json"
        else printf '{"status":"success","data":{"resultType":"vector","result":[]}}\n'; fi
        exit 0 ;;
      *buildgate_refused_by_what*)
        cat "$FIX/label-buildgate_refused_by_what.json"; exit 0 ;;
    esac
    printf '{"status":"success","data":{"resultType":"vector","result":[]}}\n'
    exit 0 ;;
esac
cat "$FIX/result.json"
EOF
chmod +x "$FIX/bin/kubectl"

run() { # $1=mode
    printf '%s\n' "$1" >"$FIX/mode"
    PATH="$FIX/bin:$PATH" COGNEVA_KUBECTL_SUDO=0 COGNEVA_KUBECTL=kubectl \
        COGNEVA_FACE_STATE="$FIX/state.txt" COGNEVA_FACES_TSV="$FIX/faces.tsv" \
        COGNEVA_FACE_CRITERIA_TSV="$FIX/criteria.tsv" \
        bash "$SCRIPT" 2>&1
}
field() { printf '%s' "$2" | awk -F'\t' -v f="face=$1" -v k="$3=" '
    $1 == f { for (i = 1; i <= NF; i++) if (index($i, k) == 1) { print $i; exit } }'; }

# ---- 1. 健康：判据返回空 ⇒ clear，退出码 0；读数本身照印 ----
out="$(run healthy)"; rc=$?
report "$(field "$FACE" "$out" first_reading_fail)" "first_reading_fail=clear" "读数在 ⇒ clear"
report "$rc" 0 "读数在 ⇒ 退出码 0"
report "$(field "$FACE" "$out" first_reading)" "first_reading=buildgate_refused_by_what=0,1.0077" "读数照印（asker×reason 两条都印）"

# ---- 2. 缺席：35 分钟一格都没有（记录规则没 apply / 上游没发）----
out="$(run absent)"; rc=$?
report "$(field "$FACE" "$out" first_reading_fail)" "first_reading_fail=hold" "缺席 ⇒ hold"
report "$rc" 1 "缺席 ⇒ 退出码 1"

printf '\n%d 格通过，%d 格失败\n' "$pass" "$fail"
[ "$fail" -eq 0 ] || exit 1
