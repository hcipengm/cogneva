#!/usr/bin/env bash
# 配置内容与 Pod 身份的接线门禁：`checksum/config`。
#
# 读 chart 配置的 Pod 只会在**启动时**读一次配置：卷里的文件由 kubelet 就地更新，
# env 更是只在容器创建时注入。只改配置（或只改 values 里那些进 ConfigMap 的键）时，
# 工作负载的 spec 可以一个字节都不变，滚动更新因此不会发生——新配置在旧 Pod 里
# 永远读不到，而从任何一侧看都是绿的：渲染成功、parity 对齐、Pod 全 Running。
# 2026-10-20 的演练里实测到的是反面：升级后配置已换、Pod 未换。
#
# 唯一的办法是把这个 Pod 模板绑到配置内容上：Pod 模板多一条
# `checksum/config: <配置的 sha256>`，配置一变注解就变，模板哈希随之变，滚动才发生。
#
# 这条注解**此前没有任何门禁看着**：chart 里删掉它，渲染照常成功；deploy/k3s/
# 静态清单同步删掉，parity 也照常绿（parity 比的是两侧是否一致，不是该不该有）。
# 于是它能被无声删掉，直到下一次只改配置的升级不出 Pod 才被发现。
#
# 判据（渲染产物 + 静态清单）：读同一份配置的工作负载，必须带着这份配置的指纹。
#     1. 凡 Pod 模板引用了 chart 渲染的任一 ConfigMap（envFrom 或卷）的工作负载，
#        必须带 `checksum/config`，值是 64 位小写十六进制的 sha256。
#     2. 同一份产物里，读配置的几条工作负载指纹必须相同——它们哈希的是同一组
#        配置文档；不等说明有人把某一条钉成了别的值（或改成了写死的字面量）。
#     3. 每种形态至少四条消费者（主应用、evolution、安全网关、沙箱执行器）。这是
#        **声明**不是推导：谁读这份配置是代码里的事，清单里读不出来。
#     4. 三种形态与静态清单之间，指纹不能全等：三份 values 渲染出的 config 不同，
#        全等意味着有人把 `sha256sum` 表达式换成了写死的字面量——那样配置变了注解
#        也不变，这道门禁本身就成了摆设。
#
#
# 用法：bash deploy/scripts/check-config-checksum-wiring.sh [仓库根目录]
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
[ "${1:-}" = "" ] || ROOT="$1"
cd "$ROOT"

command -v python3 >/dev/null || { echo "缺少依赖：python3" >&2; exit 2; }
if [ -f deploy/scripts/lib/rendered-cache.sh ]; then
  # shellcheck source=lib/rendered-cache.sh
  source deploy/scripts/lib/rendered-cache.sh
  ensure_rendered "$ROOT" || exit $?
fi
python3 - deploy <<'PYEOF' 
import glob
import os
import re
import shutil
import subprocess
import sys

import yaml

DEPLOY = sys.argv[1]
# 哪些 ConfigMap 算「配置」不在这里列名字，从产物里读：同一份产物交付的 ConfigMap
# 当中，被 Pod 模板引用到的就是配置面。写死一份四个名字的表时，第五份配置
# ——searxng-settings 就是这样——的消费者不在判据里，删掉它的指纹也不会红。
ANNOTATION = "checksum/config"
HEX64 = re.compile(r"^[0-9a-f]{64}$")
WORKLOAD_KINDS = ("Deployment", "StatefulSet", "DaemonSet", "CronJob")
MIN_CONSUMERS = 4
MIN_DISTINCT_FINGERPRINTS = 2


def workload_docs(path):
    with open(path) as fh:
        for doc in yaml.safe_load_all(fh):
            if isinstance(doc, dict) and doc.get("kind") in WORKLOAD_KINDS:
                yield doc


def shipped_configmaps(paths):
    """→ 这些产物里交付的 ConfigMap 名字集合（配置面的底数）。"""
    shipped = set()
    for path in paths:
        with open(path) as fh:
            for doc in yaml.safe_load_all(fh):
                if isinstance(doc, dict) and doc.get("kind") == "ConfigMap":
                    name = (doc.get("metadata") or {}).get("name")
                    if name:
                        shipped.add(name)
    return shipped


def pod_template(doc):
    spec = doc.get("spec") or {}
    if doc["kind"] == "CronJob":
        spec = (spec.get("jobTemplate") or {}).get("spec") or {}
    template = spec.get("template") or {}
    return template.get("spec") or {}, (template.get("metadata") or {}).get("annotations") or {}


def consumed_config(podspec, shipped):
    """→ Pod 模板引用到的交付 ConfigMap 名字集合（envFrom 与卷都算）。"""
    found = set()
    for container in (podspec.get("containers") or []) + (podspec.get("initContainers") or []):
        for env_from in container.get("envFrom") or []:
            name = (env_from.get("configMapRef") or {}).get("name")
            if name in shipped:
                found.add(name)
    for volume in podspec.get("volumes") or []:
        name = (volume.get("configMap") or {}).get("name")
        if name in shipped:
            found.add(name)
    return found


def config_groups(consumers):
    """按「读到的配置有交集」把消费者并成一族 → {配置名集合: [消费者]}。"""
    parent = list(range(len(consumers)))

    def find(i):
        while parent[i] != i:
            parent[i] = parent[parent[i]]
            i = parent[i]
        return i

    for i, (_, _, names) in enumerate(consumers):
        for j in range(i):
            if consumers[j][2] & names:
                parent[find(i)] = find(j)
    families = {}
    for i, member in enumerate(consumers):
        families.setdefault(find(i), []).append(member)
    return {frozenset().union(*[m[2] for m in members]): members
            for members in families.values()}


def scan(label, pattern):
    """→ (consumers, problems)；consumers 是 [(name, fingerprint, 读到的配置名)]。"""
    consumers = []
    problems = []
    files = sorted(glob.glob(pattern))
    shipped = shipped_configmaps(files)
    for path in files:
        for doc in workload_docs(path):
            podspec, annotations = pod_template(doc)
            names = consumed_config(podspec, shipped)
            if not names:
                continue
            name = doc["metadata"]["name"]
            value = annotations.get(ANNOTATION)
            if value is None:
                problems.append(
                    f"{label}: {name} 读 {'/'.join(sorted(names))} 却没有 {ANNOTATION}——"
                    "只改配置的那次升级不会换 Pod")
                continue
            value = str(value).strip()
            if not HEX64.match(value):
                problems.append(
                    f"{label}: {name} 的 {ANNOTATION} 不是 64 位小写十六进制（{value!r}）")
                continue
            consumers.append((name, value, names))
    return consumers, problems


# ---- 第一段：已提交产物 ----
roots = []
for profile_name in sorted(os.listdir(f"{DEPLOY}/rendered")):
    if os.path.isdir(f"{DEPLOY}/rendered/{profile_name}"):
        roots.append((f"rendered/{profile_name}", f"{DEPLOY}/rendered/{profile_name}/*.yaml"))
roots.append(("k3s", f"{DEPLOY}/k3s/*.yaml"))

if not roots:
    sys.exit(f"没有可校验的产物：{DEPLOY}/rendered 与 {DEPLOY}/k3s")

problems = []
distinct = set()
surveyed = 0
for label, pattern in roots:
    consumers, found = scan(label, pattern)
    problems.extend(found)
    surveyed += len(consumers)
    if len(consumers) < MIN_CONSUMERS and not any(p.endswith("却没有 " + ANNOTATION) for p in found):
        problems.append(
            f"{label}: 只找到 {len(consumers)} 条读 chart 配置的工作负载，"
            f"下界是 {MIN_CONSUMERS}（主应用、evolution、安全网关、沙箱执行器）")
    # 指纹只在「读同一组配置」的消费者之间必须相同：不同组本来就哈希不同的文档
    # （只读 searxng-settings 的那条与读主配置那几条不是同一份），把它们硬拉到
    # 一个值上，判的就成了「所有 Pod 共用一份配置」。同组里有人把值钉成别的
    # 字面量，这里仍然红。
    for group, members in config_groups(consumers).items():
        fingerprints = {value for _, value, _ in members}
        if len(fingerprints) > 1:
            detail = "、".join(f"{name}={value[:8]}…" for name, value, _ in sorted(members))
            problems.append(
                f"{label}: 读同一组配置（{'/'.join(sorted(group))}）的工作负载"
                f"指纹不一致（{detail}）")
    distinct |= {value for _, value, _ in consumers}

if len(distinct) < MIN_DISTINCT_FINGERPRINTS:
    problems.append(
        f"所有产物只渲染出 {len(distinct)} 个不同的指纹——"
        "读同一份配置的形态本该各不相同，全等说明注解被换成了写死的字面量")

if problems:
    print(f"CONFIG CHECKSUM WIRING FAILED（{len(problems)} 处）：", file=sys.stderr)
    for problem in problems:
        print(f"  - {problem}", file=sys.stderr)
    sys.exit(1)

print(
    f"ok：{len(roots)} 份产物里 {surveyed} 条读配置的工作负载都带着配置指纹，"
    f"{len(distinct)} 个互不相同的值")
PYEOF
