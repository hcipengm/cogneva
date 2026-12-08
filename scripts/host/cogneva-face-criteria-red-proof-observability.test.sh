#!/usr/bin/env bash
# census-keep: shapes=clocks,config,deploy-numbers,json-numbers — Prometheus 测试夹具的求值/采样间隔（每条规则一拍）：它属于 promtool 文件的约定，改它只改夹具怎么喂样本；由 promtool 的测试语义与规则自身的 for 窗口兜住
# 可观测与告警面那格判据自己的「会红」证明：把**真表**里这一面的 expr 交给读面，三种形状各跑一次，
# 并让假 Prometheus 的回答**由 expr 的腿决定**——改掉哪条腿，对应的形状就回到 clear。
#
# 为什么另立一份：`cogneva-governance-face-reading.test.sh` 钉的是 hold/clear 的通用机制，
# 它喂给判据的是夹具自己写的 expr；那只能证明读面分得清空与非空，证明不了这一面那一行
# 真的会红。这一面欠的读数是「进程手里的规则集与 ConfigMap 声明的是不是同一份」，它有两种
# 坏法，必须各有一条腿：
#   全零   `max_over_time(...[10m]) == 0`：十分钟里每一拍都对不上（或文档读不出来）
#   缺席   `absent_over_time(...[30m])`：一个样点都没有——第一腿此时是空集，**不会**触发
# 少了第一条腿，全零读成 clear；少了第二条腿，生产者停了读成 clear。两种都是「面绿而
# 读数其实没了」，这正是这一格要防的形状。
#
# 跑法（无参数，真表那一行现取）：
#   bash scripts/host/cogneva-face-criteria-red-proof-observability.test.sh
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
FACE=可观测与告警

[ -f "$SCRIPT" ] || { echo "FAIL: 读面不在：$SCRIPT" >&2; exit 1; }
[ -f "$CRITERIA" ] || { echo "FAIL: 判据表不在：$CRITERIA" >&2; exit 1; }

pass=0; fail=0
report() { # 实际 期望 说明
    if [ "$1" = "$2" ]; then printf 'ok    %s\n' "$3"; pass=$((pass + 1))
    else printf 'FAIL  %s\n        want %s\n        got  %s\n' "$3" "$2" "$1"; fail=$((fail + 1)); fi
}

row="$(awk -F'\t' -v f="$FACE" '$1 == f { print $2; exit }' "$CRITERIA")"
[ -n "$row" ] || { printf 'FAIL: 判据表里没有 %s 这一行（这一面今天就该读成「还没人写判据」）\n' "$FACE" >&2; exit 1; }

# —— 这一行的结构与两条腿。缺一条，下面三种形状里就有一种证明不了 ——
case "$row" in
    *'cogneva_alert_rule_count{state="agrees"}'*) report yes yes "判据点名的是发布侧真实那一格（state=\"agrees\"）" ;;
    *) report no yes "判据点名的是发布侧真实那一格（state=\"agrees\"）" ;;
esac
case "$row" in
    *'== 0'*) report yes yes "有「每一拍都是 0」那条腿" ;;
    *) report no yes "有「每一拍都是 0」那条腿" ;;
esac
case "$row" in
    *'absent_over_time(cogneva_alert_rule_count'*) report yes yes "有「一格都没有」那条腿（缺席不等于 0）" ;;
    *) report no yes "有「一格都没有」那条腿（缺席不等于 0）" ;;
esac

tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
FIX="$tmp/fix"; mkdir -p "$FIX/bin"
printf '%s\t%s\n' "$FACE" "$row" >"$FIX/criteria.tsv"
# 面主表：只放这一面，第一列面名、第十列读数名，其余占位（13 列，与真表同形）。
printf '%s\tface\t8e\t8b2\tc4\t-\t-\t-\t-\trule_loaded_vs_configmap\t-\t2026-10-19T14:55:00+08:00\t-\n' "$FACE" >"$FIX/faces.tsv"
now=$(date +%s)
printf '{"metric":{"face":"%s","state":"on_target"},"value":[%s,"%s"]}\n' "$FACE" "$now" "$now" >"$FIX/rows"
{ printf '{"status":"success","data":{"resultType":"vector","result":['; cat "$FIX/rows"; printf ']}}\n'; } >"$FIX/result.json"
# 这一面欠的读数本身：规则集一致时读 1。它不参与判词，只保证读面不去走「absent」那条路。
printf '{"status":"success","data":{"resultType":"vector","result":[{"metric":{"readout":"rule_loaded_vs_configmap","state":"agrees"},"value":[%s,"1"]}]}}\n' \
    "$now" >"$FIX/label-rule_loaded_vs_configmap.json"

# 假 kubectl：面序列照 result.json 吐；读数按 readout 标签取；判据那条查询按 MODE 回答。
# 回答**由 expr 的腿决定，不由 MODE 单独决定**——这样删掉一条腿时，对应的形状会回到空，
# 断言随之变红。夹具因此不是拿 expr 给自己作证，而是真的在验腿。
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
      *cogneva_alert_rule_count*)
        emit=0
        case "\$mode" in
          healthy) emit=0 ;;
          zero)    case "\$q" in *'== 0'*) emit=1 ;; esac ;;
          absent)  case "\$q" in *'absent_over_time(cogneva_alert_rule_count'*) emit=1 ;; esac ;;
        esac
        if [ "\$emit" = 1 ]; then
          printf '%s\n' '{"status":"success","data":{"resultType":"vector","result":[{"metric":{"state":"agrees"},"value":['$now',"0"]}]}}'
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

# ---- 1. 健康：每一拍都是 1 ⇒ 两条腿都空 ⇒ clear，退出码 0 ----
out="$(run healthy)"; rc=$?
report "$(field "$FACE" "$out" first_reading_fail)" "first_reading_fail=clear" "健康 ⇒ clear"
report "$rc" 0 "健康 ⇒ 退出码 0"

# ---- 2. 全零：十分钟里每一拍都对不上 ⇒ 只有 `== 0` 腿能把它变成一行 ----
out="$(run zero)"; rc=$?
report "$(field "$FACE" "$out" first_reading_fail)" "first_reading_fail=hold" "全零 ⇒ hold"
report "$rc" 1 "全零 ⇒ 退出码 1"
report "$(printf '%s' "$out" | grep -o 'first_reading_fail_held=可观测与告警')" \
    "first_reading_fail_held=可观测与告警" "红的那一行点名是这一面"

# ---- 3. 缺席：三十分钟一格都没有 ⇒ 只有 absent 腿能把它变成一行 ----
out="$(run absent)"; rc=$?
report "$(field "$FACE" "$out" first_reading_fail)" "first_reading_fail=hold" "缺席 ⇒ hold"
report "$rc" 1 "缺席 ⇒ 退出码 1"

# ---- 4. 消融：把两条腿分别删掉，对应形状必须回到 clear ----
# 这里直接改写判据表里的 expr，夹具的假 Prometheus 按腿回答，所以删腿之后那一行就没人
# 把它变成非空——如果删了腿仍然 hold，说明上面三条的形状证明是假的。
zero_leg="$(printf '%s' "$row" | sed 's/ or absent_over_time([^)]*)$//')"
absent_leg="$(printf '%s' "$row" | sed 's/^.*) or //')"
printf '%s\t%s\n' "$FACE" "$zero_leg" >"$FIX/criteria.tsv"
out="$(run absent)"; rc=$?
report "$(field "$FACE" "$out" first_reading_fail)" "first_reading_fail=clear" \
    "消融：删掉 absent 腿 ⇒ 缺席读成 clear（证明第 3 格靠的是这条腿）"
printf '%s\t%s\n' "$FACE" "$absent_leg" >"$FIX/criteria.tsv"
out="$(run zero)"; rc=$?
report "$(field "$FACE" "$out" first_reading_fail)" "first_reading_fail=clear" \
    "消融：删掉 == 0 腿 ⇒ 全零读成 clear（证明第 2 格靠的是这条腿）"

# ---- 5. 语义层：把同一行交给真的 PromQL 引擎再判一次 --------------------------
# 上面四节证明的是读面分得清非空/空、以及两条腿都在判据文本里；「缺席时第一腿为什么是
# 空集」是引擎语义，不是读面的判断。promtool 用合成序列把三种输入与两次消融各评一次。
# promtool 不在就明说跳过：不让缺工具冒充绿，也不让它把这一面判红。
prom_yaml="$HERE/cogneva-face-criteria-red-proof-observability.promtool.yaml"
if [ -f "$prom_yaml" ]; then
    report "$(grep -Fc "expr: '$row'" "$prom_yaml")" 3 \
        "promtool 夹具里有三处用的正是判据表那一行（表改了这里不改会红）"
    promtool="${PROMTOOL:-$(command -v promtool 2>/dev/null || true)}"
    if [ -z "$promtool" ]; then
        # 镜像里的二进制在 root 拥有的快照目录下，cogneva 用户不可直接执行：借 sudo 拷一份
        # 到临时目录再跑（与这些脚本读 kubectl 用的是同一条 sudo -n 通道）。
        src="$(sudo -n find /var/lib/rancher/k3s/agent/containerd -name promtool -type f 2>/dev/null | head -1)"
        if [ -n "$src" ]; then
            promtool="$tmp/promtool"
            sudo -n cp "$src" "$promtool" 2>/dev/null && sudo -n chmod 755 "$promtool" 2>/dev/null || promtool=""
        fi
    fi
    if [ -n "$promtool" ] && [ -x "$promtool" ]; then
        if "$promtool" test rules "$prom_yaml" >/dev/null 2>&1; then
            report yes yes "promtool：三种输入与两次消融在真引擎下成立"
        else
            report no yes "promtool：三种输入与两次消融在真引擎下成立"
            "$promtool" test rules "$prom_yaml" 2>&1 | sed -n '1,12p'
        fi
    else
        printf 'skip  promtool 不在：真引擎那一条今天没跑（取法见 .promtool.yaml 头部）\n'
    fi
fi

printf '\n%d 格通过，%d 格失败\n' "$pass" "$fail"
[ "$fail" -eq 0 ] || exit 1
