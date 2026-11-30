#!/usr/bin/env bash
# principle: feedback_a_day_over_day_delta_needs_a_fixed_anchor_per_day
# principle: feedback_a_verdict_must_reuse_an_existing_bound_and_match_its_shape
# principle: feedback_an_absent_reading_is_an_absent_fact_not_a_zero
# 验 `scripts/host/cogneva-resource-six-column-reading.sh` 的三条口径：
#   - 取不到 ≠ 零：没序列的列是 `unread(理由)`，退出码 3 只在「一列都取不到」时才出现；
#   - `maxmemory=0` 是**事实**不是红：现网的界由容器 limit 承担，把设计状态判红等于永久红；
#     真正判红的是 `used_memory / 容器 limit ≥ 0.90`（照抄 `redis_used_memory_of_limit` 的界）；
#   - 只报不判的三列（rss 极值、重启、持有秒数）不产生红；
#   - 六列读不全的表不许报绿：5/6 且有红仍是 red，5/6 无红是 partial。
#
# 为什么注入而不连集群：这份脚本判的是解析与判定，输入就是「抓取面长这样」。
# 桩只替掉**从哪儿读**，不替掉任何一条判据。
#
# 断言按整行相等：这几行的意义在「哪一格是哪个词」。
set -uo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
script="${here}/cogneva-resource-six-column-reading.sh"

pass=0
fail=0
ok() { printf 'ok    %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL  %s\n' "$1" >&2; fail=$((fail + 1)); }
assert_line() { # 输出, 期望整行, 名字
    if grep -qxF -- "$2" < <(printf '%s\n' "$1"); then
        ok "$3"
    else
        bad "$3（要「$2」）"
        printf '%s\n' "$1" | sed 's/^/        /' >&2
    fi
}
assert_has_prefix() { # 输出, 前缀, 名字
    if grep -q "^$2" < <(printf '%s\n' "$1"); then
        ok "$3"
    else
        bad "$3（要有以「$2」开头的行）"
        printf '%s\n' "$1" | sed 's/^/        /' >&2
    fi
}
assert_rc() { # 实际, 期望, 名字
    if [ "$1" -eq "$2" ]; then ok "$3"; else bad "$3（要退 $2，实际 $1）"; fi
}

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

# 一份响应：$1 = 文件, $2 = 值（逗号分隔的多条序列）, $3 = 时间戳（可选）
fixture() {
    python3 -I - "$1" "$2" "${3:-}" <<'PY'
import json, sys, time
out, values, ts = sys.argv[1], sys.argv[2], sys.argv[3]
t = ts or str(time.time())
res = [{"metric": {"__name__": "x", "i": str(i)}, "value": [float(t), v]}
       for i, v in enumerate(v for v in values.split(",") if v != "")]
json.dump({"status": "success", "data": {"resultType": "vector", "result": res}},
          open(out, "w"))
PY
}

baseline() { # $1 = 夹具目录；生成一份六列全绿的健康响应
    local d="$1"
    mkdir -p -- "$d"
    fixture "$d/rss_ratio.json" "0.42"
    fixture "$d/rss_bytes.json" "1073741824"
    fixture "$d/redis_used.json" "104857600"
    fixture "$d/redis_max.json" "0"
    fixture "$d/redis_limit.json" "2147483648"
    fixture "$d/redis_clients.json" "12"
    fixture "$d/redis_maxclients.json" "10000"
    fixture "$d/redis_info_ts.json" "$(date +%s)"
    fixture "$d/redis_info_interval.json" "60"
    fixture "$d/oom_events.json" "0"
    fixture "$d/restarts.json" "0"
    fixture "$d/slot_occupied.json" "0"
    fixture "$d/slot_bound.json" "1"
    fixture "$d/slot_holder.json" "3"
}

run() { # $1 = 夹具目录；其余是环境
    local d="$1"
    shift
    env COGNEVA_RESOURCE_SIX_FIXTURE="$d" \
        COGNEVA_RESOURCE_SIX_LEDGER="$tmp/ledger.tsv" \
        COGNEVA_RESOURCE_SIX_WINDOW=3600 \
        "$@" bash "$script" 2>&1
}

# --- 1. 六列全绿 -----------------------------------------------------------
d="$tmp/green"
baseline "$d"
out=$(run "$d")
rc=$?
assert_line "$out" "columns_read=6/6" "全绿：六列都读到"
assert_line "$out" "six_column_daily=green (window=3600s; 6/6 columns read, 0 red)" "全绿：判词带窗口与列数"
assert_rc "$rc" 0 "全绿：退出码 0"

# --- 2. 一列红就整表红 -----------------------------------------------------
fixture "$d/oom_events.json" "2"
out=$(run "$d")
rc=$?
assert_line "$out" "oomkill_in_window=2.0" "OOMKill：取到的是增量本身"
assert_line "$out" "columns_red=1" "OOMKill：红数列为 1"
assert_rc "$rc" 1 "OOMKill：退出码 1"

# --- 3. maxmemory=0 是事实不是红：界在容器 limit 上 ------------------------
baseline "$d"
out=$(run "$d")
rc=$?
assert_line "$out" "redis_memory_state=green" "maxmemory=0：按容器 limit 判，绿"
assert_line "$out" "redis_soft_bound=none(maxmemory=0: no eviction bound, the container limit is the only bound)" "maxmemory=0：作为事实印出来"
assert_line "$out" "redis_memory_limit_bytes=2147483648.0" "maxmemory=0：分母是容器 limit"
assert_rc "$rc" 0 "maxmemory=0：退出码 0（设计状态不是失败）"

# --- 3b. 越过 0.90 才是红：照抄 redis_used_memory_of_limit 的界 -------------
baseline "$d"
fixture "$d/redis_used.json" "2000000000"
out=$(run "$d")
rc=$?
assert_line "$out" "redis_memory_state=red" "used/limit ≥ 0.90：判红"
assert_line "$out" "columns_red=1" "used/limit ≥ 0.90：红数列为 1"
assert_rc "$rc" 1 "used/limit ≥ 0.90：退出码 1"

# --- 3c. 只报不判的三列不产生红 --------------------------------------------
baseline "$d"
fixture "$d/rss_ratio.json" "0.95"
fixture "$d/restarts.json" "17"
fixture "$d/slot_holder.json" "2400"
out=$(run "$d")
rc=$?
assert_line "$out" "rss_state=info(peak vs own limit; the near-limit rule holds the bound at 0.81 instantaneously)" "rss 极值：只报不判"
assert_line "$out" "restarts_state=info(self-exec restarts are indistinguishable from crashes here)" "重启：只报不判"
assert_line "$out" "slot_state=green" "持有秒数 2400：不判红（持有上限已撤销）"
assert_line "$out" "columns_red=0" "只报不判：红数列为 0"
assert_rc "$rc" 0 "只报不判：退出码 0"

# --- 3d. 构建槽：占用峰值越过界峰值才是红 -----------------------------------
baseline "$d"
fixture "$d/slot_occupied.json" "2"
fixture "$d/slot_bound.json" "1"
out=$(run "$d")
rc=$?
assert_line "$out" "slot_state=red" "占用峰值 2 > 界峰值 1：判红"
assert_line "$out" "columns_red=1" "占用峰值越界：红数列为 1"
assert_rc "$rc" 1 "占用峰值越界：退出码 1"
# 两侧必须是同一把尺子。只把占用取窗口极值、界取瞬时值，会在「界刚被降下来而槽还持有」
# 的那一刻假红——那是控制律故意的行为（已经在场的持有不撤），不是结构违规。
if grep -q $'slot_bound\tmax_over_time(cogneva_build_gate_slots\[' "$script"; then
    ok "界与占用取同一窗口（瞬时界会假红）"
else
    bad "界不是窗口极值：占用峰值与瞬时界不可比（会假红）"
fi

# --- 4. 侧车停更：Redis 两列变 unread，不是冻结值 --------------------------
baseline "$d"
fixture "$d/redis_info_ts.json" "$(( $(date +%s) - 600 ))"
fixture "$d/redis_info_interval.json" "60"
out=$(run "$d")
rc=$?
assert_has_prefix "$out" "redis_memory_state=unread(" "停更：内存列 unread 带理由"
assert_line "$out" "columns_read=4/6" "停更：只读到四列"
assert_line "$out" "six_column_daily=partial (window=3600s; 4/6 columns read, 0 red)" "停更：读不全不许报绿"
assert_rc "$rc" 3 "停更：读不全退 3（不是 0——单元会当它成功）"

# --- 4b. 缺的是分母而不是侧车：理由必须点名 maxclients ----------------------
# 旧实现把「分子没有 / 侧车陈旧 / 分母没有」三种原因合写成一句「没有 clients 序列或
# 侧车陈旧」，读者去查侧车日志会看到一切正常。哪一种缺，理由就得点名哪一种。
baseline "$d"
rm -f -- "$d/redis_maxclients.json"
out=$(run "$d")
rc=$?
assert_has_prefix "$out" "connections_state=unread(no cogneva_redis_maxclients series:" \
    "缺分母：理由点名的是 maxclients，不是侧车"
assert_line "$out" "columns_read=5/6" "缺分母：只少这一列"
assert_rc "$rc" 3 "缺分母：读不全退 3"

# --- 4c. 时间戳整窗都没有：新鲜度未知，不是新鲜 -----------------------------
# 旧实现把 info_ts 缺失留成 stale=0，于是内存列拿窗口里的旧值判绿——没有时间戳就等于
# 没人说这是几点的数，而它被读成了「此刻的数」。
baseline "$d"
rm -f -- "$d/redis_info_ts.json"
out=$(run "$d")
rc=$?
assert_has_prefix "$out" "redis_memory_state=unread(no cogneva_redis_info_updated_timestamp_seconds series in the window:" \
    "无时间戳：内存列 unread，理由点名时间戳"
assert_has_prefix "$out" "connections_state=unread(no timestamp for the redis info reading" \
    "无时间戳：连接列同样 unread"
assert_line "$out" "columns_read=4/6" "无时间戳：两列都读不了"
assert_rc "$rc" 3 "无时间戳：退 3"

# --- 4d. 读不到 maxmemory 不等于 maxmemory=0 --------------------------------
# `maxmemory=0` 是一条配置事实（没有淘汰上界，界由容器 limit 承担）；把这个分支和
# 「这一格没取到数」合写成一句，读者会把缺失当成那条事实。
baseline "$d"
rm -f -- "$d/redis_max.json"
out=$(run "$d")
rc=$?
assert_has_prefix "$out" "redis_soft_bound=unread(no cogneva_redis_memory_max_bytes series" \
    "缺 maxmemory：印 unread，不印 maxmemory=0"
assert_line "$out" "redis_memory_state=green" "缺 maxmemory：这一列不判它，仍是绿"
assert_rc "$rc" 0 "缺 maxmemory：不缺判据，退 0"

# --- 5. 一列都取不到：退 3，且不是任何形式的绿 -----------------------------
d="$tmp/empty"
mkdir -p -- "$d"
out=$(run "$d")
rc=$?
assert_line "$out" "columns_read=0/6" "空夹具：读到 0 列"
assert_has_prefix "$out" "six_column_daily=unread" "空夹具：判 unread"
assert_rc "$rc" 3 "空夹具：退出码 3"

# --- 6. 账本一行一天，重跑覆盖 --------------------------------------------
d="$tmp/ledger"
baseline "$d"
run "$d" >/dev/null
run "$d" >/dev/null
rows=$(grep -vc '^#' "$tmp/ledger.tsv" 2>/dev/null || echo 0)
if [ "${rows:-0}" -eq 1 ]; then ok "账本：同一天重跑只有一行"; else bad "账本：同一天重跑应只有一行，实际 $rows"; fi

# --- 7. 泄漏的差：账本上有前一天才算得出来 ---------------------------------
# 只印一个峰值，「长没长」还得靠人记；有前一天的行才印这个差。没有前一天是 `none`，
# 不是 0——「没见过昨天」和「昨天到今天没变化」是两件事。
d="$tmp/green"
yesterday="$(date -u -d 'yesterday' +%Y-%m-%d)"
printf '# day\tverdict\trss_ratio\tredis_used_bytes\tredis_clients\toomkill\trestarts\tslot_occupied\tslot_holder_max_s\tcolumns_read\n' >"$tmp/ledger.tsv"
printf '%s\tgreen\t0.4000\t1\t1\t0\t0\t0\t0\t6\n' "$yesterday" >>"$tmp/ledger.tsv"
out=$(run "$d")
assert_line "$out" "rss_peak_ratio_delta_vs_prev_day=0.02" "账本有前一天：印出昨天到今天的差"
rm -f -- "$tmp/ledger.tsv"
out=$(run "$d")
assert_line "$out" "rss_peak_ratio_delta_vs_prev_day=none" "账本没有前一天：差是 none 不是 0"

# --- 8. 暴露模式：只印序列，不印 key=value ---------------------------------
# 聚合器把 stdout 当正文抓走；一行 `window_s=3600` 进去就是整条抓取解析失败，
# 那读起来是「生产者坏了」，不是「这一面红了」。
run_prom() { # $1 = 夹具目录；stdout 给调用方，stderr 是诊断
    COGNEVA_RESOURCE_SIX_FIXTURE="$1" \
        COGNEVA_RESOURCE_SIX_LEDGER="$tmp/ledger.tsv" \
        COGNEVA_RESOURCE_SIX_WINDOW=3600 \
        bash "$script" --prometheus 2>/dev/null
}
d="$tmp/green"
baseline "$d"
rm -f -- "$tmp/ledger.tsv"
out=$(run_prom "$d")
rc=$?
assert_line "$out" "resource_six_column_daily 1" "暴露：全绿时 daily 是 1"
assert_line "$out" "resource_six_column_window_seconds 3600" "暴露：窗口本身也是读数（规则不许写死一个数）"
assert_line "$out" 'resource_six_column_state{column="rss",state="info"} 1' "暴露：逐列判词带列名与状态"
assert_line "$out" 'resource_six_column_state{column="slot",state="green"} 1' "暴露：六列都印出来"
assert_has_prefix "$out" "# TYPE resource_six_column_daily gauge" "暴露：带 TYPE 行"
if grep -qE '^[a-z_]+=' < <(printf '%s\n' "$out"); then
    bad "暴露：stdout 里混进了 key=value（整条抓取会解析失败）"
else
    ok "暴露：stdout 里只有序列"
fi
assert_rc "$rc" 0 "暴露：全绿退 0"
if [ ! -f "$tmp/ledger.tsv" ]; then
    ok "暴露：不写账本（每日差要一天一个锚点）"
else
    bad "暴露：不该写账本，实际写了"
fi

# --- 9. 暴露模式：有红 → daily=0，退 1 -------------------------------------
fixture "$d/oom_events.json" "2"
out=$(run_prom "$d")
rc=$?
assert_line "$out" "resource_six_column_daily 0" "暴露：有红时 daily 是 0"
assert_line "$out" 'resource_six_column_state{column="oomkill",state="red"} 1' "暴露：红的是哪一列能读出来"
assert_rc "$rc" 1 "暴露：有红退 1"

# --- 10. 暴露模式：读不全 → 一条序列都不印，退 3 ---------------------------
baseline "$d"
fixture "$d/redis_info_ts.json" "$(( $(date +%s) - 600 ))"
out=$(run_prom "$d")
rc=$?
if [ -z "$out" ]; then ok "暴露：读不全时一条序列都不印"; else bad "暴露：读不全时不该印任何序列"; fi
assert_rc "$rc" 3 "暴露：读不全退 3"

# --- 11. 不认识的参数退 2，不是默默跑一趟 ----------------------------------
out="$(bash "$script" --bogus 2>&1)"
rc=$?
assert_rc "$rc" 2 "陌生参数：退 2"

# --- 12. 子查询步长与写入者的节拍同档 --------------------------------------
# 时间戳每 30 秒更新一次，若用 5 分钟步长去采，max_over_time 只看得到十分之一的
# 样本：「刚更新过」会被读成最多 5 分钟前更新，3×interval 的停更判据于是恒红。
# 2026-10-22 实测：同一个指标粗采 age 242s／272s，即时 age 30s。
# 判据不靠夹具（夹具替换的是响应，不是查询），靠桩子记下脚本实际发出的 PromQL。
stub="$tmp/kubectl"
cat >"$stub" <<'SH'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"${KUBECTL_LOG:?}"
printf '{"status":"success","data":{"resultType":"vector","result":[]}}\n'
SH
chmod +x "$stub"
: >"$tmp/kubectl.log"
KUBECTL_LOG="$tmp/kubectl.log" COGNEVA_KUBECTL_SUDO=0 COGNEVA_KUBECTL="$stub" \
    COGNEVA_RESOURCE_SIX_WINDOW=3600 COGNEVA_RESOURCE_SIX_LEDGER="$tmp/ledger.tsv" \
    bash "$script" >/dev/null 2>&1
if grep -q '3600s%3A30s' "$tmp/kubectl.log"; then
    ok "子查询步长是 30s（与写入者同档）"
else
    bad "子查询步长不是 30s（实发：$(head -1 "$tmp/kubectl.log" | cut -c1-120)）"
fi
if grep -q 's%3A5m' "$tmp/kubectl.log"; then
    bad "还在用 5 分钟步长采 30 秒更新的指标"
else
    ok "没有硬编码的 5 分钟步长"
fi

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
