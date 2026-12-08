#!/usr/bin/env bash
# census-keep: shapes=clocks,config,deploy-numbers,json-numbers — Prometheus 测试夹具的求值/采样间隔（每条规则一拍）：它属于 promtool 文件的约定，改它只改夹具怎么喂样本；由 promtool 的测试语义与规则自身的 for 窗口兜住
# 原则管理面那格判据自己的「会红」证明：把**真表**里这一面的 expr 交给读面，三种形状各跑一次。
#
# 为什么另立一份：`cogneva-governance-face-reading.test.sh` 钉的是 hold/clear 的通用机制，
# 它喂的判据是夹具自己写的 expr——那只能证明「读面分得清空与非空」。这一面真正会红与否，
# 取决于判据表里那一行**长什么样**：少了 `== 0` 那条腿
# 就永远 clear（读数还在出版但内容没了），少了 `absent_over_time` 那条腿就把「没量到」
# 读成 clear（loop 停拍）。两种都是「面绿而读数其实没了」，而这正是这一格要防的形状。
#
# 跑法：真表那一行不是手抄的，直接从平台投影（`scripts/governance-declarations.sh` 定位）取；读面用
# 假 kubectl 当 Prometheus 代理，按三种形状回答**任何**含 `cogneva_principle_ledger_rows`
# 的查询。于是 expr 一旦改了名字、丢了某条腿、或窗口短到看不见一次落库间隔（300 秒），
# 下面三种形状里至少有一种会与期望不符。
#
# 三种形状：
#   健康   判据返回空   ⇒ `first_reading_fail=clear`、退出码 0
#   全零   判据返回一行 ⇒ `first_reading_fail=hold`、退出码 1（enforced 在 10 分钟里每拍都是 0）
#   缺席   判据返回一行 ⇒ `first_reading_fail=hold`、退出码 1（20 分钟一格样本都没有）
#
# 它证明的是这一行的**结构与极性**，不是 PromQL 引擎的语义（那由现网 Prometheus 判）：
# 两条腿必须同时在、度量名必须对、缺一腿则对应的形状会读成 clear。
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
FACE=原则管理

[ -f "$SCRIPT" ] || { echo "FAIL: 读面不在：$SCRIPT" >&2; exit 1; }
[ -f "$CRITERIA" ] || { echo "FAIL: 判据表不在：$CRITERIA" >&2; exit 1; }

pass=0; fail=0
report() { # 实际 期望 说明
    if [ "$1" = "$2" ]; then printf 'ok    %s\n' "$3"; pass=$((pass + 1))
    else printf 'FAIL  %s\n        want %s\n        got  %s\n' "$3" "$2" "$1"; fail=$((fail + 1)); fi
}

row="$(awk -F'\t' -v f="$FACE" '$1 == f { print $2; exit }' "$CRITERIA")"
[ -n "$row" ] || { printf 'FAIL: 判据表里没有 %s 这一行（这一面今天就该读成「还没人写判据」）\n' "$FACE" >&2; exit 1; }

# —— 这一行的结构：三条腿缺一条，下面的三种形状就证明不了它 ——
case "$row" in
    *'cogneva_principle_ledger_rows'*) report yes yes "判据点名的是原则账那一格读数" ;;
    *) report no yes "判据点名的是原则账那一格读数" ;;
esac
case "$row" in
    *'state="enforced"'*) report yes yes "判据取的是 enforced 那一格（不是四格混算）" ;;
    *) report no yes "判据取的是 enforced 那一格（不是四格混算）" ;;
esac
case "$row" in
    *'== 0'*) report yes yes "有「每一拍都是 0」那条腿" ;;
    *) report no yes "有「每一拍都是 0」那条腿" ;;
esac
case "$row" in
    *'absent_over_time(cogneva_principle_ledger_rows'*) report yes yes "有「一格都没有」那条腿（缺席不等于 0）" ;;
    *) report no yes "有「一格都没有」那条腿（缺席不等于 0）" ;;
esac
# 按面那一半：账上没有「面」这一维，分子按面拆由宿主生产者印；它的红必须接在**这一面
# 已有的消费者**上（宿主聚合器把生产者退 1 读作「判出来了」，退出码不进任何序列）。
case "$row" in
    *'max_over_time(principle_ledger_face_all_unenforced{face="原则管理"}'*) report yes yes "有「这一面一条门都没有」那条腿" ;;
    *) report no yes "有「这一面一条门都没有」那条腿" ;;
esac
case "$row" in
    *'absent_over_time(principle_ledger_face_all_unenforced'*) report yes yes "按面那条腿也有缺席腿（宿主通道停了不许装成有门）" ;;
    *) report no yes "按面那条腿也有缺席腿（宿主通道停了不许装成有门）" ;;
esac
# 第三种「分子偏低」不是没写门，是写了不算：带 `# principle:` 头的测试文件若落在扫描
# 看不见的目录（`find scripts -maxdepth 1`），它永远进不了账。那条腿判的就是这个规模。
case "$row" in
    *'max_over_time(principle_carriers_invisible_test_files'*) report yes yes "有「写了门却扫不到」那条腿" ;;
    *) report no yes "有「写了门却扫不到」那条腿" ;;
esac
win="$(printf '%s' "$row" | grep -o '\[[0-9]\+[smh]\]' | head -1 | tr -d '[]' | sed 's/m$//;s/s$//')"
if [ -n "$win" ] && [ "$win" -ge 10 ]; then
    report yes yes "第一条腿的窗口（${win}m）看得见 300 秒的落库间隔"
else
    report "unreadable" yes "第一条腿的窗口看得见 300 秒的落库间隔"
fi

tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
FIX="$tmp/fix"; mkdir -p "$FIX/bin"
printf '%s\t%s\n' "$FACE" "$row" >"$FIX/criteria.tsv"
# 面主表：只放这一面，第一列面名、第十列读数名，其余占位。
printf '%s\tface\t6e\t-\tc4\t-\t-\t-\t-\tprinciple_ledger_enforced\t-\t2026-10-20T10:47:00+08:00\tworker/70\n' "$FACE" >"$FIX/faces.tsv"
now=$(date +%s)
printf '{"metric":{"face":"%s","state":"on_target"},"value":[%s,"%s"]}\n' "$FACE" "$now" "$now" >"$FIX/rows"
{ printf '{"status":"success","data":{"resultType":"vector","result":['; cat "$FIX/rows"; printf ']}}\n'; } >"$FIX/result.json"
printf '{"status":"success","data":{"resultType":"vector","result":[{"metric":{"readout":"principle_ledger_enforced"},"value":[%s,"234"]}]}}\n' \
    "$now" >"$FIX/label-principle_ledger_enforced.json"

# 假 kubectl：面序列照 result.json 吐；读数按 readout 标签取；判据那条查询按 MODE 回答。
# 判据的回答**由 MODE 决定，不由 expr 文本决定**——否则夹具会拿 expr 给自己作证。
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
    case "\$q" in
      '{readout="'*)
        label="\$(printf '%s' "\$q" | sed -n 's/.*readout="\([^"]*\)".*/\1/p')"
        if [ -f "$FIX/label-\$label.json" ]; then cat "$FIX/label-\$label.json"
        else printf '{"status":"success","data":{"resultType":"vector","result":[]}}\n'; fi
        exit 0 ;;
      *cogneva_principle_ledger_rows*)
        # 回答由 expr 的形状决定：全零那一拍只有表达式的「== 0」腿能把它变成一行，
        # 缺席那一拍只有 absent_over_time 腿能把它变成一行。少了哪条腿，对应的形状就
        # 回到空（读成 clear）——夹具因此能证明这一行的两条腿都在起作用。
        # 注意这段注释在未加引号的 heredoc 里：反引号会被当成命令替换执行掉。
        emit=0
        case "\$mode" in
          healthy) emit=0 ;;
          zero)    case "\$q" in *'== 0'*) emit=1 ;; esac ;;
          absent)  case "\$q" in *'absent_over_time(cogneva_principle_ledger_rows'*) emit=1 ;; esac ;;
        esac
        if [ "\$emit" = 1 ]; then
          printf '%s\n' '{"status":"success","data":{"resultType":"vector","result":[{"metric":{"state":"enforced"},"value":['$now',"0"]}]}}'
        else
          printf '{"status":"success","data":{"resultType":"vector","result":[]}}\n'
        fi
        exit 0 ;;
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

# ---- 1. 健康：判据返回空 ⇒ clear，退出码 0 ----
out="$(run healthy)"; rc=$?
report "$(field "$FACE" "$out" first_reading_fail)" "first_reading_fail=clear" "健康 ⇒ clear"
report "$rc" 0 "健康 ⇒ 退出码 0"

# ---- 2. 全零：10 分钟里每拍 enforced 都是 0 ----
out="$(run zero)"; rc=$?
report "$(field "$FACE" "$out" first_reading_fail)" "first_reading_fail=hold" "全零 ⇒ hold"
report "$rc" 1 "全零 ⇒ 退出码 1（这一面此刻买不回东西）"

# ---- 3. 缺席：20 分钟一格都没有（loop 停拍）----
out="$(run absent)"; rc=$?
report "$(field "$FACE" "$out" first_reading_fail)" "first_reading_fail=hold" "缺席 ⇒ hold"
report "$rc" 1 "缺席 ⇒ 退出码 1"

printf '\n%d 格通过，%d 格失败\n' "$pass" "$fail"
[ "$fail" -eq 0 ] || exit 1
