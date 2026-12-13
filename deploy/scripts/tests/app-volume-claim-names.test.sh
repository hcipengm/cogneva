#!/usr/bin/env bash
# lane: static
# 主应用、进化与备份三处挂的卷必须是**指到实际在用的那一个卷**的 claim 名，
# 而不是模板里手抄的字面量。
#
# 为什么有这条门：claim 名是卷身份。2026-12-11 现场，chart 仍写着
# `cogneva-data-pvc` / `cogneva-git-remote-pvc`（两个 PV 留在 worker 站的旧卷
# `appdata-old` / `git-remote-old` 上），而 2026-12-09 把主应用搬到 server 站时
# 新写入已经落到 server-node 的 `app-data-new` / `app-git-remote-new`。一次 chart
# apply 把主应用改回旧 claim，Pod 的站点选择器与 PV 的节点亲和互相排斥，
# 直接 Pending；备份 Job 与进化 Pod 也跟着挂错卷。
#
# 判据：
#   1. 默认（单节点）渲染里，主应用与进化共用同一个 git-remote claim，且该
#      PVC 对象只渲染一份（同名两份是重复对象，helm 会拒）；
#   2. k3s-multi profile 渲染里，两处各自指到 profile 声明的名字，两个 PVC
#      对象都在，且卷类与 profile 一致（已绑定卷上类名不可变）；
#   3. 模板里不再有这两个名字的字面量——值只能从 values 来。
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
chart="${repo}/deploy/helm/cogneva"
profile="${chart}/profiles/k3s-multi.yaml"
fail() { echo "FAIL: $*"; exit 1; }

command -v helm >/dev/null || { echo "missing dependency: helm" >&2; exit 2; }
command -v python3 >/dev/null || { echo "missing dependency: python3" >&2; exit 2; }

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT

multi="${work}/multi.yaml"
single="${work}/single.yaml"

helm template t "${chart}" -f "${profile}" \
  -f "${chart}/values.resource-governance.k3s-multi.yaml" > "${multi}" 2>/dev/null ||
  fail "k3s-multi render failed"
helm template t "${chart}" \
  -f "${chart}/values.resource-governance.k3s-single.yaml" > "${single}" 2>/dev/null ||
  fail "single render failed"

python3 -I - "${multi}" "${single}" "${profile}" "${chart}" <<'PY'
import sys
import yaml

multi_path, single_path, profile_path, chart = sys.argv[1:]
profile = yaml.safe_load(open(profile_path))
app = profile.get("appData") or {}
app_claim = app.get("claimName")
app_git = app.get("gitRemoteClaimName")
app_git_class = app.get("gitRemoteStorageClass")
if not app_claim or not app_git:
    sys.exit("FAIL: profile must declare appData.claimName and appData.gitRemoteClaimName")

def docs(path):
    return [d for d in yaml.safe_load_all(open(path)) if isinstance(d, dict)]

def claims_of(d, workload):
    for doc in docs(d):
        if doc.get("kind") == "Deployment" and (doc.get("metadata") or {}).get("name") == workload:
            out = {}
            for vol in ((doc.get("spec") or {}).get("template") or {}).get("spec", {}).get("volumes", []):
                pvc = vol.get("persistentVolumeClaim") or {}
                if pvc.get("claimName"):
                    out[vol["name"]] = pvc["claimName"]
            return out
    sys.exit(f"FAIL: no Deployment {workload} in {d}")

def pvcs(d):
    return {doc["metadata"]["name"]: doc for doc in docs(d)
            if doc.get("kind") == "PersistentVolumeClaim"}

# 1. single: one shared git-remote claim, rendered once.
s_app = claims_of(single_path, "cogneva")
s_evo = claims_of(single_path, "cogneva-evolution")
if s_app.get("git-remote") != s_evo.get("git-remote"):
    sys.exit(f"FAIL: single-node app and evolution must share the git-remote claim: "
             f"app={s_app.get('git-remote')} evolution={s_evo.get('git-remote')}")
shared = s_app["git-remote"]
if shared not in pvcs(single_path):
    sys.exit(f"FAIL: the shared claim {shared} is not rendered")
names = [doc["metadata"]["name"] for doc in docs(single_path)
         if doc.get("kind") == "PersistentVolumeClaim"]
if names.count(shared) != 1:
    sys.exit(f"FAIL: {shared} is declared {names.count(shared)} times; a duplicate object is rejected")

# 2. multi: each side points at its own claim, both objects exist with the right class.
m_app = claims_of(multi_path, "cogneva")
m_evo = claims_of(multi_path, "cogneva-evolution")
if m_app.get("app-data") != app_claim:
    sys.exit(f"FAIL: app mounts {m_app.get('app-data')}, profile says {app_claim}")
if m_app.get("git-remote") != app_git:
    sys.exit(f"FAIL: app mounts {m_app.get('git-remote')}, profile says {app_git}")
if m_evo.get("git-remote") == app_git:
    sys.exit("FAIL: evolution must not take the app-side mirror; it keeps the worker-site one")
for name in (app_claim, app_git):
    if name not in pvcs(multi_path):
        sys.exit(f"FAIL: {name} is mounted but not rendered as a PVC")
got = (pvcs(multi_path)[app_git].get("spec") or {}).get("storageClassName")
if got != app_git_class:
    sys.exit(f"FAIL: {app_git} renders storageClassName={got!r}, profile says {app_git_class!r}")

# 2b. the profile must not declare a top-level key twice: YAML keeps the last
# one silently, so a second `backup:` block would drop the first one's verdicts
# without any parser complaining (2026-12-11 measured: the app's git-remote
# verdict sat in a shadowed section and the coverage gate stayed red).
import re as _re
top = {}
for i, line in enumerate(open(profile_path, encoding="utf-8").read().splitlines(), 1):
    m = _re.match(r"^([A-Za-z][A-Za-z0-9_-]*):", line)
    if m:
        top.setdefault(m.group(1), []).append(i)
for key, lines in top.items():
    if len(lines) > 1:
        sys.exit(f"FAIL: profile declares top-level {key!r} more than once at lines {lines}; YAML keeps only the last")

# 3. no literals left in the templates.
import pathlib, re
lit = re.compile(r"cogneva-data-pvc|cogneva-git-remote-pvc")
bad = []
for p in pathlib.Path(chart, "templates").glob("*.yaml"):
    for i, line in enumerate(p.read_text().splitlines(), 1):
        if line.lstrip().startswith("#"):
            continue
        if lit.search(line):
            bad.append(f"{p.name}:{i}: {line.strip()}")
for p in pathlib.Path(chart, "templates").glob("*.tpl"):
    for i, line in enumerate(p.read_text().splitlines(), 1):
        if line.lstrip().startswith("#"):
            continue
        if lit.search(line):
            bad.append(f"{p.name}:{i}: {line.strip()}")
if bad:
    sys.exit("FAIL: claim names are literals in templates; they can only come from values:\n" + "\n".join(bad))

print("app-volume-claim-names: ok")
PY
