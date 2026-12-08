#!/usr/bin/env bash
# census-keep: shapes=clocks,config,deploy-numbers,json-numbers — Prometheus 测试夹具的求值/采样间隔（每条规则一拍）：它属于 promtool 文件的约定，改它只改夹具怎么喂样本；由 promtool 的测试语义与规则自身的 for 窗口兜住
# principle: feedback_a_cell_that_answers_who_must_not_name_scrape_coordinates
# principle: feedback_an_absence_leg_is_only_as_good_as_its_window
# token 管理面那格判据自己的「会红」证明：把**真表**里这一面的 expr 交给真 PromQL 引擎评一遍。
#
# 为什么另立一份：`cogneva-governance-face-reading.test.sh` 喂给 read 面的永远是判据的
# **返回行**，它证明的是读面分得清空与非空，证明不了表里那条表达式在具体输入下算出来是
# 什么。这一面欠的正是后者——2026-10-20 的现网标本里，`max(llm_pool_available)` 与
# 1m/5m/10m 窗全是 0，只有 30m 窗还是 1（两个 Pod 的最后一个样点），判据返回空、面格印
# clear。形状与窗宽都在那条表达式里，只有把表达式求值一遍才判得了。
#
# 三种坏法与一条健康基线，全部由**真表那一行**现取现拼（不在仓库里另存一份 expr：两份
# 各写一遍，改了一边就分叉，谁也不会发现）：
#   健康          池子 1 + 上游新鲜健康            ⇒ 空集（clear）
#   活着的 0      池子持续 0                       ⇒ 非空，且带 upstream 标签（红的那行点得出是谁）
#   已死的 1      两条已消失 Pod 的 1 在 30m 窗内、5m 窗外，同时一条活着的 0
#                                                ⇒ 非空（这是「池子窗不许回到 30 分钟」的语义证据）
#   前半窗的 1    池子只在前半个窗口出现过、之后整族停了 ⇒ 非空（生产者停了不是 clear）
#   缺席          一个样点都没有                  ⇒ 非空
#   面丢光成员    池子 1，openai 面分母 1 分子 0  ⇒ 非空，且带 face 标签（池级那格答不了这件事）
#   面没配过      分母 0                          ⇒ 空集（没配过不是坏）
#   面丢光+池干    两条腿同时成立                  ⇒ 两行（面判据不把池级不可用当成不归我管）
# 另附两条消融：同样的输入换成宽窗表达式必须**回到 clear**——不回到 clear，说明上面两格
# 红的原因不是窗宽，这两格就证明不了任何东西。
#
# 第三段钉**时长那两格**（probe 与 hours，2026-10-28 补）：这一面的判据一直答得出「此刻
# 坏了」、答不出「坏了多久」，时长印 `unread/no_probe` 从 2026-10-20 挂到 10-28。probe 是
# expr 的机械瞬时形（拿掉时间窗），所以它的形状也得用真引擎验：池子读 0 ⇒ 非空、健康 ⇒
# 空集、整族缺席 ⇒ 非空（`absent` 的合成行）、某面配了上游却无人服务 ⇒ 非空且带 face 标签、
# 某个面上分母为 0 ⇒ 空集（没配过不是坏）。hours 取 24 是这一面的处置分界（配额复位周期），
# 钉死成数字：换成默认的半小时，75 小时的这一段落会被读成「至少半小时」。
#
# promtool 的 `time()` 是真实钟（unit test 里不跟随 eval_time），所以「新鲜」的观测时间戳
# 写成 2100 年、「过期」写成 0：前者的年龄恒为负、恒新鲜，后者恒过期。写成「此刻减 60 秒」
# 的夹具会在半小时后自己变红。
#
# promtool 不在 ⇒ 退 3，**不是 0**：这一跑什么都没判。取法（镜像里那个二进制是静态编译的，
# 与集群内同一个版本）：
#   sudo find /var/lib/rancher/k3s/agent/containerd -name promtool -type f | head -1
#   或者 PROMTOOL=<path> bash scripts/host/cogneva-face-criteria-red-proof-token.test.sh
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
FACE="token 管理"

[ -f "$CRITERIA" ] || { echo "FAIL: 判据表不在：$CRITERIA" >&2; exit 1; }

pass=0; fail=0
report() { # 实际 期望 说明
    if [ "$1" = "$2" ]; then printf 'ok    %s\n' "$3"; pass=$((pass + 1))
    else printf 'FAIL  %s\n        want %s\n        got  %s\n' "$3" "$2" "$1"; fail=$((fail + 1)); fi
}

row="$(awk -F'\t' -v f="$FACE" '$1 == f { print $2; exit }' "$CRITERIA")"
[ -n "$row" ] || { printf 'FAIL: 判据表里没有 %s 这一行（这一面今天就该读成「还没人写判据」）\n' "$FACE" >&2; exit 1; }
probe="$(awk -F'\t' -v f="$FACE" '$1 == f { print $3; exit }' "$CRITERIA")"
hours="$(awk -F'\t' -v f="$FACE" '$1 == f { print $4; exit }' "$CRITERIA")"

# ---- 1. 判据文本的形状：三条腿各自还在，且池子窗是短的 ----
# 这三格不是重复第 11 节的钉法：第 11 节钉的是「池子窗不是 30 分钟」，这里钉的是**缺席
# 腿也必须是短窗**——它原来写 30 分钟，于是「生产者 20 分钟前停了」读成 clear。
report "$(printf '%s' "$row" | grep -o 'max_over_time(llm_pool_available\[5m\])' | wc -l)" 2 \
    "两处池子窗都是 5 分钟（检测延迟上界＝窗宽＋一个抓取间隔）"
report "$(printf '%s' "$row" | grep -o 'absent_over_time(llm_pool_available\[5m\])' | wc -l)" 1 \
    "缺席腿也是 5 分钟：整族停了就是没读数，不能等满 30 分钟才认"
report "$(printf '%s' "$row" | grep -o 'llm_pool_available\[30m\]' | wc -l)" 0 \
    "没有任何一条腿回到 30 分钟的池子窗（已死序列的最后一个样点会被算成现在的值）"
report "$(printf '%s' "$row" | grep -c 'group_right()')" 1 \
    "池子那一格乘到带 upstream 的家族上（红的那一行要点得出是哪个上游）"
# 分面那一腿（2026-10-25）：池级那格答的是「任意面上有成员可用」，它读 1 而业务那一面一个
# 能接的都没有时，整条判据必须红。两格：分子与分母都按面取 5 分钟窗，且红的那一行带 face
# 标签（点得出是哪一面，与 upstream 标签同理）。
report "$(printf '%s' "$row" | grep -o 'llm_pool_face_upstreams\[5m\]' | wc -l)" 1 \
    "分面那一腿的分母按面取 5 分钟窗（没配过成员的面读 0，不参与）"
report "$(printf '%s' "$row" | grep -o 'llm_pool_face_serving\[5m\]' | wc -l)" 1 \
    "分面那一腿的分子按面取 5 分钟窗（还活着的 1 不许被旧样点顶住）"
report "$(printf '%s' "$row" | grep -c 'on (face)')" 1 \
    "分子与分母按 face 对齐（红的那一行要点得出是哪一面）"

# ---- 2. 拼夹具：真表那一行原样进去，消融版本就地改写 ----
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
wide_pool="$(printf '%s' "$row" | sed 's/llm_pool_available\[5m\]/llm_pool_available[30m]/g')"
long_absent="$(printf '%s' "$row" | sed 's/absent_over_time(llm_pool_available\[5m\])/absent_over_time(llm_pool_available[30m])/')"
report "$([ "$wide_pool" != "$row" ] && echo changed)" changed "消融能改写池子窗（改写不了说明表里已经没有 5m 窗）"
report "$([ "$long_absent" != "$row" ] && echo changed)" changed "消融能改写缺席窗（改写不了说明它已经不是 5m）"

yaml="$tmp/token.promtool.yaml"
{
    echo 'evaluation_interval: 1m'
    echo 'tests:'
    # 健康
    cat <<'EOF'
  - interval: 1m
    input_series:
      - series: 'llm_pool_available{pod="live"}'
        values: '1x45'
      - series: 'llm_upstream_healthy{upstream="kimi"}'
        values: '1x45'
      - series: 'llm_upstream_healthy_observed_timestamp_seconds{upstream="kimi"}'
        values: '4102444800x45'
EOF
    printf '    promql_expr_test:\n      - expr: %s\n        eval_time: 40m\n        exp_samples: []\n' "'$row'"
    # 活着的 0
    cat <<'EOF'
  - interval: 1m
    input_series:
      - series: 'llm_pool_available{pod="live"}'
        values: '0x45'
      - series: 'llm_upstream_healthy{upstream="kimi"}'
        values: '1x45'
      - series: 'llm_upstream_healthy_observed_timestamp_seconds{upstream="kimi"}'
        values: '4102444800x45'
EOF
    printf '    promql_expr_test:\n      - expr: %s\n        eval_time: 40m\n        exp_samples:\n          - labels: "{}"\n            value: 0\n          - labels: %s\n            value: 0\n' \
        "'$row'" "'{upstream=\"kimi\"}'"
    # 已死的 1：两条已消失的 Pod（最后样点在 11 分钟前与 21 分钟前）+ 一条活着的 0
    cat <<'EOF'
  - interval: 1m
    input_series:
      - series: 'llm_pool_available{pod="dead-a"}'
        values: '1x30 _x10'
      - series: 'llm_pool_available{pod="dead-b"}'
        values: '1x20 _x20'
      - series: 'llm_pool_available{pod="live"}'
        values: '0x45'
      - series: 'llm_upstream_healthy{upstream="kimi"}'
        values: '1x45'
      - series: 'llm_upstream_healthy_observed_timestamp_seconds{upstream="kimi"}'
        values: '4102444800x45'
EOF
    printf '    promql_expr_test:\n      - expr: %s\n        eval_time: 40m\n        exp_samples:\n          - labels: "{}"\n            value: 0\n          - labels: %s\n            value: 0\n' \
        "'$row'" "'{upstream=\"kimi\"}'"
    printf '      - expr: %s\n        eval_time: 40m\n        exp_samples: []\n' "'$wide_pool'"
    # 前半窗的 1：整族只有一条序列，20 分钟前停了，30m 窗里还有样点
    cat <<'EOF'
  - interval: 1m
    input_series:
      - series: 'llm_pool_available{pod="last"}'
        values: '1x20 _x25'
EOF
    printf '    promql_expr_test:\n      - expr: %s\n        eval_time: 40m\n        exp_samples:\n          - labels: "{}"\n            value: 1\n' "'$row'"
    printf '      - expr: %s\n        eval_time: 40m\n        exp_samples: []\n' "'$long_absent'"
    # 缺席：一个样点都没有
    cat <<'EOF'
  - interval: 1m
    input_series:
      - series: 'llm_upstream_healthy{upstream="kimi"}'
        values: '1x45'
EOF
    printf '    promql_expr_test:\n      - expr: %s\n        eval_time: 40m\n        exp_samples:\n          - labels: "{}"\n            value: 1\n' "'$row'"
    # 面丢光成员（2026-10-25 的现网形状）：池子读 1，openai 面配了一家、一家都不在服务，
    # anthropic 面活着。池级三条腿全空——过去这就是 `clear`，而每一次业务调用都在 503。
    cat <<'EOF'
  - interval: 1m
    input_series:
      - series: 'llm_pool_available{pod="live"}'
        values: '1x45'
      - series: 'llm_pool_face_upstreams{face="openai"}'
        values: '1x45'
      - series: 'llm_pool_face_serving{face="openai"}'
        values: '0x45'
      - series: 'llm_pool_face_serving{face="anthropic"}'
        values: '1x45'
EOF
    printf '    promql_expr_test:\n      - expr: %s\n        eval_time: 40m\n        exp_samples:\n          - labels: %s\n            value: 1\n' \
        "'$row'" "'{face=\"openai\"}'"
    # 面没配过成员：分母 0，不参与（「这一面从没配过」不是坏）
    cat <<'EOF'
  - interval: 1m
    input_series:
      - series: 'llm_pool_available{pod="live"}'
        values: '1x45'
      - series: 'llm_pool_face_upstreams{face="anthropic"}'
        values: '0x45'
      - series: 'llm_pool_face_upstreams{face="openai"}'
        values: '1x45'
      - series: 'llm_pool_face_serving{face="openai"}'
        values: '1x45'
EOF
    printf '    promql_expr_test:\n      - expr: %s\n        eval_time: 40m\n        exp_samples: []\n' "'$row'"
    # 面丢光成员 + 池级也不可用：两条腿同时成立，分面那腿不推让（判据不是告警，
    # 「池子整个不可用另有告警独占」那条推理在这里不成立——这一面此刻就是坏了）
    cat <<'EOF'
  - interval: 1m
    input_series:
      - series: 'llm_pool_available{pod="live"}'
        values: '0x45'
      - series: 'llm_pool_face_upstreams{face="openai"}'
        values: '1x45'
      - series: 'llm_pool_face_serving{face="openai"}'
        values: '0x45'
EOF
    printf '    promql_expr_test:\n      - expr: %s\n        eval_time: 40m\n        exp_samples:\n          - labels: "{}"\n            value: 0\n          - labels: %s\n            value: 1\n' \
        "'$row'" "'{face=\"openai\"}'"
} >"$yaml"

# ---- 3. 时长那两格：probe 是 expr 的机械瞬时形，hours 是这一面的处置分界 ----
report "$([ -n "$probe" ] && echo yes || echo no)" yes \
    "写了 probe 这一格（没写 ⇒ 时长永远印 unread/no_probe，这一面的时长 8 天没人量）"
report "$([ "$probe" != "$row" ] && echo differs || echo same)" differs \
    "probe 不是 expr 的副本：它是拿掉时间窗的瞬时形，答的是另一个问题"
report "$(printf '%s' "$probe" | grep -c '_over_time')" 0 \
    "probe 一个时间窗都不带（带窗就量着别的事，印出来的秒数是错的）"
report "$(printf '%s' "$probe" | grep -c 'time()')" 0 \
    "probe 不借 time() 判新鲜度（那支只在 expr 里；用另一套表达式才量得出来的行不写 probe）"
report "$(printf '%s' "$probe" | grep -c 'group_right')" 0 \
    "第一条腿不参与：它只是把池子那一格乘上 upstream 标签，不改变成立的时刻"
report "$(printf '%s' "$probe" | grep -oF '(max(llm_pool_available) == 0)' | wc -l | tr -d ' ')" 1 \
    "池子那条腿在瞬时形里（expr 的第二条腿原样拿掉 5 分钟窗）"
report "$(printf '%s' "$probe" | grep -oF 'absent(llm_pool_available)' | wc -l | tr -d ' ')" 1 \
    "缺席那条腿在瞬时形里（整族没了要立刻算作失败，不等到窗满）"
report "$(printf '%s' "$probe" | grep -oF '(max by (face) (llm_pool_face_serving) == 0)' | wc -l | tr -d ' ')" 1 \
    "分面那条腿在瞬时形里（池级读 1、业务那一面无人服务时，时长要说得出来）"
report "$(printf '%s' "$probe" | grep -c 'on (face)')" 1 \
    "分面那腿的分子分母按 face 对齐"
report "$hours" 24 \
    "hours 取配额复位周期（一天）：这一面的处置按天分，半小时的默认窗会把三天的段读成「至少半小时」"
# 同一个空池子还 hold 着两个下游面（可评估／商用交付）。三面的时长并排印在同一张表上，
# 尺子不一样长就把一场故障读成三个不同年纪：2026-10-28 实测三面都已经连续 ≥168 小时没断过，
# 而那两个下游面用默认的半小时窗印 `>=2403`。这一格盯的是「它们必须相等」，不是「必须是 24」——
# 真要给某一面换节奏，就把它从这一组里挪出去，并在那一行上写清理由。
report "$(awk -F'\t' '$1 == "token 管理" || $1 == "可评估" || $1 == "商用交付" { print $4 }' "$CRITERIA" | sort -u | tr '\n' ' ' | sed 's/ $//')" 24 \
    "被同一个空池子 hold 的三面用同一把尺子（并排的时长不能一面说三天、一面说四十分钟）"

probe_yaml="$tmp/token-probe.promtool.yaml"
if [ -n "$probe" ]; then
{
    echo 'evaluation_interval: 1m'
    echo 'tests:'
    # 池子读 0（活着的 Pod 在报 0）
    cat <<'EOF'
  - interval: 1m
    input_series:
      - series: 'llm_pool_available{pod="live"}'
        values: '0x45'
EOF
    printf '    promql_expr_test:\n      - expr: %s\n        eval_time: 40m\n        exp_samples:\n          - labels: "{}"\n            value: 0\n' "'$probe'"
    # 健康：池子 1，配了的那一面有成员在服务 ⇒ 空集
    cat <<'EOF'
  - interval: 1m
    input_series:
      - series: 'llm_pool_available{pod="live"}'
        values: '1x45'
      - series: 'llm_pool_face_upstreams{face="openai"}'
        values: '1x45'
      - series: 'llm_pool_face_serving{face="openai"}'
        values: '1x45'
EOF
    printf '    promql_expr_test:\n      - expr: %s\n        eval_time: 40m\n        exp_samples: []\n' "'$probe'"
    # 整族缺席：一个样点都没有 ⇒ `absent` 合成一行
    cat <<'EOF'
  - interval: 1m
    input_series:
      - series: 'llm_pool_face_serving{face="openai"}'
        values: '1x45'
EOF
    printf '    promql_expr_test:\n      - expr: %s\n        eval_time: 40m\n        exp_samples:\n          - labels: "{}"\n            value: 1\n' "'$probe'"
    # 面丢光成员：池级读 1，openai 面配了一家、一家都不在服务
    cat <<'EOF'
  - interval: 1m
    input_series:
      - series: 'llm_pool_available{pod="live"}'
        values: '1x45'
      - series: 'llm_pool_face_upstreams{face="openai"}'
        values: '1x45'
      - series: 'llm_pool_face_serving{face="openai"}'
        values: '0x45'
EOF
    printf '    promql_expr_test:\n      - expr: %s\n        eval_time: 40m\n        exp_samples:\n          - labels: %s\n            value: 1\n' \
        "'$probe'" "'{face=\"openai\"}'"
    # 面没配过成员：分母 0，不参与（「这一面从没配过」不是坏）
    cat <<'EOF'
  - interval: 1m
    input_series:
      - series: 'llm_pool_available{pod="live"}'
        values: '1x45'
      - series: 'llm_pool_face_upstreams{face="anthropic"}'
        values: '0x45'
      - series: 'llm_pool_face_upstreams{face="openai"}'
        values: '1x45'
      - series: 'llm_pool_face_serving{face="openai"}'
        values: '1x45'
EOF
    printf '    promql_expr_test:\n      - expr: %s\n        eval_time: 40m\n        exp_samples: []\n' "'$probe'"
} >"$probe_yaml"
fi

# ---- 4. 交给真引擎 ----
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
    report yes yes "promtool：三种坏法与一条健康基线在真引擎下成立，两条消融各自回到 clear"
else
    report no yes "promtool：三种坏法与一条健康基线在真引擎下成立，两条消融各自回到 clear"
    sed -n '1,40p' "$tmp/out"
fi

if [ -n "$probe" ]; then
    if "$promtool" test rules "$probe_yaml" >"$tmp/probe-out" 2>&1; then
        report yes yes "promtool：probe 的五种形状在真引擎下成立（瞬时、无窗、带 face 标签）"
    else
        report no yes "promtool：probe 的五种形状在真引擎下成立（瞬时、无窗、带 face 标签）"
        sed -n '1,40p' "$tmp/probe-out"
    fi
else
    report no yes "promtool：probe 的五种形状在真引擎下成立（probe 那一格是空的，没得验）"
fi

printf '\n%d 格通过，%d 格失败\n' "$pass" "$fail"
[ "$fail" -eq 0 ] || exit 1
