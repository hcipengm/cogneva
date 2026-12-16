#!/usr/bin/env bash
# lane: static
# 主应用、进化与备份三处挂的卷必须指到各自 profile 实际在用的 claim / 宿主路径，
# 且渲染出的 PVC 不重复、卷类正确。
#
# 判据（读渲染器交付的渲染产物）：
#   1. k3s-single：git-remote 是宿主目录 hostPath（/var/lib/cogneva-data/git-remote），
#      主应用与进化与备份三处一致；主应用数据卷是 cogneva-data-pvc；
#   2. k3s-multi：主应用挂 app-data-new 与 app-git-remote-new，进化挂
#      cogneva-evolution-v2-sandbox / cogneva-evolution-v2-data / cogneva-git-remote-v2；
#      这些 PVC 对象都在，卷类为 local-path；
#   3. 任何 profile 里同名 PVC 只渲染一份。
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
fail() { echo "FAIL: $*" >&1; exit 1; }

command -v python3 >/dev/null || { echo "missing dependency: python3" >&2; exit 2; }
python3 -c 'import yaml' 2>/dev/null || { echo "missing dependency: python3-yaml" >&2; exit 2; }

bash "${here}/../lib/rendered-cache.sh" --ensure "${repo}" \
  || { echo "真树的渲染产物生成失败：deploy/rendered" >&2; exit 2; }

python3 -I - "${repo}/deploy/rendered/k3s-single" "${repo}/deploy/rendered/k3s-multi" <<'PY'
import glob, os, sys, yaml

single_dir, multi_dir = sys.argv[1:3]

def load(directory):
    docs = []
    for path in sorted(glob.glob(os.path.join(directory, "*.yaml"))):
        docs.extend(d for d in yaml.safe_load_all(open(path)) if isinstance(d, dict))
    return docs

def workload(docs, name):
    for doc in docs:
        if doc.get("kind") in ("Deployment", "StatefulSet", "Job", "CronJob") and \
           (doc.get("metadata") or {}).get("name") == name:
            return doc
    sys.exit(f"FAIL: no workload {name}")

def pod_spec(doc):
    spec = doc.get("spec") or {}
    if doc.get("kind") == "CronJob":
        spec = (spec.get("jobTemplate") or {}).get("spec") or {}
    return ((spec.get("template") or {}).get("spec")) or {}

def volumes(doc):
    return {v.get("name"): v for v in (pod_spec(doc).get("volumes") or [])}

def pvcs(docs):
    out = {}
    for doc in docs:
        if doc.get("kind") == "PersistentVolumeClaim":
            name = doc["metadata"]["name"]
            if name in out:
                sys.exit(f"FAIL: duplicate PVC {name}")
            out[name] = doc
    return out

single, multi = load(single_dir), load(multi_dir)
s_pvcs, m_pvcs = pvcs(single), pvcs(multi)

# 1. single: one hostPath git-remote shared by app, evolution and backup.
want_path = "/var/lib/cogneva-data/git-remote"
for name in ("cogneva", "cogneva-evolution", "cogneva-backup"):
    git = volumes(workload(single, name)).get("git-remote") or {}
    got = (git.get("hostPath") or {}).get("path")
    if got != want_path:
        sys.exit(f"FAIL: single {name} git-remote hostPath={got!r}, want {want_path!r}")
if "cogneva-git-remote-pvc" in s_pvcs:
    sys.exit("FAIL: single must not render the multi-site git-remote PVC")
app_data = (volumes(workload(single, "cogneva")).get("app-data") or {}).get("persistentVolumeClaim", {}).get("claimName")
if app_data != "cogneva-data-pvc" or "cogneva-data-pvc" not in s_pvcs:
    sys.exit(f"FAIL: single app-data claim={app_data!r}, PVCs={sorted(s_pvcs)}")

# 2. multi: app and evolution take their profile's claims, both PVC objects exist.
m_app = volumes(workload(multi, "cogneva"))
m_evo = volumes(workload(multi, "cogneva-evolution"))
def claim(vols, name):
    return (vols.get(name) or {}).get("persistentVolumeClaim", {}).get("claimName")
if claim(m_app, "app-data") != "app-data-new":
    sys.exit(f"FAIL: multi app mounts {claim(m_app, 'app-data')!r}, want app-data-new")
if claim(m_app, "git-remote") != "app-git-remote-new":
    sys.exit(f"FAIL: multi app mounts {claim(m_app, 'git-remote')!r}, want app-git-remote-new")
if claim(m_evo, "git-remote") != "cogneva-git-remote-v2":
    sys.exit(f"FAIL: multi evolution mounts {claim(m_evo, 'git-remote')!r}, want cogneva-git-remote-v2")
if claim(m_evo, "sandbox-data") != "cogneva-evolution-v2-sandbox":
    sys.exit(f"FAIL: multi evolution mounts {claim(m_evo, 'sandbox-data')!r}, want cogneva-evolution-v2-sandbox")
if claim(m_evo, "app-data") != "cogneva-evolution-v2-data":
    sys.exit(f"FAIL: multi evolution mounts {claim(m_evo, 'app-data')!r}, want cogneva-evolution-v2-data")
for name in ("app-data-new", "app-git-remote-new", "cogneva-evolution-v2-sandbox", "cogneva-evolution-v2-data", "cogneva-git-remote-v2"):
    if name not in m_pvcs:
        sys.exit(f"FAIL: {name} is mounted but not rendered as a PVC")
if (m_pvcs["app-git-remote-new"].get("spec") or {}).get("storageClassName") != "local-path":
    sys.exit("FAIL: app-git-remote-new storageClassName is not local-path")

print("app-volume-claim-names: ok")
PY
