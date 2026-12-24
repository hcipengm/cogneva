#!/usr/bin/env bash
# 「集群拓扑」读面的消费者门禁。
#
# `/api/v1/cluster/topology` 的成品不是那份 JSON，是**有人打开就能从集群点到
# 节点、再点到 Pod 和容器**的那一屏。这一面坏起来没有症状：路由在、数据全、
# 组件也在，只是它把话说错了。实测错过的四种：
#   1. 节点读失败（权限不够）时，节点列表是空的，而 Pod 全都写着自己在哪台机器上——
#      旧写法把它们一次性塞进「没有落在任何节点上的 Pod」，整屏假话；
#   2. Job 跑完了是 Succeeded，旧写法按「不是 Running 就是红点」，十几个完成的 Job
#      把真正 Failed 的那两个淹掉；
#   3. Pod 行不显示命名空间，读的人以为这一屏是整台集群（它其实只读一个命名空间）；
#   4. 集群那一行的名字是接口占位 `in-cluster`；
#   5. 拓扑接口给的是一个集群数组，而读面把 `clusters[0]` 当成整个列表——接上第二个
#      集群那天，它在屏上不存在，而没有一处会因此变红：一个只画了一半机器的读面，
#      看起来和一张完整的读面一模一样。
#
# 判据：
#   1. `client.ts` 声明 `/api/v1/cluster/topology` 并导出 `getClusterTopology`；
#   2. 从 `main.tsx` 可达的源码里有一处调用它，且有一格渲染出来的组件用得上；
#   3. 那一屏渲染了 `unplaced`（节点没读到的那一栏）——不渲染它，这些 Pod 就等于
#      从屏上消失；
#   4. 那一屏显示每个 Pod 的命名空间；
#   5. 那一屏按阶段判颜色，且 `Succeeded` 被单独判过（不是「非 Running 即红」）；
#   6. 完成的与失败的分开数；
#   7. 服务端 `place_pods` 真的把「写着在节点上、但没匹配到节点」的 Pod 放进
#      `unplaced`，且有一条按名字守这件事的测试；
#   8. 集群列表被遍历过（`clusters.map`），且没有任何一处把整份列表折成第一个；
#   9. 没有把卷 / 挂载 / 事件画成容器的下一级——箭头链是在断言包含关系，而这三样
#      不是容器的下级（卷定义在 Pod 上，容器只是挂进来；事件是独立对象，按
#      `involvedObject` 关联）；
#   10. 服务端量到的进程数（kubelet `process_stats`）在屏上出现过——量到不显示，
#      这个数就只是 JSON 里的一格，没有一处会红，也没有一个人看得见。
#
#   11. 容器自报的进程表要显示出名字——那一份是容器自己推上来的 `/proc`，它答的是
#       「这个容器里跑着什么」，只显示 Pod 级的计数等于把它收下又扔掉。
#
#   12. 资源页顶部也挂这棵树。资源这一面回答的是「这些东西分别占了什么」，而最自然的
#       读法是从最大的包含关系往下读；只在观测面的拓扑板里的话，打开「资源」的人看到
#       的是一堆数，而不知道这些数说的是谁。两处必须是同一个组件、同一份读数——
#       各画一份的那天，同一台节点的 CPU 会在两页上给出两个数。
#
#   13. 没量到的用量不许印成 0。服务端没有样本时发的是 `null`（cluster.rs 里那句
#       「没有样不是 0 毫核」），读面写成 `formatBytes(memory_used_bytes ?? 0)`
#       就把「这一拍没量到」印成「用了 0」——一个要去查采集器的容器，与一个真
#       闲着没吃内存的容器在屏上同形，而两件事该做的动作相反。
#
# 用法：bash deploy/scripts/check-web-topology-panel.sh [仓库根目录]
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
[ "${1:-}" = "" ] || ROOT="$1"
cd "$ROOT"

command -v python3 >/dev/null || { echo "缺少依赖：python3" >&2; exit 2; }
python3 - "$ROOT" <<'PYEOF'
import os, re, sys

ROOT = sys.argv[1]
WEB = os.path.join(ROOT, "web/src")
CLIENT = "api/client.ts"
ENTRY = "main.tsx"
ROUTE = "/api/v1/cluster/topology"
FETCHER = "getClusterTopology"
SERVER = "crates/cog-gateway/src/cluster.rs"
SERVER_TEST = "a_pod_on_a_node_that_was_not_read_is_not_called_unscheduled"

if not os.path.isdir(WEB):
    sys.exit(f"读不到前端源码目录：{WEB}")

client = os.path.join(WEB, CLIENT)
if not os.path.isfile(client):
    sys.exit(f"读不到 {CLIENT}——没有它，「谁在读这条路由」无从问起")
client_src = open(client, encoding="utf-8").read()

# ── 1. 读面来源：同源派生投影 `state@cursor(cluster_console).topology` 是唯一读法 ──
PROJECTION_MODE = False
for root, _dirs, names in os.walk(WEB):
    for name in names:
        if name.endswith((".ts", ".tsx")):
            if "page.topology" in open(os.path.join(root, name), encoding="utf-8").read():
                PROJECTION_MODE = True
if not PROJECTION_MODE:
    if ROUTE not in client_src:
        sys.exit(f"{CLIENT} 里没有 {ROUTE}：前端这一侧没有声明拓扑读取")
    if not re.search(rf"export\s+(?:async\s+)?function\s+{FETCHER}\b", client_src):
        sys.exit(f"{CLIENT} 没有导出 {FETCHER}：路径在了，但没有人能取它")

# ── import 图 ──
IMPORT = re.compile(r"""^\s*(?:import|export)\b[^'"]*?from\s+['"]([^'"]+)['"]""", re.M)
EXT = ("", ".ts", ".tsx", "/index.ts", "/index.tsx")


def read(rel):
    return open(os.path.join(WEB, rel), encoding="utf-8").read()


def resolve(rel, spec):
    base = spec[2:] if spec.startswith("@/") else os.path.normpath(os.path.join(os.path.dirname(rel), spec))
    for ext in EXT:
        if os.path.isfile(os.path.join(WEB, base + ext)):
            return base + ext
    return None


def reachable():
    if not os.path.isfile(os.path.join(WEB, ENTRY)):
        sys.exit(f"读不到入口 {ENTRY}——可达性无从算起")
    seen, queue = set(), [ENTRY]
    while queue:
        rel = queue.pop()
        if rel in seen:
            continue
        seen.add(rel)
        for spec in IMPORT.findall(read(rel)):
            target = resolve(rel, spec)
            if target and target not in seen:
                queue.append(target)
    return seen


graph = reachable()


def direct_imports(rel):
    out = set()
    for spec in IMPORT.findall(read(rel)):
        target = resolve(rel, spec)
        if target and target in graph:
            out.add(target)
    return out


def imported_by(src_chain, dst):
    seen, queue = set(), list(src_chain)
    while queue:
        rel = queue.pop()
        if rel in seen:
            continue
        seen.add(rel)
        if rel == dst:
            return True
        queue.extend(direct_imports(rel))
    return False


screens = [
    (rel, name)
    for rel in sorted(graph)
    for name in re.findall(r"export\s+function\s+([A-Z]\w+)\s*\(", read(rel))
    if any(re.search(rf"<{name}[\s/>]", read(other)) for other in graph)
]

problems = []

# ── 2. 可达的调用点与渲染出来的读者 ──
# 这一面的取数函数是**交给 hook 的引用**（`useResource('…', getClusterTopology, …)`），
# 不是直接调用，所以判的是「import 之外出现过这个名字」，再要求它被一格渲染出来的
# 组件用上——只有 import 不算。
def uses_fetcher(src):
    stripped = IMPORT.sub("", src)
    return bool(re.search(rf"\b{FETCHER}\b", stripped))


if PROJECTION_MODE:
    callers = [
        rel for rel in sorted(graph) if rel != CLIENT and "page.topology" in read(rel)
    ]
    if not callers:
        sys.exit("从入口可达的源码里没有任何一处读 cluster_console.topology：投影没有活的消费者")
    readers = [s for s in screens if any(imported_by([s[0]], rel) for rel in callers)]
    if not readers:
        sys.exit(
            f"{', '.join(callers)}: 读了 cluster_console.topology，但可达图里没有一格渲染出来的组件用到它"
        )
else:
    callers = [rel for rel in sorted(graph) if rel != CLIENT and uses_fetcher(read(rel))]
    if not callers:
        sys.exit(
            f"从 {ENTRY} 可达的源码里没有任何一处调用 {FETCHER}："
            "这条路由没有活的消费者（死文件里的调用点不算，它不可达）"
        )

    readers = [s for s in screens if any(imported_by([s[0]], rel) for rel in callers)]
    if not readers:
        sys.exit(
            f"{', '.join(callers)}: 调用了 {FETCHER}，但可达图里没有一格渲染出来的组件用到它"
            "（只有 import、没有渲染不算读者）"
        )

screen_files = sorted({s[0] for s in readers} | set(callers))
shown = "".join(read(f) for f in screen_files)
where = ", ".join(screen_files)

# ── 3. 节点没读到的 Pod 有自己的一栏 ──
if "unplaced" not in shown:
    problems.append(
        f"{where}: 没有渲染 unplaced——节点列表读失败时，写着「在某台节点上」的 Pod "
        "会从屏上消失（或者被塞进「没有落在任何节点上」，那是一句假话）"
    )

# ── 4. 每个 Pod 的命名空间看得见 ──
if not re.search(r"\bpod\.namespace\b", shown):
    problems.append(
        f"{where}: Pod 行没有显示 pod.namespace——这一面只读一个命名空间，"
        "不写出来的那一屏会被读成整台集群"
    )

# ── 5. 阶段颜色把 Succeeded 单独判过 ──
phase_fn = re.search(r"function\s+phaseTone\s*\([^)]*\)[^{]*\{(.*?)\n\}", shown, re.S)
if not phase_fn:
    problems.append(
        f"{where}: 没有 phaseTone 这样的判色函数——按「不是 Running 就红」判，"
        "跑完的 Job 会被画成失败"
    )
elif "'Succeeded'" not in phase_fn.group(1) and '"Succeeded"' not in phase_fn.group(1):
    problems.append(
        f"{where}: 判色函数里没有单独判 Succeeded——完成的 Job 会被画成红点，"
        "真正的 Failed 就淹在里面"
    )
elif not re.search(r"\bphaseTone\s*\(", shown.split("function phaseTone")[1]):
    problems.append(f"{where}: phaseTone 定义了却没人调用——判色还是原来那一行")

# ── 6. 完成的与失败的分开数 ──
for field in ("finished", "failed"):
    if not re.search(rf"\b{field}\s*:", shown):
        problems.append(
            f"{where}: 没有把 {field} 单独数出来——「Pod N」把跑完的和正在跑的加在一起，"
            "读的人会以为有 N 个东西在跑"
        )

# ── 7. 服务端：节点没匹配上的 Pod 进 unplaced，并有测试守着 ──
server = os.path.join(ROOT, SERVER)
if not os.path.isfile(server):
    sys.exit(f"读不到 {SERVER}")
server_src = open(server, encoding="utf-8").read()
if not re.search(r"pub\s+unplaced:\s*Vec<PodView>", server_src):
    problems.append(f"{SERVER}: ClusterView 没有 unplaced 这一栏")
place = re.search(r"fn\s+place_pods\s*\(.*?\n\}", server_src, re.S)
if not place:
    problems.append(f"{SERVER}: 找不到 place_pods——本门问的那一段无从检查")
elif not re.search(r"unplaced\s*\.\s*push", place.group(0)):
    problems.append(
        f"{SERVER}: place_pods 没有把「写着在节点上、但没匹配到节点」的 Pod 放进 unplaced"
    )
if SERVER_TEST not in server_src:
    problems.append(
        f"{SERVER}: 没有测试 {SERVER_TEST}——这条分流可以被人改回去而不让任何东西红"
    )

# ── 8. 每个集群都要上屏：列表被遍历过，且没有人把它折成第一个 ──
# 「折成第一个」不是少画一个点，是把「还有几个集群」这件事整块抹掉：屏上照样有节点、
# 有 Pod、有事件，读者没有任何线索能看出自己看到的不是全部。
FIRST_ONLY = re.compile(r"data\s*\??\.clusters\s*\[\s*0\s*\]")
folders = []
mapped = False
for root, _dirs, names in os.walk(WEB):
    for name in names:
        if not name.endswith((".ts", ".tsx")):
            continue
        path = os.path.join(root, name)
        src = open(path, encoding="utf-8").read()
        if FIRST_ONLY.search(src):
            folders.append(os.path.relpath(path, WEB))
if folders:
    problems.append(
        f"{', '.join(folders)}: 把集群列表折成了第一个（`data.clusters[0]`）——"
        "接上第二个集群那天，它在屏上不存在，而没有任何东西会变红"
    )
if not re.search(r"\bclusters\b[^\n]*\.map\s*\(", shown):
    problems.append(
        f"{where}: 没有一个面遍历 clusters——集群列表拿在手里却只渲染其中一个"
    )

# ── 9. 卷与事件不是容器的下级 ──
# 一条箭头链是在断言包含关系。卷写在 Pod 的 `spec.volumes` 里，容器用
# `volumeMounts` 把其中一卷挂进自己的文件系统；事件是独立对象，靠 `involvedObject`
# 关联到 Pod 或节点。把任何一个排进容器的下一级，读者就会以为卷跟着容器走、
# Pod 删了事件就没了，而屏上没有任何东西会因此显得不对。
ARROW = re.compile(r"\s*(?:→|->)\s*")
BELOW_CONTAINER = re.compile(r"^(?:挂载|卷|事件)")
misplaced = []
for root, _dirs, names in os.walk(WEB):
    for name in names:
        if not name.endswith((".ts", ".tsx", ".md")):
            continue
        path = os.path.join(root, name)
        for lineno, line in enumerate(open(path, encoding="utf-8"), 1):
            parts = [part for part in ARROW.split(line.rstrip("\n")) if part.strip()]
            arrows = len(parts) - 1
            if arrows >= 2 and BELOW_CONTAINER.match(parts[-1].strip()):
                misplaced.append(f"{os.path.relpath(path, WEB)}:{lineno}")
if misplaced:
    problems.append(
        f"{', '.join(misplaced)}: 箭头链以挂载/卷/事件收尾，把它们写成了容器的下一级——"
        "卷定义在 Pod 上、容器只是挂进来，事件是独立对象按 involvedObject 关联"
    )

# ── 10. 量到的进程数要上屏 ──
# 进程名字读不到（要 exec 进容器），但数读得到：kubelet 的 summary 每个 Pod 给一个
# `process_stats.process_count`。后端既然把它读出来了，屏上就得有——否则「容器里还有
# 东西在跑」这件事只活在 JSON 里。
server_path = os.path.join(ROOT, SERVER)
server_src = open(server_path, encoding="utf-8").read() if os.path.isfile(server_path) else ""
measures = "process_count" in server_src and re.search(r"pub\s+processes\s*:", server_src)
if measures and "processes" not in shown:
    problems.append(
        f"{where}: 服务端从 kubelet 的 summary 读到了 Pod 的进程数，读面没有一处显示它"
    )

# ── 11. 容器自报的进程表要显示出名字 ──
# 进程属于容器：每个容器有自己的 PID 命名空间，Pod 级的数是加总，回答不了「里面跑着
# 什么」。容器自己把 `/proc` 推上来（网关的 process-report 端点），服务端把它挂在
# ContainerView 上；屏上如果只显示 Pod 级的计数，这一份名单就只是 JSON 里的一格。
CONTAINER_PROCESSES = re.search(r"pub\s+processes:\s*Option<\s*Vec<", server_src)
reports_path = os.path.join(ROOT, "crates/cog-gateway/src/process_reports.rs")
reports_processes = os.path.isfile(reports_path) and "process_report_handler" in open(
    reports_path, encoding="utf-8"
).read()
shows_container_processes = any(
    re.search(r"\bcontainer\.processes\b", read(rel)) for rel in graph
)
if CONTAINER_PROCESSES and reports_processes and not shows_container_processes:
    problems.append(
        f"{where}: 服务端收到了容器自报的进程表并挂在每个容器上，"
        "读面没有一处遍历它——「容器里跑着什么」仍然只有数、没有名字"
    )

# ── 12. 资源页顶部也挂这棵树，且是同一个组件 ──
# 资源页自己已经读着 `/api/v1/cluster/topology`（它算节点余量要用），所以这里额外要求
# 读数是从外面递进去的：再开一条自己的轮询，同一屏上同一个接口会问两次，两处的数按
# 各自的间隔跳。
RESOURCES = os.path.join(WEB, "views/ResourcesView.tsx")
if not os.path.isfile(RESOURCES):
    problems.append("读不到 web/src/views/ResourcesView.tsx——资源页在不在都没人问")
else:
    resources = open(RESOURCES, encoding="utf-8").read()
    if not re.search(r"from\s+'@/topology/ClusterTopology'", resources):
        problems.append(
            "ResourcesView: 没有挂拓扑树（`@/topology/ClusterTopology`）——资源页只给数，"
            "不给人「这些东西分别是谁」"
        )
    elif not re.search(r"<ClusterTopology\b[^>]*\breading=", resources):
        problems.append(
            "ResourcesView: 挂了拓扑树但没把读数递进去——它会自己再读一条，"
            "同一屏上同一个接口问两次，两处的数各按各的间隔跳"
        )

# ── 13. 没量到的用量不许印成 0 ──
# 用量这一列只有两种写法：量到的数，或者「无读数」。服务端没样本时发 `null`，
# 折成 0（`?? 0`）的屏上没有人看得出那是一次没做成的测量。
FOLDED_USAGE = re.compile(
    r"\b(?:cpu_used_millicores|memory_used_bytes)\s*\?\?\s*0(?![\d.])"
)
folded = []
for root, _dirs, names in os.walk(WEB):
    for name in names:
        if not name.endswith((".ts", ".tsx")):
            continue
        path = os.path.join(root, name)
        for lineno, line in enumerate(open(path, encoding="utf-8"), 1):
            if FOLDED_USAGE.search(line):
                folded.append(f"{os.path.relpath(path, WEB)}:{lineno}")
if folded:
    problems.append(
        f"{', '.join(folded)}: 把没量到的用量折成了 0（`?? 0`）——服务端没读到那一格时"
        "发的是 null，「这一拍没量到」与「用了 0」不该在屏上同形"
    )

if problems:
    sys.exit("拓扑读面的消费者不合格：\n  " + "\n  ".join(problems))

print(
    "ok：拓扑读取有活的消费者（"
    + ", ".join(f"{s[0]} ← {s[1]}" for s in readers)
    + "），未读到的节点与未调度的 Pod 分栏、阶段按 Succeeded 判色、命名空间看得见"
)
PYEOF
