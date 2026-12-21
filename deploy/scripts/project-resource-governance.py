#!/usr/bin/env python3
"""把命名空间额度从渲染集里投影出来，而不是由人写进 values。

为什么是投影而不是标定
----------------------
命名空间额度（ResourceQuota 的 hard、LimitRange 的每容器/每卷上限）不是环境
参数，是**这套清单自己的函数**：容器声明了多大、副本有几个、滚动时同时存在几个
Pod、PVC 声明了多少——额度必须装得下这些，一个字节也不用多。同一条算式在人手
写下来的两份文件里（chart values 与 deploy/k3s 基线）已经漂过两次，漂的形态都是
「工作负载长大了，额度没跟」：准入先拒掉下一次滚动，现场读起来却是「这一版永远
滚不上去」。所以这里把它做成算出来的：输入是渲染集，输出是额度，换一套工作负载
额度自己就变。

渲染集里没有的只有一样：DaemonSet 逐节点铺开后有几分 Pod。节点数不是 chart 里的
一个数，也不是 profile 里的一个数——投影器在**渲染宿主**上从 live cluster 读
（`get nodes` 的条数），并把它记进生成文件首部（`# topology-nodes: N`）。CI 没有
集群，`--check` 就按生成文件里记下的拓扑重算：记录的拓扑与渲染集一起被审阅，
改工作负载没重算会让数漂，改拓扑则必须在一份连得上目标集群的检出上重跑渲染。
没有集群的机器要显式给拓扑（`COGNEVA_NODES=N` 或 `--nodes N`），投影不替它猜
一个 1——猜 1 与真只有 1 个节点在产物上同形。

口径
----
- 每个 Pod 的占用取 `max(Σ 业务容器, max init 容器)`，与 kubelet 的记账一致。
- 副本数：Deployment/StatefulSet 取 `spec.replicas`（缺省 1）；DaemonSet 取
  集群节点数；Job/CronJob 取 `parallelism`（缺省 1）。
- 替换重叠：滚动更新的 Deployment 会同时存在 `maxSurge` 个新 Pod 与旧 Pod。
  额度按**最坏同时滚动**算：主线一次 apply 可以改多个 Deployment，部署器会在
  上一轮尚未收尾时进入下一轮，所以所有 Deployment 的 surge 之和都要装得下；
  按「一次只滚一个」算的那一版被 2026-12-11 的滚动顶穿。
- 声明和之外没有任何余量：向上取整到整数核 / 整 GiB 就是那点余量。

用法
----
  python3 project-resource-governance.py --rendered <目录或单个 YAML> \\
      --values deploy/helm/cogneva/values.yaml \\
      --profile deploy/helm/cogneva/profiles/<profile>.yaml \\
      [--write-values FILE] [--write-quota FILE] [--check] \\
      [--nodes N | --nodes-from FILE]

`--values` 与 `--profile` 只提供 LimitRange 策略（那几项是量纲上的下限/默认值，
不是这套清单的函数）。节点数按 `--nodes` > `--nodes-from <生成文件的首部>` >
`COGNEVA_NODES` > live cluster（`COGNEVA_KUBECTL`，默认 `sudo -n k3s kubectl`）
的顺序解析；都拿不到就退 2 并说明怎么给，不猜一个 1。

`--check` 只比不写：目标文件与投影不一致就退 1（渲染新鲜度门禁用它）。
"""

import argparse
import json
import math
import os
import re
import shlex
import subprocess
import sys

try:
    import yaml
except ImportError:  # pragma: no cover - 与 render-deploy.sh 同一依赖
    sys.exit("需要 python3-yaml（与 render-deploy.sh 同一依赖）")


# 服务端连接上限的推导：每个进程每一池要装得下**实测过的并发**，再加 20% 余量；
# 读数被自己的上限截断时（in_use 触到 pool_max），按「至少这么多」再加一档，
# 否则界会永远停在被测出来的饱和点上。倍率与卷容量的 120% 同一条约定。
PG_SUPERUSER_RESERVED = 3  # PostgreSQL 的 superuser_reserved_connections 默认


def postgres_max_connections(
    in_use_peak: int, pool_max: int, sharing: int, pools: int, reserved: int = PG_SUPERUSER_RESERVED
) -> int:
    if in_use_peak >= pool_max:
        per_pool = pool_max + 1
    else:
        per_pool = math.ceil(in_use_peak * 1.2)
    return sharing * pools * per_pool + reserved


def pg_from_file(path):
    """生成文件首部的 pg-* 读数，离线 --check 按它重算。"""
    values = {}
    try:
        with open(path) as handle:
            for line in handle:
                if not line.startswith("# pg-"):
                    continue
                key, _, value = line[2:].partition(": ")
                values[key.strip()] = int(value.strip())
    except (OSError, ValueError):
        return None
    keys = ("pg-sharing", "pg-pools", "pg-in-use-peak", "pg-pool-max")
    if any(key not in values for key in keys):
        return None
    return {
        "sharing": values["pg-sharing"],
        "pools": values["pg-pools"],
        "in_use_peak": values["pg-in-use-peak"],
        "pool_max": values["pg-pool-max"],
    }


def generated_header(nodes, pg=None, capacity=None, largest_limit=None):
    capacity_lines = ""
    if capacity is not None:
        storage_lines = ""
        storage = capacity.get("storage")
        if storage is not None:
            storage_lines = (
                f"# capacity-storage-bytes: {storage[0]}\n"
                f"# capacity-storage-max-bytes: {storage[1]}\n"
                "# ↑ 盘：Ready 节点 allocatable.ephemeral-storage 之和与单台最大值；\n"
                "#   存储额度和单卷上限按它算，没有集群的 --check 按这两行重算。\n"
            )
        capacity_lines = (
            f"# capacity-cpu-milli: {capacity['cpu']}\n"
            f"# capacity-memory-bytes: {capacity['mem']}\n"
            f"# capacity-slots: {capacity['slots']}\n"
            "# ↑ 容量律的输入：全集群 allocatable 的 CPU/内存与本渲染集的最坏同时共存容器数。\n"
            "#   默认 request=limit=均等一份；没有集群的 --check 按这几行重算。\n"
            + storage_lines
        )
    pg_lines = ""
    if pg is not None:
        pg_lines = (
            f"# pg-sharing: {pg['sharing']}\n"
            f"# pg-pools: {pg['pools']}\n"
            f"# pg-in-use-peak: {pg['in_use_peak']}\n"
            f"# pg-pool-max: {pg['pool_max']}\n"
            "# ↑ 连接上限的读数：每池实测并发峰值与当时的池上限（被上限截断时按「至少」读）；\n"
            "#   没有集群的 --check 按这几行重算，与 topology-nodes 同属这份产物。\n"
        )
    workload_lines = ""
    if largest_limit is not None and largest_limit.get("workloads"):
        workload_lines = (
            "# 实测 workload-resources-json: "
            + json.dumps(largest_limit["workloads"], sort_keys=True, separators=(",", ":"))
            + "\n"
            + "# ↑ 每工作负载第一容器的活 requests/limits 读数：渲染集里不声明 resources\n"
            + "#   的工作负载由回路按实测抬高，这份读数就是下一次渲染要写回去的值。\n"
        )
    largest_lines = ""
    if largest_limit is not None:
        # `render-set` 是「没量到」：写数值 0 会被下一跑当成一次读数。只留来源，
        # 读的人看到的是「这一份的天花板只按渲染集算」，不是一个测出来的数。
        measured_lines = ""
        if largest_limit.get("cpu_milli") is not None:
            measured_lines = (
                f"# largest-limit-cpu-milli: {largest_limit['cpu_milli']}\n"
                f"# largest-limit-memory-bytes: {largest_limit['memory_bytes']}\n"
            )
        largest_lines = (
            measured_lines
            + f"# largest-limit-source: {largest_limit['source']}\n"
            + "# ↑ 活工作负载的最大单容器 limits（准入上限必须 ≥ 它）：渲染时从连着的\n"
            "#   集群量到；没有集群时按这份产物自己的首部重算，或显式给读数。\n"
        )
    return (
        "# GENERATED by deploy/scripts/project-resource-governance.py — DO NOT EDIT.\n"
        "# 输入：渲染集里各工作负载自己的声明（容器 limits/requests、副本数、滚动策略、\n"
        "#       PVC 声明）＋ DaemonSet 逐节点铺开时的节点数。输出：这套清单必须为\n"
        "#       自己留出的额度。换一套工作负载，这份数跟着变——它不描述任何一台机器。\n"
        f"# topology-nodes: {nodes}\n"
        "# ↑ 节点数取自渲染时连着的那个集群。没有集群的 --check 按这一行重算，所以它\n"
        "#   与下面那些数同属这份产物：拓扑变了，要在一份连得上目标集群的检出上重渲染。\n"
        + pg_lines
        + capacity_lines
        + largest_lines
        + workload_lines
    )

# 存储额度的余量。它同时受两个约束，而这两个约束要的是同一个方向：
#   1) 必须大于 1——额度与声明和相等时，任何一条卷声明调大都要先改额度才装得进去；
#   2) 必须大于 1/0.9——kube-prometheus-stack 自带的 KubeQuotaAlmostFull 在
#      used/hard 过 0.9 时报警，而这个额度的**稳态 used 就是 PVC 声明和本身**
#      （准入按声明记，声明多少就占多少）。余量给 1.1 时稳态占比正好是 0.909，
#      那盏灯从装机那一刻起就是红的：2026-10-30 现网实测 requests.storage
#      391Gi/430Gi＝90.9%，把「额度没留够」与「额度一直贴着报警线」两件事绑成了
#      一个常数。1.25 把稳态压到 0.80，两件事各归各位。
STORAGE_HEADROOM = 1.25
# 上游那盏灯的阈值。这里抄的是它的判据而不是它的名字：余量与它的关系由
# `tests/project-resource-governance.test.sh` 判，改小余量会在那一格红。
QUOTA_ALERT_RATIO = 0.9
# 拓扑副本律的上限：标了 `cogneva.io/replica-policy: topology` 的工作负载，
# 运行期按就绪节点数跑，封顶 2 副（`replicas_for_ready_nodes`，crates/
# cog-reflection/src/workload_resources.rs）。渲染集里写的是回路第一次读到节点数
# 之前的种子，通常是 1；额度若只按种子算，第二副的 requests 没有位置，滚动时
# 准入会以「requests.memory 越界」拒掉它——那一维与被拒的原因看起来无关。
TOPOLOGY_REPLICA_CAP = 2
# 这条律的标记名与 `REPLICA_POLICY_ANNOTATION` 同一份词；改词要两处一起改，
# `tests/project-resource-governance.test.sh` 用一份带标记的夹具判它确实进了投影。
TOPOLOGY_REPLICA_ANNOTATION = "cogneva.io/replica-policy"

# ── 量纲 ─────────────────────────────────────────────────────────────────────

_CPU_RE = re.compile(r"^([0-9.]+)(m?)$")
_MEM_SUFFIX = {
    "": 1,
    "k": 1000,
    "K": 1000,
    "M": 1000**2,
    "G": 1000**3,
    "T": 1000**4,
    "P": 1000**5,
    "E": 1000**6,
    "Ki": 1024,
    "Mi": 1024**2,
    "Gi": 1024**3,
    "Ti": 1024**4,
    "Pi": 1024**5,
    "Ei": 1024**6,
}


def cpu_cores(value):
    """`"4"`→4.0，`"500m"`→0.5。空/缺省按 0。"""
    if value is None:
        return 0.0
    text = str(value).strip()
    if not text:
        return 0.0
    m = _CPU_RE.match(text)
    if not m:
        raise ValueError(f"认不出的 CPU 量：{value!r}")
    number, suffix = m.group(1), m.group(2)
    return float(number) / 1000.0 if suffix == "m" else float(number)


def mem_bytes(value):
    """`"512Mi"`→字节数。空/缺省按 0。"""
    if value is None:
        return 0
    text = str(value).strip()
    if not text:
        return 0
    m = re.match(r"^([0-9.]+)([A-Za-z]*)$", text)
    if not m or m.group(2) not in _MEM_SUFFIX:
        raise ValueError(f"认不出的内存量：{value!r}")
    return int(float(m.group(1)) * _MEM_SUFFIX[m.group(2)])


def fmt_cpu(cores):
    """向上取整到整数核；整数核之外不要小数（额度是准入面，小数点后面没有意义）。"""
    return str(int(math.ceil(cores - 1e-9)))


def fmt_mem(nbytes):
    """向上取整到整 GiB。"""
    gib = math.ceil(nbytes / (1024**3) - 1e-9)
    return f"{gib}Gi"


# ── 渲染集 ───────────────────────────────────────────────────────────────────


def load_docs(paths):
    docs = []
    for path in paths:
        with open(path) as fh:
            for doc in yaml.safe_load_all(fh):
                if isinstance(doc, dict) and doc.get("kind"):
                    doc["__path__"] = path
                    docs.append(doc)
    return docs


def render_docs(rendered):
    if os.path.isdir(rendered):
        paths = sorted(
            os.path.join(rendered, n) for n in os.listdir(rendered) if n.endswith(".yaml")
        )
    else:
        paths = [rendered]
    return load_docs(paths)


def admission_defaults(docs):
    """准入会给「没有声明的容器」填上的那组值（LimitRange 的 Container 条目）。

    缺省是 0：渲染集里没有 LimitRange 时，未声明的容器就是 0——与准入一致。
    """
    for doc in docs:
        if doc.get("kind") != "LimitRange":
            continue
        for entry in (doc.get("spec") or {}).get("limits") or []:
            if entry.get("type") != "Container":
                continue
            default = entry.get("default") or {}
            request = entry.get("defaultRequest") or {}
            return (
                cpu_cores(request.get("cpu")),
                mem_bytes(request.get("memory")),
                cpu_cores(default.get("cpu")),
                mem_bytes(default.get("memory")),
            )
    return (0.0, 0.0, 0.0, 0.0)


def pod_footprint(spec, defaults=(0.0, 0.0, 0.0, 0.0)):
    """一个 Pod 的 (requests.cpu, requests.mem, limits.cpu, limits.mem)。

    与 kubelet 的记账同一口径：业务容器求和，init 容器取最大值，两者再取大者。
    容器**没有声明**的那一维按准入会给它填的那组值算（[`admission_defaults`]）：
    按 0 算的那一版把额度投影得比实际准入的小，差额恰好等于默认层——于是「工作
    负载长大了、额度没跟」在下一次滚动时表现为「这一版永远滚不上去」。
    """
    pod = spec.get("template", {}).get("spec") or {}
    d_cpu_r, d_mem_r, d_cpu_l, d_mem_l = defaults

    def tally(containers):
        cpu_r = cpu_l = 0.0
        mem_r = mem_l = 0
        for c in containers:
            res = c.get("resources") or {}
            req = res.get("requests") or {}
            lim = res.get("limits") or {}
            # 一维一维地取：只声明了 cpu 的容器，内存那一维仍由准入的默认值填。
            cpu_r += cpu_cores(req.get("cpu")) if req.get("cpu") is not None else d_cpu_r
            mem_r += mem_bytes(req.get("memory")) if req.get("memory") is not None else d_mem_r
            cpu_l += cpu_cores(lim.get("cpu")) if lim.get("cpu") is not None else d_cpu_l
            mem_l += mem_bytes(lim.get("memory")) if lim.get("memory") is not None else d_mem_l
        return cpu_r, mem_r, cpu_l, mem_l

    (c_r, m_r, c_l, m_l) = tally(pod.get("containers") or [])
    (i_r, im_r, i_l, im_l) = tally(pod.get("initContainers") or [])
    return (
        max(c_r, i_r),
        max(m_r, im_r),
        max(c_l, i_l),
        max(m_l, im_l),
    )


def surge_extra(doc, replicas):
    """一次滚动要多占几份 Pod（maxSurge 的控制器取整口径）。"""
    spec = doc.get("spec") or {}
    strategy = spec.get("strategy") or {}
    if strategy.get("type", "RollingUpdate") != "RollingUpdate":
        return 0
    raw = str((strategy.get("rollingUpdate") or {}).get("maxSurge", "25%"))
    if raw.endswith("%"):
        return int(-(-(float(raw[:-1]) * replicas) // 100))
    return int(raw)


def declared_workloads(docs, nodes, defaults=(0.0, 0.0, 0.0, 0.0)):
    """(副本数, Pod 占用, 滚动重叠份数) 的逐对象清单。"""
    rows = []
    for doc in docs:
        kind = doc.get("kind")
        if kind not in ("Deployment", "StatefulSet", "DaemonSet", "Job", "CronJob"):
            continue
        spec = doc.get("spec") or {}
        if kind == "DaemonSet":
            replicas = nodes
        elif kind == "Job":
            replicas = int(spec.get("parallelism") or 1)
        elif kind == "CronJob":
            job = spec.get("jobTemplate", {}).get("spec") or {}
            replicas = int(job.get("parallelism") or 1)
        else:
            replicas = int(spec.get("replicas", 1) or 0)
        if (
            kind == "Deployment"
            and ((doc.get("metadata") or {}).get("annotations") or {}).get(
                TOPOLOGY_REPLICA_ANNOTATION
            )
            in ("topology", "hpa")
        ):
            # 两条律的结构下限都是 min(就绪节点数, 上限)：topology 直接把它写成
            # 副本数，hpa 把它写成 minReplicas。额度至少要容下这个下限，否则第二
            # 副在准入处就被拒——那会读成容量不足，而实际是额度只按渲染种子算。
            # hpa 的 maxReplicas 由实测峰值派生、没有静态上限；超出下限的那一段
            # 是运行期容量读数与 ResourceQuota 的准入边界，不在投影里猜一个数。
            # nodes==0 时保留声明值：没有拓扑就没有律。
            if nodes > 0:
                replicas = min(nodes, TOPOLOGY_REPLICA_CAP)
        pod_spec = spec
        if kind == "CronJob":
            pod_spec = spec.get("jobTemplate", {}).get("spec") or {}
        cpu_r, mem_r, cpu_l, mem_l = pod_footprint(pod_spec, defaults)
        surge = surge_extra(doc, replicas) if kind == "Deployment" else 0
        rows.append(
            {
                "name": doc.get("metadata", {}).get("name", "?"),
                "kind": kind,
                "replicas": replicas,
                "requests_cpu": cpu_r,
                "requests_mem": mem_r,
                "limits_cpu": cpu_l,
                "limits_mem": mem_l,
                "surge": surge,
            }
        )
    return rows


def pvc_bytes(docs, default_storage=0):
    """卷声明的字节数，以及最大的一份。

    没写 `requests.storage` 的声明按准入会填的默认值算（`default_storage`）：
    模板现在不写这个尺寸，PVC 的 LimitRange `default` 在创建时补上，卷容量回路
    再从那份声明往实测抬。按 0 算的话，额度换算出来的 requests.storage 恰好是
    0——一张 PVC 也进不来，回路连起点都没有。
    """
    total = 0
    largest = 0
    for doc in docs:
        kind = doc.get("kind")
        if kind == "PersistentVolumeClaim":
            spec = doc.get("spec") or {}
            raw = ((spec.get("resources") or {}).get("requests") or {}).get("storage")
            want = mem_bytes(raw) if raw is not None and str(raw).strip() else default_storage
        elif kind == "StatefulSet":
            want = 0
            for tpl in (doc.get("spec") or {}).get("volumeClaimTemplates") or []:
                raw = (
                    ((tpl.get("spec") or {}).get("resources") or {}).get("requests") or {}
                ).get("storage")
                want += (
                    mem_bytes(raw) if raw is not None and str(raw).strip() else default_storage
                )
        else:
            continue
        total += want
        largest = max(largest, want)
    return total, largest


def largest_container(docs):
    """全表最大的那份单容器声明：LimitRange 的上限必须 ≥ 它，否则该 Pod 进不来。"""
    cpu = 0.0
    mem = 0
    for doc in docs:
        spec = doc.get("spec") or {}
        if doc.get("kind") == "CronJob":
            spec = spec.get("jobTemplate", {}).get("spec") or {}
        pod = spec.get("template", {}).get("spec") or {}
        for c in (pod.get("containers") or []) + (pod.get("initContainers") or []):
            res = c.get("resources") or {}
            lim = res.get("limits") or {}
            cpu = max(cpu, cpu_cores(lim.get("cpu")))
            mem = max(mem, mem_bytes(lim.get("memory")))
    return cpu, mem


def _find(docs, kind, name):
    for doc in docs:
        if doc.get("kind") == kind and (doc.get("metadata") or {}).get("name") == name:
            return doc
    return None


def deployer_job_size(docs, defaults=(0.0, 0.0, 0.0, 0.0)):
    """部署器判据 Job 的尺寸：它在集群里由代码建。

    部署面可以给它一组覆盖值（进化侧 configmap 的四个 env），也可以不写——
    现在不写。没写的那几维在准入时由 LimitRange 的 Container 默认值填上，
    所以这里必须用同一组默认值补，而不是按 0 算：按 0 算的额度刚好放不下
    这个 Job 自己的默认层，滚动时准入会拒掉新 Pod，理由写在别的维度上。
    """
    d_cpu_r, d_mem_r, d_cpu_l, d_mem_l = defaults
    cm = _find(docs, "ConfigMap", "cogneva-evolution-config")
    data = (cm or {}).get("data") or {}

    def pick(raw):
        return str(raw).strip() if raw is not None else ""

    limit_cpu_raw, limit_mem_raw = pick(
        data.get("COGNEVA_MAINLINE_DEPLOYER_ROLLOUT_JOB_CPU_LIMIT")
    ), pick(data.get("COGNEVA_MAINLINE_DEPLOYER_ROLLOUT_JOB_MEMORY_LIMIT"))
    req_cpu_raw, req_mem_raw = pick(
        data.get("COGNEVA_MAINLINE_DEPLOYER_ROLLOUT_JOB_CPU_REQUEST")
    ), pick(data.get("COGNEVA_MAINLINE_DEPLOYER_ROLLOUT_JOB_MEMORY_REQUEST"))
    return {
        "limits_cpu": cpu_cores(limit_cpu_raw) if limit_cpu_raw else d_cpu_l,
        "limits_mem": mem_bytes(limit_mem_raw) if limit_mem_raw else d_mem_l,
        "requests_cpu": cpu_cores(req_cpu_raw) if req_cpu_raw else d_cpu_r,
        "requests_mem": mem_bytes(req_mem_raw) if req_mem_raw else d_mem_r,
    }


def project(
    docs,
    nodes,
    default_cpu="500m",
    default_memory="512Mi",
    pvc_min="1Gi",
    storage_capacity=None,
    largest_limit_cpu_milli=0,
    largest_limit_memory_bytes=0,
    admission=None,
):
    if admission is None:
        admission = admission_defaults(docs)
    rows = declared_workloads(docs, nodes, admission)
    if not rows:
        raise SystemExit("渲染集里没有工作负载，投影没有输入")

    limits_cpu = sum(r["replicas"] * r["limits_cpu"] for r in rows)
    limits_mem = sum(r["replicas"] * r["limits_mem"] for r in rows)
    requests_cpu = sum(r["replicas"] * r["requests_cpu"] for r in rows)
    requests_mem = sum(r["replicas"] * r["requests_mem"] for r in rows)
    # 最坏同时滚动：主线一次 apply 可以改多个 Deployment，部署器也可能在上一轮
    # 尚未收尾时进入下一轮——所有 Deployment 的 surge 之和都要装得下。按「一次
    # 只滚一个」取最大值的版本被 2026-12-11 的滚动顶穿（redis 重建被 quota 拒）。
    overlap_cpu = sum(r["surge"] * r["limits_cpu"] for r in rows)
    overlap_mem = sum(r["surge"] * r["limits_mem"] for r in rows)
    # 重叠在 requests 这一维同样存在：新 Pod 与旧 Pod 并排站着时，两者的 requests
    # 一起向调度器要位置。只把它算进 limits 会让 requests 的余量恰好为零——那时
    # 额度放得下新 Pod 的 limits，却放不下它自己的 requests，准入拒掉的理由会写在
    # 另一维上，读起来像另一件事。
    overlap_req_cpu = sum(r["surge"] * r["requests_cpu"] for r in rows)
    overlap_req_mem = sum(r["surge"] * r["requests_mem"] for r in rows)

    job = deployer_job_size(docs, admission)
    pods_at_rest = sum(r["replicas"] for r in rows)
    storage, largest_pvc = pvc_bytes(docs, mem_bytes(pvc_min))
    max_container_cpu, max_container_mem = largest_container(docs)

    if storage_capacity is None:
        # 量不到盘：额度只按这份渲染集自己的声明和留余量。它不是机器的规格，
        # 但也不会是 0——卷声明缺席时上面已经把准入默认值算进来了。
        storage_quota = f"{math.ceil(storage * STORAGE_HEADROOM / (1024**3))}Gi"
        pvc_max_storage = f"{math.ceil(max(largest_pvc, mem_bytes(pvc_min)) / (1024**3))}Gi"
    else:
        storage_sum, storage_max = storage_capacity
        storage_quota = f"{math.ceil(storage_sum / (1024**3))}Gi"
        pvc_max_storage = (
            f"{math.ceil(max(storage_max, largest_pvc, mem_bytes(pvc_min)) / (1024**3))}Gi"
        )

    return {
        "limitsCpu": fmt_cpu(limits_cpu + job["limits_cpu"] + overlap_cpu),
        "limitsMemory": fmt_mem(limits_mem + job["limits_mem"] + overlap_mem),
        "requestsCpu": fmt_cpu(requests_cpu + job["requests_cpu"] + overlap_req_cpu),
        "requestsMemory": fmt_mem(requests_mem + job["requests_mem"] + overlap_req_mem),
        # Pod 数按「常驻 + 最坏同时滚动的 surge 之和」算：新旧两版会同时在准入里
        # 站着，运维临时 Pod 与判据 Job 也在同一个额度下。它跟着工作负载规模走，
        # 不跟着某一台机器的规格走。
        "pods": str(pods_at_rest + sum(r["surge"] for r in rows)),
        # 存储额度的分子是目标集群的盘：Ready 节点 allocatable.ephemeral-storage
        # 之和（命名空间的卷声明总量可以铺满这些盘），单卷上限取最大的一台
        # （local-path 的卷落在一台节点上，一张卷不可能比最大的那张盘更大）。
        # 渲染宿主量不到盘时退回「声明和 × 余量」：那是这套清单自己的体量，
        # 不是机器的规格——它不会给出一张装不下的额度，但也长不出实测的上限。
        "requestsStorage": storage_quota,
        # 准入上限必须 ≥ 活工作负载声明：渲染集里没有声明 resources 的工作负载会被
        # 自适应循环按实测抬高（evolution、patroni 的活声明都高于 chart 的声明）。
        # 只按渲染集算出来的上限会在下一次重建时把那些 Pod 拒掉——那不是
        # 更安全，是这一版永远滚不上去。
        "maxCpu": fmt_cpu(
            max(max_container_cpu, cpu_cores(default_cpu), largest_limit_cpu_milli / 1000.0)
        ),
        "maxMemory": fmt_mem(
            max(max_container_mem, mem_bytes(default_memory), largest_limit_memory_bytes)
        ),
        "_max_container_cpu": max_container_cpu,
        "_max_container_mem": max_container_mem,
        "pvcMaxStorage": pvc_max_storage,
        "_detail": {
            "limits_cpu_declared": limits_cpu,
            "limits_mem_declared": limits_mem,
            "overlap_cpu": overlap_cpu,
            "overlap_mem": overlap_mem,
            "overlap_req_cpu": overlap_req_cpu,
            "overlap_req_mem": overlap_req_mem,
            "job": job,
            "pods_at_rest": pods_at_rest,
            "storage": storage,
            "rows": rows,
        },
    }


# ── 输出 ─────────────────────────────────────────────────────────────────────


def values_document(p):
    pg_line = ""
    if p.get("_pg"):
        pg_line = f"  postgresMaxConnections: {p['_pg']['max']}\n"
    return generated_header(
        p["_nodes"], p.get("_pg"), p.get("_capacity"), p.get("_largest")
    ) + (
        "resourceGovernance:\n"
        "  quota:\n"
        f'    requestsCpu: "{p["requestsCpu"]}"\n'
        f"    requestsMemory: {p['requestsMemory']}\n"
        f'    limitsCpu: "{p["limitsCpu"]}"\n'
        f"    limitsMemory: {p['limitsMemory']}\n"
        f'    pods: "{p["pods"]}"\n'
        f"    requestsStorage: {p['requestsStorage']}\n"
        # 产品自己按需建的 Pod（评测台）在创建前把自己那份形状加到配额上、结束
        # 再减回去，所以额度的声明里替它们留的是 0——不是"没有这类 Pod"，而是
        # "它们不靠声明里的余量活着"。剩下要在这里声明的是**别人**（运维临时
        # Pod 等）建的那类：它们同样记在这只配额的 used 上，却没有谁替它们抬额度。
        # 没有这类 Pod 时写成 0，而不是省略——缺注解与 0 在判词里不是一回事。
        "  runtimeSum:\n"
        f'    limitsCpu: "{p["_runtime_cpu"]}"\n'
        f"    limitsMemory: {p['_runtime_mem']}\n"
        "  limitRange:\n"
        # 容量律给的四格：默认 request=limit=均等一份。它们不是 values 的输入，
        # 是这份渲染集与目标集群的函数；首部记着分子与分母，离线可重算。
        f'    defaultCpu: "{p["_default_cpu"]}"\n'
        f"    defaultMemory: {p['_default_mem']}\n"
        f'    defaultRequestCpu: "{p["_default_request_cpu"]}"\n'
        f"    defaultRequestMemory: {p['_default_request_mem']}\n"
        f'    maxCpu: "{p["maxCpu"]}"\n'
        f"    maxMemory: {p['maxMemory']}\n"
        f"    pvcMaxStorage: {p['pvcMaxStorage']}\n"
        + pg_line
        + workloads_block(p)
    )


def workloads_block(p):
    """每工作负载的活声明读数：模板发出 resources 的唯一来源。

    空表时整段不写：模板回落到 limitRange 的 equal-share 默认层（首启没有活工作
    负载，那正是该用默认层的场景）。写一个空 workloads: 会让读者以为量到了。
    """
    workloads = (p.get("_largest") or {}).get("workloads") or {}
    if not workloads:
        return ""
    out = ["  workloads:\n"]
    for name in sorted(workloads):
        w = workloads[name]
        req, lim = w.get("requests") or {}, w.get("limits") or {}
        out.append(f"    {name}:\n")
        out.append(
            "      requests: {cpu: \"%s\", memory: \"%s\"}\n"
            % (req.get("cpu", ""), req.get("memory", ""))
        )
        out.append(
            "      limits: {cpu: \"%s\", memory: \"%s\"}\n"
            % (lim.get("cpu", ""), lim.get("memory", ""))
        )
    return "".join(out)


def quota_document(p, namespace="cogneva"):
    return generated_header(p["_nodes"], largest_limit=p.get("_largest")) + (
        "# 本文件是 parity 基线兼 GitOps 消费物：数值由 chart 渲染集投影，与 chart\n"
        "# 渲染出的 spec 逐字段相等（check-deploy-parity.sh 会比）。\n"
        "apiVersion: v1\n"
        "kind: ResourceQuota\n"
        "metadata:\n"
        "  name: cogneva-quota\n"
        f"  namespace: {namespace}\n"
        "  # 声明里替运行期 Pod 留的额度（产品自己建的那类会自行抬额度，不计在这里），\n"
        "  # 与 chart 的 resourceGovernance.runtimeSum 逐字段相等；缺注解报错，不当作 0。\n"
        "  annotations:\n"
        f'    cogneva.io/runtime-pods-limits-cpu: "{p["_runtime_cpu"]}"\n'
        f"    cogneva.io/runtime-pods-limits-memory: {p['_runtime_mem']}\n"
        "  labels:\n"
        "    app.kubernetes.io/name: cogneva\n"
        "    app.kubernetes.io/component: resource-governance\n"
        "spec:\n"
        "  hard:\n"
        f'    requests.cpu: "{p["requestsCpu"]}"\n'
        f"    requests.memory: {p['requestsMemory']}\n"
        f'    limits.cpu: "{p["limitsCpu"]}"\n'
        f"    limits.memory: {p['limitsMemory']}\n"
        f'    pods: "{p["pods"]}"\n'
        f"    requests.storage: {p['requestsStorage']}\n"
        "---\n"
        "apiVersion: v1\n"
        "kind: LimitRange\n"
        "metadata:\n"
        "  name: cogneva-limits\n"
        f"  namespace: {namespace}\n"
        "  labels:\n"
        "    app.kubernetes.io/name: cogneva\n"
        "    app.kubernetes.io/component: resource-governance\n"
        "spec:\n"
        "  limits:\n"
        "    - type: Container\n"
        "      default:\n"
        f"        cpu: {p['_default_cpu']}\n"
        f"        memory: {p['_default_mem']}\n"
        "      defaultRequest:\n"
        f"        cpu: {p['_default_request_cpu']}\n"
        f"        memory: {p['_default_request_mem']}\n"
        "      max:\n"
        f'        cpu: "{p["maxCpu"]}"\n'
        f"        memory: {p['maxMemory']}\n"
        "      min:\n"
        f"        cpu: {p['_min_cpu']}\n"
        f"        memory: {p['_min_mem']}\n"
        "    - type: PersistentVolumeClaim\n"
        "      # 模板不再写 requests.storage：创建时准入把这张默认值填上去，卷容量\n"
        "      # 回路再把声明往实测抬。没有这一条，PVC 会带着空声明创建，回路读\n"
        "      # 不到起点（它只抬已有声明，不造声明）。默认值就是回路的量化格。\n"
        "      default:\n"
        f"        storage: {p['_pvc_min']}\n"
        "      max:\n"
        f"        storage: {p['pvcMaxStorage']}\n"
        "      min:\n"
        f"        storage: {p['_pvc_min']}\n"
    )


_TOPOLOGY_RE = re.compile(r"(?m)^# topology-nodes: ([0-9]+)$")


def refuse(message):
    """拿不到拓扑是「这一跑没判成」（2），不是漂移，也不是通过。"""
    print(message, file=sys.stderr)
    sys.exit(2)


def recorded_nodes(path):
    """生成文件首部记下的拓扑。`--out`（CI 与构建期）在无集群时按它重算。"""
    with open(path) as fh:
        m = _TOPOLOGY_RE.search(fh.read())
    if not m:
        refuse(
            f"{path} 首部没有 `# topology-nodes: N`：它不是投影产物，或还是旧格式。"
            f"拿不到拓扑就按它重算不了，去连得上目标集群的检出上重跑 "
            f"deploy/scripts/render-deploy.sh"
        )
    return int(m.group(1))


def live_nodes():
    """DaemonSet 逐节点铺开后有几分 Pod：只有 live cluster 知道。"""
    kubectl = shlex.split(os.environ.get("COGNEVA_KUBECTL", "sudo -n k3s kubectl"))
    try:
        out = subprocess.run(
            kubectl + ["get", "nodes", "-o", "json"],
            capture_output=True,
            text=True,
            check=True,
        )
        items = (json.loads(out.stdout) or {}).get("items") or []
    except (OSError, subprocess.CalledProcessError, json.JSONDecodeError) as exc:
        refuse(
            f"读不到 live cluster 的节点数（COGNEVA_KUBECTL={' '.join(kubectl)}）："
            "DaemonSet 的副本数就是它，额度必须按拓扑算。没有集群时用 `--nodes N`"
            "（或 COGNEVA_NODES=N）显式给拓扑；`--check` 用 `--nodes-from <生成文件>`"
            f"读上次记录的拓扑。不猜一个 1。原始错误：{exc}"
        )
    if not items:
        refuse(
            "live cluster 报 0 个节点：这份拓扑下没有任何 Pod 会落地，额度算不成。"
            "先查集群，不要把它当成 1"
        )
    return len(items)


def live_capacity():
    """目标集群每节点的 allocatable 之和（millicores, bytes, 盘的 (和, 最大))。

    容量是环境事实，不是参数：渲染宿主连得上集群时现读，读不到就拒绝出产物，
    不用一份写死的规格顶上（量不到 ≠ 猜一个）。盘的读数取自
    `status.allocatable.ephemeral-storage`：它说的是节点上 kubelet 能用的那块
    文件系统，也就是 local-path 卷躺着的地方。节点不报这一维时盘的那一项是
    None——量不到，与"量到 0"分开。
    """
    kubectl = shlex.split(os.environ.get("COGNEVA_KUBECTL", "sudo -n k3s kubectl"))
    try:
        out = subprocess.run(
            kubectl + ["get", "nodes", "-o", "json"],
            capture_output=True,
            text=True,
            check=True,
        )
        items = (json.loads(out.stdout) or {}).get("items") or []
    except (OSError, subprocess.CalledProcessError, json.JSONDecodeError) as exc:
        refuse(
            f"读不到 live cluster 的容量（COGNEVA_KUBECTL={' '.join(kubectl)}）："
            "容量律默认值来自节点 allocatable，量不到就不出产物；没有集群时用 "
            "--capacity-from <生成文件> 按首部重算，或 --capacity-cpu-milli/"
            "--capacity-memory-bytes 显式给。不猜一个规格。原始错误：" + str(exc)
        )
    cpu_milli = 0
    mem_bytes_total = 0
    storage_sum = 0
    storage_max = 0
    storage_unreported = False
    ready = 0
    for item in items:
        status = item.get("status") or {}
        is_ready = any(
            c.get("type") == "Ready" and c.get("status") == "True"
            for c in (status.get("conditions") or [])
        )
        # 不 Ready 的节点不能接收 Pod，它的容量不是分母能分给谁的东西。
        if not is_ready:
            continue
        ready += 1
        alloc = status.get("allocatable") or {}
        cpu_milli += int(cpu_cores(alloc.get("cpu")) * 1000)
        mem_bytes_total += mem_bytes(alloc.get("memory"))
        raw_storage = alloc.get("ephemeral-storage")
        if raw_storage is None:
            storage_unreported = True
        else:
            disk = mem_bytes(raw_storage)
            storage_sum += disk
            storage_max = max(storage_max, disk)
    if ready == 0:
        refuse("live cluster 没有 Ready 节点：容量律的分母没有可落地的机器")
    if cpu_milli <= 0 or mem_bytes_total <= 0:
        refuse("live cluster 的 allocatable 报 0：容量律没有分子，不出产物")
    storage = None if storage_unreported or storage_sum <= 0 else (storage_sum, storage_max)
    return (cpu_milli, mem_bytes_total), storage


def capacity_from_file(path):
    """生成文件首部的容量行，离线 --check 按它重算。"""
    values = {}
    try:
        with open(path) as handle:
            for line in handle:
                if not line.startswith("# capacity-"):
                    continue
                key, _, value = line[2:].partition(": ")
                values[key.strip()] = int(value.strip())
    except (OSError, ValueError):
        return None
    cpu = values.get("capacity-cpu-milli")
    mem = values.get("capacity-memory-bytes")
    if cpu is None or mem is None:
        return None
    storage_sum = values.get("capacity-storage-bytes")
    storage_max = values.get("capacity-storage-max-bytes")
    storage = (
        (storage_sum, storage_max)
        if storage_sum is not None and storage_max is not None
        else None
    )
    return (cpu, mem), storage


def pod_slots(docs, nodes):
    """一个节点上可能同时存在的容器数（容量律的分母）。

    每个 Pod 的槽位取 max(业务容器数, init 容器数)：init 串行跑在业务容器之前，
    不会与它们同时占位置。并发份数按最坏同时滚动算（副本 + maxSurge，DaemonSet
    按节点数），与 quota 同一口径。
    """
    slots = 0
    for doc in docs:
        kind = doc.get("kind")
        if kind not in ("Deployment", "StatefulSet", "DaemonSet", "Job", "CronJob"):
            continue
        spec = doc.get("spec") or {}
        if kind in ("Deployment", "StatefulSet"):
            replicas = spec.get("replicas")
        elif kind == "DaemonSet":
            replicas = nodes
        elif kind == "Job":
            replicas = spec.get("parallelism")
        else:  # CronJob
            job_spec = ((spec.get("jobTemplate") or {}).get("spec")) or {}
            replicas = job_spec.get("parallelism")
        # HPA 管副本时模板故意不写 `replicas`（渲染成 `replicas:` 空值）：结构下限
        # 仍是 1，容量律的分母按 1 算，与调度前的真实形态一致。
        if replicas is None:
            replicas = 1
        pod = ((spec.get("template") or {}).get("spec")) or {}
        if kind == "CronJob":
            pod = (((job_spec.get("template") or {}).get("spec")) or {})
        containers = len(pod.get("containers") or [])
        inits = len(pod.get("initContainers") or [])
        per_pod = max(containers, inits, 1)
        slots += (replicas + surge_extra(doc, replicas)) * per_pod
    return slots


def capacity_defaults(cpu_milli, mem_bytes_total, slots):
    """等分容量律：每个容器拿 allocatable 的均等一份，Guaranteed。

    分母是上面算出的槽位数；floor 到 1m / 1Mi，保证所有容器的和不超过机器。
    """
    if slots <= 0:
        refuse("渲染集里没有可共存的容器，容量律的分母是 0：这份清单算不出默认值")
    cpu_share = max(1, int(cpu_milli // slots))
    mem_share_mib = max(1, int(mem_bytes_total // slots // (1024**2)))
    return f"{cpu_share}m", f"{mem_share_mib}Mi"


_LARGEST_CPU_RE = re.compile(r"(?m)^# largest-limit-cpu-milli: ([0-9]+)$")
_LARGEST_MEMORY_RE = re.compile(r"(?m)^# largest-limit-memory-bytes: ([0-9]+)$")


_LARGEST_SOURCE_RE = re.compile(r"(?m)^# largest-limit-source: (\S+)$")


def recorded_largest_limit(path):
    """生成文件首部记下的活声明上限（数 + 来源），离线 --check 按它重算。

    来源一起读回：核对的是**这一份产物**，它当初是量到的（live）还是给的
    （explicit），重算必须落成同一个字；只回读数值会让每一份 live 产物在离线
    核对时都被读成漂移。
    """
    try:
        text = open(path).read()
    except OSError:
        return None
    cpu = _LARGEST_CPU_RE.search(text)
    mem = _LARGEST_MEMORY_RE.search(text)
    source = _LARGEST_SOURCE_RE.search(text)
    # `render-set` 是「没量到」：哪怕数值行还在（旧产物），也不许当成一次读数。
    if not cpu or not mem or (source and source.group(1) == "render-set"):
        return None
    return int(cpu.group(1)), int(mem.group(1)), (source.group(1) if source else "recorded")


_WORKLOADS_RE = re.compile(r"(?m)^# 实测 workload-resources-json: (\{.*\})$")


def recorded_workloads(path):
    try:
        text = open(path).read()
    except OSError:
        return None
    m = _WORKLOADS_RE.search(text)
    if not m:
        return None
    try:
        return json.loads(m.group(1))
    except json.JSONDecodeError:
        return None


def live_workload_limits(namespace):
    """活工作负载的最大单容器 limits（millicores, bytes）；量不到返回 None。

    为什么上限不能只从渲染集来：自适应循环会把容器 limits 按实测抬到声明之上
    （evolution、patroni 的活声明都不在 chart 里）。只按渲染集
    算出的上限会在下一次重建时把那些 Pod 拒掉，而准入拒的是一个 Pod，现场读作
    「这一版永远滚不上来」。量不到（没有集群、没有权限、API 抖断）与「量到没有
    工作负载」分开：前者返回 None，由调用方决定退还是回落并在读数里点名。
    """
    kubectl = shlex.split(os.environ.get("COGNEVA_KUBECTL", "sudo -n k3s kubectl"))
    try:
        out = subprocess.run(
            kubectl + ["get", "deploy,sts,ds,cronjob,job", "-n", namespace, "-o", "json"],
            capture_output=True,
            text=True,
            check=True,
        )
        items = (json.loads(out.stdout) or {}).get("items") or []
    except (OSError, subprocess.CalledProcessError, json.JSONDecodeError):
        return None
    cpu_milli = 0
    mem = 0
    measured = 0
    for item in items:
        spec = item.get("spec") or {}
        if item.get("kind") == "CronJob":
            spec = (spec.get("jobTemplate") or {}).get("spec") or {}
        pod = spec.get("template", {}).get("spec") or {}
        for c in (pod.get("containers") or []) + (pod.get("initContainers") or []):
            lim = (c.get("resources") or {}).get("limits") or {}
            if lim.get("cpu"):
                if not _CPU_RE.match(str(lim["cpu"]).strip()):
                    refuse(
                        f"{namespace}/{item.get('metadata', {}).get('name')} 的容器 "
                        f"{c.get('name')} 声明了读不懂的 CPU limit {lim['cpu']!r}："
                        "量不到不是按 0 算"
                    )
                measured += 1
                cpu_milli = max(cpu_milli, int(round(cpu_cores(lim.get("cpu")) * 1000)))
            if lim.get("memory"):
                m = re.match(r"^([0-9.]+)([A-Za-z]+)$", str(lim["memory"]).strip())
                if not m or m.group(2) not in _MEM_SUFFIX:
                    refuse(
                        f"{namespace}/{item.get('metadata', {}).get('name')} 的容器 "
                        f"{c.get('name')} 声明了读不懂的内存 limit {lim['memory']!r}："
                        "量不到不是按 0 算"
                    )
                measured += 1
                mem = max(mem, mem_bytes(lim.get("memory")))
    workloads = {}
    for item in items:
        name = (item.get("metadata") or {}).get("name")
        spec = item.get("spec") or {}
        if item.get("kind") == "CronJob":
            spec = (spec.get("jobTemplate") or {}).get("spec") or {}
        pod = spec.get("template", {}).get("spec") or {}
        containers = (pod.get("containers") or []) + (pod.get("initContainers") or [])
        if not name or not containers:
            continue
        def shape_of(c):
            res = c.get("resources") or {}
            req = res.get("requests") or {}
            lim = res.get("limits") or {}
            if not lim:
                return None
            return {
                "requests": {
                    "cpu": str(req.get("cpu", lim.get("cpu", ""))).strip(),
                    "memory": str(req.get("memory", lim.get("memory", ""))).strip(),
                },
                "limits": {
                    "cpu": str(lim.get("cpu", "")).strip(),
                    "memory": str(lim.get("memory", "")).strip(),
                },
            }
        first = shape_of(containers[0])
        if not first:
            continue
        workloads[name] = first
        # 每个容器的活声明（含 sidecar / init 容器）以 `workload/container` 记下；
        # 渲染器用它覆盖所有工作负载的模板，避免每次交付把回路写回的值改回种子。
        for c in containers:
            container_name = str(c.get("name") or "").strip()
            if not container_name:
                continue
            probe = c.get("startupProbe") or {}
            ft = str(probe.get("failureThreshold", "")).strip()
            if ft:
                workloads[f"{name}/{container_name}//startupProbe"] = {
                    "requests": {"cpu": ft, "memory": ft},
                    "limits": {"cpu": ft, "memory": ft},
                }
            shape = shape_of(c)
            if not shape:
                continue
            fields = (
                shape["requests"]["cpu"],
                shape["requests"]["memory"],
                shape["limits"]["cpu"],
                shape["limits"]["memory"],
            )
            if all(fields):
                workloads[f"{name}/{container_name}"] = shape
    if measured == 0:
        # 空列表、全无 limits、命名空间写错在 API 上都长这样。0 是一个「量到」的数，
        # 而这里什么都没量到——返回 None 让调用方走「读不到」的回落与说明。
        return None
    return {"cpu_milli": cpu_milli, "memory_bytes": mem, "workloads": workloads}


def resolve_largest_limit(args):
    """活声明上限的输入：显式 > 生成文件首部 > 环境 > live cluster > 回落渲染集。

    回落（live 量不到且没人给读数）**必须留下痕迹**：首部的 source 写
    `render-set`，并在 stderr 说明只按渲染集算——运行期被抬到渲染集之上的负载
    会被这份上限拒。量不到不是绿，也不是一个默许的数。
    """
    if (
        args.largest_limit_cpu_milli is not None
        or args.largest_limit_memory_bytes is not None
    ):
        if (
            args.largest_limit_cpu_milli is None
            or args.largest_limit_memory_bytes is None
        ):
            refuse(
                "活声明上限缺输入：--largest-limit-cpu-milli 与 "
                "--largest-limit-memory-bytes 要一起给"
            )
        return {
            "cpu_milli": int(args.largest_limit_cpu_milli),
            "memory_bytes": int(args.largest_limit_memory_bytes),
            "source": "explicit",
            "workloads": (recorded_workloads(args.largest_limit_from) if args.largest_limit_from else {}) or {},
        }
    if args.largest_limit_from:
        recorded = recorded_largest_limit(args.largest_limit_from)
        if recorded is None:
            refuse(
                f"{args.largest_limit_from} 首部没有 largest-limit-* 读数；"
                "量不到不是给一个默认值"
            )
        return {
            "cpu_milli": recorded[0],
            "memory_bytes": recorded[1],
            "source": recorded[2],
            "workloads": (recorded_workloads(args.largest_limit_from) if args.largest_limit_from else {}) or {},
        }
    env_cpu = os.environ.get("COGNEVA_LARGEST_LIMIT_CPU_MILLI")
    env_mem = os.environ.get("COGNEVA_LARGEST_LIMIT_MEMORY_BYTES")
    if env_cpu or env_mem:
        if not env_cpu or not env_mem:
            refuse(
                "活声明上限缺输入：COGNEVA_LARGEST_LIMIT_CPU_MILLI 与 "
                "COGNEVA_LARGEST_LIMIT_MEMORY_BYTES 要一起给"
            )
        return {
            "cpu_milli": int(env_cpu),
            "memory_bytes": int(env_mem),
            "source": "env",
        }
    namespace = os.environ.get("COGNEVA_NAMESPACE", "cogneva")
    live = live_workload_limits(namespace)
    if live is not None:
        return {
            "cpu_milli": live["cpu_milli"],
            "memory_bytes": live["memory_bytes"],
            "source": "live",
            "workloads": live["workloads"],
        }
    # 写回路径在没有集群的构建环境里：上一份产物首部记着的读数就是这台集群量到
    # 过的数（与 pg-* 同一处置）。用它而不是回落渲染集——构建期把 max 写回 2/3Gi
    # 正是这次要修的那个自停摆。
    if args.write_values:
        recorded = recorded_largest_limit(args.write_values)
        if recorded is not None:
            print(
                "NOTE: 读不到活集群，按 "
                f"{args.write_values} 首部记下的上次读数重算（不会把 max 写回渲染集）。",
                file=sys.stderr,
            )
            return {
                "cpu_milli": recorded[0],
                "memory_bytes": recorded[1],
                "source": recorded[2],
                "workloads": recorded_workloads(args.write_values) or {},
            }
    print(
        "NOTE: 读不到活集群里工作负载的 limits（COGNEVA_NAMESPACE="
        f"{namespace}）——准入上限只按渲染集算。运行期被自适应循环抬到渲染集"
        "之上的负载会在下一次重建时被这份上限拒；连得上目标集群时重跑，或用 "
        "--largest-limit-cpu-milli/--largest-limit-memory-bytes 显式给读数。",
        file=sys.stderr,
    )
    return {"cpu_milli": None, "memory_bytes": None, "source": "render-set"}


def resolve_nodes(explicit, from_file):
    """`--nodes` > `--nodes-from` > `COGNEVA_NODES` > live cluster。

    顺序里没有任何一环会回落到 1：猜 1 与"真只有 1 个节点"在产物上完全同形，
    而前者会让多节点集群收到一份逐节点铺不开的额度。
    """
    if explicit is not None:
        nodes = int(explicit)
    elif from_file:
        nodes = recorded_nodes(from_file)
    elif os.environ.get("COGNEVA_NODES"):
        nodes = int(os.environ["COGNEVA_NODES"])
    else:
        nodes = live_nodes()
    if nodes < 1:
        refuse(f"节点数是 {nodes}：DaemonSet 至少要在一个节点上铺开，这份拓扑不算额度")
    return nodes


# cap: fixed — the admission floor is the resource loop's own quantization grid
# (CPU_QUANTUM_MILLICORES = 10m); a different floor would refuse what the loop can express.
LIMIT_RANGE_MIN_CPU = "10m"
# cap: fixed — the admission floor is the resource loop's memory grid (16Mi).
LIMIT_RANGE_MIN_MEMORY = "16Mi"
# cap: fixed — the smallest PVC admitted is the volume loop's whole-GiB grid (1Gi).
LIMIT_RANGE_PVC_MIN = "1Gi"
# cap: fixed — the default request/limit seeds before the capacity law computes
# the equal-share values; they are the seeds of one container, not a dial.
LIMIT_RANGE_SEED_CPU = "500m"
LIMIT_RANGE_SEED_MEMORY = "512Mi"
LIMIT_RANGE_SEED_REQUEST_CPU = "50m"
LIMIT_RANGE_SEED_REQUEST_MEMORY = "64Mi"


def governance_inputs(_values_path=None, _profile_path=None):
    """Fixed LimitRange policy values; profile switches live in the renderer."""
    return {
        "default_cpu": LIMIT_RANGE_SEED_CPU,
        "default_memory": LIMIT_RANGE_SEED_MEMORY,
        "default_request_cpu": LIMIT_RANGE_SEED_REQUEST_CPU,
        "default_request_memory": LIMIT_RANGE_SEED_REQUEST_MEMORY,
        "min_cpu": LIMIT_RANGE_MIN_CPU,
        "min_memory": LIMIT_RANGE_MIN_MEMORY,
        "pvc_min": LIMIT_RANGE_PVC_MIN,
    }


def emit_workload_resources_json(args):
    """渲染器要的 COGNEVA_WORKLOAD_RESOURCES_JSON：活集群优先，读不到按记录快照。

    每一格 requests/limits 都是读数：量不到活集群时回落到投影产物首部记下的
    上一次读数；两处都没有就拒绝出数，而不是编一份默认声明。输出是写进
    COGNEVA_WORKLOAD_RESOURCES_JSON 的扁平对象（渲染器的形状）；来源打在
    stderr，stdout 只有那一份 JSON。
    """
    namespace = os.environ.get("COGNEVA_NAMESPACE", "cogneva")
    workloads = None
    source = None
    live = live_workload_limits(namespace)
    if live is not None:
        workloads = live["workloads"]
        source = "live"
    else:
        snapshot = args.workload_resources_from or args.write_values
        if snapshot:
            recorded = recorded_workloads(snapshot)
            if recorded:
                workloads = recorded
                source = "recorded"
    if workloads is None:
        where = args.workload_resources_from or args.write_values
        print(
            "FAIL: 读不到活集群里工作负载的 requests/limits（COGNEVA_NAMESPACE="
            f"{namespace}），也没有可回落的记录快照"
            + (f"（{where} 首部没有 `# 实测 workload-resources-json:`）" if where else "")
            + "：COGNEVA_WORKLOAD_RESOURCES_JSON 是渲染输入，量不到不编一个数。",
            file=sys.stderr,
        )
        return 2
    flat = {}
    for name, spec in workloads.items():
        req = spec.get("requests") or {}
        lim = spec.get("limits") or {}
        flat[name] = {
            "requests_cpu": str(req.get("cpu", "")).strip(),
            "requests_memory": str(req.get("memory", "")).strip(),
            "limits_cpu": str(lim.get("cpu", "")).strip(),
            "limits_memory": str(lim.get("memory", "")).strip(),
        }
    print(f"NOTE: workload resources came from {source}", file=sys.stderr)
    print(json.dumps(flat, sort_keys=True, separators=(",", ":")))
    return 0


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--rendered", help="渲染产物目录或单个 YAML")
    ap.add_argument(
        "--values", help="chart values.yaml（读 LimitRange 默认值/上下限）"
    )
    ap.add_argument("--profile", help="profile values（读 LimitRange 覆盖）")
    ap.add_argument("--nodes", type=int, help="拓扑：节点数（离线渲染时显式给）")
    ap.add_argument(
        "--nodes-from", help="拓扑：从这份生成文件首部的 `# topology-nodes:` 读"
    )
    ap.add_argument("--write-values")
    ap.add_argument("--write-quota")
    ap.add_argument("--capacity-cpu-milli", type=int, help="容量律分子：全集群 allocatable 的 CPU（millicores）")
    ap.add_argument("--capacity-memory-bytes", type=int, help="容量律分子：全集群 allocatable 的内存（bytes）")
    ap.add_argument(
        "--capacity-storage-bytes",
        type=int,
        help="盘的总量：Ready 节点 allocatable.ephemeral-storage 之和（bytes）",
    )
    ap.add_argument(
        "--capacity-storage-max-bytes",
        type=int,
        help="盘的单台最大值：最大的一台 Ready 节点的 ephemeral-storage（bytes）",
    )
    ap.add_argument(
        "--capacity-from", help="从这份生成文件首部的 capacity-* 行重算（离线 --check 用）"
    )
    ap.add_argument("--default-cpu")
    ap.add_argument("--default-memory")
    ap.add_argument("--default-request-cpu")
    ap.add_argument("--default-request-memory")
    ap.add_argument("--min-cpu")
    ap.add_argument("--min-memory")
    ap.add_argument("--pvc-min")
    ap.add_argument("--pg-sharing", type=int, help="PG 共享进程数（chart 的 lit 常数）")
    ap.add_argument("--pg-pools", type=int, help="每进程的池数（storage 插件的 POSTGRES_POOL_COUNT）")
    ap.add_argument("--pg-in-use-peak", type=int, help="每池实测并发峰值（已发布读数）")
    ap.add_argument("--pg-pool-max", type=int, help="峰值当时的每池上限")
    ap.add_argument("--pg-from", help="从这份生成文件首部的 pg-* 行重算（离线 --check 用）")
    ap.add_argument(
        "--largest-limit-cpu-milli",
        type=int,
        help="活工作负载里最大单容器 CPU limit（millicores）；LimitRange max 必须 ≥ 它",
    )
    ap.add_argument(
        "--largest-limit-memory-bytes",
        type=int,
        help="活工作负载里最大单容器内存 limit（bytes）",
    )
    ap.add_argument(
        "--largest-limit-from",
        help="从这份生成文件首部的 largest-limit-* 行重算（离线 --check 用）",
    )
    ap.add_argument("--check", action="store_true")
    ap.add_argument(
        "--render-env",
        action="store_true",
        help="print the COGNEVA_* env the renderer consumes for the LimitRange inputs",
    )
    ap.add_argument(
        "--workload-resources-json",
        action="store_true",
        help="print COGNEVA_WORKLOAD_RESOURCES_JSON (live cluster first, recorded snapshot fallback)",
    )
    ap.add_argument(
        "--workload-resources-from",
        help="从这份生成文件首部的 `# 实测 workload-resources-json:` 读记录快照（离线复算用）",
    )
    ap.add_argument(
        "--admission-defaults",
        action="store_true",
        help="渲染输入是治理层关闭的 raw 一遍：未声明维度按本次容量律导出的准入默认值计，而不是按 0",
    )
    ap.add_argument("--quiet", action="store_true")
    args = ap.parse_args()

    if args.workload_resources_json:
        return emit_workload_resources_json(args)
    if not args.rendered:
        ap.error("--rendered is required unless --workload-resources-json is given")

    declared = governance_inputs(args.values, args.profile)
    nodes = resolve_nodes(args.nodes, args.nodes_from)

    docs = render_docs(args.rendered)
    # 容量律默认值：分子是目标集群的 allocatable，分母是本渲染集的共存槽位。
    # 输入只认三种：显式给（CI 夹具）、生成文件首部（离线）、live cluster。
    capacity = None
    storage_capacity = None
    if args.capacity_from:
        loaded = capacity_from_file(args.capacity_from)
        if loaded is None:
            refuse(
                f"{args.capacity_from} 首部没有 capacity-* 读数；量不到不是给一个默认值"
            )
        capacity, storage_capacity = loaded
    elif args.capacity_cpu_milli is not None or args.capacity_memory_bytes is not None:
        if args.capacity_cpu_milli is None or args.capacity_memory_bytes is None:
            refuse("容量律缺输入：--capacity-cpu-milli 与 --capacity-memory-bytes 要一起给")
        capacity = (args.capacity_cpu_milli, args.capacity_memory_bytes)
        if args.capacity_storage_bytes is not None or args.capacity_storage_max_bytes is not None:
            if (
                args.capacity_storage_bytes is None
                or args.capacity_storage_max_bytes is None
            ):
                refuse(
                    "盘的容量缺输入：--capacity-storage-bytes 与 "
                    "--capacity-storage-max-bytes 要一起给"
                )
            storage_capacity = (
                args.capacity_storage_bytes,
                args.capacity_storage_max_bytes,
            )
    elif os.environ.get("COGNEVA_CAPACITY_CPU_MILLI") or os.environ.get(
        "COGNEVA_CAPACITY_MEMORY_BYTES"
    ):
        cpu_env = os.environ.get("COGNEVA_CAPACITY_CPU_MILLI", "")
        mem_env = os.environ.get("COGNEVA_CAPACITY_MEMORY_BYTES", "")
        if not cpu_env or not mem_env:
            refuse(
                "容量律缺输入：COGNEVA_CAPACITY_CPU_MILLI 与 "
                "COGNEVA_CAPACITY_MEMORY_BYTES 要一起给"
            )
        capacity = (int(cpu_env), int(mem_env))
        ssum = os.environ.get("COGNEVA_CAPACITY_STORAGE_BYTES")
        smax = os.environ.get("COGNEVA_CAPACITY_STORAGE_MAX_BYTES")
        if ssum and smax:
            storage_capacity = (int(ssum), int(smax))
    else:
        capacity, storage_capacity = live_capacity()
    slots = pod_slots(docs, nodes)
    derived_cpu, derived_mem = capacity_defaults(capacity[0], capacity[1], slots)

    for name in ("min_cpu", "min_memory", "pvc_min"):
        if getattr(args, name) is None:
            setattr(args, name, declared[name])
    # 这四个不再从 values 读：容量律是唯一来源。显式 flag 只给夹具。
    args.default_cpu = args.default_cpu or derived_cpu
    args.default_memory = args.default_memory or derived_mem
    args.default_request_cpu = args.default_request_cpu or derived_cpu
    args.default_request_memory = args.default_request_memory or derived_mem

    largest_limit = resolve_largest_limit(args)
    # 只记渲染集里点名的那些工作负载：活读里还有部署器自己建的判据 Job、评测台
    # 临时 Pod 之类，它们每次运行换名字；带进产物会让「重渲染」每次都不同，而
    # 模板只消费渲染集里的 workload。
    declared_names = {
        (doc.get("metadata") or {}).get("name")
        for doc in docs
        if doc.get("kind") in ("Deployment", "StatefulSet", "DaemonSet", "Job", "CronJob")
    }
    if largest_limit.get("workloads"):
        largest_limit["workloads"] = {
            name: spec
            for name, spec in largest_limit["workloads"].items()
            if name in declared_names
        }
    if args.admission_defaults:
        # raw 渲染跳过了治理层，文档里没有 LimitRange；最终渲染会发出的那条
        # 准入默认正好是这一轮容量律导出的四格。按 0 计会把额度算成只装得下
        # 已声明资源的 Pod，而未声明维度的 Pod 在准入时会被填上默认值。
        admission = (
            cpu_cores(args.default_request_cpu),
            mem_bytes(args.default_request_memory),
            cpu_cores(args.default_cpu),
            mem_bytes(args.default_memory),
        )
    else:
        admission = admission_defaults(docs)
    p = project(
        docs,
        nodes,
        default_cpu=args.default_cpu,
        default_memory=args.default_memory,
        pvc_min=args.pvc_min,
        storage_capacity=storage_capacity,
        largest_limit_cpu_milli=largest_limit["cpu_milli"] or 0,
        largest_limit_memory_bytes=largest_limit["memory_bytes"] or 0,
        admission=admission,
    )
    p.update(
        {
            "_nodes": nodes,
            "_runtime_cpu": fmt_cpu(0),
            "_runtime_mem": fmt_mem(0),
            "_capacity": {
                "cpu": capacity[0],
                "mem": capacity[1],
                "slots": slots,
                "storage": storage_capacity,
            },
            "_default_cpu": args.default_cpu,
            "_default_mem": args.default_memory,
            "_default_request_cpu": args.default_request_cpu,
            "_default_request_mem": args.default_request_memory,
            "_min_cpu": args.min_cpu,
            "_min_mem": args.min_memory,
            "_pvc_min": args.pvc_min,
            "_largest": largest_limit,
        }
    )

    # 准入上限必须 ≥ 活声明：这条在算式里是 max()，恒成立；写在算完之后是为了守住
    # 「算式被人改小」这一类改动——那时它不红在最显眼的那一行，而是红成一次 FailedCreate。
    if largest_limit.get("cpu_milli") and cpu_cores(p["maxCpu"]) * 1000 < largest_limit["cpu_milli"]:
        refuse(
            f"投影的 maxCpu={p['maxCpu']} 小于活工作负载声明的最大 CPU limit "
            f"({largest_limit['cpu_milli']}m)：那份 Pod 下一次重建会被准入拒"
        )
    if largest_limit.get("memory_bytes") and mem_bytes(p["maxMemory"]) < largest_limit["memory_bytes"]:
        refuse(
            f"投影的 maxMemory={p['maxMemory']} 小于活工作负载声明的最大内存 limit "
            f"({largest_limit['memory_bytes']} bytes)：那份 Pod 下一次重建会被准入拒"
        )

    pg = None
    if args.pg_in_use_peak is not None or args.pg_pool_max is not None or args.pg_sharing is not None or args.pg_pools is not None:
        missing = [
            name
            for name, value in (
                ("--pg-sharing", args.pg_sharing),
                ("--pg-pools", args.pg_pools),
                ("--pg-in-use-peak", args.pg_in_use_peak),
                ("--pg-pool-max", args.pg_pool_max),
            )
            if value is None
        ]
        if missing:
            print(
                "FAIL: 连接上限的推导缺输入：%s（量不到不是给一个默认值）" % " ".join(missing),
                file=sys.stderr,
            )
            return 2
        pg = {
            "sharing": args.pg_sharing,
            "pools": args.pg_pools,
            "in_use_peak": args.pg_in_use_peak,
            "pool_max": args.pg_pool_max,
        }
    elif args.pg_from:
        pg = pg_from_file(args.pg_from)
        if pg is None:
            print(
                "FAIL: %s 首部没有 pg-* 读数；量不到不是给一个默认值" % args.pg_from,
                file=sys.stderr,
            )
            return 2
    if pg is not None:
        pg["max"] = postgres_max_connections(
            pg["in_use_peak"], pg["pool_max"], pg["sharing"], pg["pools"]
        )
    p["_pg"] = pg

    if args.render_env:
        largest = p.get("_largest") or {}
        source = largest.get("source")
        if source == "live":
            render_source = "live"
        elif source in ("explicit", "env"):
            render_source = "published"
        else:
            render_source = "unmeasured"
        env_lines = {
            "COGNEVA_DEFAULT_CPU": p["_default_cpu"],
            "COGNEVA_DEFAULT_MEMORY": p["_default_mem"],
            "COGNEVA_DEFAULT_REQUEST_CPU": p["_default_request_cpu"],
            "COGNEVA_DEFAULT_REQUEST_MEMORY": p["_default_request_mem"],
            "COGNEVA_MIN_CPU": p["_min_cpu"],
            "COGNEVA_MIN_MEMORY": p["_min_mem"],
            "COGNEVA_PVC_DEFAULT_STORAGE": p["_pvc_min"],
            "COGNEVA_PVC_MAX_STORAGE": p["pvcMaxStorage"],
            "COGNEVA_PVC_MIN_STORAGE": p["_pvc_min"],
            "COGNEVA_LARGEST_LIMIT_SOURCE": render_source,
        }
        if render_source != "unmeasured":
            env_lines["COGNEVA_LARGEST_LIMIT_CPU_MILLI"] = largest.get("cpu_milli", 0)
            env_lines["COGNEVA_LARGEST_LIMIT_MEMORY_BYTES"] = largest.get(
                "memory_bytes", 0
            )
        env_lines["COGNEVA_TOTAL_NODES"] = p["_nodes"]
        storage = (p.get("_capacity") or {}).get("storage")
        if storage:
            env_lines["COGNEVA_CLUSTER_DISK_CAPACITY_BYTES"] = storage[0]
        for key, value in env_lines.items():
            print(f"{key}={shlex.quote(str(value))}")
        return 0

    targets = []
    if args.write_values:
        targets.append((args.write_values, "values"))
    if args.write_quota:
        targets.append((args.write_quota, "quota"))

    def document(path, kind):
        # 没有显式给读数时，比对按**这一份产物自己的首部**重算：离线 --check 与
        # 当初写出它的那一跑用同一组输入，读数不需要在调用处再传一遍。
        # 核对一份已有产物时，按**这一份自己的首部**重算：读数与天花板同源，
        # 否则会写出「天花板按新读数、首部记旧读数」的自相矛盾产物，下一次核对
        # 永远红。写回路径不在这里改：它一律用 resolve 出来的那份读数。
        if args.check and largest_limit["source"] != "explicit":
            recorded = recorded_largest_limit(path)
            if recorded is not None:
                p["_largest"] = {
                    "cpu_milli": recorded[0],
                    "memory_bytes": recorded[1],
                    "source": recorded[2],
                    "workloads": recorded_workloads(path) or {},
                }
                p["maxCpu"] = fmt_cpu(
                    max(
                        p.get("_max_container_cpu", 0.0),
                        cpu_cores(p.get("_default_cpu")),
                        recorded[0] / 1000.0,
                    )
                )
                p["maxMemory"] = fmt_mem(
                    max(
                        p.get("_max_container_mem", 0),
                        mem_bytes(p.get("_default_mem")),
                        recorded[1],
                    )
                )
        target_pg = p.get("_pg")
        if target_pg is None:
            target_pg = pg_from_file(path)
        if target_pg is not None and "max" not in target_pg:
            target_pg = dict(target_pg)
            target_pg["max"] = postgres_max_connections(
                target_pg["in_use_peak"],
                target_pg["pool_max"],
                target_pg["sharing"],
                target_pg["pools"],
            )
        p["_pg"] = target_pg
        return values_document(p) if kind == "values" else quota_document(p)

    if args.check:
        # 零份比对与「两份都与渲染集一致」印的是同一句话。`--check` 单独跑（没给
        # --write-values/--write-quota）时 targets 是空表，下面的循环一次也不进，
        # drift 自然是空的，于是这一跑什么都没证明却印 OK。判 3：没判成，不是通过。
        if not targets:
            print(
                "FAIL: --check 没有可比对的投影产物：既没给 --write-values 也没给 "
                "--write-quota，零份文件与「全部一致」在输出上同形",
                file=sys.stderr,
            )
            return 3
        drift = []
        for path, kind in targets:
            if not os.path.exists(path):
                drift.append(f"{path}: 不存在（投影产物没生成）")
                continue
            text = document(path, kind)
            current = open(path).read()
            if current != text:
                drift.append(f"{path}: 与投影不一致（改工作负载后没重新投影，或被人手改了）")
        if drift:
            for line in drift:
                print(f"FAIL: {line}", file=sys.stderr)
            print(
                "      重跑 bash deploy/scripts/render-deploy.sh 会让投影重算并写回。",
                file=sys.stderr,
            )
            return 1
        if not args.quiet:
            print("GOVERNANCE PROJECTION OK：额度与渲染集一致")
        return 0

    for path, kind in targets:
        text = document(path, kind)
        os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
        with open(path, "w") as fh:
            fh.write(text)
    if not args.quiet:
        d = p["_detail"]
        print(
            "GOVERNANCE PROJECTION: "
            f"limits {p['limitsCpu']} 核 / {p['limitsMemory']} "
            f"（渲染集声明和 + Job + 重叠 = {p['limitsCpu']}；"
            f"替运行期 Pod 留 {p['_runtime_cpu']}——产品自建的那类自行抬额度），"
            f"拓扑 {p['_nodes']} 节点，"
            f"requests {p['requestsCpu']} 核 / {p['requestsMemory']}，"
            f"pods {p['pods']}，"
            # 声明和一起印：额度的稳态占比只有两个变量（额度、声明和），少印一个，
            # 读的人就得自己把渲染集再求和一遍才能说「这个余量够不够」。
            f"storage {p['requestsStorage']}"
            f"（声明和 {d['storage'] / (1024**3):.2f}GiB，余量 {STORAGE_HEADROOM:g}×）"
        )
    return 0


if __name__ == "__main__":
    sys.exit(main())
