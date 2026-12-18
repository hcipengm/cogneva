#!/usr/bin/env bash
# reading: producer=refusal_redispatch
# reading: series=cogneva_refusal_redispatch_judged,cogneva_refusal_redispatch_refused_runs=conditional:cogneva_refusal_redispatch_state{state="idle_no_runs"},cogneva_refusal_redispatch_redispatch_completed,cogneva_refusal_redispatch_redispatch_tasks,cogneva_refusal_redispatch_state=verdict
# reading: note=任务管理面：护栏拒绝之后交回派发层重投这条路值不值得留（拒绝按角色加总、被重投的任务后来完成了多少、没种进去与被拒了没重投分开判）。判词：cogneva_refusal_redispatch_state（拒绝后重派那一趟停在哪一步；停在红上时与「没人拒绝」同形）
# 判一件事：护栏拒绝之后**交回派发层重投**这条路，值不值得留着。
#
# 为什么单立一条读数：拒绝本身已经被压到零重试（`is_deterministic_failure` 认
# `guardrail_blocked:` 标记），但「零重试」只是止住流血，不是让工作继续。让工作继续的
# 是派发层把「哪条规则、被拒的是什么」种进任务下一次会读的那半输入、**免费重投一次**。
# 这条路存在之后，「它到底有没有让工作重新走起来」在指标面上是两件事，必须一起读：
#
#   分子：被重投的任务里，后来有几条 `task_completed`；
#   分母：一共重投过几条任务。
#
# 只看分子会把「没重投过」读成「重投有救」；只看分母会把「还在路上」读成「重投没用」。
#
# 两个数的来源不同，所以这条读数横跨两处：
#   - 拒绝次数：Prometheus 的 `agent_guardrail_refused_runs{role}`（agent 进程按角色发的
#     累计计数，`crates/cog-agent/src/observable.rs`）。**只走抓取面**——这条序列不进
#     `cog_metrics_samples`，所以不许拿采样表代替（那里读到的是「没有这一族」，不是 0）。
#   - 重投后果：`cog_dag_tasks` 里 `task->'input'` 带 `guardrail_refusal` 键的那些行，
#     以及它们的 `status`。那个键就是派发层种进去的那半输入本身——不是另为读数置的标记，
#     所以「种进去过」与「后来成没成」是同一行上的两个字段，读的是任务的真实去向。
#     **不走 `cog_events`**：2026-10-20 实测那张表只有 `ralph_iteration` 一种事件（27,088
#     行），任务生命周期的 `task_retried`/`task_completed` 一条都没落库。按事件表写这条
#     读数会永远印 0，而「永远 0」与「一次没发生」在这里长得一模一样。
#
# 四种「空」不许混成一句：
#   查询没取回来            ⇒ `unread`、退出码 3，**一条序列都不印**；
#   拒绝序列在、值全 0      ⇒ `no_refusals`（这段时间没有拒绝，不是「重投没用」）；
#   拒绝序列不在            ⇒ `not_wired`（镜像里还没有这条序列，或生产者没起来）；
#   有拒绝但没有免费重投    ⇒ `refused_no_redispatch`——**这是最贵的那个断点**：规则在挡，
#                              而交回派发层那一步没落地（旧镜像，或种输入失败退回了判死）。
#
# 判词（闭集，印在 `verdict=` 与 `state{state=…}`）：
#   idle_no_runs           没有拒绝序列，而这一段时间里一轮 agent 都没跑过（不是断点）
#   not_wired              没有拒绝序列、也没有任何重投事件，但轮次跑过
#   no_refusals            拒绝序列在，累计为 0
#   refused_no_redispatch  有拒绝、免费重投为 0
#   undecided              免费重投的任务 < 3 条，样本不够判（不是绿）
#   keep                   成功完成的比例 ≥ 1/3（先用这个门槛，改它要改下面的 BARS）
#   below_bar              有完成但不到 1/3
#   turn_off               免费重投 ≥ 10 条任务、完成 0 条 ⇒ 按预登记的判据该关掉
#
# 退出码：0 绿（not_wired/no_refusals/undecided/keep）；1 红（refused_no_redispatch/
# below_bar/turn_off）；3 读不到。判据的原话与阈值都在下面一格，不在别处另写一份。
#
# 用法：
#   bash scripts/host/cogneva-refusal-redispatch-reading.sh                 # key=value
#   bash scripts/host/cogneva-refusal-redispatch-reading.sh --prometheus    # 统一端口
#   bash scripts/host/cogneva-refusal-redispatch-reading.sh --since 24h     # 窗口（默认 24h）
#   bash scripts/host/cogneva-refusal-redispatch-reading.sh --check         # 只跑判词夹具
#
# 环境：COGNEVA_KUBECTL（默认 `sudo -n kubectl`）、COGNEVA_NAMESPACE、COGNEVA_PROM（直连 URL）、
#       COGNEVA_PROM_SERVICE（apiserver 代理用的服务名）。
set -uo pipefail

NS="${COGNEVA_NS:-cogneva}"
KUBECTL="${COGNEVA_KUBECTL:-sudo -n kubectl}"
PROM_SVC="${COGNEVA_PROM_SERVICE:-cog-observability-prometheus:9090}"
P=cogneva_refusal_redispatch

# 预登记的门槛：改动这两个数就是改判据，要与发起这次变更的文档同一次提交。
KEEP_RATIO_NUM=1      # 完成 / 重投任务 ≥ 1/3 就留
KEEP_RATIO_DEN=3
TURN_OFF_TASKS=10     # ≥10 条重投任务且一条都没完成 ⇒ 关掉

MODE=kv
SINCE=24h
while [ $# -gt 0 ]; do
    case "$1" in
        --key-value) MODE=kv; shift ;;
        --prometheus) MODE=prom; shift ;;
        --since) SINCE="${2:-}"; shift 2 ;;
        --check) MODE=check; shift ;;
        -h|--help) sed -n '2,50p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "cogneva-refusal-redispatch-reading: 不认识的参数 $1" >&2; exit 2 ;;
    esac
done

# 判词只在这一处：退出码与判词同源，不许两处各写一份。
verdict_of() { # $1=refusals_read (ok|absent) $2=refusal_total $3=free_tasks $4=completed [$5=agent runs]
    local read="$1" total="${2:-0}" tasks="${3:-0}" done="${4:-0}" runs="${5:-unknown}"
    # 序列不在、而这一段时间里根本没有过一轮：那是「没跑」，不是「没接线」。
    if [ "$read" = absent ] && [ "$runs" = 0 ]; then echo idle_no_runs; return; fi
    if [ "$read" = absent ] && [ "$tasks" = 0 ]; then echo not_wired; return; fi
    if [ "$total" = 0 ] && [ "$tasks" = 0 ]; then echo no_refusals; return; fi
    if [ "$total" != 0 ] && [ "$tasks" = 0 ]; then echo refused_no_redispatch; return; fi
    if [ "$tasks" -lt 3 ]; then echo undecided; return; fi
    if [ "$done" = 0 ] && [ "$tasks" -ge "$TURN_OFF_TASKS" ]; then echo turn_off; return; fi
    # 整数判 1/3：done*3 >= tasks*1
    if [ $((done * KEEP_RATIO_DEN)) -ge $((tasks * KEEP_RATIO_NUM)) ]; then echo keep; return; fi
    if [ "$done" = 0 ]; then echo below_bar; return; fi
    echo below_bar
}

verdict_rc() { # $1=verdict
    case "$1" in
        refused_no_redispatch|below_bar|turn_off) echo 1 ;;
        *) echo 0 ;;
    esac
}

if [ "$MODE" = check ]; then
    fail=0
    ok() { echo "ok   $1"; }
    no() { echo "FAIL $1"; fail=1; }
    [ "$(verdict_of absent 0 0 0)" = not_wired ] && ok "序列不在、无重投 ⇒ not_wired" || no "not_wired"
    [ "$(verdict_of absent 0 0 0 0)" = idle_no_runs ] && ok "序列不在且一轮没跑 ⇒ idle_no_runs（不是接线问题）" || no "idle_no_runs"
    [ "$(verdict_of absent 0 0 0 7)" = not_wired ] && ok "跑过 7 轮却没有这条序列 ⇒ not_wired（这才是接线问题）" || no "not_wired vs idle"
    [ "$(verdict_of absent 0 0 0 unknown)" = not_wired ] && ok "轮次读不到时不冒充 idle" || no "unknown 轮次"
    [ "$(verdict_of ok 0 0 0)" = no_refusals ] && ok "序列在、累计 0 ⇒ no_refusals（不是绿得没话说，是没发生）" || no "no_refusals"
    # 最贵的一格：规则在挡，交回派发层那一步没落地。
    [ "$(verdict_of ok 17 0 0)" = refused_no_redispatch ] && ok "有拒绝、零免费重投 ⇒ refused_no_redispatch" || no "refused_no_redispatch"
    [ "$(verdict_of ok 17 2 2)" = undecided ] && ok "样本 <3 条任务 ⇒ undecided（不许当成 keep）" || no "undecided"
    [ "$(verdict_of ok 17 3 1)" = keep ] && ok "3 条重投 1 条完成 ⇒ keep（1/3 是门槛本身）" || no "keep 边界"
    [ "$(verdict_of ok 17 3 0)" = below_bar ] && ok "3 条重投 0 条完成 ⇒ below_bar" || no "below_bar"
    [ "$(verdict_of ok 40 10 0)" = turn_off ] && ok "10 条重投 0 完成 ⇒ turn_off（预登记的上限）" || no "turn_off"
    [ "$(verdict_of ok 40 9 0)" != turn_off ] && ok "9 条重投 0 完成还不到关掉的线" || no "关早了"
    [ "$(verdict_rc not_wired)" = 0 ] && [ "$(verdict_rc refused_no_redispatch)" = 1 ] \
        && ok "退出码与判词同源" || no "退出码"
    exit $fail
fi

say() { [ "$MODE" = prom ] && return 0; printf '%s=%s\n' "$1" "$2"; }

die_unreadable() { # $1 = 原因
    [ "$MODE" = prom ] && exit 3
    echo "verdict=unread"
    echo "refusal_redispatch_unreadable=$1"
    exit 3
}

# --- 拒绝次数：Prometheus ---------------------------------------------------------
prom_query() { # $1 = 已编码 query；印到 stdout，失败返回非零
    if [ -n "${COGNEVA_PROM:-}" ]; then
        curl -sf "${COGNEVA_PROM}/api/v1/query?query=$1"
    else
        $KUBECTL get --raw "/api/v1/namespaces/monitoring/services/${PROM_SVC}/proxy/api/v1/query?query=$1"
    fi
}

enc=$(python3 -I -c 'import sys,urllib.parse;print(urllib.parse.quote(sys.argv[1],safe=""))' \
      'agent_guardrail_refused_runs')
prom_json=$(prom_query "$enc") || die_unreadable "prometheus query failed"

# 拒绝序列只在「某个角色跑完过一轮」之后才存在（`collect_metrics` 按角色遍历标定表）。
# 所以「序列不在」有两种完全不同的成因：进程里根本没有过一轮，或者有过轮次却没发这条序列
# ——后者才是接线问题。`agent_run_count` 区分这两件：它是每轮开始时加的计数，与标定表
# 无关，进程一启动就在。这一问读不到时**不判**，别拿「没有这一族」冒充「没跑过」。
runs_enc=$(python3 -I -c 'import sys,urllib.parse;print(urllib.parse.quote(sys.argv[1],safe=""))' \
           'agent_run_count')
runs_total=unknown
if runs_json=$(prom_query "$runs_enc"); then
    runs_total=$(python3 -I - "$runs_json" <<'PY'
import json, sys
try:
    doc = json.loads(sys.argv[1])
except ValueError:
    print("unknown"); raise SystemExit(0)
series = doc.get("data", {}).get("result", [])
if doc.get("status") != "success" or not series:
    # 没有 `agent_run_count`：无法分辨「没跑过」与「没接线」，保持 unknown。
    print("unknown"); raise SystemExit(0)
# 每个进程各报各的计数：加总才是这台机器上跑过的轮次。
total = 0.0
for s in series:
    try:
        total += float(s["value"][1])
    except (KeyError, IndexError, ValueError):
        continue
print(int(total))
PY
)
fi

refusals=$(python3 -I - "$prom_json" <<'PY'
import json, sys
try:
    doc = json.loads(sys.argv[1])
except ValueError:
    print("unread"); raise SystemExit(0)
if doc.get("status") != "success":
    print("unread"); raise SystemExit(0)
series = doc.get("data", {}).get("result", [])
if not series:
    # 取回来了、但没有这条序列：这是「没有」而不是「0」，所以只留协议行，不印 total。
    print("absent 0")
    print("read ok")
    raise SystemExit(0)
# 同一个角色可能被多个进程各报一份（主应用与演化 Pod 各跑各的 agent）。这是一个**计数器**，
# 与 `cogneva_tasks_current` 那种「每个发布者报整份快照」的 gauge 不同：两个进程数的是
# 各自跑过的轮次，所以按角色加总是对的。按角色取最大会把另一个进程的拒绝吞掉。
per_role = {}
for s in series:
    role = s.get("metric", {}).get("role", "-")
    try:
        v = float(s["value"][1])
    except (KeyError, IndexError, ValueError):
        continue
    per_role[role] = per_role.get(role, 0.0) + v
for role in sorted(per_role):
    print("role %s %d" % (role, int(per_role[role])))
print("total %d" % int(sum(per_role.values())))
print("read ok")
PY
)
[ -n "$refusals" ] || die_unreadable "prometheus payload unreadable"
case "$(tail -1 <<<"$refusals")" in
    "read ok") ;;
    *) die_unreadable "prometheus returned no data" ;;
esac
refusal_read=ok
refusal_total=$(awk '$1=="total"{print $2}' <<<"$refusals")
if [ -z "$refusal_total" ]; then
    # 序列缺席不等于 0：后面的判词要用「不在」这一支，不能用 0 冒充。
    refusal_read=absent
    refusal_total=0
fi
refusal_absent=$([ "$refusal_read" = absent ] && echo 1 || echo 0)

# 只留每个角色的那几行解析结果，去掉 `absent 0` / `read ok` 这些协议行。
role_lines=$(grep '^role ' <<<"$refusals" || true)

# --- 重投后果：cog_events ---------------------------------------------------------
since_sql=$(python3 -I - "$SINCE" <<'PY'
import sys, datetime
raw = sys.argv[1].strip()
now = datetime.datetime.now(datetime.timezone.utc)
if raw.endswith(("h", "d")) and raw[:-1].isdigit():
    n = int(raw[:-1]); unit = raw[-1]
    delta = datetime.timedelta(hours=n) if unit == "h" else datetime.timedelta(days=n)
    print((now - delta).strftime("%Y-%m-%d %H:%M:%S+00"))
else:
    try:
        print(int(float(raw)))
    except ValueError:
        dt = datetime.datetime.fromisoformat(raw.replace("Z", "+00:00"))
        if dt.tzinfo is None:
            dt = dt.replace(tzinfo=datetime.timezone.utc)
        print(int(dt.timestamp()))
PY
) || die_unreadable "无法解析 --since ${SINCE}"

sql() {
    $KUBECTL -n "$NS" exec postgres-0 -- bash -lc \
        "PGPASSWORD=\$POSTGRES_PASSWORD psql -U \${POSTGRES_USER:-postgres} -d \${POSTGRES_DB:-cogneva} -tA -F'|' -c \"$1\"" 2>/dev/null
}

# 一行里取齐「种进去过没有」「后来去哪了」：`jsonb_exists` 而不是 `?` 运算符——`?` 在
# 一些驱动里是占位符，同一个字符在两层的含义不同。`jsonb_typeof` 先挡非对象（历史行里
# `input` 可能是字符串），否则一条形状不对的老行会让整条查询报错、被读成「读不到」。
# 定义在 `task_definition_read`（一处一版，取每件活最新一版），状态在
# `task_transition_read` 的最后一条。
rows=$(sql "
WITH planted AS (
  SELECT DISTINCT ON (task_id) task_id, input
    FROM task_definition_read
   WHERE jsonb_typeof(input::jsonb) = 'object'
     AND jsonb_exists(input::jsonb,'guardrail_refusal')
   ORDER BY task_id, rev DESC
), latest_state AS (
  SELECT DISTINCT ON (task_id) task_id, to_state AS status, at AS updated_at
    FROM task_transition_read ORDER BY task_id, seq DESC
)
SELECT
  count(*),
  count(*) FILTER (WHERE status = 'completed'),
  count(*) FILTER (WHERE status = 'failed'),
  count(*) FILTER (WHERE status = 'pending'),
  count(*) FILTER (WHERE updated_at >= '${since_sql}'),
  count(*) FILTER (WHERE updated_at >= '${since_sql}' AND status = 'completed')
FROM planted LEFT JOIN latest_state USING (task_id)
") || die_unreadable "task_definition_read/task_transition_read 查询失败"

IFS='|' read -r planted_all planted_done planted_failed planted_pending \
                  planted_window planted_window_done <<<"$rows"
[ -n "${planted_all:-}" ] || die_unreadable "task_definition_read 返回空"

# 判词用窗口内的数：这条路的判据是「最近的交回有没有让工作重新走起来」，全历史的完成率
# 会被一次好的旧样本长期撑住。两项都印出来，读的人能自己看出窗口占全历史多少。
verdict=$(verdict_of "$refusal_read" "$refusal_total" "$planted_window" "$planted_window_done" "$runs_total")
rc=$(verdict_rc "$verdict")

# --- 出口 -------------------------------------------------------------------------
if [ "$MODE" = prom ]; then
    printf '# HELP %s Whether this beat reached a verdict (0 = missing wiring, not a red).\n' "${P}_judged"
    printf '# TYPE %s gauge\n' "${P}_judged"
    printf '%s 1\n' "${P}_judged"
    printf '# HELP %s Which verdict this beat reached, as a one-hot series.\n' "${P}_state"
    printf '# TYPE %s gauge\n' "${P}_state"
    printf '%s{state="%s"} 1\n' "${P}_state" "$verdict"
    printf '# HELP %s Runs a rule stopped, by role, summed over the processes that run agents.\n' "${P}_refused_runs"
    printf '# TYPE %s gauge\n' "${P}_refused_runs"
    if [ "$refusal_absent" = 0 ]; then
        while read -r _ role val; do
            [ -n "${role:-}" ] || continue
            printf '%s{role="%s"} %s\n' "${P}_refused_runs" "$role" "$val"
        done <<<"$role_lines"
    fi
    printf '# HELP %s Tasks whose input carries a planted refusal (the hand-back reached dispatch).\n' "${P}_redispatch_tasks"
    printf '# TYPE %s gauge\n' "${P}_redispatch_tasks"
    printf '%s %s\n' "${P}_redispatch_tasks" "$planted_all"
    printf '# HELP %s Handed-back tasks that later completed.\n' "${P}_redispatch_completed"
    printf '# TYPE %s gauge\n' "${P}_redispatch_completed"
    printf '%s %s\n' "${P}_redispatch_completed" "$planted_done"
    exit "$rc"
fi

say verdict "$verdict"
if [ "$refusal_read" = absent ]; then
    say refusals_series absent
    if [ "$verdict" = idle_no_runs ]; then
        say refusals_note "一条序列都没有，但 agent 轮次也是 0：这是「这段时间没跑」，不是接线问题——拒绝序列只在某个角色跑完过一轮之后才存在"
    else
        say refusals_note "agent_guardrail_refused_runs 一条序列都没有，而 agent 轮次已经动过：序列没接线（镜像里没有这条序列，或抓取面没收到）"
    fi
else
    say refusals_source "prometheus:agent_guardrail_refused_runs"
    while read -r _ role val; do
        [ -n "${role:-}" ] || continue
        say "refused_runs{role=$role}" "$val"
    done <<<"$role_lines"
fi
say window "$SINCE"
say agent_runs_since_process_start "$runs_total"
say redispatch_tasks_all_time "$planted_all"
say "redispatch_tasks_window{since=$SINCE}" "$planted_window"
say redispatch_completed_all_time "$planted_done"
say "redispatch_completed_window{since=$SINCE}" "$planted_window_done"
say redispatch_failed "$planted_failed"
say redispatch_still_pending "$planted_pending"
exit "$rc"
