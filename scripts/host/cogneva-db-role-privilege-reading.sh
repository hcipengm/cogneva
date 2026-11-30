#!/usr/bin/env bash
# reading: producer=db_role_privilege
# reading: series=cogneva_db_role_measured,cogneva_db_role_workload_roles,cogneva_db_role_workload_roles_superuser,cogneva_db_role_workload_roles_superuser_planned,cogneva_db_role_workload_roles_superuser_unplanned,cogneva_db_role_superusers,cogneva_db_role_owned_databases,cogneva_db_role_exempt_stale,cogneva_db_role_over_privileged=error,cogneva_db_role_planned_superuser=conditional:cogneva_db_role_workload_roles_superuser_planned
# reading: note=数据库角色权限面·每个工作负载连库用的那个角色**是不是超权**：带 `rolsuper=t` 的角色（这台实例上是 bootstrap 的 `cog_user`，那个位收不掉）拿到的是整台实例，不是这几个库的读写（`COPY … FROM PROGRAM`、任意库、`pg_read_file`）。这一格读三件事：`workload_roles`＝从现网工作负载的 `COGNEVA_DATABASE_URL` 里解析出的角色数、`workload_roles_superuser`＝其中超权的那些、`owned_databases`＝这些角色仍是属主的库数（换角色不会顺带搬走属主身份，别把「不在清单里了」读成「不再是属主」）。**判词在没有预案修饰的那一格**：`workload_roles_superuser_unplanned`，非 0 即红——`workload_roles_superuser` 只是事实（今天一条预案也没有：备份演练在 2026-11-02 移到自带的 `cog_backup` 上，那之后没有任何工作负载该连超权角色），拿事实当判词会让这一格在旁角色超权时也红、红久了就没人看。分母一起印：`workload_roles` 为 0 时「没有超权角色」什么也不说明——一个 DSN 都没读到时它是 0。读不到另算：PG 不通、工作负载 JSON 解析不了 ⇒ 一条序列都不印、退 3，避免「没有超权」与「读不出来」同形
#
# 可观测与告警面·**连库的那个角色到底能做什么**。
#
# 为什么需要这一格：权限是一件在树上看不见的事。清单里每个连接串都只是一个用户名，而
# `pg_roles.rolsuper` 才是它真正的能力边界——同一个名字在树上看不出是不是超权。业务侧
# 已经换到受限角色上了（2026-11-02 起连备份演练都用自己的 `cog_backup`），但**那件事
# 只有读现网才成立**：清单可以改回去、新加的工作负载可以照抄旧 DSN。这一格回答的是
# **现在跑着的每个工作负载用哪个角色、那个角色还是不是超权**。没有它，答案只能靠人
# `psql` 现场敲，而换角色前后恰好是两个不同的答案。
#
# 超权位本身收不掉：`cog_user` 是 initdb 建出来的 bootstrap 角色，PostgreSQL 16 不许
# 任何人把它改成 NOSUPERUSER。所以这一格不判「这台实例有没有超权角色」（永远有，见
# `superusers` 那一格＝事实），只判「有没有工作负载在连它」。
#
# 判什么：
#   - 角色名字从**现网工作负载的 env** 里读，不是从 values 或树上的清单一字不差地抄：
#     「chart 说要换」与「Pod 真的用上了」是两件事，这一格要判的是后者。
#   - 超权只看 `rolsuper`。`createdb` / `createrole` / `bypassrls` 一起印出来当事实，
#     不进判词：它们各自严重，但「一条 SQL 能读整台实例」这件事由 `rolsuper` 独自决定，
#     把三个都算进判词会让这一格在演练那个带 CREATEDB 的角色上红，而那一格是设计。
#   - 属主的库数单独一格：它是「这个角色除了连接之外还是谁的东西」的读数。受限角色
#     一般不是任何库的属主（今天 `owned_databases=0`），而 `cog_user` 是那 4 个库的属主；
#     换角色不会顺带搬走属主身份，别把它读成「它已经不是属主了」，下次建库/建扩展时被打脸。
#   - 今天**一条预案也没有**，而这是一条结论不是一处遗漏：备份演练曾经是那个「按设计要
#     超权」的例外（它在实例上 `CREATE DATABASE` 一个一次性库，业务角色没有 CREATEDB），
#     2026-11-02 起它有自己那个只带 CREATEDB 的角色 `cog_backup`——恢复在没有超权位时按
#     外键依赖顺序装载、检查开着，演练要的另外两样（读全部表、写自己那一行结论）各有一条
#     GRANT。所以「有工作负载连着超权角色」不再有正当形态，一律是 `unplanned`。
#     预案机制还在（`COGNEVA_DB_ROLE_EXEMPT`），留给下一个真的需要它的腿：判词要能分开
#     「按设计的」与「忘了换的」，否则红着的判据与「还没做」同形，做完了也读不出来。
#   - 预案点到一个现网没有的工作负载、或点到的角色与现网用的不一致 ⇒ 这条预案已经不在
#     掌事（工作负载改名了、角色换了），印 `exempt_stale=1` 并具名说出来。**它不进判词**：
#     预案失效只会让这一格更严（那一条腿原样落进 unplanned 里红），而拿它判红会让人
#     去查一条根本没发生的权限事故。
#
# 用法：
#   bash scripts/host/cogneva-db-role-privilege-reading.sh                # key=value 多行
#   bash scripts/host/cogneva-db-role-privilege-reading.sh --prometheus   # 文本暴露格式
# 退出码：0 绿（没有一个业务角色是超权）/ 1 红（有）/ 2 用法不对 / 3 读不到。
#
# 注入（只替掉「从哪儿读」，不替任何一条判据）：
#   COGNEVA_DB_ROLE_ROWS             角色行，每行
#                                    `rolname|rolsuper|rolcreatedb|rolcreaterole|rolbypassrls|owned_databases`
#   COGNEVA_DB_ROLE_WORKLOAD_ROLES   工作负载与它连库用的角色，每行 `workload=role`
#   COGNEVA_DB_ROLE_EXEMPT           预案：按设计与业务不同的那几条腿，每行 `workload=role`
#                                    （设成空串＝一条预案也没有，不是「用默认值」）
set -uo pipefail

# 今天一条预案也没有，而且这是一条结论不是一处遗漏：最后一条「按设计要超权」的腿
# ——备份演练——在 2026-11-02 换到了它自己的受限角色 `cog_backup`（只带 CREATEDB，
# 外加读全部表与写 `backup_drills` 各一条 GRANT）。恢复本身从来不要求超权位：没有它时
# 按外键依赖顺序装载、检查开着。所以「有工作负载连着超权角色」不再有正当形态。
# 机制留着（`COGNEVA_DB_ROLE_EXEMPT`）给下一个真的需要它的腿：判词要能分开「按设计的」
# 与「忘了换的」，否则这一格在降权做完了之后仍然红，并由此变成一条没人看的常红告警。
DB_ROLE_EXEMPT_DEFAULT=''

case "${1:-}" in
  ""|--key-value|--prometheus) ;;
  *)
    echo "usage: $0 [--key-value|--prometheus]" >&2
    exit 2
    ;;
esac

NS="${COGNEVA_NS:-cogneva}"
kubectl_bin="${COGNEVA_KUBECTL:-kubectl}"

kubectl_sudo="${COGNEVA_KUBECTL_SUDO:-}"
if [ -z "$kubectl_sudo" ]; then
  if sudo -n true 2>/dev/null; then kubectl_sudo=1; else kubectl_sudo=0; fi
fi
kube() {
  if [ "$kubectl_sudo" = 1 ]; then sudo -n "$kubectl_bin" "$@"; else "$kubectl_bin" "$@"; fi
}

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

unreadable() {
  printf 'db-role-privilege reading: %s\n' "$*" >&2
  exit 3
}

# 角色表：与判词无关的列也取回来，印出来当事实。`pg_%` 是内置角色，不参与判词。
# 查询走 `-c`，不走 `-f -`：`kubectl exec` 只有带 `-i` 才转发 stdin，不带时 psql 读到空，
# 而空结果看起来就像「这台实例上没有任何角色」——那一态会被判成「没有超权角色」。
if [ -n "${COGNEVA_DB_ROLE_ROWS+x}" ]; then
  printf '%s\n' "$COGNEVA_DB_ROLE_ROWS" >"$work/roles.txt"
else
  kube -n "$NS" exec postgres-0 -- psql -U cog_user -d cogneva -A -F'|' -t -c \
    "select r.rolname, r.rolsuper, r.rolcreatedb, r.rolcreaterole, r.rolbypassrls,
            (select count(*) from pg_database d where d.datdba = r.oid)
       from pg_roles r
      where r.rolname not like 'pg\\_%'
      order by r.rolname;" >"$work/roles.txt" 2>"$work/err" ||
    unreadable "cannot read pg_roles: $(head -1 "$work/err" 2>/dev/null)"
fi

# 工作负载用哪个角色：从现网 env 里解析，不从 values 或静态清单里抄。
if [ -n "${COGNEVA_DB_ROLE_WORKLOAD_ROLES+x}" ]; then
  printf '%s\n' "$COGNEVA_DB_ROLE_WORKLOAD_ROLES" >"$work/workloads.txt"
else
  kube -n "$NS" get deploy,statefulset,cronjob -o json >"$work/workloads.json" 2>"$work/err" ||
    unreadable "cannot read the workloads: $(head -1 "$work/err" 2>/dev/null)"
  python3 -I - "$work/workloads.json" >"$work/workloads.txt" 2>"$work/err" <<'PY'
import json, sys, urllib.parse

try:
    doc = json.load(open(sys.argv[1], encoding="utf-8"))
except Exception as e:  # noqa: BLE001 - any parse failure is "cannot read"
    print("cannot parse the workloads JSON: %s" % e, file=sys.stderr)
    sys.exit(3)

for item in doc.get("items", []):
    name = item.get("metadata", {}).get("name", "")
    spec = item.get("spec", {})
    template = (spec.get("template") or {}).get("spec") or spec.get("jobTemplate", {}).get("spec", {}).get("template", {}).get("spec") or {}
    for container in template.get("containers", []) or []:
        for env in container.get("env", []) or []:
            if env.get("name") != "COGNEVA_DATABASE_URL":
                continue
            value = env.get("value") or ""
            user = urllib.parse.urlparse(value).username
            if not value:
                # 值的来源不是字面量（`valueFrom`）。读不到角色就不知道它是不是超权，
                # 而「跳过它」会让分母少一格、判词跟着变绿——那是把读不到当成没超权。
                print("workload %s sets COGNEVA_DATABASE_URL without a literal value, so the "
                      "role it connects as cannot be read here" % name, file=sys.stderr)
                sys.exit(3)
            if not user:
                print("workload %s has a COGNEVA_DATABASE_URL with no user part: %r"
                      % (name, value), file=sys.stderr)
                sys.exit(3)
            print("%s=%s" % (name, user))
PY
  parse_rc=$?
  if [ "$parse_rc" -ne 0 ]; then
    unreadable "cannot parse the workloads: $(head -1 "$work/err" 2>/dev/null)"
  fi
fi

# 空工作负载表是合法答案（这一版没有任何工作负载声明 DSN），与读失败不同形；此时分母 0，
# 判词也是 0，而分母为 0 就是「这一格什么也没说明」的那一态，读的人要先看它。
mode_arg="${1:-}"
mode_arg="${mode_arg#--}"
printf '%s\n' "${COGNEVA_DB_ROLE_EXEMPT-$DB_ROLE_EXEMPT_DEFAULT}" >"$work/exempt.txt"
python3 -I - "$work/roles.txt" "$work/workloads.txt" "$work/exempt.txt" "$mode_arg" <<'PY'
import sys

roles_path, workloads_path, exempt_path = sys.argv[1], sys.argv[2], sys.argv[3]
mode = sys.argv[4]

def unread(what):
    print("db-role-privilege reading: " + what, file=sys.stderr)
    sys.exit(3)

def truth(value):
    return value.strip().lower() in ("t", "true", "1", "yes")

roles = {}
for line in open(roles_path, encoding="utf-8", errors="replace"):
    line = line.rstrip("\n")
    if not line.strip():
        continue
    fields = line.split("|")
    if len(fields) != 6:
        unread("a role row does not have six columns: %r" % line)
    name = fields[0].strip()
    if not name:
        unread("a role row has an empty name: %r" % line)
    try:
        owned = int(fields[5].strip())
    except ValueError:
        unread("a role row's database count is not a number: %r" % line)
    roles[name] = {
        "super": truth(fields[1]),
        "createdb": truth(fields[2]),
        "createrole": truth(fields[3]),
        "bypassrls": truth(fields[4]),
        "owned": owned,
    }

workload_roles = {}
for line in open(workloads_path, encoding="utf-8", errors="replace"):
    line = line.rstrip("\n")
    if not line.strip():
        continue
    if "=" not in line:
        unread("a workload row is not workload=role: %r" % line)
    workload, role = line.split("=", 1)
    workload, role = workload.strip(), role.strip()
    if not workload or not role:
        unread("a workload row has an empty side: %r" % line)
    workload_roles.setdefault(workload, role)

# 一个工作负载点名的角色不在 `pg_roles` 里，是「工作负载会连不上」，不是权限判词；
# 但把它读成 0 会让它悄悄从分母里掉出去，所以具名退 3。
missing = sorted({r for r in workload_roles.values() if r not in roles})
if missing:
    unread("the workloads name roles that are not in pg_roles: " + ", ".join(missing))

# 预案：按设计要超权的那几条腿。一条也没设就是空表，不是「用默认值」。
exempt = {}
stale = []
for line in open(exempt_path, encoding="utf-8", errors="replace"):
    line = line.rstrip("\n")
    if not line.strip():
        continue
    if "=" not in line:
        unread("an exempt row is not workload=role: %r" % line)
    workload, role = line.split("=", 1)
    workload, role = workload.strip(), role.strip()
    if not workload or not role:
        unread("an exempt row has an empty side: %r" % line)
    if workload not in workload_roles:
        stale.append("%s (no such workload)" % workload)
        continue
    if workload_roles[workload] != role:
        stale.append("%s (runs %s, the plan says %s)" % (workload, workload_roles[workload], role))
        continue
    exempt[workload] = role

distinct = sorted(set(workload_roles.values()))
super_users = sorted(r for r in distinct if roles[r]["super"])
planned = sorted({r for r in exempt.values() if roles[r]["super"]})
unplanned = sorted(r for r in super_users if r not in planned)
owned = sum(roles[r]["owned"] for r in distinct)
all_super = sorted(r for r, p in roles.items() if p["super"])

for what in stale:
    print("db-role-privilege reading: exempt declaration no longer applies to %s" % what,
          file=sys.stderr)

series = [
    ("cogneva_db_role_measured", 1, {}),
    ("cogneva_db_role_workload_roles", len(distinct), {}),
    ("cogneva_db_role_workload_roles_superuser", len(super_users), {}),
    ("cogneva_db_role_workload_roles_superuser_planned", len(planned), {}),
    ("cogneva_db_role_workload_roles_superuser_unplanned", len(unplanned), {}),
    ("cogneva_db_role_superusers", len(all_super), {}),
    ("cogneva_db_role_owned_databases", owned, {}),
    ("cogneva_db_role_exempt_stale", len(stale), {}),
]
for role in planned:
    series.append(("cogneva_db_role_planned_superuser", 1, {"role": role}))
for role in unplanned:
    series.append(("cogneva_db_role_over_privileged", 1, {"role": role}))

def render(fmt):
    out = []
    for name, value, labels in series:
        if fmt == "prometheus":
            if labels:
                pairs = ",".join('%s="%s"' % (k, v) for k, v in sorted(labels.items()))
                out.append("%s{%s} %s" % (name, pairs, value))
            else:
                out.append("%s %s" % (name, value))
        else:
            if labels:
                pairs = ",".join("%s=%s" % (k, v) for k, v in sorted(labels.items()))
                out.append("%s{%s}=%s" % (name, pairs, value))
            else:
                out.append("%s=%s" % (name, value))
    return "\n".join(out)

print(render(mode))

# 判词只看「工作负载真的在用的、没有预案认领的超权角色」。行级事实（createdb 等）、
# 全库超权角色数、按设计要超权的那条腿都在序列里，读的人要看得见，但它们不进判词：
# 判词一旦收进「任何超权角色」，就会在业务侧已经干净之后继续红在一条无关的系统角色上；
# 判词一旦收进「工作负载用的任何一个超权角色」，就会红在演练那条按设计超权的腿上——
# 而那一红永远不会消失，等于把这一格变成一条常红告警。
sys.exit(1 if unplanned else 0)
PY
