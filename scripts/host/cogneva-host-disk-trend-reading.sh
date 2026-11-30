#!/usr/bin/env bash
# reading: producer=host_disk_trend
# reading: series=disk_trend_avail_at_trigger_gib,disk_trend_avail_now_gib,disk_trend_avail_start_gib,disk_trend_big_reclaims_over_10gib,disk_trend_days_to_full=conditional:disk_trend_state,disk_trend_days_to_full_recent=conditional:disk_trend_recent_rate_gib_per_day,disk_trend_days_to_full_recent_margin=verdict=conditional:disk_trend_recent_rate_gib_per_day,disk_trend_days_to_trigger=conditional:disk_trend_trigger_line_readable,disk_trend_days_to_trigger_margin=verdict=conditional:disk_trend_trigger_line_readable,disk_trend_days_to_trigger_recent=conditional:disk_trend_recent_rate_gib_per_day,disk_trend_days_to_trigger_recent_margin=conditional:disk_trend_recent_rate_gib_per_day,disk_trend_delta_gib,disk_trend_endpoint_rate_gib_per_day,disk_trend_full_lead_days,disk_trend_gross_consumed_gib,disk_trend_gross_rate_gib_per_day,disk_trend_recent_24h_delta_gib,disk_trend_recent_rate_gib_per_day,disk_trend_reclaim_rate_gib_per_day,disk_trend_reclaimed_gib,disk_trend_reserved_gib,disk_trend_sample_age_s,disk_trend_size_gib,disk_trend_state,disk_trend_trigger_gap_gib,disk_trend_trigger_lead_days,disk_trend_trigger_line_readable,disk_trend_trigger_unbounded=conditional:disk_trend_trigger_line_readable,disk_trend_trigger_used_pct,disk_trend_used_growth_gib_per_day,disk_trend_used_pct_brake,disk_trend_used_pct_node_exporter
# reading: note=资源泄漏与长稳面：根盘在往哪走、到刹车触发线还有几天、到写满还有几天（刹车那把尺子与 node-exporter 那把各自印出来）。**不标判词**：`disk_trend_state` 只印 growing／stable；unread 在暴露模式下一条序列都不印（脚本退 3，「缺席要长得像缺席」），所以 `state="unread"` 在指标面上不存在——「没量出来」归聚合器的 `host_reading_producer_unreadable{producer="host_disk_trend"}`（`CognevaHostReadingProducerUnreadable` 在读它），趋势的界由 `disk_trend_days_to_full_recent`／`disk_trend_trigger_line_readable` 那几条规则持有；提前期是策略输入、由宿主公布（`disk_trend_trigger_lead_days`／`disk_trend_full_lead_days`），规则只把余量 `disk_trend_days_to_trigger_margin` 与 0 比——改提前期是一次公布，不是一次改规则
# 读根盘**在往哪走**，不是读它现在多满。
#
# 为什么需要这一格：宿主上唯一那条刹车是水位的——`cogneva-host-target-gc.timer`
# 每 30 分钟问一句「用到 70% 了吗」，没到就 `released=0.0KiB` 回去。2026-10-20 实测
# 它连续几次都在 `65%–68%` 之间报 `below_trigger`。水位是**滞后量**：它只在越线之后
# 才说话，而越线之后还剩多少时间，取决于**斜率**，不取决于那几个百分数。
# 同一刻从 Prometheus 取 7 天的 `node_filesystem_avail_bytes` 一拟合：可用空间
# 576.2 → 299.5 GiB，即每天吃掉约 39.5 GiB；按这条线 0.5 天后触发、7.6 天后写满。
# 「67% 还很安全」与「7.6 天填满」是同一台机器的同一个时刻——差别只在读水位还是读速率。
#
# 只读。每行一个 key=value。退出码只表可读性：
#   0 读得到（往哪走是判词，判词本身不决定退出码）
#   3 读不到（响应取不回来、样本不足两点、认不出序列、最新样本停了三拍以上）
#
# 三条口径，都是同一趟读数里踩出来的：
#   - **两把尺子**。「用了百分之几」有两个都在用的定义：node-exporter 的 `1 - avail/size`
#     （分母含 root 保留块，告警规则 75%/85% 用它）与 `df` 的 `used/(used+avail)`
#     （分母不含保留块，刹车 `host-target-gc` 每 30 分钟用它问「到 70% 了吗」）。本机
#     实测同一刻 68.1% 对 66.7%。触发线必须落在**刹车那把尺子**上，否则算出来的
#     「还有几天到线」不是刹车会动手的位置（2026-10-22：42.9 GiB 被读成 18.2 GiB）。
#   - **一条线不是一条序列**。抓取断过一次，Prometheus 就把断点两边当两条同标签序列；
#     挑样本多的读到几小时前的世界，挑最新的只剩断点后那几小时。按时间戳合并。
#   - **整窗与最近一段用同一个估计量**（最小二乘）。两边各用一把尺子，就会一边说
#     「每天吃 55 GiB」一边说「最近在退」，问的人只能自己拍一个数。
#
# 用法：
#   bash scripts/host/cogneva-host-disk-trend-reading.sh            # 默认 7 天、1 小时一步
#   COGNEVA_DISK_TREND_DAYS=14 COGNEVA_DISK_TREND_STEP=3600 bash …
#   COGNEVA_DISK_TREND_DIR=/tmp/fixture bash …                      # 测试注入：目录下放
#       # avail.json、size.json、free.json（Prometheus query_range 的原样响应）；
#       # 再给 COGNEVA_DISK_TREND_NOW 时，新鲜度这一关也照判
set -uo pipefail

PROM="${COGNEVA_GOVERNANCE_PROM_URL:-}"
prom_ns="${COGNEVA_PROM_NAMESPACE:-monitoring}"
prom_svc="${COGNEVA_PROM_SERVICE:-cog-observability-prometheus}"
prom_svc_port="${COGNEVA_PROM_SERVICE_PORT:-9090}"
prom_proxy="/api/v1/namespaces/$prom_ns/services/$prom_svc:$prom_svc_port/proxy"
kubectl_bin="${COGNEVA_KUBECTL:-kubectl}"

days="${COGNEVA_DISK_TREND_DAYS:-7}"
case "$days" in ''|*[!0-9]*) days=7 ;; esac
step="${COGNEVA_DISK_TREND_STEP:-3600}"
case "$step" in ''|*[!0-9]*) step=3600 ;; esac
mountpoint="${COGNEVA_DISK_TREND_MOUNTPOINT:-/}"
trigger_pct="${COGNEVA_DISK_TREND_TRIGGER_PCT:-70}"
flat_gib="${COGNEVA_DISK_TREND_FLAT_GIB_PER_DAY:-1}"
# 「还够不够一个提前期」里的提前期，是政策输入，不是读数：它由人定，但必须**自己成为一条
# 读数**，否则同一个 7 天对一块一天长 40 GiB 的盘和对一块一天长 4 GiB 的盘说的是两件事，
# 而规则那一侧只能看到一个写死的数。与 NVMe 磨损那一格同一处置：提前期单独发一条序列，
# 界（这里是「余量」）由它减出来。
full_lead_days="${COGNEVA_HOST_DISK_FULL_LEAD_DAYS:-7}"
case "$full_lead_days" in ''|*[!0-9]*|0) printf 'cogneva-host-disk-trend-reading: 到期提前期不是正整数：%s\n' "$full_lead_days" >&2; exit 2 ;; esac
trigger_lead_days="${COGNEVA_HOST_DISK_TRIGGER_LEAD_DAYS:-1}"
case "$trigger_lead_days" in ''|*[!0-9]*|0) printf 'cogneva-host-disk-trend-reading: 触发线提前期不是正整数：%s\n' "$trigger_lead_days" >&2; exit 2 ;; esac

# `--prometheus`：按文本暴露格式印，供宿主统一出口并进一条抓取。key=value 里的句子
# （`n/a (...)`）在这一模式下**整条不印**——没量到与量到 0 必须不同形。
mode=kv
for arg in "$@"; do
    case "$arg" in
        --prometheus) mode=prom ;;
        *) printf 'cogneva-host-disk-trend-reading: 不认识的参数 %s\n' "$arg" >&2; exit 2 ;;
    esac
done

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

kubectl_sudo="${COGNEVA_KUBECTL_SUDO:-}"
if [ -z "$PROM" ] && [ -z "$kubectl_sudo" ]; then
    if sudo -n true 2>/dev/null; then kubectl_sudo=1; else kubectl_sudo=0; fi
fi

fetch() { # $1 = promql  $2 = 输出文件
    local q url
    q="$(printf '%s' "$1" | sed 's/ /%20/g; s/{/%7B/g; s/}/%7D/g; s/"/%22/g; s/=/%3D/g; s/,/%2C/g')"
    url="/api/v1/query_range?query=$q&start=$(( now - days * 86400 ))&end=$now&step=$step"
    if [ -n "$PROM" ]; then
        curl -sf "$PROM$url" -o "$2" 2>"$work/err"
    elif [ "$kubectl_sudo" = 1 ]; then
        # shellcheck disable=SC2024  # 重定向落在用户自己建的临时目录里，sudo 只包住读
        sudo -n "$kubectl_bin" get --raw "$prom_proxy$url" >"$2" 2>"$work/err"
    else
        "$kubectl_bin" get --raw "$prom_proxy$url" >"$2" 2>"$work/err"
    fi
}

fixture="${COGNEVA_DISK_TREND_DIR:-}"
if [ -n "$fixture" ]; then
    where="injected"
    # 注入模式默认没有「此刻」；给出 COGNEVA_DISK_TREND_NOW 时新鲜度这一关照样判——
    # 不判的那一关就是没有判据的那一关。
    now="${COGNEVA_DISK_TREND_NOW:-}"
    avail_json="$fixture/avail.json"
    size_json="$fixture/size.json"
    free_json="$fixture/free.json"
    [ -r "$avail_json" ] || {
        if [ "$mode" = kv ]; then
            echo "where=$where"
            echo "disk_trend=unread (注入目录里没有 avail.json：这不是「没在长」)"
        fi
        exit 3
    }
else
    where="${PROM:-k8s:$prom_ns/$prom_svc:$prom_svc_port}"
    now="$(date +%s)"
    avail_json="$work/avail.json"
    size_json="$work/size.json"
    free_json="$work/free.json"
    fetch "node_filesystem_avail_bytes{mountpoint=\"$mountpoint\"}" "$avail_json"
    if [ ! -s "$avail_json" ]; then
        if [ "$mode" = kv ]; then
            echo "where=$where"
            echo "disk_trend=unread (取不回来：读法=$where；$(head -1 "$work/err" 2>/dev/null))"
        fi
        exit 3
    fi
    fetch "node_filesystem_size_bytes{mountpoint=\"$mountpoint\"}" "$size_json"
    # free 与 avail 差的是 root 保留块。刹车（`host-target-gc`）读的是 `df` 的 Use%，
    # 它的分母是 used+avail，不是 size——触发线落在哪儿只有拿到 free 才算得出来。
    fetch "node_filesystem_free_bytes{mountpoint=\"$mountpoint\"}" "$free_json"
fi

report="$(python3 -I - "$avail_json" "$size_json" "$where" "$mountpoint" "$days" "$step" "$trigger_pct" "$flat_gib" "${now:-}" "$free_json" "$full_lead_days" "$trigger_lead_days" <<'PY'
import json, sys

avail_path, size_path, where, mountpoint, days, step, trigger_pct, flat_gib = sys.argv[1:9]
free_path = sys.argv[10] if len(sys.argv) > 10 else ""
full_lead = float(sys.argv[11]) if len(sys.argv) > 11 else 7.0
trigger_lead = float(sys.argv[12]) if len(sys.argv) > 12 else 1.0
now_s = sys.argv[9] if len(sys.argv) > 9 else ""
now = float(now_s) if now_s else None          # 注入模式没有「此刻」，新鲜度就不判
days, step = float(days), int(step)
trigger_pct, flat_gib = float(trigger_pct), float(flat_gib)
GIB = 1024.0 ** 3


def load(path):
    try:
        with open(path) as f:
            return json.load(f)["data"]["result"]
    except (OSError, ValueError, KeyError, TypeError):
        return None


def samples(result):
    """一个挂载点会查出不止一条序列，要做的不是「挑一条」而是**按文件系统分组再并起来**。

    Prometheus 不是按身份存序列的，是按标签：抓取断过一次（node-exporter 换 Pod、宿主
    重启），断点两边就是两条同标签的序列。挑哪一条都错，而且错法相反——按样本多的挑，
    读到的是几小时前的世界（2026-10-22 实测：165 点的老序列停在 04:13 的 317.9 GiB，
    新的 4 点序列到 08:13 的 298.7 GiB，`df /` 同一刻报 298.4，差 20 GiB，还把「盘在长」
    读成「盘在退」）；按最新的挑，只剩断点之后那一小段历史，斜率就成了三小时的斜率。
    按时间戳合并两组，两样都不丢。

    分组键是认文件系统的三个标签（device／fstype／mountpoint）；同一挂载点上不同 device
    是不同文件系统，各算各的。返回（样本最多且最新的那一组, 序列条数, 组数）。"""
    groups = {}
    for r in result or []:
        m = r.get("metric", {})
        key = (m.get("device"), m.get("fstype"), m.get("mountpoint"))
        pts = groups.setdefault(key, {"metric": m, "vals": {}})
        for t, v in r.get("values") or []:
            pts["vals"][float(t)] = float(v)
    best = None
    for pts in groups.values():
        vals = sorted(pts["vals"].items())
        if len(vals) < 2:
            continue
        cand = {"metric": pts["metric"], "vals": vals}
        if best is None or (vals[-1][0], len(vals)) > (best["vals"][-1][0], len(best["vals"])):
            best = cand
    return best, len(result or []), len(groups)


def fit_rate(vals):
    """最小二乘斜率，GiB/天，正数＝可用空间在涨。整窗与最近一段用**同一个**估计量：
    两段各用一把尺子，就会一边说「每天吃 55 GiB」、一边说「最近在退」，问的人只能
    自己拍一个数（2026-10-22 的读数就是这个形状）。"""
    n = len(vals)
    if n < 2:
        return None
    mean_t = sum(t for t, _ in vals) / n
    mean_v = sum(v for _, v in vals) / n
    den = sum((t - mean_t) ** 2 for t, _ in vals)
    if not den:
        return None
    return sum((t - mean_t) * (v - mean_v) for t, v in vals) / den * 86400 / GIB


avail = load(avail_path)
if avail is None:
    print("where=%s" % where)
    print("disk_trend=unread (avail 响应读不成查询结果)")
    sys.exit(3)

av, matched, groups = samples(avail)
if av is None:
    print("where=%s" % where)
    print("disk_trend=unread (没有一条序列有两点以上：量不出方向)")
    sys.exit(3)

vals = av["vals"]
first_t, first_v = vals[0]
last_t, last_v = vals[-1]
n = len(vals)

# 新鲜度：最新那一点是不是此刻的。三拍都不打点，说明这条线停了，窗口里剩下的都是
# 旧值——旧值照样能拟出一条很漂亮的斜率，那正是「停住的读数」最危险的地方。
sample_age = (now - last_t) if now is not None else None
if sample_age is not None and sample_age > 3 * step:
    print("where=%s" % where)
    print("sample_age_s=%.0f" % sample_age)
    print("disk_trend=unread (最新样本在 %.0f 秒前，超过三拍：这条线已经不打点了，"
          "窗口里的斜率是旧世界)" % sample_age)
    sys.exit(3)

# 斜率用最小二乘，不用首尾两点：首尾对单个异常样本过敏（一次清理、一次导入都会把
# 「每天吃多少」翻个方向）。首尾速率同时印出来当交叉核对，两者差得多时读者能看见。
slope_gib_day = fit_rate(vals) or 0.0              # 正数=可用空间在涨
used_growth = -slope_gib_day                       # 正数=在吃盘
endpoint_gib_day = -(last_v - first_v) / max(last_t - first_t, 1) * 86400 / GIB

# 逐小时差分：把「净增长」拆成「毛消耗」与「回收」两条。
# 为什么这几格必要：净斜率把一次 +170 GiB 的清理和之后几天的猛写摊平成了一个温和的数，
# 于是「还有几天」看起来比实际宽，而「是不是有人在反复清」根本看不出来。毛消耗率回答
# 「这台机器每天写多少」，回收率回答「有人在清多少」，两者之差才是填满的那一块。
deltas = [(t1, v1 - v0) for (t0, v0), (t1, v1) in zip(vals, vals[1:])]
gross = -sum(d for _, d in deltas if d < 0) / GIB          # 正数＝被吃掉的 GiB
reclaimed = sum(d for _, d in deltas if d > 0) / GIB       # 正数＝被收回的 GiB
span_days = max((last_t - first_t) / 86400.0, 1e-9)
gross_gib_day = gross / span_days
reclaim_gib_day = reclaimed / span_days
big_reclaims = [(t, d / GIB) for t, d in deltas if d / GIB > 10]

# 最近一段的斜率单独算：决定何时见底的是**现在**的速率，不是整窗的平均。
# 窗口取满 24 小时，不足就按有的算并在名字里说明。
#
# 最近一段用**同一个**估计量（最小二乘），不用首尾两点——理由与整窗完全相同，而后果更
# 尖锐：一次 170 GiB 的清理落在这一段里，首尾差会把「每天吃 41 GiB」翻成「今天退了 23
# GiB」，于是同一趟读数一边说 0.7 天后触线、一边说最近没在吃盘。2026-10-22 实测就是
# 这个形状。首尾差照样印（`recent_24h_delta_gib`），它是对清理敏感的交叉核对，不是速率。
recent_hours = 24
recent = [(t, v) for t, v in vals if t >= last_t - recent_hours * 3600]
recent_delta = (recent[-1][1] - recent[0][1]) / GIB if len(recent) > 1 else None
recent_rate = fit_rate(recent) if recent_delta is not None else None   # 正数=可用空间在涨

size = None
size_series = load(size_path)
if size_series:
    sv, _, _ = samples(size_series)
    if sv:
        size = sv["vals"][-1][1]

free = None
free_series = load(free_path) if free_path else None
if free_series:
    fv, _, _ = samples(free_series)
    if fv:
        free = fv["vals"][-1][1]

print("where=%s" % where)
print("mountpoint=%s device=%s series_matched=%d filesystems_matched=%d" % (
    mountpoint, av["metric"].get("device", "?"), matched, groups))
print("window_days=%.1f samples=%d step_seconds=%d" % ((last_t - first_t) / 86400, n, step))
print("full_lead_days=%.0f" % full_lead)
print("trigger_lead_days=%.0f" % trigger_lead)
print("sample_age_s=%s" % ("n/a (injected)" if sample_age is None else "%.0f" % sample_age))
print("avail_start_gib=%.1f" % (first_v / GIB))
print("avail_now_gib=%.1f" % (last_v / GIB))
print("delta_gib=%.1f" % ((last_v - first_v) / GIB))
print("used_growth_gib_per_day=%.1f" % used_growth)
print("endpoint_rate_gib_per_day=%.1f" % endpoint_gib_day)
print("gross_consumed_gib=%.1f" % gross)
print("reclaimed_gib=%.1f" % reclaimed)
print("gross_rate_gib_per_day=%.1f" % gross_gib_day)
print("reclaim_rate_gib_per_day=%.1f" % reclaim_gib_day)
print("big_reclaims_over_10gib=%d" % len(big_reclaims))
if big_reclaims:
    t_big, d_big = max(big_reclaims, key=lambda x: x[1])
    print("largest_reclaim_gib=%.1f at_unix=%d" % (d_big, int(t_big)))
if recent_rate is None:
    print("recent_24h_delta_gib=n/a (不足两点)")
    print("recent_rate_gib_per_day=n/a")
    print("days_to_full_recent=n/a")
else:
    print("recent_24h_delta_gib=%.1f" % recent_delta)
    print("recent_rate_gib_per_day=%.1f" % (-recent_rate))
    if recent_rate < 0:
        days_recent = last_v / GIB / (-recent_rate)
        print("days_to_full_recent=%.1f" % days_recent)
        # 余量 = 到满还剩几天 − 提前期，**负数即不够提前期**（与 NVMe 磨损那一格同极性：
        # 负数＝越界）。规则读这一个数、与 0 比：把提前期从规则里搬到读数上，同一个界才
        # 说得清是「按这块盘算的」还是「替所有盘拍的」。
        print("days_to_full_recent_margin=%.1f" % (days_recent - full_lead))
    else:
        print("days_to_full_recent=n/a (最近这一段没有在吃盘)")
if size:
    print("size_gib=%.1f" % (size / GIB))
    # 两把尺子，各自印出来，谁也不冒充谁：
    #   node-exporter：`1 - avail/size`，分母含 root 保留块。告警规则（75%/85%）用它。
    #   df / 刹车    ：`used/(used+avail)`，分母不含保留块。`host-target-gc` 每 30 分钟
    #                  用 `df -Pk` 的 Use% 问一句「到 70% 了吗」，触发线落在这把尺子上。
    # 同一刻两把尺子差一个保留块的分额（本机实测 68.1% 对 66.7%，约 1.3 个点）。
    # 触发线必须按**刹车那把尺子**算：按 size 算出来的触发线比刹车真正动手的位置低
    # 十几 GiB，2026-10-22 实测把「还有 42.7 GiB」读成「还有 18.2 GiB」，把 1.5 天
    # 读成 0.6 天——同一台机器、同一个时刻，只是分母换了。
    print("used_pct_node_exporter=%.1f" % (100 * (1 - last_v / size)))
    if free is None:
        print("used_pct_brake=n/a (no free series: the brake measures used/(used+avail), "
              "which cannot be recovered from size alone)")
        print("trigger_line_readable=0")
        print("trigger_used_pct=%.0f" % trigger_pct)
        print("avail_at_trigger_gib=n/a (触发线在刹车那把尺子上，缺 free 就落不下来；"
              "按 size 算出来的那条线不是刹车动手的位置)")
    else:
        df_used = size - free
        df_avail = last_v
        used_pct_brake = 100 * df_used / (df_used + df_avail) if (df_used + df_avail) else 0.0
        # (size-free)/((size-free)+avail) = trigger/100 解出 avail
        avail_at_trigger = (1 - trigger_pct / 100.0) / (trigger_pct / 100.0) * df_used
        print("used_pct_brake=%.1f" % used_pct_brake)
        print("trigger_line_readable=1")
        print("reserved_gib=%.1f" % ((free - last_v) / GIB))
        print("trigger_used_pct=%.0f" % trigger_pct)
        print("avail_at_trigger_gib=%.1f" % (avail_at_trigger / GIB))
        print("trigger_gap_gib=%.1f" % ((last_v - avail_at_trigger) / GIB))
        if used_growth > 0:
            days_trig = max(last_v - avail_at_trigger, 0) / used_growth / GIB
            print("days_to_trigger=%.1f" % days_trig)
            print("days_to_trigger_margin=%.1f" % (days_trig - trigger_lead))
        else:
            # 「不在往那条线走」也是一条读得出的结论，不能与「没量到」同形：
            # 前者印 1，后者连这一行都没有（触发线读不出来时只印 trigger_line_readable=0）。
            print("trigger_unbounded=1")
        # 触发线的那一行也要有最近一段的版本：真正决定「今天要不要动手」的是现在的
        # 速率，而整窗拟合在加速段里会把 0.7 天算成 1.7 天（2026-10-20 实测）。
        if recent_rate is not None and recent_rate < 0:
            days_trig_recent = max(last_v - avail_at_trigger, 0) / (-recent_rate) / GIB
            print("days_to_trigger_recent=%.1f" % days_trig_recent)
            print("days_to_trigger_recent_margin=%.1f" % (days_trig_recent - trigger_lead))
else:
    print("size_gib=n/a (size 序列取不回来：触发线那几行不印，不猜)")

if used_growth > flat_gib:
    if used_growth > 0:
        print("days_to_full=%.1f" % (last_v / used_growth / GIB))
    print("disk_trend=growing")
elif used_growth < -flat_gib:
    print("disk_trend=shrinking")
else:
    print("disk_trend=flat")
PY
)"
rc=$?

if [ "$mode" = kv ]; then
    printf '%s\n' "$report"
    exit "$rc"
fi
# 文本暴露格式。退 3 时一条序列都不印（连 HELP 都不印）：缺席要长得像缺席。
[ "$rc" -eq 3 ] && exit 3
printf '%s\n' "$report" | python3 -I -c '
import sys

lines = [l.strip() for l in sys.stdin if l.strip()]
mount = "?"
for l in lines:
    if l.startswith("mountpoint="):
        tok = l.split("=", 1)[1].split()
        if tok:
            mount = tok[0]
        break
mount = mount.replace("\\", "\\\\").replace("\"", "\\\"")

out = []
for l in lines:
    if "=" not in l:
        continue
    key, val = l.split("=", 1)
    if not key or not key.replace("_", "").isalnum():
        continue
    if key == "disk_trend":
        # 判词是状态，不是数：印成 one-hot，读的人不用解析字符串。
        out.append("disk_trend_state{mountpoint=\"%s\",state=\"%s\"} 1" % (mount, val))
        continue
    try:
        float(val)
    except ValueError:
        continue          # 句子（n/a (...)）不进暴露面
    out.append("disk_trend_%s{mountpoint=\"%s\"} %s" % (key, mount, val))
print("\n".join(out))
'
exit "$rc"
