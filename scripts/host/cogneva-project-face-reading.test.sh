#!/usr/bin/env bash
# 项目管理面读数（`scripts/host/cogneva-project-face-reading.sh`）的定向测试。
#
# 这一格量的是「范围结构被用起来没有」：任务总数、有父节点的行、有验收标准的行、
# 有计划基线的行、项目个数。它要发现的是那种「四个读面都很细、而整片数据停在第一次
# 写进来的样子」——2026-10-27 实测 3917 行里只有 37 行有父节点。
#
# 测试钉住的几件事，每一条都是这份读数写错时的样子：
#   - 空数组/空串被当成「有验收标准」⇒ 判据在自己的分母上失效；
#   - 少一列还照印 ⇒ 半张表拼出来的数冒充整张；
#   - 读不到当成 0 ⇒「这套部署还没建过项目」与「没人读得出来」同形；
#   - 分母为 0 时比例算成 0% 或崩掉 ⇒ 人读的那一版比 Prometheus 那一版更会骗人。
# 夹具全部走注入：这份生产者只做「读一行数、印出来」，判它不需要真集群。
set -uo pipefail
unset GIT_INDEX_FILE COGNEVA_COMMIT_INDEX

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PRODUCER="$HERE/cogneva-project-face-reading.sh"
pass=0
fail=0
ok() { printf 'ok    %s\n' "$1"; pass=$((pass + 1)); }
no() { printf 'FAIL  %s\n' "$1"; [ -n "${2:-}" ] && printf '        %s\n' "$2"; fail=$((fail + 1)); }
ck() { if [ "$2" = "$3" ]; then ok "$1"; else no "$1" "expected [$3] got [$2]"; fi; }
ck_has() { if grep -qF -- "$3" < <(printf '%s\n' "$2"); then ok "$1"; else no "$1" "missing [$3] in [$2]"; fi; }
ck_not() { if grep -qF -- "$3" < <(printf '%s\n' "$2"); then no "$1" "unexpected [$3] in [$2]"; else ok "$1"; fi; }
ck_rc() { if [ "$2" = "$3" ]; then ok "$1"; else no "$1" "exit $2, expected $3"; fi; }

run() { # $1=注入行 其余=额外环境
  local rows="$1"; shift
  env COGNEVA_PROJECT_FACE_ROWS="$rows" "$@" bash "$PRODUCER" 2>/dev/null
}

# 1. 今天的样子：树基本是平的，但每一格都读得出来。
out="$(run '3960|4|4|2412|3833|80|20|7')"; rc=$?
ck_rc "读得到 ⇒ 退 0" "$rc" 0
ck_has "任务总数" "$out" "tasks=3960"
ck_has "有父节点的行" "$out" "with_parent=4"
ck_has "有验收标准的行" "$out" "with_acceptance=4"
ck_has "有计划基线的行" "$out" "with_plan=2412"
ck_has "项目个数" "$out" "projects=3833"
ck_has "比例跟着数一起给" "$out" "(0.1%)"
ck_has "不在 DAG 工作区里的有多少" "$out" "governance_workspace_rows=80"
ck_has "分母里面节点有多少" "$out" "face_rows=20"
ck_has "共用一个项目的行" "$out" "tasks_sharing_a_project=7"

# 2. Prometheus 模式：八个值 + 一条 measured，名字与登记表第四列一致。
out="$(env COGNEVA_PROJECT_FACE_ROWS='10|4|3|5|2|7|1|9' bash "$PRODUCER" --prometheus 2>/dev/null)"
ck_has "任务数" "$out" "cogneva_project_face_tasks 10"
ck_has "有父节点" "$out" "cogneva_project_face_tasks_with_parent 4"
ck_has "有验收标准" "$out" "cogneva_project_face_tasks_with_acceptance 3"
ck_has "有基线" "$out" "cogneva_project_face_tasks_with_plan 5"
ck_has "项目数" "$out" "cogneva_project_face_projects 2"
ck_has "治理文档行数" "$out" "cogneva_project_face_governance_workspace_rows 7"
ck_has "面节点行数" "$out" "cogneva_project_face_face_rows 1"
ck_has "共用一个项目的行数" "$out" "cogneva_project_face_tasks_sharing_a_project 9"
ck_has "读到了" "$out" "cogneva_project_face_measured 1"
run '10|4|3|5|2|7|1|9' >/dev/null; ck_rc "读到了就是 0" "$?" 0

# 3. 空库是一个答案，不是读不到：八个 0 照印，退 0。
out="$(env COGNEVA_PROJECT_FACE_ROWS='0|0|0|0|0|0|0|0' bash "$PRODUCER" --prometheus 2>/dev/null)"; rc=$?
ck_rc "空库 ⇒ 退 0" "$rc" 0
ck_has "空库照印 0" "$out" "cogneva_project_face_tasks 0"

# 4. 分母为 0 时比例不崩、也不印成 0.0%——那会读成「用起来了，但一条都没有」。
out="$(run '0|0|0|0|0|0|0|0')"
ck_has "分母为 0 时比例印 n/a" "$out" "n/a"

# 5. 少一列 ⇒ 读不到（3），一个数都不许印：半张表拼出来的数比没有数更坏。
out="$(env COGNEVA_PROJECT_FACE_ROWS='10|4|3|5' bash "$PRODUCER" 2>/dev/null)"; rc=$?
ck_rc "少一列 ⇒ 退 3" "$rc" 3
ck_not "读不到时不印任何一格" "$out" "tasks="

# 5b. 上一版是七列。补了第八列以后，旧形状必须当场读不到，而不是把少的那一格
# 静默地读成空、再被下面的循环判成 0——那会让这一格永远是 0 而看着像「没人共用项目」。
out="$(env COGNEVA_PROJECT_FACE_ROWS='10|4|3|5|2|7|1' bash "$PRODUCER" 2>/dev/null)"; rc=$?
ck_rc "旧的七列形状 ⇒ 退 3" "$rc" 3

# 6. 非数字 ⇒ 同样算读不到，不许把 psql 的报错行当成一个数印出去。
out="$(env COGNEVA_PROJECT_FACE_ROWS='ERROR: relation "cog_dag_tasks" does not exist' \
  bash "$PRODUCER" --prometheus 2>/dev/null)"; rc=$?
ck_rc "报错行 ⇒ 退 3" "$rc" 3
ck_not "不印序列" "$out" "cogneva_project_face_tasks"

# 7. 完全空的输出也是读不到，不是「零行」。
env COGNEVA_PROJECT_FACE_ROWS='' bash "$PRODUCER" >/dev/null 2>&1
ck_rc "空输出 ⇒ 退 3" "$?" 3

# 8. 用法不对是 2，不是 1 也不是 3。
bash "$PRODUCER" --nonsense >/dev/null 2>&1
ck_rc "未知参数 ⇒ 2" "$?" 2

# 9. 查询要按 JSON 路径取字段。
#
# 这一格不是形式主义：上面 1–7 全部走注入，替掉了「从哪儿读」，于是它们**看不见
# 查询本身写错了**。2026-10-27 的现场是 `cog_dag_tasks`：`parent_task_id`、
# `acceptance`、`goal_id` 都在 `task` 这个 JSONB 里。095 那次迁移把那张表换成了
# `task_defined`：三个字段成了列，面名留在 `input` 这个 JSON 里；旧表已被删。
#
# 所以这一格直接判语句的形状：三个字段真的在列上、面名经 `input->>` 取、旧名不再
# 出现。判据是文本级的，粗，但它红的时候正对应「有人照着想象的表结构重写了查询」。
prod="$(cat "$PRODUCER")"
ck_has "父节点是列" "$prod" "parent_task_id"
ck_has "验收标准是列" "$prod" "cardinality(acceptance)"
ck_has "goal_id 是列" "$prod" "nullif(goal_id"
ck_has "面名优先读自己的列" "$prod" "coalesce(nullif(face_id"
ck_not "不再查已退役的 cog_dag_tasks" "$prod" "from cog_dag_tasks"

printf '\ncogneva-project-face-reading.test: %d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
