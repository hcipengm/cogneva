#!/usr/bin/env bash
# reading: producer=resource_six_column_daily
# reading: series=resource_six_column_daily,resource_six_column_state=verdict,resource_six_column_window_seconds
# reading: note=资源泄漏与长稳面：六列（RSS／Redis 内存／连接／OOMKill／重启／构建槽）这一趟各判成什么，红在哪一列。判词：resource_six_column_daily（六列合一；红了说不出是哪一列，所以它自己也需要一个读者）；resource_six_column_state（六列逐格判词，conn／slot 两格此前没有任何规则读）**不标判词**（理由：指不出修法）：`resource_six_column_daily` 是六列的合一（2026-10-22 实测 1，6/6 列读到、0 红），红了也说不出是哪一列；逐格判词 `resource_six_column_state{column=…}` 才是能动手的那一格，它已经有规则读。摘掉这一格不改任何一列的读数，也不让任何告警少一条
# 资源泄漏与长稳横切线的每日六列红绿表：RSS、Redis 内存、连接数、OOMKill、重启、
# 构建槽水位。
#
# 为什么是这六列、为什么读窗口而不是累计值：泄漏的形状是「没人动它、它自己往上走」，
# 累计计数器答不了这个问题——进程一重启，累计值归零，读起来像「什么都没发生」；
# 而一个只涨不落的 gauge 用单点样本读，涨没涨取决于你几点按下快门。所以每一列都取
# **窗口内的极值**（默认 86400 秒，结论句里写的就是它），OOMKill 与重启这两个
# 事件计数取 `increase(...[窗口])`——窗口内的增量，不是开机以来的总数。
#
# 六列怎么判红，以及**为什么不自己发明一个界**：这张表是旁表，界已经在别处有人定过。
# 自己再定一个数，两处就会对同一件事各说各话——更糟的是本表窗口读的是**极值**，拿极值去
# 比一条按瞬时值定的告警界，几乎天天都红，红久了就没人看。所以下面每一列要么复用一条
# 已经存在的界（并写明出处），要么只报数不判红。
#   rss         每个容器「RSS / 它自己的 memory limit」的窗口内最大值，**只报不判**：
#               分母是容器自己的 limit 而不是宿主的量（一个 Pod 逼近自己的 limit 才是它要
#               OOMKill 的前兆，宿主还剩多少是另一件事）；但界由 `container_memory_near_limit`
#               那条规则按**瞬时** 0.81 持有，窗口极值不能替它判。本表另印
#               `rss_peak_ratio_delta_vs_prev_day`——泄漏是「昨天到今天自己长上去的」，
#               这个差就是那张表唯一想说的事，它在账本上有前一天时才有值。
#   redis_mem   `used_memory / 容器 memory limit` ≥ 0.90 红。0.90 是 `redis_used_memory_of_limit`
#               那条规则自己的界，照抄它，不另定。分母取**容器 limit** 而不是 `maxmemory`：
#               现网 `maxmemory=0`，`maxmemory` 不是策略的一部分，容器 limit 才是唯一的界
#               （chart 的 values 与两条 redis 规则的 help 都这么写）。`maxmemory` 的值照样
#               印出来（`redis_maxmemory_bytes`），它是事实，不是失败。
#   conn        `connected_clients / maxclients` 到 **1.0** 才红：撞上 maxclients 就是新连接
#               被拒，这是这条界的定义本身，不是挑出来的比例。
#   oomkill     窗口内 `container_oom_events_total` 的增量，红在 > 0。OOMKill 没有别的解释。
#   restarts    窗口内 `kube_pod_container_status_restarts_total` 的增量，**只报不判**：
#               自执行重启在这列里和崩溃同形（同一份进程重开，计数 +1），实测最近 24 小时
#               22.9 次、摊在八个 Pod 上每 Pod 二三次，判红等于天天红。
#   slot        构建槽水位：窗口内 `occupied` 的最大值，**超过同一窗口内 `slots` 的最大值**
#               才红（那是结构违规：占用超过了这一天提供过的最高界）。两侧都是窗口极值，缺一
#               不可——拿 24 小时的占用峰值去比**此刻**的界，会因为「界忙时立刻降、闲时再爬」
#               而假红：2026-10-20 实测界从 2 降到 1 时两个槽仍被持有（控制律故意的，已在场
#               的持有不撤），占用峰值 2 对瞬时界 1 判红，可那一天根本没有任何一次越界准入。
#               窗口内 `holder_seconds` 的最大值只报不判——持有上限 2026-10-20 由闸主撤销，
#               长构建本来就可以跑几十分钟，拿 `RESERVE_FRESH=900` 当持有上限是把预留的
#               有效期错读成活得干多久的界。
#
# 三条口径，缺一条就会把「没量到」读成好消息：
#   1. **取不到 ≠ 零**。任何一列取不到序列、或 Redis 的 INFO 侧车停更超过三个周期，
#      这一列就是 `unread(理由)`，不是 0，也不是绿。
#   2. **红是「不达标」，灰是「测不出」，两者分开印**。合计行只数红，另印
#      `columns_read=<n>/6`——一个 5/6 的绿表不等于六列全绿。
#   3. **每条读数带上它的时间点**。表是当天的一张快照，同一天重复跑覆盖当天那一行，
#      不会追加第二行；历史在账本里，一行一天。
#
# 只读。每行一个 key=value。退出码：0 六列全部取到且没有红 / 1 六列全部取到但有红 /
# 3 有列取不到（含一列都取不到）。3 不是 0：一条「5/6 列、其余全绿」的表如果退 0，
# 定时单元会当它成功，暗掉的那一列就再也没人知道——读不全必须走同一个失败出口。
#
# 两条通道、一套判据。每日那趟（默认）写账本；宿主读数聚合器
# （名册里的一行，即这份脚本头里的自声明）每分钟用 `--prometheus` 跑同一套判据，
# 把结论落成序列。**账本只在每日那趟写**：它的差是「这一趟减上一趟」，而两趟的时刻
# 一旦不同（每分钟一趟），差的两边就是两段起点不同的 24 小时窗口，会随时间点自己漂；
# 差只有在一天一趟、锚点固定时才是「今天比昨天长了多少」。
#
# `--prometheus` 下 stdout 只许有暴露表：key=value 诊断全部改道 stderr。任何一行
# `window_s=86400` 混进去都是一个解析错误，整条抓取判 down——那不是「这一面红了」，
# 是「这一面的生产者坏了」，两者必须不同形。读不全（退出 3）时**一条序列都不印**：
# 印一个 `daily=1` 就是把「有列没量到」写成绿。
#
# 用法：
#   bash scripts/host/cogneva-resource-six-column-reading.sh                 # 每日一趟，写账本
#   bash scripts/host/cogneva-resource-six-column-reading.sh --prometheus    # 暴露格式，不写账本
#   COGNEVA_RESOURCE_SIX_WINDOW=21600 bash scripts/host/cogneva-resource-six-column-reading.sh
#   COGNEVA_RESOURCE_SIX_FIXTURE=<dir> bash ...   # 离线：目录下放 <查询名>.json
#
# 环境：
#   COGNEVA_GOVERNANCE_PROM_URL   Prometheus 基址；默认走 kubectl 的 service 代理
#   COGNEVA_KUBECTL              默认 kubectl；宿主上需要免密 sudo 时自动加
#   COGNEVA_KUBECTL_SUDO         0/1 显式钉住
#   COGNEVA_NS                   业务命名空间，默认 cogneva
#   COGNEVA_RESOURCE_SIX_WINDOW  窗口秒数，默认 86400
#   COGNEVA_RESOURCE_SIX_STEP    子查询步长（秒），默认 30＝写入者的节拍；
#                                比它粗就让「刚更新过」读成很久以前
#   COGNEVA_RESOURCE_SIX_LEDGER  账本路径，默认 ~/.local/state/cogneva/resource-six-column.tsv
#   COGNEVA_RESOURCE_SIX_FIXTURE 离线夹具目录（里面每个查询名一个 .json 响应）
set -uo pipefail

mode=daily
case "${1:-}" in
    '' | --daily | --key-value) ;;
    --prometheus) mode=prometheus ;;
    -h | --help) awk 'NR > 1 && /^set -uo pipefail/{exit} NR > 1' "${BASH_SOURCE[0]}"; exit 0 ;;
    *) printf 'cogneva-resource-six-column-reading: 不认识的参数 %s\n' "$1" >&2; exit 2 ;;
esac
# 暴露模式：诊断走 stderr，正文回 fd 3。见文件头「两条通道、一套判据」那一段。
if [ "$mode" = prometheus ]; then exec 3>&1 1>&2; fi

NS="${COGNEVA_NS:-cogneva}"
prom="${COGNEVA_GOVERNANCE_PROM_URL:-}"
prom_ns="${COGNEVA_PROM_NAMESPACE:-monitoring}"
prom_svc="${COGNEVA_PROM_SERVICE:-cog-observability-prometheus}"
prom_svc_port="${COGNEVA_PROM_SERVICE_PORT:-9090}"
prom_proxy="/api/v1/namespaces/$prom_ns/services/$prom_svc:$prom_svc_port/proxy"
kubectl_bin="${COGNEVA_KUBECTL:-kubectl}"

window="${COGNEVA_RESOURCE_SIX_WINDOW:-86400}"
case "$window" in '' | *[!0-9]*) window=86400 ;; esac
step="${COGNEVA_RESOURCE_SIX_STEP:-30}"
case "$step" in '' | *[!0-9]*) step=30 ;; esac

ledger="${COGNEVA_RESOURCE_SIX_LEDGER:-${XDG_STATE_HOME:-$HOME/.local/state}/cogneva/resource-six-column.tsv}"
fixture="${COGNEVA_RESOURCE_SIX_FIXTURE-}"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

kubectl_sudo="${COGNEVA_KUBECTL_SUDO:-}"
if [ -z "$prom" ] && [ -z "$fixture" ] && [ -z "$kubectl_sudo" ]; then
    if sudo -n true 2>/dev/null; then kubectl_sudo=1; else kubectl_sudo=0; fi
fi

# 查询名 → PromQL。名字是给夹具与列取的钥匙，改名字等于改夹具的接口。
# 右手的 `kube_pod_container_resource_limits` 先按 (pod, container) 聚合：同一对标签
# 被两个抓取端点各报一份，直接 join 会让 Prometheus 422（duplicate series），
# 整条 RSS 读数读成「没有 pair」——2026-11-27 现场就是这样。
queries() {
    cat <<'EOF'
rss_ratio	max_over_time((container_memory_rss{namespace="NS",container!=""} / on(pod,container) group_left() max by (pod, container) (kube_pod_container_resource_limits{namespace="NS",resource="memory"}))[WINDOWs:STEPs])
rss_bytes	max_over_time(sum(container_memory_rss{namespace="NS"})[WINDOWs:STEPs])
redis_used	max_over_time(cogneva_redis_memory_used_bytes[WINDOWs:STEPs])
redis_max	max(max_over_time(cogneva_redis_memory_max_bytes[WINDOWs:STEPs]))
redis_limit	max(kube_pod_container_resource_limits{namespace="NS",container="redis",resource="memory"})
redis_clients	max_over_time(cogneva_redis_connected_clients[WINDOWs:STEPs])
redis_maxclients	max(max_over_time(cogneva_redis_maxclients[WINDOWs:STEPs]))
redis_info_ts	max(max_over_time(cogneva_redis_info_updated_timestamp_seconds[WINDOWs:STEPs]))
redis_info_interval	max(max_over_time(cogneva_redis_info_interval_seconds[WINDOWs:STEPs]))
oom_events	sum(increase(container_oom_events_total{namespace="NS"}[WINDOWs]))
restarts	sum(increase(kube_pod_container_status_restarts_total{namespace="NS"}[WINDOWs]))
slot_occupied	max_over_time(cogneva_build_gate_occupied[WINDOWs:STEPs])
slot_bound	max_over_time(cogneva_build_gate_slots[WINDOWs:STEPs])
slot_holder	max_over_time(cogneva_build_gate_holder_seconds[WINDOWs:STEPs])
EOF
}

fetch_one() { # name, promql -> writes $work/<name>.json, returns non-zero when it could not ask
    local name="$1" q="$2"
    if [ -n "$fixture" ]; then
        [ -s "$fixture/$name.json" ] || return 1
        cp -- "$fixture/$name.json" "$work/$name.json"
        return 0
    fi
    local enc url
    enc="$(python3 -c 'import urllib.parse,sys; print(urllib.parse.quote(sys.argv[1]))' "$q")"
    url="/api/v1/query?query=$enc"
    if [ -n "$prom" ]; then
        curl -sf "$prom$url" -o "$work/$name.json" 2>"$work/$name.err"
    elif [ "$kubectl_sudo" = 1 ]; then
        # shellcheck disable=SC2024  # 重定向落在用户自己的临时目录里，sudo 只包住读
        sudo -n "$kubectl_bin" get --raw "$prom_proxy$url" >"$work/$name.json" 2>"$work/$name.err"
    else
        "$kubectl_bin" get --raw "$prom_proxy$url" >"$work/$name.json" 2>"$work/$name.err"
    fi
}

# 一格里所有序列的最大值。同一查询会返回多条序列（每个 Pod / 每个 asker 一条），
# 取最大值而不是第一条：第一条是 Prometheus 的返回顺序，不是「最坏的那一条」。
# 取不到、解析不成、或结果是 NaN/Inf 时印 `none`——这三种都不许被当成 0。
value_of() { # name -> value or none
    local name="$1"
    [ -s "$work/$name.json" ] || { echo none; return; }
    python3 - "$work/$name.json" <<'PY'
import json, math, sys
try:
    d = json.load(open(sys.argv[1]))
except Exception:
    print("none"); raise SystemExit
res = (d.get("data") or {}).get("result") or []
vals = []
for r in res:
    try:
        v = float(r["value"][1])
    except Exception:
        continue
    if math.isnan(v) or math.isinf(v):
        continue
    vals.append(v)
print(repr(max(vals)) if vals else "none")
PY
}

# 同上，但同时把序列条数写出来：0 条与 1 条读数上的 0 是两件事，前者是没量到。
series_of() {
    python3 - "$work/$1.json" <<'PY' 2>/dev/null || echo 0
import json, sys
d = json.load(open(sys.argv[1]))
print(len(((d.get("data") or {}).get("result") or [])))
PY
}

ok=0
while IFS="$(printf '\t')" read -r name q; do
    [ -n "$name" ] || continue
    q="${q//NS/$NS}"
    # 步长必须与写入者的节拍同档：30 秒更新的时间戳用 5 分钟步长去采，
    # max_over_time 只看得到十分之一的样本，「刚更新过」会被读成最多 5 分钟前更新
    # （2026-10-22 实测粗采 242s／272s 对即时 30s），3×interval 的停更判据于是恒红。
    q="${q//WINDOW/$window}"
    q="${q//STEP/$step}"
    if fetch_one "$name" "$q"; then ok=$((ok + 1)); fi
done < <(queries)

now="$(date +%s)"
day="$(date -u +%Y-%m-%d)"
echo "window_s=$window"
echo "now_unix=$now"

read_col() { # name -> value, prints none when absent
    local v
    v="$(value_of "$1")"
    printf '%s' "$v"
}

num_or() { # value, fallback
    case "${1:-}" in '' | none) printf '%s' "$2" ;; *) printf '%s' "$1" ;; esac
}

state_word() { # 一格判词 -> green|red|info|unread
    case "${1:-}" in
        green*) printf 'green' ;;
        red*) printf 'red' ;;
        info*) printf 'info' ;;
        *) printf 'unread' ;;
    esac
}

print_prom() {
    # 面表（平台投影第 10 列）欠的这一格就叫这个名字，按名字取，
    # 不按这里另起的名字取；改这个名字等于让那一格重新回到 absent。
    local daily=1
    [ "$verdict" = red ] && daily=0
    printf '# HELP resource_six_column_daily Whether all six columns were read and none was red, over the window this producer was started with.\n'
    printf '# TYPE resource_six_column_daily gauge\n'
    printf 'resource_six_column_daily %d\n' "$daily"
    # 窗口本身也要是读数：下面每一格的判词都是**窗口内极值**算出来的，规则读它时
    # 必须能说出「这个窗口有多长」，而不是在规则里写死一个数。窗口由这一趟的参数决定，
    # 所以它随生产者走，不随规则走。
    printf '# HELP resource_six_column_window_seconds The window every column in this reading was measured over.\n'
    printf '# TYPE resource_six_column_window_seconds gauge\n'
    printf 'resource_six_column_window_seconds %s\n' "$window"
    # 逐列判词：只说「这一面红了」说不出是哪一列红，而处置每一列都不同。
    # 状态写成标签而不是数值，是为了读的人不必记住一张 0/1/2 的对照表。
    printf '# HELP resource_six_column_state What each of the six columns judged on this run.\n'
    printf '# TYPE resource_six_column_state gauge\n'
    printf 'resource_six_column_state{column="rss",state="%s"} 1\n' "$(state_word "$rss_state")"
    printf 'resource_six_column_state{column="redis_mem",state="%s"} 1\n' "$(state_word "$redis_state")"
    printf 'resource_six_column_state{column="conn",state="%s"} 1\n' "$(state_word "$conn_state")"
    printf 'resource_six_column_state{column="oomkill",state="%s"} 1\n' "$(state_word "$oom_state")"
    printf 'resource_six_column_state{column="restarts",state="%s"} 1\n' "$(state_word "$restarts_state")"
    printf 'resource_six_column_state{column="slot",state="%s"} 1\n' "$(state_word "$slot_state")"
}

reds=0
unread=0
readable=0

# --- 1. rss ----------------------------------------------------------------
rss_ratio="$(read_col rss_ratio)"
rss_bytes="$(read_col rss_bytes)"
if [ "$rss_ratio" = none ]; then
    rss_state="unread(no container_memory_rss/limit pair in the window)"
    unread=$((unread + 1))
else
    readable=$((readable + 1))
    # 只报不判：界在 `container_memory_near_limit`（瞬时 0.81），窗口极值不是它的读数形状。
    rss_state="info(peak vs own limit; the near-limit rule holds the bound at 0.81 instantaneously)"
fi
echo "rss_peak_bytes=$(num_or "$rss_bytes" none)"
echo "rss_peak_ratio=$(num_or "$rss_ratio" none)"
# 泄漏是「昨天到今天自己长上去的」：这个差要有账本上的前一天才有值，没有就印 none
# （不是 0——没见过昨天与昨天到今天没变化，是两件事）。
prev_rss="$(awk -F'\t' -v d="$day" '!/^#/ && $1 < d && $3 != "none" { v = $3 } END { print v }' "$ledger" 2>/dev/null)"
if [ -n "${prev_rss:-}" ] && [ "$rss_ratio" != none ]; then
    echo "rss_peak_ratio_delta_vs_prev_day=$(python3 -c 'import sys; print(round(float(sys.argv[1]) - float(sys.argv[2]), 4))' "$rss_ratio" "$prev_rss")"
else
    echo "rss_peak_ratio_delta_vs_prev_day=none"
fi
echo "rss_state=$rss_state"

# --- 2. redis memory -------------------------------------------------------
redis_used="$(read_col redis_used)"
redis_max="$(read_col redis_max)"
redis_limit="$(read_col redis_limit)"
redis_ts="$(read_col redis_info_ts)"
redis_interval="$(read_col redis_info_interval)"
info_age=""
case "$redis_ts" in
'' | none) info_age=none ;;
*) info_age="$(python3 -c 'import sys; print(int(float(sys.argv[1]) and float(sys.argv[2]) - float(sys.argv[1])))' "$redis_ts" "$now" 2>/dev/null || echo none)" ;;
esac
redis_stale=0
if [ "$info_age" != none ] && [ "$info_age" != "" ]; then
    # not-a-bound: 轮询节拍，不结束任何活；删掉会忙等
case "$redis_interval" in '' | none) redis_interval=60 ;; esac
    redis_stale="$(python3 -c 'import sys; a=float(sys.argv[1]); i=float(sys.argv[2]); print(1 if a > 3*i else 0)' "$info_age" "$redis_interval")"
else
    # 时间戳整窗都没有：新鲜度**未知**，不是「新鲜」。旧实现把这一支留成 stale=0，
    # 于是时间戳一消失，内存列就拿着窗口里的旧值判绿——缺失被当成了没问题。
    redis_stale=2
fi
if [ "$redis_used" = none ] || [ "$redis_limit" = none ]; then
    redis_state="unread(no cogneva_redis_memory_* or kube_pod_container_resource_limits series)"
    unread=$((unread + 1))
elif [ "$redis_stale" = 1 ]; then
    # 侧车停更：数字是冻结的旧值，与「内存没长」在数字上完全一样。
    redis_state="unread(redis info is ${info_age}s old, more than three intervals)"
    unread=$((unread + 1))
elif [ "$redis_stale" = 2 ]; then
    # 有时间戳才谈得上新旧。没有它而照窗口里的值判绿，等于把「没人说这是几点的数」
    # 读成「这是此刻的数」。
    redis_state="unread(no cogneva_redis_info_updated_timestamp_seconds series in the window: the value is from somewhere in it, but nothing says how old it is)"
    unread=$((unread + 1))
elif python3 -c 'import sys; sys.exit(0 if float(sys.argv[1]) <= 0 else 1)' "$redis_limit"; then
    # 容器 limit 读成 0 是「没有分母」，不是「用了 0%」：这一列判不了，不许绿。
    redis_state="unread(the redis container reports a zero memory limit)"
    unread=$((unread + 1))
else
    readable=$((readable + 1))
    # 0.90 是 `redis_used_memory_of_limit` 规则自己的界，这里照抄，不另定。
    redis_state="$(python3 -c 'import sys; r=float(sys.argv[1])/float(sys.argv[2]); print("red" if r >= 0.90 else "green")' "$redis_used" "$redis_limit")"
    [ "$redis_state" = red ] && reds=$((reds + 1))
fi
echo "redis_memory_used_bytes=$(num_or "$redis_used" none)"
echo "redis_memory_limit_bytes=$(num_or "$redis_limit" none)"
echo "redis_memory_max_bytes=$(num_or "$redis_max" none)"
# `maxmemory=0` 是事实不是失败：没有淘汰上界，界由容器 limit 承担。照印，不判。
# 但**读不到**不等于 0：两者印成同一句，读者会把「这一格没取到数」当成「Redis 没设淘汰界」，
# 而后者是一条配置事实——2026-10-22 之前的实现就是把这个分支合写的。
case "$(num_or "$redis_max" none)" in
none) echo "redis_soft_bound=unread(no cogneva_redis_memory_max_bytes series in the window, so whether an eviction bound is set is unknown rather than unset)" ;;
0 | 0.0) echo "redis_soft_bound=none(maxmemory=0: no eviction bound, the container limit is the only bound)" ;;
*) echo "redis_soft_bound=maxmemory" ;;
esac
echo "redis_info_age_s=${info_age:-none}"
echo "redis_memory_state=$redis_state"

# --- 3. connections --------------------------------------------------------
redis_clients="$(read_col redis_clients)"
redis_maxclients="$(read_col redis_maxclients)"
# 这一列要两个输入才判得动：分子（连着几个客户端）与分母（Redis 的 maxclients）。
# 分别点名缺的是哪一个：两者都印成同一句「读不到」，读者带着「侧车没发数」去找，
# 而实际缺的是分母那一条序列时，他会在侧车日志里找到一切正常。
#
# 两侧必须取**同一个窗口**。分母原先取瞬时值 `max(cogneva_redis_maxclients)`，分子取
# 窗口极值：整棵树被重新 apply 一次（`redis-0` 换一代、`instance` 换一个 IP）就会在两次
# 抓取之间留一个空当，此时分子还从窗口里答得出上一代的数、分母已经空了，于是这一列报
# 「没有分母」——2026-10-22 实测到的正是这个形状，而侧车那时一直在发（六小时里三条
# redis 序列的覆盖段完全一致，一段对应一次重新 apply，见 `redis_info_ts` 一并改为窗口极值）。
if [ "$redis_clients" = none ]; then
    conn_state="unread(no cogneva_redis_connected_clients series: the info sidecar is not publishing, so nothing says how many clients are attached)"
    unread=$((unread + 1))
elif [ "$redis_stale" = 1 ]; then
    conn_state="unread(the redis info reading is stale, so its client count is the last value it wrote rather than this one)"
    unread=$((unread + 1))
elif [ "$redis_stale" = 2 ]; then
    conn_state="unread(no timestamp for the redis info reading, so the client count has no age and cannot be called current)"
    unread=$((unread + 1))
elif [ "$redis_maxclients" = none ]; then
    conn_state="unread(no cogneva_redis_maxclients series: the numerator is there, but there is no bound to read it against)"
    unread=$((unread + 1))
else
    readable=$((readable + 1))
    conn_state="$(python3 -c '
import sys
m = float(sys.argv[2])
if m <= 0:
    print("unread(maxclients=0, no bound to compare against)")
else:
    print("red" if float(sys.argv[1]) >= m else "green")' "$redis_clients" "$redis_maxclients")"
    case "$conn_state" in unread*) unread=$((unread + 1)) ;; red) reds=$((reds + 1)) ;; esac
fi
echo "redis_connected_clients_peak=$(num_or "$redis_clients" none)"
echo "redis_maxclients=$(num_or "$redis_maxclients" none)"
echo "connections_state=$conn_state"

# --- 4. oomkill ------------------------------------------------------------
oom="$(read_col oom_events)"
if [ "$oom" = none ]; then
    oom_state="unread(no container_oom_events_total series)"
    unread=$((unread + 1))
else
    readable=$((readable + 1))
    oom_state="$(python3 -c 'import sys; print("red" if float(sys.argv[1]) > 0.0001 else "green")' "$oom")"
    [ "$oom_state" = red ] && reds=$((reds + 1))
fi
echo "oomkill_in_window=$(num_or "$oom" none)"
echo "oomkill_state=$oom_state"

# --- 5. restarts -----------------------------------------------------------
restarts="$(read_col restarts)"
if [ "$restarts" = none ]; then
    restarts_state="unread(no kube_pod_container_status_restarts_total series)"
    unread=$((unread + 1))
else
    readable=$((readable + 1))
    # 只报不判：自执行重启与崩溃在这一列同形，实测每 Pod 每天二三次，判红等于天天红。
    restarts_state="info(self-exec restarts are indistinguishable from crashes here)"
fi
echo "restarts_in_window=$(num_or "$restarts" none)"
echo "restarts_state=$restarts_state"

# --- 6. build slot level ---------------------------------------------------
slot_occupied="$(read_col slot_occupied)"
slot_bound="$(read_col slot_bound)"
slot_holder="$(read_col slot_holder)"
if [ "$slot_occupied" = none ] || [ "$slot_bound" = none ]; then
    slot_state="unread(no cogneva_build_gate_* series)"
    unread=$((unread + 1))
else
    readable=$((readable + 1))
    slot_state="$(python3 -c '
import sys
occ, bound = float(sys.argv[1]), float(sys.argv[2])
print("red" if occ > bound else "green")' "$slot_occupied" "$slot_bound")"
    case "$slot_state" in red*) reds=$((reds + 1)) ;; esac
fi
echo "slot_occupied_peak=$(num_or "$slot_occupied" none)"
echo "slot_bound=$(num_or "$slot_bound" none)"
echo "slot_holder_max_s=$(num_or "$slot_holder" none)"
echo "slot_state=$slot_state"

# --- verdict ---------------------------------------------------------------
echo "columns_read=$readable/6"
echo "columns_red=$reds"
echo "columns_unread=$unread"
if [ "$readable" -eq 0 ]; then
    echo "six_column_daily=unread (not one of the six columns could be read)"
    exit 3
fi

if [ "$reds" -gt 0 ]; then
    verdict="red"
elif [ "$readable" -lt 6 ]; then
    # 读不全的表不能报绿：少掉的那一列恰恰可能是唯一红的那一列。
    verdict="partial"
else
    verdict="green"
fi
echo "six_column_daily=$verdict (window=${window}s; $readable/6 columns read, $reds red)"

# 暴露模式只在判得出来的时候印：partial 退 3，聚合器把这一趟记成
# `host_reading_producer_unreadable{producer="resource_six_column_daily"}=1`——
# 那比印一份缺了列的结论更准，也不会让「读不全」看起来像绿。
if [ "$mode" = prometheus ] && [ "$verdict" != partial ]; then
    print_prom >&3
fi

# 账本：一行一天，同一天重跑覆盖当天那一行。历史是这张表唯一能回答「今天长了多少」的地方。
# 只有每日那趟写：每分钟一趟会把这个锚点一路往前推，而差值两边锚在不同时刻就是两回事。
if [ "$mode" = daily ]; then
    row="$(printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s' \
        "$day" "$verdict" "$(num_or "$rss_ratio" none)" "$(num_or "$redis_used" none)" \
        "$(num_or "$redis_clients" none)" "$(num_or "$oom" none)" "$(num_or "$restarts" none)" \
        "$(num_or "$slot_occupied" none)" "$(num_or "$slot_holder" none)" "$readable")"
    mkdir -p -- "$(dirname -- "$ledger")" 2>/dev/null || true
    if [ -f "$ledger" ]; then
        grep -v "^${day}	" "$ledger" >"$work/ledger" 2>/dev/null || true
    else
        printf '# day\tverdict\trss_ratio\tredis_used_bytes\tredis_clients\toomkill\trestarts\tslot_occupied\tslot_holder_max_s\tcolumns_read\n' >"$work/ledger"
    fi
    printf '%s\n' "$row" >>"$work/ledger"
    mv -- "$work/ledger" "$ledger" 2>/dev/null || true
    echo "ledger=$ledger"
else
    echo "ledger=not-written(in --prometheus mode: the day-over-day delta needs one fixed anchor per day)"
fi

[ "$verdict" = red ] && exit 1
[ "$verdict" = partial ] && exit 3
exit 0
