#!/usr/bin/env bash
# 治理数值的结构判据：ResourceQuota 的额度与 LimitRange 的上下限是**命名空间
# 准入**面，而声明它们的是同一套清单里的工作负载与卷。两者必须自洽，否则这套
# 清单装不进自己的命名空间——而失败发生在安装/落地时，读到的错误是"声明越界"，
# 跟"新版本好不好"毫无关系，却足以让整条落地通道停下（实机事故：卷声明和
# 实测 188Gi vs 配额 110Gi，三个 PVC 被拒，落地通道断了整天）。数值本身是策略，
# 由 values 定；这个脚本不管数值该是多少，只管它们彼此不矛盾，并把头寸打出来，
# 让"剩多少"永远可见而不是靠人记。
#
# 校核的四条（都从渲染产物推导，不重复 values 里的任何常量）：
#   1. 每条卷声明都在 LimitRange 的 PVC 上下限内
#   2. 卷声明之和 ≤ ResourceQuota 的 requests.storage，且头寸 > 0（打印头寸）
#   3. 每个容器显式声明的 requests/limits 都在 LimitRange 的容器上下限内；
#      LimitRange 自己的 default/defaultRequest 也要在上下限内
#   4. 工作负载的单副本下限和（副本数 × 每 Pod 请求，DaemonSet 按 1 计），
#      **加上部署器运行期必然自己创建的判据 Job**，**再加 ResourceQuota 注解
#      声明的运行期自建 Pod**（注解是投影替**别人**建的 Pod 留的额度；产品自己
#      建的那类——评测台——在创建前按线上部署的容器声明自行抬额度、Pod 消失后
#      放回，不计在这里），≤ quota 的 cpu/memory 额度。
#      本门按每个 DaemonSet 1 份、每份并发 Job 1 份计，所以这是一个**下限**：下限
#      越界必定越界，下限不越界不等于多节点下也不越界（多节点那份由投影按 live
#      节点数算进额度，本门不读它）。后两项不是外推的下限——判据 Job 每一次滚动
#      都在，别人按需建的 Pod 就在，且它们都记在同一只配额的 used 上；把它们挡在
#      判词之外，就是让必然到达的量躲在「头寸」那行后面（两次实测都是这么越界的：
#      判据 Job 一次、运行期自建 Pod 一次）。注解缺失报错，不当作 0。
#
# 本门读的是**声明值**（渲染产物里的 `spec.hard`），不与 live 集群那只 ResourceQuota
# 比对。所以本门绿只说「声明的天花板容得下声明的工作负载」——**不等于**「集群此刻装得下」。
# 后者是运行期准入预检的判词（部署器在替换 Pod 前读 live `resourcequota` + 目标
# Deployment 再判）。live 偏离声明时（手工 apply 过旧值、或声明已改但尚未落地），
# **以运行期预检为准，不以本门为准**——本门对 live 一无所知，绿是本分不是保证。
#
# 用法：bash deploy/scripts/check-governance-consistency.sh <渲染产物目录>
#       bash deploy/scripts/check-governance-consistency.sh deploy/rendered/k3s-single
set -euo pipefail

DIR="${1:?用法: check-governance-consistency.sh <渲染产物目录>}"
[ -d "$DIR" ] || { echo "目录不存在：$DIR" >&2; exit 2; }
command -v python3 >/dev/null || { echo "缺少依赖：python3" >&2; exit 2; }

python3 - "$DIR" <<'PYEOF'
import glob, os, re, sys

import yaml

DIR = sys.argv[1]
PROFILE = os.path.basename(DIR.rstrip('/'))

_SUFFIX = {
    '': 1, 'm': 1e-3,
    'k': 1e3, 'M': 1e6, 'G': 1e9, 'T': 1e12, 'P': 1e15, 'E': 1e18,
    'Ki': 2 ** 10, 'Mi': 2 ** 20, 'Gi': 2 ** 30, 'Ti': 2 ** 40, 'Pi': 2 ** 50, 'Ei': 2 ** 60,
}


def qty(text):
    """K8s 数量串 → 浮点数。只认十进制与二进制后缀，不认 '1.5Gi' 之外的写法。"""
    m = re.fullmatch(r'(\d+(?:\.\d+)?)([a-zA-Z]*)', str(text).strip())
    if not m or m.group(2) not in _SUFFIX:
        raise ValueError(f"无法解析数量 {text!r}")
    return float(m.group(1)) * _SUFFIX[m.group(2)]


def size(value):
    for unit, div in (('Gi', 2 ** 30), ('Mi', 2 ** 20), ('Ki', 2 ** 10)):
        if abs(value) >= div:
            return f"{value / div:.1f}{unit}"
    return f"{value:.0f}B"


def milli(cpu):
    return f"{cpu * 1000:.0f}m"


def pct(part, whole):
    return f"{100.0 * part / whole:.1f}%" if whole else "n/a"


docs = []
for path in sorted(glob.glob(os.path.join(DIR, '*.yaml'))):
    with open(path) as fh:
        docs.extend(d for d in yaml.safe_load_all(fh) if d and d.get('kind'))

by_kind = {}
for d in docs:
    by_kind.setdefault(d['kind'], []).append(d)

quotas = by_kind.get('ResourceQuota', [])
limits = by_kind.get('LimitRange', [])
claims = by_kind.get('PersistentVolumeClaim', [])
# Job 也在名单里：下面的注释一直写「并发 Job 按 1 计」，而这里原先只枚举四种，
# 声明的覆盖面比代码大（今天渲染集里没有 Job，所以数字没动过；但「有 Job 就漏算」
# 这件事必须由代码而不是由运气来保证）。
workloads = [d for k in ('Deployment', 'StatefulSet', 'DaemonSet', 'CronJob', 'Job')
             for d in by_kind.get(k, [])]


def workload_pod(doc):
    """The Pod template of any workload kind, including CronJob's jobTemplate."""
    spec = doc.get('spec') or {}
    if doc.get('kind') == 'CronJob':
        return ((((spec.get('jobTemplate') or {}).get('spec') or {}).get('template') or {})
                .get('spec') or {})
    return ((spec.get('template') or {}).get('spec') or {})


if not quotas and not limits:
    # 「profile 关掉了治理」（k8s-standard 默认 enabled=false）与「这一份渲染什么都没
    # 产出」在产物上是同一种形状：没有这两类对象。区别在于后者连工作负载都没有。
    # 不分开的话，渲染塌成空目录时本脚本印的是一句 SKIP、退 0，读起来与「治理关了、
    # 没必要核」一模一样，而下游拿到的是空清单。
    if not workloads and not claims:
        sys.exit(
            f"GOVERNANCE 校验失败 [{PROFILE}]：{DIR} 里一个工作负载、一条卷声明都没有读到——"
            f"这是渲染没产出东西，与「profile 关掉了治理」不是一回事"
        )
    print(
        f"GOVERNANCE SKIP [{PROFILE}]：未渲染 ResourceQuota/LimitRange（resourceGovernance.enabled=false），"
        f"无数值可核；渲染集里的 {len(workloads)} 个工作负载与 {len(claims)} 条卷声明本轮没有天花板"
    )
    sys.exit(0)
if len(quotas) > 1 or len(limits) > 1:
    sys.exit(f"GOVERNANCE 校验失败 [{PROFILE}]：命名空间治理对象应各至多一个，实得 quota={len(quotas)} limitrange={len(limits)}")

hard = (quotas[0].get('spec', {}).get('hard') or {}) if quotas else {}
lr_container, lr_pvc = None, None
for entry in (limits[0].get('spec', {}).get('limits') or []) if limits else []:
    if entry.get('type') == 'Container':
        lr_container = entry
    elif entry.get('type') == 'PersistentVolumeClaim':
        lr_pvc = entry

errors = []
notes = []


def workload_claim_storage(doc):
    """StatefulSet 的 volumeClaimTemplates 也是卷声明——控制器按它建 PVC，
    照样进命名空间的 requests.storage 账、照样受 LimitRange 的 PVC 上限约束。
    只数 PersistentVolumeClaim 对象会把这一份漏掉（漏掉的是配额账上真实存在
    的 15Gi）。"""
    out = []
    for tpl in (doc.get('spec') or {}).get('volumeClaimTemplates') or []:
        # 每一层都写 `or {}`：声明量缺席是合法形态（尺寸由命名空间的 PVC
        # 默认值给，而那个默认值本身就是投影出来的）。上一版在这里直接
        # `.get` 下一层，遇到 `requests:` 渲染成空（null）就让门崩成
        # AttributeError——那是把「没声明」读成了「门坏了」。
        raw = ((((tpl.get('spec') or {}).get('resources') or {}).get('requests') or {})
               .get('storage'))
        if raw is not None:
            out.append((f"{doc['metadata']['name']}/{tpl.get('metadata', {}).get('name')}", raw))
    return out


# 卷声明：逐条核单卷上限，再核总和与配额。
declarations = [(d['metadata']['name'],
                 ((((d.get('spec') or {}).get('resources') or {}).get('requests') or {})
                  .get('storage')))
                for d in claims]
declarations = [(n, raw) for n, raw in declarations if raw is not None]
for doc in workloads:
    declarations.extend(workload_claim_storage(doc))

# 天花板的两项各是一批判据的输入：`type: Container` 给判据 3 与判据 4 的「没显式
# 声明的容器按默认值算」，`type: PersistentVolumeClaim` 给卷声明的单卷上下限。
# 模板把这两项无条件写出来，所以少一项不是「这一类没有边界」，而是这份产物少了
# 半张天花板——而缺的那一半让对应判据整段 `continue`，印出来的却是「自洽」。
# 判据 4 尤其如此：容器不写 requests 时它按 LimitRange 的默认值补，补不上的 Pod
# 记成 0，和偏小而绿，正是实例里那次「头寸看着还有、准入已经拒人」的方向。
if workloads and lr_container is None:
    errors.append(
        "LimitRange 里没有 type: Container 那一项：容器的上下限没得比，"
        "判据 3 与判据 4 的默认值回填整段跳过——没写 requests 的容器会被算成 0，"
        "头寸偏大而判词照旧说自洽")
if declarations and lr_pvc is None:
    errors.append(
        f"LimitRange 里没有 type: PersistentVolumeClaim 那一项：{len(declarations)} 条"
        "卷声明没有单卷上下限可比，判据 1 整段跳过")

total_storage, largest = 0.0, None
if declarations:
    for name, raw in declarations:
        value = qty(raw)
        total_storage += value
        if largest is None or value > largest[1]:
            largest = (name, value)
        if lr_pvc:
            upper = lr_pvc.get('max', {}).get('storage')
            lower = lr_pvc.get('min', {}).get('storage')
            if upper is not None and value > qty(upper):
                errors.append(
                    f"卷声明 {name} = {raw} 超过 LimitRange 单卷上限 {upper}"
                    f"（声明越界在安装面直接被拒，不是更安全而是装不进来）")
            if lower is not None and value < qty(lower):
                errors.append(f"卷声明 {name} = {raw} 低于 LimitRange 单卷下限 {lower}")

if 'requests.storage' in hard:
    ceiling = qty(hard['requests.storage'])
    headroom = ceiling - total_storage
    if headroom <= 0:
        relation = '超过' if total_storage > ceiling else '等于'
        errors.append(
            f"卷声明之和 {size(total_storage)} {relation}配额 requests.storage "
            f"{hard['requests.storage']}：没有头寸，再添一条卷声明或调大任何一条"
            f"都会让这套清单装不进自己的命名空间")
    else:
        notes.append(
            f"卷声明之和 {size(total_storage)} ≤ 配额 {hard['requests.storage']}，"
            f"头寸 {size(headroom)} ({pct(headroom, ceiling)})")
elif declarations:
    notes.append(f"卷声明之和 {size(total_storage)}（配额未设 requests.storage，不校核上限）")

if lr_pvc and largest:
    upper = lr_pvc.get('max', {}).get('storage')
    notes.append(
        f"最大单卷声明 {size(largest[1])} ({largest[0]})"
        + (f" ≤ 单卷上限 {upper}" if upper else "（LimitRange 未设单卷上限）"))

# 容器：显式声明逐条核上下限；LimitRange 自己的默认值也要自洽（默认值是给
# 未声明资源的容器用的，默认值越界等于默认就违规）。
if lr_container:
    lo, hi = lr_container.get('min') or {}, lr_container.get('max') or {}

    def bound_error(where, face, key, raw):
        value = qty(raw)
        if key in lo and value < qty(lo[key]):
            return f"{where} {face}.{key} = {raw} 低于 LimitRange min.{key} = {lo[key]}"
        if key in hi and value > qty(hi[key]):
            return f"{where} {face}.{key} = {raw} 超过 LimitRange max.{key} = {hi[key]}"
        return None

    checked = 0
    for doc in workloads:
        pod = workload_pod(doc)
        for c in (pod.get('containers') or []) + (pod.get('initContainers') or []):
            res = c.get('resources') or {}
            where = f"{doc['kind']}/{doc['metadata']['name']} [{c.get('name')}]"
            for face in ('requests', 'limits'):
                for key, raw in (res.get(face) or {}).items():
                    if key not in lo and key not in hi:
                        continue
                    checked += 1
                    if msg := bound_error(where, face, key, raw):
                        errors.append(msg)
    for face in ('default', 'defaultRequest'):
        for key, raw in (lr_container.get(face) or {}).items():
            if msg := bound_error("LimitRange 自身", face, key, raw):
                errors.append(msg + "（未声明资源的容器会拿到这个默认值）")
    for key, raw in (lr_container.get('defaultRequest') or {}).items():
        cap = (lr_container.get('default') or {}).get(key)
        if cap is not None and qty(raw) > qty(cap):
            errors.append(
                f"LimitRange 自身 defaultRequest.{key} = {raw} 超过 default.{key} = {cap}"
                f"（请求大于上限，容器一旦用默认值就被拒）")
    notes.append(f"容器显式声明 {checked} 项，均在 LimitRange 边界内")

# 部署器在推进时**自己创建**的那个判据 Job：它的资源面声明在进化 ConfigMap 里
# （渲染产物中读得到），但 Job 对象本身不是这个渲染集里的工作负载——渲染期不存
# 在，运行期必定存在。上面那条头寸因此看不见它：实机读数是渲染集 16400m + 判据
# Job 2000m > 配额 17，而头寸那一行照旧打「600m」，准入被拒时读文件读不出所以然。
# 这里把它一起算进判词：这个 Job 每一次滚动都在，越界不是多节点外推而是每次都发生。
def runtime_rollout_job():
    # 部署面可以不写这四个覆盖值（现在的形态）：那时 Job 的容器不声明资源，
    # 准入按 LimitRange 的 Container 默认值填。判词要按准入会填的那组算，
    # 不是按 0 算——按 0 算的头寸恰好放不下这个 Job 自己的默认层。
    defaults = {'limits': {}, 'requests': {}}
    for entry in (limits[0].get('spec', {}).get('limits') or []) if limits else []:
        if entry.get('type') == 'Container':
            defaults = {
                'limits': entry.get('default') or {},
                'requests': entry.get('defaultRequest') or {},
            }
            break
    for cm in by_kind.get('ConfigMap', []):
        data = cm.get('data') or {}
        if str(data.get('COGNEVA_MAINLINE_DEPLOYER_ENABLED', '')).lower() != 'true':
            continue
        declared = {
            'requests.cpu': data.get('COGNEVA_MAINLINE_DEPLOYER_ROLLOUT_JOB_CPU_REQUEST'),
            'requests.memory': data.get('COGNEVA_MAINLINE_DEPLOYER_ROLLOUT_JOB_MEMORY_REQUEST'),
            'limits.cpu': data.get('COGNEVA_MAINLINE_DEPLOYER_ROLLOUT_JOB_CPU_LIMIT'),
            'limits.memory': data.get('COGNEVA_MAINLINE_DEPLOYER_ROLLOUT_JOB_MEMORY_LIMIT'),
        }
        for key, side, field in (
            ('requests.cpu', 'requests', 'cpu'), ('requests.memory', 'requests', 'memory'),
            ('limits.cpu', 'limits', 'cpu'), ('limits.memory', 'limits', 'memory'),
        ):
            if declared[key] is None:
                declared[key] = defaults[side].get(field)
        if declared['limits.cpu'] is None:
            continue
        return {'config': cm['metadata']['name'], **declared}
    return None


runtime_job = runtime_rollout_job()


# 运行期按需建的 Pod（评测台、验收演练）占多少 limits 额度，只在 ResourceQuota
# 的注解里声明得出来：它们由运行方按需创建，没有任何渲染集工作负载能推出它们的
# 大小。2026-10-19 的准入越界正是这一截——稳态 + 判据 Job 小于额度，而用了额度
# 的一半以上被运行时 Pod 占着，部署器的滚动 Job 在准入被拒。
# 缺注解不当作 0：那样门禁会替一个从没声明过的量算头寸，与事故前那行「头寸
# 1.8Gi」的实测读数正是同一种错觉。返回错误标记，让判词点名缺的是哪一个。
def runtime_pod_budget():
    if not quotas:
        return None
    ann = (quotas[0].get('metadata') or {}).get('annotations') or {}
    out = {}
    for unit, key in (('cpu', 'cogneva.io/runtime-pods-limits-cpu'),
                      ('memory', 'cogneva.io/runtime-pods-limits-memory')):
        raw = ann.get(key)
        if raw is None or not str(raw).strip():
            return {'error': key}
        out[unit] = str(raw).strip()
    return out


runtime_pods = runtime_pod_budget()

# 工作负载的单副本下限和 vs quota（cpu/memory）。
for face, quota_key, unit in (('requests', 'requests.cpu', 'cpu'),
                             ('requests', 'requests.memory', 'memory'),
                             ('limits', 'limits.cpu', 'cpu'),
                             ('limits', 'limits.memory', 'memory')):
    if quota_key not in hard or not lr_container:
        continue
    default_face = 'defaultRequest' if face == 'requests' else 'default'
    totals = 0.0
    for doc in workloads:
        spec = doc.get('spec') or {}
        if doc['kind'] in ('Deployment', 'StatefulSet'):
            # Keep an explicit scale-to-zero (evolution-standby) at zero; the
            # previous coercion turned it into one running replica.
            replicas = spec.get('replicas', 1)
            if replicas is None:
                replicas = 0
        elif doc['kind'] == 'CronJob':
            replicas = ((spec.get('jobTemplate') or {}).get('spec') or {}).get('parallelism') or 1
        elif doc['kind'] == 'Job':
            replicas = spec.get('parallelism') or 1
        else:
            replicas = 1
        pod = workload_pod(doc)

        def side(containers):
            total = 0.0
            for c in containers or []:
                declared = ((c.get('resources') or {}).get(face) or {}).get(unit)
                if declared is not None:
                    total += qty(declared)
                else:
                    fallback = (lr_container.get(default_face) or {}).get(unit)
                    if fallback is not None:
                        total += qty(fallback)
            return total

        # Kubelet books a Pod as max(sum of containers, sum of initContainers),
        # the same law the quota renderer and the projection use. Summing both
        # lists overcounted every workload that declares an init container and
        # stopped matching the quota once small workloads declared their own
        # requests instead of inheriting the LimitRange default.
        per_pod = max(side(pod.get('containers')), side(pod.get('initContainers')))
        totals += replicas * per_pod
    ceiling = qty(hard[quota_key])
    headroom = ceiling - totals
    label = 'CPU' if unit == 'cpu' else '内存'

    def shown(value):
        return milli(value) if unit == 'cpu' else size(value)

    if headroom < 0:
        errors.append(
            f"工作负载单副本{face}.{unit} 下限和 {shown(totals)} 已超过配额 {quota_key} = "
            f"{hard[quota_key]}：按 1 副本就已经越界")
    else:
        notes.append(
            f"{face}.{label} 单副本下限和 {shown(totals)} ≤ 配额 {hard[quota_key]}，"
            f"头寸 {shown(headroom)}（DaemonSet 与并发 Job 按 1 计）")

    if runtime_job is not None and runtime_job.get(quota_key) is not None:
        extra = qty(runtime_job[quota_key])
        together = ceiling - totals - extra
        where = (f"{runtime_job['config']} 声明 COGNEVA_MAINLINE_DEPLOYER_ROLLOUT_JOB_"
                 f"{'CPU' if unit == 'cpu' else 'MEMORY'}_{'LIMIT' if face == 'limits' else 'REQUEST'}"
                 f" = {runtime_job[quota_key]}")
        if together < 0:
            # 这个 Job 在推进期**必然**与全部工作负载并存：它不是"多节点下才
            # 会外推出来的下限"，而是每一次滚动都真的在跑。把它挡在判词之外，
            # 就是让一个必然到达的量躲在"头寸"那一行后面——实机就是这么越界的
            # （渲染集之和 + 判据 Job > 配额），而准入被拒是以 FailedCreate 落到
            # 超时判词上的，读文件读不出所以然。判词改到这里来。
            errors.append(
                f"工作负载单副本{face}.{unit} 下限和 {shown(totals)} + 部署器运行期"
                f"自己创建的判据 Job（{where}） = {shown(totals + extra)} 已超过配额 "
                f"{quota_key} = {hard[quota_key]}：这个 Job 在推进期必然与全部工作负载"
                f"并存，越界不是多节点外推而是每次都发生（准入被拒 FailedCreate）")
        else:
            notes.append(
                f"  └ 上面那条下限没算部署器运行期自己创建的判据 Job（{where}）："
                f"把它一起算进来 {shown(totals + extra)} vs 配额 {hard[quota_key]}，"
                f"头寸 {shown(together)}。每 Pod 按 max(容器和, init 和) 计，"
                f"与 kubelet 和额度投影的口径一致")

    # 再一截：运行时按需建的 Pod。这一截不在任何声明里，只能读注解；它的
    # 存在已经把准入提前顶穿过一次，所以它进判词而不是只进说明。
    if face == 'limits':
        if isinstance(runtime_pods, dict) and 'error' in runtime_pods:
            msg = (
                f"ResourceQuota 缺少注解 {runtime_pods['error']}：运行期按需建的 Pod"
                f"（不由产品创建的那类）同样记在这只配额的 used 上，只有这一行声明"
                f"它们；缺了就无从核「额度替它留够没有」。产品自己创建的 Pod（评测台）"
                f"在创建前按线上部署的容器声明把额度抬上去、Pod 消失后放回去，不算在"
                f"这一行里。没有"
                f"这类 Pod 也要写成 0，不要留空——留空在这里读作缺声明，不读作零")
            if msg not in errors:
                errors.append(msg)
        elif runtime_pods:
            ann_key = 'cogneva.io/runtime-pods-limits-' + unit
            budget = qty(runtime_pods[unit])
            job_extra = 0.0
            if runtime_job is not None and runtime_job.get(quota_key) is not None:
                job_extra = qty(runtime_job[quota_key])
            covered = ceiling - totals - job_extra - budget
            if covered < 0:
                errors.append(
                    f"工作负载单副本{face}.{unit} 下限和 {shown(totals)} + 部署器判据 Job "
                    f"{shown(job_extra)} + 运行期自建 Pod（注解 {ann_key} = "
                    f"{runtime_pods[unit]}）= {shown(totals + job_extra + budget)} 已超过"
                    f"配额 {quota_key} = {hard[quota_key]}：运行期自建的 Pod 记在同一只"
                    f"配额的 used 上，这一项留不够，准入会先拒掉下一次滚动 Job 而不是"
                    f"等到声明和越界")
            else:
                notes.append(
                    f"  └ 再计入运行期自建 Pod（注解 {ann_key} = "
                    f"{runtime_pods[unit]}）：{shown(totals)} + 判据 Job "
                    f"{shown(job_extra)} + 运行期 Pod {shown(budget)} = "
                    f"{shown(totals + job_extra + budget)} vs 配额 {hard[quota_key]}，"
                    f"头寸 {shown(covered)}（仍不含替换重叠）")

    # 再一截：替换重叠。一个 `maxSurge ≥ 1` 的 Deployment 在滚动那一刻会多一个
    # Pod 进准入，而旧 Pod 还没删，两者同时记在这只配额的 used 上。取各工作负载
    # 里的最大值而不是求和：部署器一次只滚一个。
    # 与 `check-cross-layer-reconcile.sh` 判据 3 是同一条判据，区别只在**问的时机**：
    # 那一条问的是此刻的集群，这一条问的是声明自己。少了这一条，一份「稳态恰好装
    # 得下」的声明照样渲染通过、照样过 CI，然后在准入处把每一次滚动都拒掉；被拒的
    # 是**新** Pod，旧 Pod 继续服役，于是读起来是「这一版永远滚不上去」而不是
    # 「配额不够」。2026-10-24 抬额度只抬了稳态那一份，10-25 主应用就卡在这里，
    # 最后一个滚上去的版本停在 05:15。
    if face == 'limits':
        def surge_of(doc, unit):
            spec = doc.get('spec') or {}
            strategy = spec.get('strategy') or {}
            if strategy.get('type', 'RollingUpdate') != 'RollingUpdate':
                return 0.0, ''
            replicas = spec.get('replicas', 1)
            replicas = 1 if not isinstance(replicas, int) else replicas
            raw = (strategy.get('rollingUpdate') or {}).get('maxSurge', '25%')
            if isinstance(raw, int):
                extra = raw
            elif isinstance(raw, str) and raw.endswith('%'):
                try:
                    # 与 kube-controller-manager 同一个取整方向：向上。
                    extra = int(-(-(float(raw[:-1]) * replicas) // 100))
                except ValueError:
                    extra = 0
            elif isinstance(raw, str):
                try:
                    extra = int(raw)
                except ValueError:
                    extra = 0
            else:
                extra = 0
            if extra <= 0:
                return 0.0, ''
            pod = spec.get('template', {}).get('spec', {})
            per = 0.0
            for c in (pod.get('containers') or []) + (pod.get('initContainers') or []):
                declared = ((c.get('resources') or {}).get('limits') or {}).get(unit)
                if declared is not None:
                    per += qty(declared)
                elif lr_container:
                    fallback = (lr_container.get('default') or {}).get(unit)
                    if fallback is not None:
                        per += qty(fallback)
            return extra * per, f"{doc['metadata']['name']}(+{extra})"

        overlap = 0.0
        overlap_who = ''
        for doc in workloads:
            if doc.get('kind') != 'Deployment':
                continue
            add, who = surge_of(doc, unit)
            if add > overlap:
                overlap, overlap_who = add, who
        if overlap > 0:
            job_extra = 0.0
            if runtime_job is not None and runtime_job.get(quota_key) is not None:
                job_extra = qty(runtime_job[quota_key])
            budget = 0.0
            if isinstance(runtime_pods, dict) and unit in runtime_pods:
                budget = qty(runtime_pods[unit])
            rolled = ceiling - totals - job_extra - budget - overlap
            if rolled < 0:
                errors.append(
                    f"工作负载单副本{face}.{unit} 下限和 {shown(totals)} + 判据 Job "
                    f"{shown(job_extra)} + 运行期 Pod {shown(budget)} + 替换重叠 "
                    f"{shown(overlap)}（{overlap_who}）= "
                    f"{shown(totals + job_extra + budget + overlap)} 已超过配额 "
                    f"{quota_key} = {hard[quota_key]}：滚动那一刻新旧两个 Pod 同时在"
                    f"准入里，这条声明**滚不动**自己最大的那份工作负载；不越界的是稳态，"
                    f"被拒的是新 Pod，读起来是「这一版永远滚不上去」而不是「配额不够」")
            else:
                notes.append(
                    f"  └ 再计入替换重叠 {shown(overlap)}（{overlap_who}）："
                    f"{shown(totals)} + 判据 Job {shown(job_extra)} + 运行期 Pod "
                    f"{shown(budget)} + 重叠 {shown(overlap)} = "
                    f"{shown(totals + job_extra + budget + overlap)} vs 配额 "
                    f"{hard[quota_key]}，头寸 {shown(rolled)}")

notes.append(
    "limits 两维的头寸算的是声明的工作负载 + 部署器自己创建的判据 Job + 注解声明的"
    "运行期自建 Pod + 最大一份替换重叠：这四项加起来才是一次滚动真正需要的准入"
    "余量。负载波动仍不在这条不等式里，此刻集群装不装得下由运行期判词回答"
    "（check-cross-layer-reconcile.sh 判据 3）")

if errors:
    print(f"GOVERNANCE 校验失败 [{PROFILE}]：")
    for e in errors:
        print("  - " + e)
    sys.exit(1)
print(f"GOVERNANCE OK [{PROFILE}]：")
for n in notes:
    print("  - " + n)
PYEOF
