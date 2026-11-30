#!/usr/bin/env bash
# `cogneva-refusal-redispatch-reading.sh` 的离线测试：kubectl 换成桩，按参数形状回答
# （`--raw` 走 Prometheus、`exec postgres-0` 走 psql）。
#
# 判的是四件事：
#   1. 计数器按角色**加总**、不按角色取最大：两个进程各报一份时，取最大会把另一份吞掉。
#   2. 序列缺席印 `absent`、一条 `refused_runs` 都不印——不许用 0 冒充「没有拒绝」。
#   3. 查询没取回来 ⇒ `verdict=unread`、退出码 3、**一个 0 都不印**（Prometheus 与 psql 各一格）。
#   4. 判词的那几格：有拒绝零重投＝红；重投 10 条零完成＝turn_off；1/3 完成＝keep。
set -uo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
script="${here}/cogneva-refusal-redispatch-reading.sh"
[ -f "$script" ] || { echo "FAIL: 读数脚本不在：$script" >&2; exit 1; }

pass=0; fail=0
ok()  { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL- %s\n' "$1" >&2; fail=$((fail + 1)); }
ck_has() { if grep -qF -- "$2" < <(printf '%s\n' "$3"); then ok "$1"; else
  printf 'FAIL- %s\n        期望含：%s\n' "$1" "$2" >&2
  printf '%s\n' "$3" | sed 's/^/        实得: /' | head -20 >&2; fail=$((fail + 1)); fi; }
ck_hasnt() { if grep -qF -- "$2" < <(printf '%s\n' "$3"); then
  printf 'FAIL- %s\n        不许含：%s\n' "$1" "$2" >&2
  printf '%s\n' "$3" | sed 's/^/        实得: /' | head -20 >&2; fail=$((fail + 1)); else ok "$1"; fi; }
ck_rc() { if [ "$2" = "$3" ]; then ok "$1"; else
  printf 'FAIL- %s（期望退出码 %s，实得 %s）\n' "$1" "$2" "$3" >&2; fail=$((fail + 1)); fi; }

tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
cat > "${tmp}/kubectl" <<'STUB'
#!/usr/bin/env bash
case "$*" in
  *"--raw"*)
             [ "${STUB_PROM:-ok}" = "fail" ] && { echo "error: connection refused" >&2; exit 1; }
             # 两问：拒绝序列与轮次计数。按 URL 里的查询分派——只回一份文件的话，
             # 第二问会拿到拒绝那份 JSON，于是 `agent_run_count` 永远是 unknown。
             case "$*" in
               *agent_run_count*) cat "${STUB_RUNS_FILE:-/dev/null}" ;;
               *) cat "${STUB_PROM_FILE}" ;;
             esac ;;
  *"exec postgres-0"*) [ "${STUB_SQL:-ok}" = "fail" ] && exit 1
             cat "${STUB_SQL_FILE}" ;;
  *) exit 1 ;;
esac
STUB
chmod +x "${tmp}/kubectl"

# prom <name> <json 条目…>；条目形如 `role=<名> instance=<名> value=<数>`
prom() {
  name=$1; shift
  {
    printf '{"status":"success","data":{"resultType":"vector","result":['
    first=1
    for spec in "$@"; do
      role=""; inst=""; val=""
      for kv in $spec; do case "$kv" in role=*) role=${kv#role=};; instance=*) inst=${kv#instance=};; value=*) val=${kv#value=};; esac; done
      [ "$first" = 1 ] || printf ','
      first=0
      printf '{"metric":{"__name__":"%s","role":"%s","instance":"%s"},"value":[0,"%s"]}' "$name" "$role" "$inst" "$val"
    done
    printf ']}}\n'
  } > "${tmp}/prom.json"
}
sqlrow() { printf '%s\n' "$1" > "${tmp}/sql.txt"; }
runs() { # $1 = 轮次总数；不调用则默认回「没有这一族」＝unknown
  if [ -z "${1:-}" ]; then : > "${tmp}/runs.json"; return; fi
  printf '{"status":"success","data":{"resultType":"vector","result":[{"metric":{"__name__":"agent_run_count","pod":"p1"},"value":[0,"%s"]}]}}\n' "$1" > "${tmp}/runs.json"
}
run() { COGNEVA_KUBECTL="${tmp}/kubectl" STUB_PROM_FILE="${tmp}/prom.json" STUB_SQL_FILE="${tmp}/sql.txt" STUB_RUNS_FILE="${tmp}/runs.json" \
  STUB_PROM="${STUB_PROM:-ok}" STUB_SQL="${STUB_SQL:-ok}" bash "$script" "$@" 2>&1; }

# 1 计数器按角色加总：同一角色两个进程各报 3、4 ⇒ 7（取最大会印 4）。
prom agent_guardrail_refused_runs "role=writer instance=a value=3" "role=writer instance=b value=4"
sqlrow '4|2|1|1|4|2'
out=$(run); rc=$?
ck_has "同一角色两个进程相加" "refused_runs{role=writer}=7" "$out"
ck_has "种进去过的任务数原样印出" "redispatch_tasks_all_time=4" "$out"
ck_has "窗口内的重投数单列一行" "redispatch_tasks_window{since=24h}=4" "$out"
ck_has "4 条重投 2 条完成 ⇒ keep" "verdict=keep" "$out"
ck_rc "keep 退出码 0" 0 "$rc"

# 2 序列缺席：印 absent、不印 refused_runs=0。
prom agent_guardrail_refused_runs
sqlrow '0|0|0|0|0|0'
out=$(run); rc=$?
ck_has "缺席印 absent" "refusals_series=absent" "$out"
ck_hasnt "缺席不许印成 0" "refused_runs{role=" "$out"
ck_has "没有拒绝也没有重投 ⇒ not_wired（不是红）" "verdict=not_wired" "$out"
ck_rc "not_wired 退出码 0" 0 "$rc"

# 3 有拒绝、零免费重投 ⇒ 红。这一格是「交回派发层没落地」的形状。
prom agent_guardrail_refused_runs "role=writer instance=a value=17"
sqlrow '0|0|0|0|0|0'
out=$(run); rc=$?
ck_has "有拒绝零重投 ⇒ refused_no_redispatch" "verdict=refused_no_redispatch" "$out"
ck_rc "refused_no_redispatch 退出码 1" 1 "$rc"

# 4 重投 10 条零完成 ⇒ turn_off。
prom agent_guardrail_refused_runs "role=writer instance=a value=30"
sqlrow '10|0|10|0|10|0'
out=$(run); rc=$?
ck_has "10 条零完成 ⇒ turn_off" "verdict=turn_off" "$out"
ck_rc "turn_off 退出码 1" 1 "$rc"

# 5 Prometheus 取不回来 ⇒ 一条序列都不印、退出码 3。
prom agent_guardrail_refused_runs "role=writer instance=a value=3"
sqlrow '0|0|0|0|0|0'
out=$(STUB_PROM=fail run); rc=$?
ck_has "Prometheus 读不到 ⇒ unread" "verdict=unread" "$out"
ck_hasnt "读不到时不许印 0" "refused_runs{role=" "$out"
ck_rc "读不到退出码 3" 3 "$rc"

# 6 psql 取不回来 ⇒ 同样 unread，且不许拿拒绝次数当结论。
prom agent_guardrail_refused_runs "role=writer instance=a value=3"
out=$(STUB_SQL=fail run); rc=$?
ck_has "任务表读不到 ⇒ unread" "verdict=unread" "$out"
ck_rc "任务表读不到退出码 3" 3 "$rc"

# 6b 序列缺席的两种成因要分开：一轮没跑过 ⇒ idle_no_runs（绿），跑过却没有这条序列 ⇒
#    not_wired。混成一句会让「平台今天没干活」被读成「读数没接线」。
prom agent_guardrail_refused_runs
sqlrow '0|0|0|0|0|0'
runs 0
out=$(run); rc=$?
ck_has "无轮次 ⇒ idle_no_runs" "verdict=idle_no_runs" "$out"
ck_has "轮次数原样印出" "agent_runs_since_process_start=0" "$out"
ck_rc "idle_no_runs 退出码 0" 0 "$rc"
runs 7
out=$(run); rc=$?
ck_has "跑过 7 轮仍无序列 ⇒ not_wired" "verdict=not_wired" "$out"
ck_has "轮次数原样印出" "agent_runs_since_process_start=7" "$out"

# 7 --prometheus 出口：三格读数 + 状态 one-hot；读不到时什么都不印（聚合器按 unreadable 记）。
prom agent_guardrail_refused_runs "role=writer instance=a value=7"
sqlrow '3|1|1|1|3|1'
out=$(run --prometheus); rc=$?
ck_has "prom 出口印判活" "cogneva_refusal_redispatch_judged 1" "$out"
ck_has "prom 出口印状态" 'cogneva_refusal_redispatch_state{state="keep"} 1' "$out"
ck_has "prom 出口印角色计数" 'cogneva_refusal_redispatch_refused_runs{role="writer"} 7' "$out"
ck_has "prom 出口印种进去的数量" "cogneva_refusal_redispatch_redispatch_tasks 3" "$out"
ck_hasnt "prom 出口不带 key=value" "verdict=" "$out"
ck_rc "prom 出口退出码随判词" 0 "$rc"
# 这一格要的正是「stdout 一个字节都没有」：`run` 会把桩自己的 stderr 并进来，所以这里直调。
out=$(COGNEVA_KUBECTL="${tmp}/kubectl" STUB_PROM_FILE="${tmp}/prom.json" STUB_SQL_FILE="${tmp}/sql.txt" \
      STUB_PROM=fail bash "$script" --prometheus 2>/dev/null); rc=$?
[ -z "$out" ] && ok "prom 出口读不到时一条都不印" || { bad "prom 出口读不到时印了字节"; printf '%s\n' "$out" >&2; }
ck_rc "prom 出口读不到退出码 3" 3 "$rc"

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" = 0 ]
