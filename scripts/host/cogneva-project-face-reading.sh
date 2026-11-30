#!/usr/bin/env bash
# reading: producer=project_face
# reading: series=cogneva_project_face_tasks,cogneva_project_face_tasks_with_parent,cogneva_project_face_tasks_with_acceptance,cogneva_project_face_tasks_with_plan,cogneva_project_face_projects,cogneva_project_face_governance_workspace_rows,cogneva_project_face_face_rows,cogneva_project_face_measured,cogneva_project_face_tasks_sharing_a_project
# reading: note=项目管理面·**范围结构被用起来没有**：四个读面（WBS / 看板 / 甘特 / 挣值）写得很细，但此前没有一条常驻读数量过「这些数被谁改过」，于是一个面可以看起来完整、而整片数据停在它第一次被写进来的样子——2026-10-27 晚上补了两格，起因是这条读数当晚被读错过两次。第一次：「一个项目平均一个任务 ⇒ goal_id 没被当成 WBS 的根用过」——差一点被当成误判推翻，因为按 `task_type.custom` 是否存在去分类会数出 3943 行「带 custom」，看着像几乎全是治理文档；那个分类是错的，真正的 DAG 任务也带 `task_type.custom`，那只是活的种类。按工作区分才对：`default` 3879 行是真任务，`__governance__` 80 行才是面节点与治理文档。于是原来那句是对的——把 `default` 按种类分开数，`change_ledger` 2419 行 2419 个 goal、`self_signal` 1314 行 1314 个 goal，一类一比一，没有一类是两个任务共用一个根，范围树确实是平的。第二次读错就是上面那个只看 `custom` 不看 `workspace_id` 的读法。所以后面两格（`governance_workspace_rows` / `face_rows`）是前五格的分母说明书：前者回答「不在 DAG 工作区里的有多少」，后者回答「里面节点有多少」，让下一个人不必再靠猜来判断分母装的是什么。读库不读接口：`/api/v1/projects` 要凭据，而它的每一格都是 `cog_dag_tasks`（`parent_task_id` / `acceptance` / `goal_id` 都在 `task` 这个 JSONB 里，不在列上）与 `task_plan` 的直接投影。五个数在同一条语句里取，比例才落在同一拍；库读不回来退 3、一条序列都不印（「这套部署还没建过项目」＝五个真 0，那是答案不是故障）。五条都不标判词：它们量的是「用得多不多」，不是「坏没坏」，红了没有既定动作，标进判词只会把分母撑大　第八格 `tasks_sharing_a_project` 是 2026-10-27 深夜补的：前七格量出「树是平的」，这一格量「平到什么程度、以及修法有没有生效」——它量的是和别的任务共用一个 goal 的行数，当晚实读 7。平的原因是交接出去的活在生产者侧一任务一 goal（变更账 2419 行、信号 1314 行各自一一对应），修法按 scope／触发条件给 goal，读数应当从 7 涨到几千；`projects` 那一格不会动，因为存量行的 goal 不改。
# 项目管理面：**范围结构在这套数据里被用起来没有**。
#
# 为什么需要这一格：项目面此前一条常驻读数都没有。四个读面写得很细（出处、未排期、
# 归因缺口都点得出来），但没有人量过「这些数被谁改过」。于是一个面可以看起来完整、
# 同时整片数据都停在它第一次被写进来的样子。
#
# 这一格量八件事，前五件回答「有没有人在用这条路」，接着两件回答「分母里装的是什么」，
# 最后一件回答「一个项目里现在装得下几个任务」：
#   tasks            行数（分母）
#   tasks_with_parent  有父节点的行：范围树被拆过没有
#   tasks_with_acceptance 有验收标准的行：「做完」有判据的活有多少
#   tasks_with_plan  有计划基线的行：排过期没有
#   projects         不同的 goal 根个数
#   governance_workspace_rows  `__governance__` 那个工作区里的行：面节点与治理文档
#   face_rows        带 `face_id` 的行：面节点
#   tasks_sharing_a_project  和别的任务共用一个 goal 的行
#
# 最后一格是 2026-10-27 深夜补的。前七格把「树是平的」量清楚了，但平是有原因的：交接出去
# 的活（变更账、信号）每次只提交一个任务，而目标路径在任务没带 goal 时给它铸一个新 id，
# 于是一任务一项目。那两种活 2419 + 1314 行就是 2419 + 1314 个项目。修法在生产者侧
# （按 scope／触发条件给 goal），这一格是修法的读数：它现在是 7，修法生效后应当涨到
# 几千。`projects` 这一格不会动——存量行的 goal 不会改，只有新提交的活才会落到一起。
#
# 后两格是 2026-10-27 晚上补的，因为前五格在那一天被读错过两次。
#
# 第一次读错是「一个项目平均一个任务 ⇒ goal_id 没被当成 WBS 的根用过」——差一点被当成
# 误判推翻：按 `task_type.custom` 是否存在去分类，数出来 3943 行「带 custom」，于是有人说
# 分母里几乎全是治理文档、这张表根本没有任务。**那个分类是错的**：真正的 DAG 任务也带
# `task_type.custom`，那只是活的种类（`self_signal` / `change_ledger` / `change_rework` …），
# 不是「够不够格算任务」。按工作区分才对得上：`cog_dag_tasks` 里 `default` 3879 行是真任务，
# `__governance__` 80 行才是面节点与治理文档。
#
# 于是前五格原来那句话是对的：`default` 工作区 3879 个任务散在 3832 个 goal 上——按种类分开
# 数，`change_ledger` 2419 行 2419 个 goal、`self_signal` 1314 行 1314 个 goal，一类一比一，
# 没有一类是两个任务共用一个根。范围树确实是平的。
#
# 补这两格是因为第二次读错：有人只看 `task_type.custom`、没看 `workspace_id`，就把整个分母
# 判成了治理文档。一格写「不在 DAG 工作区里的有多少」，是让这种读法下一次能当场自证是错的。
# 为什么读库而不是读接口：`/api/v1/projects` 要凭据，宿主侧拿不到；而它的每一格都是
# `cog_dag_tasks` 与 `task_plan` 的直接投影，读库与读接口看到的是同一份字节。
#
# 三个 0 不许混成一句：
#   库读不回来 ⇒ 一条序列都不印，退 3；
#   库读回来了但 0 行 ⇒ 印真的 0，那是一个答案（这套部署确实还没建过项目）。
#
# 用法：
#   bash scripts/host/cogneva-project-face-reading.sh                 # key=value 多行
#   bash scripts/host/cogneva-project-face-reading.sh --prometheus    # 文本暴露格式
# 退出码：0 读到 / 2 用法不对 / 3 读不到。
#
# 注入（只替掉「从哪儿读」，不替掉任何一条判据）：
#   COGNEVA_PROJECT_FACE_ROWS  八个数，
#                              `tasks|with_parent|with_acceptance|with_plan|projects|governance|face|sharing`
#                              （governance 是 `__governance__` 工作区的行数）
#                              （少一列或多一列都算读不到，见下）
set -uo pipefail

case "${1:-}" in
  ""|--key-value|--prometheus) ;;
  *)
    echo "usage: $0 [--key-value|--prometheus]" >&2
    exit 2
    ;;
esac
mode="${1:---key-value}"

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
  printf 'project-face reading: %s\n' "$*" >&2
  exit 3
}

# 一条语句取七个数：同一次快照，七个数才互相对得上。分几条查会让「有父节点的行」
# 与「总行数」落在两个瞬间，比例就不再是这一拍的。
#
# `acceptance` 存的是 JSON 数组：只有真的是数组且非空才算「有验收标准」。存成别的
# 形状（null、字符串、空数组）都不算——那是「这一列没写」，不是「写了但为空」。
read_rows() {
  if [ -n "${COGNEVA_PROJECT_FACE_ROWS+x}" ]; then
    printf '%s\n' "$COGNEVA_PROJECT_FACE_ROWS"
    return 0
  fi
  # 三个字段都在 `task` 这个 JSONB 里，不在列上：`cog_dag_tasks` 的列只有
  # workspace_id / task_id / status / face_id / owner_unit 这几样。号错位（把 JSON
  # 路径当成列名）时 psql 报错、这格退 3——不会印出一片 0 冒充「树是平的」。
  # 正本换了地方：定义在 `task_defined`（一处一版，取每件活最新一版），父指针、
  # 验收与目标是列；面名与其余入参在 `input` 这个 JSON 里。`cog_dag_tasks` 已经在
  # 迁移里改名，旧名在现网不存在——查它会整格退 3（2026-11-27 现场实测）。
  local sql
  sql="
    -- 每件活取最新一版：走 (task_id, rev DESC) 那个索引做 842 次点查，而不是把
    -- 三万八千行整表排序一遍——后者在拍里并发读的时候会撞上 30 秒的拍长（2026-11-27
    -- 现场：project_face 被读成 capped）。
    with ids as (select distinct task_id from task_defined),
    tasks as (
      select i.task_id, d.workspace_id, d.input::jsonb as input,
             d.goal_id, d.parent_task_id, d.acceptance
        from ids i
        join lateral (
          select * from task_defined d
           where d.task_id = i.task_id
           order by d.rev desc limit 1
        ) d on true
    )
    select count(*),
           count(*) filter (where nullif(parent_task_id,'') is not null),
           count(*) filter (where cardinality(acceptance) > 0),
           (select count(*) from task_plan),
           count(distinct nullif(goal_id,''))
             + case when count(*) filter (where nullif(goal_id,'') is null) > 0
                    then 1 else 0 end,
           count(*) filter (where workspace_id = '__governance__'),
           -- 面名优先读它自己的列（迁移 130 起面节点行会写 `face_id`）；列还空着的那段
             -- 过渡期回落到 `input` 的文本——列一填上，这条回落就永远不命中。
           count(*) filter (where coalesce(nullif(face_id,''), nullif((input::jsonb)->>'face','')) is not null),
           (select coalesce(sum(sharing), 0)
              from (select count(*) as sharing
                      from tasks
                     where nullif(goal_id,'') is not null
                     group by goal_id
                    having count(*) > 1) grouped)
      from tasks;"
  # 凭据用容器内环境变量取，不写死在命令行上：进程表是全局可读的。
  kube -n "$NS" exec postgres-0 -c postgres -- \
    sh -c 'psql -U "$POSTGRES_USER" -d "${POSTGRES_DB:-cogneva}" -A -F"|" -t -c "$1"' \
    sh "$sql" 2>"$work/err"
}

if ! rows="$(read_rows)"; then
  unreadable "$(head -1 "$work/err" 2>/dev/null || echo 'psql failed')"
fi
rows="$(printf '%s' "$rows" | tr -d '[:space:]')"
[ -n "$rows" ] || unreadable "the query returned nothing at all"

IFS='|' read -r tasks with_parent with_acceptance with_plan projects governance face sharing <<EOF
$rows
EOF

# 少一列就说明这条语句与这个读数的约定已经分家了。这时候印出来的任何数都是
# 半张表拼出来的，宁可说读不到。
for v in "$tasks" "$with_parent" "$with_acceptance" "$with_plan" "$projects" "$governance" "$face" "$sharing"; do
  case "${v:-}" in
    ''|*[!0-9]*) unreadable "the query answered '$rows', which is not eight integers" ;;
  esac
done

if [ "$mode" = "--prometheus" ]; then
  cat <<PROM
cogneva_project_face_tasks $tasks
cogneva_project_face_tasks_with_parent $with_parent
cogneva_project_face_tasks_with_acceptance $with_acceptance
cogneva_project_face_tasks_with_plan $with_plan
cogneva_project_face_projects $projects
cogneva_project_face_governance_workspace_rows $governance
cogneva_project_face_face_rows $face
cogneva_project_face_tasks_sharing_a_project $sharing
cogneva_project_face_measured 1
PROM
  exit 0
fi

# 人读的那一版：比例跟着数一起给，因为「37」这个数离开分母什么也不说。
share() { # $1 = part, $2 = whole
  if [ "$2" -eq 0 ]; then echo "n/a"; else
    awk -v a="$1" -v b="$2" 'BEGIN { printf "%.1f%%", (a / b) * 100 }'
  fi
}
# 每一行都写成 `key=value (比例)`：人读的一版也要能被 grep 出单个格子，
# 否则「树被拆开多少」只能靠人眼从对齐的空格里数出来，读数就接不进别的门。
printf 'project face: tasks=%s projects=%s\n' "$tasks" "$projects"
printf '  governance_workspace_rows=%s face_rows=%s\n' "$governance" "$face"
printf '  with_parent=%s (%s)\n' "$with_parent" "$(share "$with_parent" "$tasks")"
printf '  with_acceptance=%s (%s)\n' "$with_acceptance" "$(share "$with_acceptance" "$tasks")"
printf '  with_plan=%s (%s)\n' "$with_plan" "$(share "$with_plan" "$tasks")"
printf '  tasks_sharing_a_project=%s (%s)\n' "$sharing" "$(share "$sharing" "$tasks")"
