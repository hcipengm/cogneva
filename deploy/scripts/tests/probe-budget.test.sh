#!/usr/bin/env bash
# lane: static
# principle: feedback_a_startup_budget_is_sized_by_the_first_walk_not_by_process_start
# 探针失败预算的确定性判据：每个探针都必须显式给出 timeoutSeconds 与
# failureThreshold；渲染器与保留的手写基础设施参考都要写全，不能依赖 kubelet 默认值。
#
# 为什么需要它：Kubernetes 对 timeoutSeconds 默认 1 秒、failureThreshold 默认
# 3 次，**省略就等于按空闲节点取值**。共址构建把节点 load 拉到 20+、可用内存
# 掉到几百 Mi 时，kubelet 连自己的 Pod IP 都 dial 不进去（实测 09-23 redis
# 被 liveness 杀掉，后端跟着再断一次）。判据只问"有没有取值面、是不是同一个"，
# 不问"值合不合理"——后者取决于负载事实，不是结构问题。
#
# 被查的文件由**内容**发现（`deploy/` 下谁写了探针就查谁），不列在名单里：名单
# 必然会漏掉新长出来的目录——`observability/manifests/` 与 `k8s/` 就是这么
# 漏掉的，两处正在犯这条判据要治的病（漏 timeoutSeconds）。为了让"漏掉"这件事
# 在结构上不可能，判据同时核对**覆盖面 census**：今天带探针的目录集合等于一个
# 显式声明的集合，多出一个目录即失败，逼下一次加树的人把它纳入判据。
#
# 判据自带对照组：同一份检查函数喂一个故意漏写 timeoutSeconds 的样例必须报错，
# 否则这条门禁是空转的。
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"

# 渲染产物不进仓：探针的覆盖面含三个渲染树，读之前现场生成。
bash "${here}/../lib/rendered-cache.sh" --ensure "${repo}" >/dev/null \
  || { echo "probe-budget: 真树的渲染产物生成失败：deploy/rendered" >&2; exit 2; }

python3 - "${repo}" <<'PY'
import pathlib, re, sys

repo = pathlib.Path(sys.argv[1])
probe_keys = ("startupProbe", "livenessProbe", "readinessProbe")
required = ("timeoutSeconds", "failureThreshold")


def containers(doc):
    spec = doc.get("spec", {})
    pod = spec.get("template", {}).get("spec", spec)
    return (pod.get("containers") or []) + (pod.get("initContainers") or [])


def check_docs(docs, origin):
    """每个探针都要显式声明完整预算。缺任何一个键 = 依赖 kubelet 默认值。

    返回 (问题, 这份文件里是否真的有一个工作负载容器带探针)。后者是覆盖面
    census 的输入：判的是**清单里的探针**，不是文件里出现过 `livenessProbe`
    这几个字母——判词或配置正文里提到探针字段，它没有工作负载，把它算进 census
    会让「新树上多了探针」和「文字提到了这个字段」变成同一件事。
    """
    bad = []
    seen = False
    for d in docs:
        if not d or d.get("kind") not in ("Deployment", "StatefulSet", "DaemonSet", "Job", "CronJob"):
            continue
        name = d.get("metadata", {}).get("name", "?")
        for c in containers(d):
            for key in probe_keys:
                probe = c.get(key)
                if probe is None:
                    continue
                seen = True
                for field in required:
                    if field not in probe:
                        bad.append(f"{origin} {name}[{c['name']}] {key} 缺少 {field}")
    return bad, seen


yaml = None
try:
    import yaml as _yaml
    yaml = _yaml
except ImportError:
    pass

if yaml is None:
    print("需要 python3 的 yaml 模块（pip install pyyaml）", file=sys.stderr)
    sys.exit(2)

problems = []

# 每一份会被 apply 的清单（静态树与预渲染产物）都要写全预算。
checked = {}
for path in sorted((repo / "deploy").rglob("*.yaml")):
    text = path.read_text()
    if not any(key in text for key in probe_keys):
        continue
    rel = str(path.relative_to(repo))
    bad, seen = check_docs(list(yaml.safe_load_all(text)), rel)
    problems += bad
    # Only a file where a workload container actually declares a probe counts
    # toward the census. A file that merely spells the field names -- the
    # tunable registry lists them as keys -- is not a tree this gate covers,
    # and counting it would let that distinction go unread.
    if seen:
        checked[rel] = str(path.parent.relative_to(repo / "deploy"))

# 覆盖面 census：带探针的目录集合必须与声明一致。两个方向都会失败——新目录出现
# （有人加了一份带探针的清单而没进判据）或目录消失（有人搬了树而声明没跟上）。
declared_trees = {
    "observability/manifests",
    "observability/monitoring",
    "observability/patroni",
    "rendered/k3s-single",
    "rendered/k3s-multi",
    "rendered/k8s-standard",
}
found_trees = set(checked.values())
if found_trees != declared_trees:
    for missing in sorted(declared_trees - found_trees):
        problems.append(
            f"声明的探针目录 {missing} 下一份带探针的清单都没有：判据的覆盖面 census 过期了"
        )
    for extra in sorted(found_trees - declared_trees):
        problems.append(
            f"{extra} 下有带探针的清单但不在声明的目录集合里："
            "把它纳入判据（并确认这些探针写全了预算）后再更新 census"
        )

# 对照组：同一份判据喂一个漏写 timeoutSeconds 的样例必须报错。
control = list(
    yaml.safe_load_all(
        """
kind: Deployment
metadata: {name: control}
spec:
  template:
    spec:
      containers:
        - name: c
          livenessProbe:
            httpGet: {path: /health, port: http}
            periodSeconds: 20
            failureThreshold: 6
"""
    )
)
if not check_docs(control, "control"):
    problems.append("对照组未被判出：判据对漏写 timeoutSeconds 的样例失明（门禁空转）")

if problems:
    print("探针预算判据失败：")
    for p in problems:
        print("  - " + p)
    sys.exit(1)
print("PASS: 每个探针的预算都显式给出（渲染器产物与手写参考各自写全）")
PY
