#!/usr/bin/env bash
# `cogneva-tasks-face-reading.sh` 的离线测试：kubectl 换成桩，按参数形状回答。
#
# 判的是「三种空不许混成一句」与「取最大不能把分歧盖掉」这两件事：
#   1. 两个发布者报同一份账 ⇒ 行数**不加总**（加总就是一份账数成两份）。
#   2. 两个发布者的快照错位（能动的状态格之间搬家、总数不变）⇒ 仍判 agree=yes，
#      但逐个印、取最大不加总——那是同一份账的两拍，不是两份账。
#   2b. 真读错了账（总数不同，或终态不同）⇒ agree=NO。
#   3. 查询取回来了但序列为空 ⇒ `absent` ＋ `tasks_publishers=0`，退出码 0。
#   4. 查询没取回来 ⇒ `unread`、退出码 3、**一个 0 都不印**。
#   5. `--deployed-since` 只数创建时刻 ≥ 该时刻的修订，并印现网修订名。
#   6. ReplicaSet 读不回来 ⇒ 部署那半印 `unread`，任务那半照常印（两半不互相吞）。
set -uo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
script="${here}/cogneva-tasks-face-reading.sh"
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
    [ "${STUB_PROM:-ok}" = "fail" ] && { echo "error: You must be logged in to the server" >&2; exit 1; }
    # 桩要按查询**求值**，不能对任何查询都回同一份：两件事只有求值才看得见。
    #   1. 只问行数的表达式，Prometheus 只回行数那一族；
    #   2. 集合运算 `or` 按「除指标名以外的全部标签」匹配，右边与左边某条其余标签
    #      全同的序列会被**静默丢掉**——裸 `or` 拿不回未主那一族（2026-10-24 实测）。
    python3 -I - "${STUB_PROM_FILE}" "$*" <<'PY'
import json, sys, urllib.parse
doc = json.load(open(sys.argv[1], encoding="utf-8"))
q = urllib.parse.unquote(sys.argv[2])
def name(s): return s["metric"].get("__name__")
def key(s): return frozenset((k, v) for k, v in s["metric"].items() if k != "__name__")
res = doc["data"]["result"]
keep = [s for s in res
        if name(s) not in ("cogneva_task_unowned_rows", "cogneva_task_oldest_untouched_seconds")
        or name(s) in q]
if " or " in q and "label_replace" not in q:
    left = {key(s) for s in keep if name(s) == "cogneva_tasks_current"}
    keep = [s for s in keep if name(s) == "cogneva_tasks_current" or key(s) not in left]
json.dump({"status": "success", "data": {"resultType": "vector", "result": keep}}, sys.stdout)
PY
    ;;
  "get rs "*) [ "${STUB_RS:-ok}" = "fail" ] && exit 1; cat "${STUB_RS_FILE}" ;;
  "get deploy "*) cat "${STUB_DEPLOY_FILE}" ;;
  *) exit 1 ;;
esac
STUB
chmod +x "${tmp}/kubectl"

prom() { # $1 = 序列条目…（每行一个 instance<SP>status<SP>value）
  # 前缀 `u:` 造 `cogneva_task_unowned_rows`、`o:` 造 `cogneva_task_oldest_untouched_seconds`
  # （同一份快照的旁两个切面，读数用一条 `or` 表达式一起取回）；不带前缀的是行数。
  {
    printf '{"status":"success","data":{"resultType":"vector","result":['
    first=1
    while [ $# -gt 0 ]; do
      entry=$1; shift
      case "$entry" in
        u:*) rest=${entry#u:}; inst=${rest%% *}; rest=${rest#* }
             st=${rest%% *}; val=${rest#* }
             name=cogneva_task_unowned_rows ;;
        o:*) rest=${entry#o:}; agent=${rest%% *}; rest=${rest#* }
             inst=${rest%% *}; val=${rest#* }; st=-
             name=cogneva_task_oldest_untouched_seconds ;;
        *)   inst=${entry%% *}; rest=${entry#* }; st=${rest%% *}; val=${rest#* }
             name=cogneva_tasks_current ;;
      esac
      [ "$first" = 1 ] || printf ','
      first=0
      if [ "$name" = cogneva_task_oldest_untouched_seconds ]; then
        printf '{"metric":{"__name__":"%s","instance":"%s","agent":"%s"},"value":[0,"%s"]}' \
          "$name" "$inst" "$agent" "$val"
      else
        printf '{"metric":{"__name__":"%s","instance":"%s","status":"%s"},"value":[0,"%s"]}' \
          "$name" "$inst" "$st" "$val"
      fi
    done
    printf ']}}\n'
  } > "${tmp}/prom.json"
}
run() { COGNEVA_KUBECTL="${tmp}/kubectl" STUB_PROM_FILE="${tmp}/prom.json" \
  STUB_RS_FILE="${tmp}/rs.json" STUB_DEPLOY_FILE="${tmp}/deploy.json" \
  STUB_PROM="${STUB_PROM:-ok}" STUB_RS="${STUB_RS:-ok}" bash "$script" "$@" 2>&1; }

# 1 两个发布者报同一份账：行数不加总
prom "10.0.0.1:8080 pending 2037" "10.0.0.1:8080 running 0" \
     "10.0.0.2:8080 pending 2037" "10.0.0.2:8080 running 0"
out=$(run); rc=$?
ck_has "同一份账：行数不加总" "tasks_rows_read=2037" "$out"
ck_has "同一份账：两个发布者一致" "tasks_publishers=2 tasks_publishers_agree=yes" "$out"
ck_rc "同一份账：退出码 0" 0 "$rc"

# 2 两拍错位：一拍看到 2037 pending + 1 running，另一拍看到 2038 pending + 0 running。
#   总数都是 2038、终态一格都没变，差的只是那一行还在不在 running 里——同一份账的
#   两次读，不是两份账。2026-11-02 现网正是这个形状（pending 2007/2003、
#   scheduled 1519/1523，两边总数都是 3675），而逐格相等把它判成了分歧。
prom "10.0.0.1:8080 pending 2037" "10.0.0.1:8080 running 1" \
     "10.0.0.2:8080 pending 2038" "10.0.0.2:8080 running 0"
out=$(run)
ck_has "两拍错位：仍是 agree=yes" "tasks_publishers_agree=yes" "$out"
ck_has "两拍错位：按发布者取最大（不按格加总）" "tasks_rows_read=2038" "$out"
ck_hasnt "两拍错位：不许合出 2039" "tasks_rows_read=2039" "$out"
ck_has "两拍错位：照样逐个印发布者 1" "tasks_publisher 10.0.0.1:8080 pending=2037 running=1" "$out"
ck_has "两拍错位：照样逐个印发布者 2" "tasks_publisher 10.0.0.2:8080 pending=2038 running=0" "$out"
ck_has "读数自己声明答不了什么" "tasks_owner_label=absent" "$out"

# 2b 真读错了账：两边总数不同（一个发布者少了一行）⇒ 判红。
prom "10.0.0.1:8080 pending 2037" "10.0.0.1:8080 completed 12" \
     "10.0.0.2:8080 pending 2036" "10.0.0.2:8080 completed 12"
out=$(run)
ck_has "总数不同：agree=NO" "tasks_publishers_agree=NO" "$out"

# 2c 总数相同但终态不同：一个发布者还没看见那次完成 ⇒ 判红。
prom "10.0.0.1:8080 pending 2036" "10.0.0.1:8080 completed 13" \
     "10.0.0.2:8080 pending 2037" "10.0.0.2:8080 completed 12"
out=$(run)
ck_has "终态不同：agree=NO" "tasks_publishers_agree=NO" "$out"

# 3 序列为空：absent 不是 0
prom
out=$(run); rc=$?
ck_has "序列为空：印 absent" "tasks_rows_read=absent" "$out"
ck_has "序列为空：发布者 0" "tasks_publishers=0" "$out"
ck_hasnt "序列为空：不许印一个 0 冒充读到" "tasks_rows_read=0" "$out"
ck_rc "序列为空：退出码 0" 0 "$rc"

# 4 查询失败：unread ＋ 退出码 3，一个 0 都不印
prom "10.0.0.1:8080 pending 5"
out=$(STUB_PROM=fail run); rc=$?
ck_has "查询失败：印 unread" "tasks_rows_read=unread" "$out"
ck_hasnt "查询失败：不许印 0" "tasks_rows_read=0" "$out"
ck_rc "查询失败：退出码 3" 3 "$rc"

# 5 部署那半：只数 ≥ 截止时刻的修订
prom "10.0.0.1:8080 pending 3"
cat > "${tmp}/rs.json" <<'JSON'
{"items":[
 {"metadata":{"name":"cogneva-aaa","creationTimestamp":"2026-10-19T20:00:00Z",
   "annotations":{"deployment.kubernetes.io/revision":"1"},
   "ownerReferences":[{"kind":"Deployment","name":"cogneva"}]},
  "spec":{"template":{"spec":{"containers":[{"image":"reg/cogneva:main-aaaa1111"}]}}}},
 {"metadata":{"name":"cogneva-bbb","creationTimestamp":"2026-10-20T00:31:00Z",
   "annotations":{"deployment.kubernetes.io/revision":"2"},
   "ownerReferences":[{"kind":"Deployment","name":"cogneva"}]},
  "spec":{"template":{"spec":{"containers":[{"image":"reg/cogneva:main-bbbb2222"}]}}}},
 {"metadata":{"name":"other-ccc","creationTimestamp":"2026-10-20T00:31:00Z",
   "annotations":{"deployment.kubernetes.io/revision":"9"},
   "ownerReferences":[{"kind":"Deployment","name":"别的部署"}]},
  "spec":{"template":{"spec":{"containers":[{"image":"reg/cogneva:main-cccc3333"}]}}}}
]}
JSON
cat > "${tmp}/deploy.json" <<'JSON'
{"spec":{"template":{"spec":{"containers":[{"image":"reg/cogneva:main-bbbb2222"}]}}}}
JSON
out=$(run --deployed-since 2026-10-20T00:00:00Z); rc=$?
ck_has "部署半：只数一个修订" "deployed_since=1 deployment=cogneva" "$out"
ck_has "部署半：印出那个修订" "deployed_rev rev=2 at=2026-10-20T00:31:00Z image=main-bbbb2222" "$out"
ck_hasnt "部署半：别的部署的 RS 不算" "main-cccc3333" "$out"
ck_has "部署半：印现网修订" "live_rev=main-bbbb2222" "$out"
ck_rc "部署半：退出码 0" 0 "$rc"

# 6 ReplicaSet 读不回来：部署半 unread，任务半照常
out=$(STUB_RS=fail run --deployed-since 2026-10-20T00:00:00Z); rc=$?
ck_has "RS 读不回来：部署半 unread" "deployed_since=unread" "$out"
ck_has "RS 读不回来：任务半照常" "tasks_rows_read=3" "$out"
ck_rc "RS 读不回来：退出码仍是 0" 0 "$rc"

# 7 文本暴露格式：聚合器按「一条序列都不印 + 退 3」判读不到，所以三种形状必须分开
prom "10.0.0.1:8080 pending 3" "10.0.0.1:8080 running 1"
out=$(run --prometheus); rc=$?
ck_has "暴露格式：印按状态的分布" 'tasks_rows_by_status{status="pending"} 3' "$out"
ck_hasnt "暴露格式：不许混进 key=value" "tasks_rows_by_status=" "$out"
ck_hasnt "暴露格式：行数不再由这一路发布（应用自己发，同一个量两条序列没人判谁死）" "tasks_rows_read " "$out"
ck_has "暴露格式：发布者一致" "tasks_publishers_agree 1" "$out"
ck_rc "暴露格式：退出码 0" 0 "$rc"

prom
out=$(run --prometheus); rc=$?
ck_has "暴露格式：账空时印 present=0" "tasks_graph_present 0" "$out"
ck_hasnt "暴露格式：账空时不许印 0 冒充读到" "tasks_rows_read 0" "$out"
ck_rc "暴露格式：账空退出码 0" 0 "$rc"

out=$(STUB_PROM=fail run --prometheus); rc=$?
ck_rc "暴露格式：读不到时退 3" 3 "$rc"
ck_hasnt "暴露格式：读不到时一条序列都不印" "tasks_" "$out"

# 8 「各在谁手上」由同一份快照的旁两个切面回答，不由行数那张表回答。
#   过去这条读数只查 `cogneva_tasks_current`，于是印 `tasks_owner_label=absent`——
#   应用一直在发这两个量（2026-10-24 实测 pending 2041 全无主、最久 4.2 天），
#   缺的是消费者。三个切面必须按 `__name__` 拆开：混着算会把「没主的行数」当成总行数。
prom "10.0.0.1:8080 pending 2041" "10.0.0.1:8080 running 0" \
     "u:10.0.0.1:8080 pending 2041" "u:10.0.0.1:8080 running 0" \
     "o:unassigned 10.0.0.1:8080 363040"
out=$(run); rc=$?
ck_has "切面在：行数仍只数行数那张表" "tasks_rows_read=2041" "$out"
ck_has "切面在：没主的行数按状态印" "tasks_unowned pending=2041 running=0" "$out"
ck_has "切面在：最久没动过的那一行按 agent 印" "tasks_oldest_untouched agent=unassigned 363040s (instance=10.0.0.1:8080)" "$out"
ck_has "切面在：owner 这一问答了" "tasks_owner_label=unowned_by_status" "$out"
ck_hasnt "切面在：不再说答不了" "tasks_owner_label=absent" "$out"
ck_rc "切面在：退出码 0" 0 "$rc"

# 9 切面不在：说清是没取到，不是「没有这个量」。两者对读者是同一个空白，对修法是两件事。
prom "10.0.0.1:8080 pending 2041"
out=$(run); rc=$?
ck_has "切面不在：未主的行数印 absent" "tasks_unowned=absent" "$out"
ck_has "切面不在：最久没动的印 absent" "tasks_oldest_untouched=absent" "$out"
ck_has "切面不在：owner 这一问仍答不了" "tasks_owner_label=absent" "$out"
ck_rc "切面不在：行数照常读到 ⇒ 0" 0 "$rc"

# 10 只有切面、没有行数：账的骨架读不到 ⇒ absent，不许拿切面冒充总数。
prom "u:10.0.0.1:8080 pending 2041" "o:unassigned 10.0.0.1:8080 363040"
out=$(run); rc=$?
ck_has "只有切面：行数印 absent" "tasks_rows_read=absent" "$out"
ck_hasnt "只有切面：不许把没主的行数当成总行数" "tasks_rows_read=2041" "$out"
ck_rc "只有切面：退出码 0" 0 "$rc"

# 11 暴露格式下旁两个切面不再发一份：应用已经发了它们，同一个量两条序列时没人判谁旧。
prom "10.0.0.1:8080 pending 2041" "u:10.0.0.1:8080 pending 2041" "o:unassigned 10.0.0.1:8080 363040"
out=$(run --prometheus); rc=$?
ck_hasnt "暴露格式：不重发行数切面" "cogneva_task_unowned_rows" "$out"
ck_hasnt "暴露格式：不重发最久未动切面" "task_oldest_untouched" "$out"
ck_has "暴露格式：按状态分布照常" 'tasks_rows_by_status{status="pending"} 2041' "$out"
ck_rc "暴露格式：退出码 0" 0 "$rc"

printf '\n%s: %d passed, %d failed\n' "$(basename "$0" .test.sh).test" "$pass" "$fail"
[ "$fail" = 0 ]
