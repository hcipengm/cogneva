#!/usr/bin/env bash
# 数据库角色权限读数（`scripts/host/cogneva-db-role-privilege-reading.sh`）的定向测试。
#
# 这一格判的是「跑着的业务 Pod 连库用的那个角色是不是超权」。它要抓的是树上看不见的那一态：
# chart 里四处 `COGNEVA_DATABASE_URL` 都写着同一个用户名，而那个角色在 `pg_roles` 里可能是
# `rolsuper=t`——一条注入的 SQL 拿到的就是整台实例。
#
# 测试钉住的几件事，每一条都是这份读数写错时的样子：
#   - 判词收成「任何超权角色」⇒ 业务侧降完之后，仍会红在一条不相关系统角色上，永远不绿；
#   - 判词只看角色名不看 `rolsuper` ⇒ 「叫 cog_user 就一定超权」这种假设跟着名字走，
#     而名字可以照抄、权限不能；
#   - 分母（工作负载点名的角色数）不印 ⇒「一个 DSN 都没读到」与「读到了、不超权」同形；
#   - 工作负载点名一个 `pg_roles` 里没有的角色 ⇒ 读成 0，它从分母里悄悄掉出去；
#   - 属主的库数按工作负载累加 ⇒ 三个 Pod 用同一个角色时印成 3 倍；
#   - 角色行字段数不对 ⇒ 当成解析失败，而不是退 3 让「读不出来」与「没超权」不同形。
#   - 判词收成「工作负载用的任何一个超权角色」⇒ 备份演练那条按设计要超权的腿永远红，
#     降权做完了这一格还是红的，于是「做完了」与「还没做」同形；
#   - 预案点到一个现网没有的工作负载 / 角色对不上 ⇒ `exempt_stale` 要看得见，
#     但它不进判词：预案失效只会让这一格更严，拿它判红会让人去查没发生的权限事故。
# 夹具全部走注入：这份生产者只做「读两张表、判一次、印序列」，判它不需要真集群。
set -uo pipefail
unset GIT_INDEX_FILE COGNEVA_COMMIT_INDEX

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PRODUCER="$HERE/cogneva-db-role-privilege-reading.sh"
TMPD="$(mktemp -d)"
trap 'rm -rf "$TMPD"' EXIT
pass=0
fail=0
ok() { printf 'ok    %s\n' "$1"; pass=$((pass + 1)); }
no() { printf 'FAIL  %s\n' "$1"; [ -n "${2:-}" ] && printf '        %s\n' "$2"; fail=$((fail + 1)); }
ck() { if [ "$2" = "$3" ]; then ok "$1"; else no "$1" "expected [$3] got [$2]"; fi; }
ck_has() { if grep -qF -- "$3" < <(printf '%s\n' "$2"); then ok "$1"; else no "$1" "missing [$3] in [$2]"; fi; }
ck_not() { if grep -qF -- "$3" < <(printf '%s\n' "$2"); then no "$1" "unexpected [$3] in [$2]"; else ok "$1"; fi; }
ck_rc() { if [ "$2" = "$3" ]; then ok "$1"; else no "$1" "exit $2, expected $3"; fi; }
val() {
  printf '%s\n' "$1" | tr ' ' '\n' | grep -F -- "$2=" | head -1 | cut -d= -f2-
}

run() { # $1=角色行 $2=工作负载行 其余=环境
  local roles="$1" workloads="$2"; shift 2
  # shellcheck disable=SC2069  # 故意的次序：stderr 留给调用方读，stdout 丢掉
  env COGNEVA_DB_ROLE_ROWS="$roles" COGNEVA_DB_ROLE_WORKLOAD_ROLES="$workloads" \
    "$@" bash "$PRODUCER" 2>/dev/null
}
run_err() {
  local roles="$1" workloads="$2" errf rc=0
  errf="$(mktemp)"
  env COGNEVA_DB_ROLE_ROWS="$roles" COGNEVA_DB_ROLE_WORKLOAD_ROLES="$workloads" \
    bash "$PRODUCER" >/dev/null 2>"$errf" || rc=$?
  cat "$errf"
  rm -f "$errf"
  return "$rc"
}

# 今天现网的那个形状：业务 Pod 全部用 cog_user，而它是超权角色。
out="$(run 'cog_user|t|t|t|t|3' 'cogneva=cog_user
cogneva-evolution=cog_user
cogneva-security-gateway=cog_user')"; rc=$?
ck_rc "业务角色超权 ⇒ 红" "$rc" 1
ck "读到了一大格" "$(val "$out" cogneva_db_role_measured)" 1
ck "三个工作负载用同一个角色，只算一个" "$(val "$out" cogneva_db_role_workload_roles)" 1
ck "其中超权的也是 1" "$(val "$out" cogneva_db_role_workload_roles_superuser)" 1
ck "点名了正好一个角色" "$(printf '%s\n' "$out" | grep -c '^cogneva_db_role_over_privileged{')" 1
ck_has "标签带着角色名" "$out" 'cogneva_db_role_over_privileged{role=cog_user}=1'
ck "属主的库数只算一次，不按工作负载累加" "$(val "$out" cogneva_db_role_owned_databases)" 3

# 降权之后：同一个角色名，`rolsuper=f`。判词必须跟着权限走，不跟着名字走。
out="$(run 'cog_user|f|f|f|f|3' 'cogneva=cog_user
cogneva-evolution=cog_user')"; rc=$?
ck_rc "同一个角色不再是超权 ⇒ 绿" "$rc" 0
ck "分母仍然是 1（它确实在用这个角色）" "$(val "$out" cogneva_db_role_workload_roles)" 1
ck "超权的那一格是 0" "$(val "$out" cogneva_db_role_workload_roles_superuser)" 0
ck_not "不点名任何角色" "$out" "cogneva_db_role_over_privileged"

# 一条超权角色没人用：事实要印，判词不能红。它修法与业务侧降权不同，红了只会让人去改错地方。
out="$(run 'admin_probe|t|f|f|f|0
app_ro|f|f|f|f|1' 'cogneva=app_ro')"; rc=$?
ck_rc "旁角色超权、业务角色不超权 ⇒ 绿" "$rc" 0
ck "但全库超权角色数照印（1）" "$(val "$out" cogneva_db_role_superusers)" 1
ck "业务角色里超权的是 0" "$(val "$out" cogneva_db_role_workload_roles_superuser)" 0

# 非超权但有 createdb / createrole / bypassrls：判词只认 `rolsuper`，其余当事实印出来。
out="$(run 'app_wide|f|t|t|t|2' 'cogneva=app_wide')"; rc=$?
ck_rc "只有 createdb/createrole/bypassrls ⇒ 不红" "$rc" 0
ck "超权的那一格仍是 0" "$(val "$out" cogneva_db_role_workload_roles_superuser)" 0

# 两个不同的角色各连一半：分母 2，超权 1。
out="$(run 'a|t|f|f|f|1
b|f|f|f|f|4' 'cogneva=a
cogneva-evolution=b')"; rc=$?
ck_rc "两个角色里有一个超权 ⇒ 红" "$rc" 1
ck "分母 2" "$(val "$out" cogneva_db_role_workload_roles)" 2
ck "属主的库数按两个角色相加" "$(val "$out" cogneva_db_role_owned_databases)" 5

# 今天现网的形状：业务 Pod 全在 `cog_app` 上，备份演练在只带 CREATEDB 的 `cog_backup`
# 上，而实例的 bootstrap 超级用户 `cog_user` 一个工作负载都没连着——它的超权位收不掉
# （PostgreSQL 16 不许改 bootstrap 超级用户），可没人连它就没人拿得到。判词绿，超权角色
# 数照印 1（那是事实），预案一条也没有（不再需要）。
live_roles='cog_user|t|t|t|t|23
cog_app|f|f|f|f|0
cog_backup|f|t|f|f|0'
live_workloads='cogneva=cog_app
cogneva-evolution=cog_app
cogneva-security-gateway=cog_app
cogneva-backup=cog_app
cogneva-backup-drill=cog_backup'
out="$(run "$live_roles" "$live_workloads")"; rc=$?
ck_rc "没有任何工作负载连着超权角色 ⇒ 绿" "$rc" 0
ck "分母是 2（两个受限角色都在用）" "$(val "$out" cogneva_db_role_workload_roles)" 2
ck "工作负载里的超权角色是 0" "$(val "$out" cogneva_db_role_workload_roles_superuser)" 0
ck "全库超权角色数照印（1：bootstrap 那个，收不掉）" "$(val "$out" cogneva_db_role_superusers)" 1
ck "没有预案，也没有过期的预案" "$(val "$out" cogneva_db_role_exempt_stale)" 0
ck_not "不点名成超权问题" "$out" "cogneva_db_role_over_privileged"

# 默认预案是空的：把演练那条腿改回 `cog_user`（有人顺手改回去，或者新加一个工作负载
# 照抄旧 DSN），**不设任何环境变量**也必须红。这一格盯的是「默认值里有没有偷偷留一条
# 免检」——留了的话上面那个绿就只是那条免检撑着的。
out="$(run "$live_roles" 'cogneva=cog_app
cogneva-backup-drill=cog_user')"; rc=$?
ck_rc "有工作负载连超权角色、而默认没有预案 ⇒ 红" "$rc" 1
ck "没有预案修饰的超权是 1" "$(val "$out" cogneva_db_role_workload_roles_superuser_unplanned)" 1
ck "被认领的是 0" "$(val "$out" cogneva_db_role_workload_roles_superuser_planned)" 0
ck_has "点名成超权问题" "$out" 'cogneva_db_role_over_privileged{role=cog_user}=1'

# 预案点到一个现网没有的工作负载（改名了）：预案不再掌事，那条腿原样落进 unplanned。
out="$(run "$live_roles" 'cogneva=cog_app
cogneva-backup-drill-renamed=cog_user' \
    env COGNEVA_DB_ROLE_EXEMPT='cogneva-backup-drill=cog_user')"; rc=$?
ck_rc "预案失效、腿还在超权 ⇒ 仍然红" "$rc" 1
ck "预案过期一格亮（1）" "$(val "$out" cogneva_db_role_exempt_stale)" 1
ck "没有预案修饰的超权是 1" "$(val "$out" cogneva_db_role_workload_roles_superuser_unplanned)" 1

# 预案点到的角色与现网用的对不上：同样算失效，不把它当成「已经认领了」。这一格现在是
# 绿的——工作负载一个都不连超权角色——而 `exempt_stale` 仍然亮：预案失效不进判词，
# 它只是让这一格更严（原先那条腿会原样落进 unplanned 里红）。
out="$(run "$live_roles" "$live_workloads" env COGNEVA_DB_ROLE_EXEMPT='cogneva-backup-drill=cog_app')"; rc=$?
ck_rc "预案角色对不上 ⇒ 绿（没有工作负载连超权角色）" "$rc" 0
ck "预案过期一格亮（1）" "$(val "$out" cogneva_db_role_exempt_stale)" 1

# 预案行本身写坏了：退 3，不把它读成「没有预案」——那会把红判词读成绿。
err="$(env COGNEVA_DB_ROLE_ROWS='cog_app|f|f|f|f|0' COGNEVA_DB_ROLE_WORKLOAD_ROLES='cogneva=cog_app' \
  COGNEVA_DB_ROLE_EXEMPT='cogneva-backup-drill' bash "$PRODUCER" 2>&1 >/dev/null)"; rc=$?
ck_rc "预案行不是 workload=role ⇒ 退 3" "$rc" 3
ck_not "不印任何序列" "$err" "cogneva_db_role_measured"

# 工作负载点名一个 `pg_roles` 里没有的角色：读不出来，不是「没有超权角色」。
err="$(run_err 'app_ro|f|f|f|f|1' 'cogneva=ghost_role')"; rc=$?
ck_rc "工作负载点名一个不存在的角色 ⇒ 退 3" "$rc" 3
ck_has "点名那个角色" "$err" "ghost_role"
ck_not "不印任何序列" "$err" "cogneva_db_role_measured"

# 角色行少一列：解析不了就退 3，不把它读成一个权限为空的角色。
err="$(run_err 'app_ro|f|f|f' 'cogneva=app_ro')"; rc=$?
ck_rc "角色行字段数不对 ⇒ 退 3" "$rc" 3
ck_not "不印任何序列" "$err" "cogneva_db_role_measured"

# 库里的数不是数：同样退 3。
err="$(run_err 'app_ro|f|f|f|f|many' 'cogneva=app_ro')"; rc=$?
ck_rc "属主库数不是数字 ⇒ 退 3" "$rc" 3

# 现网 DSN 的值不是字面量（`valueFrom`）：读不到角色 ⇒ 退 3，不许跳过它让分母变小。
# 这一格必须走真 kubectl 分支（注入路径只替输入，替不出「值不是字面量」这个形状），
# 所以拿一个假 kubectl 顶上去：它只回答「工作负载 JSON」与「角色行」两个问题。
fake_bin="$TMPD/bin"
mkdir -p "$fake_bin"
cat >"$fake_bin/kubectl" <<'SH'
#!/usr/bin/env bash
case "$*" in
  *"get deploy"*) cat "$FAKE_WORKLOADS" ;;
  *) printf 'app_ro|f|f|f|f|1\n' ;;
esac
SH
chmod +x "$fake_bin/kubectl"
printf '%s' '{"items":[{"metadata":{"name":"w"},"spec":{"template":{"spec":{"containers":[{"env":[{"name":"COGNEVA_DATABASE_URL","valueFrom":{"secretKeyRef":{"name":"s","key":"k"}}}]}]}}}}]}' >"$TMPD/workloads.json"
err="$(env -u COGNEVA_DB_ROLE_ROWS -u COGNEVA_DB_ROLE_WORKLOAD_ROLES \
  PATH="$fake_bin:$PATH" COGNEVA_KUBECTL=kubectl COGNEVA_KUBECTL_SUDO=0 FAKE_WORKLOADS="$TMPD/workloads.json" \
  bash "$PRODUCER" 2>&1 >/dev/null)"; rc=$?
ck_rc "DSN 不是字面量 ⇒ 退 3" "$rc" 3
ck_has "说出是哪个工作负载" "$err" "without a literal value"
ck_not "不印任何序列" "$err" "cogneva_db_role_measured"

# 没有任何工作负载声明 DSN：分母 0，判词 0，绿——但那一格说的是「这一拍什么也没说明」。
out="$(run 'app_ro|f|f|f|f|1' '')"; rc=$?
ck_rc "没有工作负载 ⇒ 绿" "$rc" 0
ck "分母是 0" "$(val "$out" cogneva_db_role_workload_roles)" 0
ck "读到了一大格" "$(val "$out" cogneva_db_role_measured)" 1

# 文本暴露格式：同一批数，形状不同。
out="$(env COGNEVA_DB_ROLE_ROWS='app_ro|f|f|f|f|1' COGNEVA_DB_ROLE_WORKLOAD_ROLES='cogneva=app_ro' \
  bash "$PRODUCER" --prometheus 2>/dev/null)"
ck_has "prometheus 模式印出序列名与值" "$out" "cogneva_db_role_measured 1"
ck_not "prometheus 模式不用 key=value 的形状" "$out" "cogneva_db_role_measured=1"

# 用法不对：退 2，不误当成红或读不到。
bash "$PRODUCER" --nonsense >/dev/null 2>&1
ck_rc "未知参数 ⇒ 退 2" "$?" 2

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
