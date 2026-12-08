#!/usr/bin/env bash
# census-keep: shapes=clocks,config,deploy-numbers,json-numbers — Prometheus 测试夹具的求值/采样间隔（每条规则一拍）：它属于 promtool 文件的约定，改它只改夹具怎么喂样本；由 promtool 的测试语义与规则自身的 for 窗口兜住
# principle: feedback_a_criterion_that_fires_on_the_steady_state_is_a_permanent_red
# 端到端演练面那格判据自己的「会红」证明：把**真表**里这一面的 expr 交给真 PromQL 引擎评一遍。
#
# 为什么另立一份：`cogneva-governance-face-reading.test.sh` 钉的是 hold/clear 的通用机制，
# 它喂给读面的永远是判据的**返回行**——那证明不了表里那条表达式在具体输入下算出来是什么。
# 这一面欠的正是后者：2026-10-28 之前它写的是 `e2e_ten_rings_yes == 0`，而 `yes` 把第 3、4、6
# 环也算进失败——那三环问的是「主线头有没有被送上线」，只要构建或部署在飞就红，是**稳态**。
# 于是这一面 84% 的拍子是红的（7 天窗按样本加权：`ring_yes==1` 16.4%），而红的原因不是链断了。
#
# 七种形状，全部由**真表那一行**现取现拼（不在测试里另存一份 expr：两份各写一遍，改了一边
# 就分叉，谁也不会发现）：
#   追赶中        十环里只有 3、4 环不 ok（构建与部署在路上）⇒ **空集**（这一条就是缺陷本身：
#                 换回旧写法必须回到非空，见最后那条消融）
#   滞留的失败    有环 fail 且不是 3/4/6                            ⇒ 非空
#   缺判据        有环根本没有判据（`unchecked` > 0）                ⇒ 非空
#   持续读不回来  某环连续十分钟读不回来                            ⇒ 非空
#   一拍读不回来  只有一拍读不回来                                  ⇒ 空集（一次抓取失败不是没量到）
#   整族缺席      26 小时里有过、最近 35 分钟一个样点都没有          ⇒ 非空（生产者死了）
#   从没出现过    装完机器头一天，这一族一条样点都没有                ⇒ 空集（那天不该红）
# 另附一条消融：把第 1 条腿换回 `e2e_ten_rings_yes == 0`，「追赶中」那一格必须**非空**。
# 消融不回去，说明「追赶中 ⇒ clear」不是这次改动带来的，这一整套就证明不了任何东西。
#
# 同一行的第三、四列（probe 与回看小时）一起钉：判据只答「此刻在失败」，probe 答「这样多久了」。
# 没有 probe 时读面把时长印成 `first_reading_hold_s=unread` / `hold_why=no_probe`——只有结论，
# 没有「坏了多久」，也就说不出这是刚抖一下还是已经坏了半天。probe 必须**不晚于**判据成立，
# 所以它不许带窗口函数（`min_over_time` / `absent_over_time` 都是判据的形状）；七份夹具同时
# 喂判据与 probe，两者每一拍的「空 / 非空」必须一致。回看的 24 小时也要长过判据那条 26 小时
# 的缺席腿，否则时序一错就把「刚满窗」读成「一直在」。
#
# promtool 不在 ⇒ 退 3，**不是 0**：这一跑什么都没判。取法（镜像里那个二进制是静态编译的）：
#   PROMTOOL=<path> bash scripts/host/cogneva-face-criteria-red-proof-e2e.test.sh
# 为什么选退 3 而不是印一行 skip 照过：同目录的 `cogneva-face-criteria-red-proof-token.test.sh`
# 就是这么做的，而 宿主测试套件（不在本仓） 只看 rc 是不是 0——两种口径并存本身没有理由，
# 这里跟同族走。代价是缺 promtool 时整套宿主测试会红；那是「这一跑少了件工具」的红，
# 不是「判据坏了」的红，判词里写着。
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
FACE="端到端演练"

[ -f "$CRITERIA" ] || { echo "FAIL: 判据表不在：$CRITERIA" >&2; exit 1; }

pass=0; fail=0
report() { # 实际 期望 说明
    if [ "$1" = "$2" ]; then printf 'ok    %s\n' "$3"; pass=$((pass + 1))
    else printf 'FAIL  %s\n        want %s\n        got  %s\n' "$3" "$2" "$1"; fail=$((fail + 1)); fi
}

row="$(awk -F'\t' -v f="$FACE" '$1 == f { print $2; exit }' "$CRITERIA")"
[ -n "$row" ] || { printf 'FAIL: 判据表里没有 %s 这一行（这一面今天就该读成「还没人写判据」）\n' "$FACE" >&2; exit 1; }
# 同一行的 probe 与回看小时：判据答「此刻在失败」，probe 答「这样多久了」。
probe="$(awk -F'\t' -v f="$FACE" '$1 == f { print $3; exit }' "$CRITERIA")"
probe_hours="$(awk -F'\t' -v f="$FACE" '$1 == f { print $4; exit }' "$CRITERIA")"

# ---- 1. 判据文本的形状：四条腿各自还在，且不再按 `yes` 判 ----
report "$(printf '%s' "$row" | grep -oF '(e2e_ten_rings_failed_settled > 0)' | wc -l | tr -d ' ')" 1 \
    "失败腿取「滞留的失败」（构建与部署还在路上不算这一面坏）"
report "$(printf '%s' "$row" | grep -oF '(e2e_ten_rings_yes == 0)' | wc -l | tr -d ' ')" 0 \
    "不再拿「yes == 0」当失败：第 3、4、6 环在飞时它健康时就成立"
report "$(printf '%s' "$row" | grep -oF 'min_over_time(e2e_ten_rings_unread[10m]) > 0' | wc -l | tr -d ' ')" 1 \
    "读不到那一腿取十分钟里每一拍（一次抓取失败不等于没量到）"
report "$(printf '%s' "$row" | grep -oF '(e2e_ten_rings_unchecked > 0)' | wc -l | tr -d ' ')" 1 \
    "缺判据那一腿在（把没写判据的环读成绿，是这一面最该防的假绿）"
report "$(printf '%s' "$row" | grep -oF 'absent_over_time(e2e_ten_rings_yes[35m])' | wc -l | tr -d ' ')" 1 \
    "缺席那一腿在（生产者死了与「刚跑过且干净」必须分开）"

# ---- 1b. 时长那一格：没有 probe 时判据一成立读面就印 `hold_s=unread`/`hold_why=no_probe` ----
report "$([ -n "$probe" ] && [ "$probe" != "-" ] && echo has || echo none)" has \
    "这一行带 probe（不带的话「失败多久了」永远读不出来，只剩一句「此刻在失败」）"
report "$(printf '%s' "$probe" | grep -oF '(e2e_ten_rings_unread > 0)' | wc -l | tr -d ' ')" 1 \
    "probe 的「读不到」是瞬时形状（不带窗口，才会早于判据成立）"
report "$(printf '%s' "$probe" | grep -oF 'absent(e2e_ten_rings_yes)' | wc -l | tr -d ' ')" 1 \
    "probe 的缺席腿是瞬时形状"
report "$(printf '%s' "$probe" | grep -oE '(min_over_time|absent_over_time)\(' | wc -l | tr -d ' ')" 0 \
    "probe 里不许留窗口函数（那还是判据，读不出「多久」）"
report "$probe_hours" 24 "回看 24 小时（判据那条缺席腿看 26 小时，回看短于它会读成「刚满窗」）"

# ---- 2. 拼夹具：真表那一行原样进去，消融版本就地改写 ----
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
old_row="$(printf '%s' "$row" | sed 's/(e2e_ten_rings_failed_settled > 0)/(e2e_ten_rings_yes == 0)/')"
report "$([ "$old_row" != "$row" ] && echo changed)" changed \
    "消融能换回旧写法（换不回去说明表里已经不是这一条腿）"

# probe 与判据**喂同一份夹具**：判据这一拍成不成立，probe 这一拍就该读出同样的「成立」。
# 这一条钉的正是表里那句注释——probe 不会晚于判据成立（晚一拍，时长就从「已经坏了多久」
# 缩成「坏了一瞬间」，读面印出来的数字是假的）。
probe_case() { # $1=eval_time $2=结果标签（空串即空集）
    if [ -z "$2" ]; then
        printf '      - expr: %s\n        eval_time: %s\n        exp_samples: []\n' "'$probe'" "$1"
    else
        printf '      - expr: %s\n        eval_time: %s\n        exp_samples:\n          - labels: %s\n            value: 1\n' \
            "'$probe'" "$1" "'$2'"
    fi
}

# 十环：3、4 环不 ok，其余全部 ok（2026-10-28 现网的形状）。
rings="      - series: 'e2e_ten_rings{ring=\"01\"}'
        values: '1x45'
      - series: 'e2e_ten_rings{ring=\"02\"}'
        values: '1x45'
      - series: 'e2e_ten_rings{ring=\"03\"}'
        values: '0x45'
      - series: 'e2e_ten_rings{ring=\"04\"}'
        values: '0x45'
      - series: 'e2e_ten_rings{ring=\"05\"}'
        values: '1x45'
      - series: 'e2e_ten_rings{ring=\"06\"}'
        values: '1x45'
      - series: 'e2e_ten_rings{ring=\"07\"}'
        values: '1x45'
      - series: 'e2e_ten_rings{ring=\"08\"}'
        values: '1x45'
      - series: 'e2e_ten_rings{ring=\"09\"}'
        values: '1x45'
      - series: 'e2e_ten_rings{ring=\"10\"}'
        values: '1x45'"

yaml="$tmp/e2e.promtool.yaml"
{
    echo 'evaluation_interval: 1m'
    echo 'tests:'
    # 追赶中：只有第 3、4 环不 ok。`yes` 因此是 0，而这一面**不该**红。
    cat <<EOF
  - interval: 1m
    input_series:
$rings
      - series: 'e2e_ten_rings_yes{main_rev="aaaaaaaaaaaa",deployer_rev="bbbbbbbbbbbb"}'
        values: '0x45'
      - series: 'e2e_ten_rings_failed'
        values: '2x45'
      - series: 'e2e_ten_rings_failed_settled'
        values: '0x45'
      - series: 'e2e_ten_rings_unread'
        values: '0x45'
      - series: 'e2e_ten_rings_unchecked'
        values: '0x45'
EOF
    printf '    promql_expr_test:\n      - expr: %s\n        eval_time: 40m\n        exp_samples: []\n' "'$row'"
    printf '      - expr: %s\n        eval_time: 40m\n        exp_samples:\n          - labels: %s\n            value: 0\n' \
        "'$old_row'" "'{__name__=\"e2e_ten_rings_yes\",main_rev=\"aaaaaaaaaaaa\",deployer_rev=\"bbbbbbbbbbbb\"}'"
    probe_case 40m ''   # 判据空、probe 也空：追赶中不是「坏着」
    # 滞留的失败：第 7 环这种「不是在路上」的环 fail。
    cat <<EOF
  - interval: 1m
    input_series:
$rings
      - series: 'e2e_ten_rings_yes{main_rev="aaaaaaaaaaaa",deployer_rev="bbbbbbbbbbbb"}'
        values: '0x45'
      - series: 'e2e_ten_rings_failed'
        values: '1x45'
      - series: 'e2e_ten_rings_failed_settled'
        values: '1x45'
      - series: 'e2e_ten_rings_unread'
        values: '0x45'
      - series: 'e2e_ten_rings_unchecked'
        values: '0x45'
EOF
    printf '    promql_expr_test:\n      - expr: %s\n        eval_time: 40m\n        exp_samples:\n          - labels: %s\n            value: 1\n' \
        "'$row'" "'{__name__=\"e2e_ten_rings_failed_settled\"}'"
    probe_case 40m '{__name__="e2e_ten_rings_failed_settled"}'
    # 缺判据：有环根本没有能执行的东西。
    cat <<'EOF'
  - interval: 1m
    input_series:
      - series: 'e2e_ten_rings_yes{main_rev="aaaaaaaaaaaa",deployer_rev="bbbbbbbbbbbb"}'
        values: '0x45'
      - series: 'e2e_ten_rings_failed_settled'
        values: '0x45'
      - series: 'e2e_ten_rings_unread'
        values: '0x45'
      - series: 'e2e_ten_rings_unchecked'
        values: '1x45'
EOF
    printf '    promql_expr_test:\n      - expr: %s\n        eval_time: 40m\n        exp_samples:\n          - labels: %s\n            value: 1\n' \
        "'$row'" "'{__name__=\"e2e_ten_rings_unchecked\"}'"
    probe_case 40m '{__name__="e2e_ten_rings_unchecked"}'
    # 持续读不回来：某环的输入整段读不到（注册表挂了、库连不上）。
    cat <<'EOF'
  - interval: 1m
    input_series:
      - series: 'e2e_ten_rings_yes{main_rev="aaaaaaaaaaaa",deployer_rev="bbbbbbbbbbbb"}'
        values: '0x45'
      - series: 'e2e_ten_rings_failed_settled'
        values: '0x45'
      - series: 'e2e_ten_rings_unread'
        values: '1x45'
      - series: 'e2e_ten_rings_unchecked'
        values: '0x45'
EOF
    printf '    promql_expr_test:\n      - expr: %s\n        eval_time: 40m\n        exp_samples:\n          - labels: "{}"\n            value: 1\n' "'$row'"
    probe_case 40m '{__name__="e2e_ten_rings_unread"}'
    # 一拍读不回来：整段窗口里只有一拍 unread，其余都是 0。
    cat <<'EOF'
  - interval: 1m
    input_series:
      - series: 'e2e_ten_rings_yes{main_rev="aaaaaaaaaaaa",deployer_rev="bbbbbbbbbbbb"}'
        values: '0x45'
      - series: 'e2e_ten_rings_failed_settled'
        values: '0x45'
      - series: 'e2e_ten_rings_unread'
        values: '0x20 1x1 0x24'
      - series: 'e2e_ten_rings_unchecked'
        values: '0x45'
EOF
    printf '    promql_expr_test:\n      - expr: %s\n        eval_time: 40m\n        exp_samples: []\n' "'$row'"
    probe_case 40m ''   # 只有一拍读不回来：判据与 probe 都读成 clear
    # 整族缺席：26 小时里有过（0x10 是它的历史），最近 35 分钟一格都没有。
    cat <<'EOF'
  - interval: 1m
    input_series:
      - series: 'e2e_ten_rings_yes{main_rev="aaaaaaaaaaaa",deployer_rev="bbbbbbbbbbbb"}'
        values: '0x10 _x50'
EOF
    printf '    promql_expr_test:\n      - expr: %s\n        eval_time: 60m\n        exp_samples:\n          - labels: "{}"\n            value: 1\n' "'$row'"
    probe_case 60m '{}'
    # 从没出现过：装完机器头一天，这一族一条样点都没有——那天不该红。
    cat <<'EOF'
  - interval: 1m
    input_series:
      - series: 'e2e_ten_rings_failed_settled'
        values: '0x45'
      - series: 'e2e_ten_rings_unchecked'
        values: '0x45'
EOF
    printf '    promql_expr_test:\n      - expr: %s\n        eval_time: 40m\n        exp_samples: []\n' "'$row'"
    probe_case 40m ''   # 装完头一天：判据与 probe 都不该亮
} >"$yaml"

# ---- 3. 交给真引擎 ----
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
if [ -z "$promtool" ] || [ ! -x "$promtool" ]; then
    printf 'FAIL  promtool 不在：这一跑什么都没判（取法见本文件头部）\n' >&2
    exit 3
fi

if "$promtool" test rules "$yaml" >"$tmp/out" 2>&1; then
    report yes yes "promtool：七种形状在真引擎下成立，旧写法在「追赶中」上回到非空"
else
    report no yes "promtool：七种形状在真引擎下成立，旧写法在「追赶中」上回到非空"
    sed -n '1,60p' "$tmp/out"
fi

printf '\n%d 格通过，%d 格失败\n' "$pass" "$fail"
[ "$fail" -eq 0 ] || exit 1
