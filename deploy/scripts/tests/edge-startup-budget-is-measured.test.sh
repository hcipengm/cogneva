#!/usr/bin/env bash
# lane: services
# deps: helm,pyyaml
# 边缘的启动预算必须由**它自己实测的启动时长**决定，而不是别的站点的数字。
#
# 为什么有这条门：edge 跑在 worker 站上，一次启动里每个读数据库的插件都要把
# 结果集经站点链路拉回来（2026-12-11 现场：summary 层一次 `list_all()` 读
# 179 MB，worker 站的下行把它拖过 600 s 的启动预算，容器按 startupProbe 被杀）。
# 主应用在 server 站上启动快，拿它的数字当边缘的预算是把另一台机器的读数写进
# 这里；而把一个更大的常数写进 values 只是换一个拍出来的数。
#
# 判据：
#   1. 渲染出的 `cogneva-edge` Deployment 带 `cogneva.io/startup-policy: measured`
#      ——没有这条标记，workload-resources 那条律不会改写它的预算；
#   2. 它声明的 startupProbe 预算等于 values 里的下限（`healthProbes.appStartup`），
#      改 values 就改渲染结果，模板里不留字面量；
#   3. liveness/readiness 的预算仍来自探针契约那三档（`healthProbes.liveness` /
#      `healthProbes.readiness`）：kubelet 在启动探针成功之前不跑 liveness，
#      把启动的时长算进 liveness 会把同一个失败数两遍。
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

rendered="${work}/multi.yaml"
helm template t "${chart}" -f "${profile}" \
  -f "${chart}/values.resource-governance.k3s-multi.yaml" > "${rendered}" 2>/dev/null ||
  fail "k3s-multi render failed"

python3 -I - "${rendered}" "${chart}/values.yaml" <<'PY'
import sys
import yaml

rendered_path, values_path = sys.argv[1:]
values = yaml.safe_load(open(values_path))
probes = values.get("healthProbes") or {}
app_startup = probes.get("appStartup") or {}
liveness = probes.get("liveness") or {}
readiness = probes.get("readiness") or {}

docs = [d for d in yaml.safe_load_all(open(rendered_path)) if isinstance(d, dict)]
edge = None
for doc in docs:
    if doc.get("kind") == "Deployment" and (doc.get("metadata") or {}).get("name") == "cogneva-edge":
        edge = doc
        break
if edge is None:
    sys.exit("FAIL: the render has no cogneva-edge Deployment")

annotations = (edge.get("metadata") or {}).get("annotations") or {}
policy = annotations.get("cogneva.io/startup-policy")
if policy != "measured":
    sys.exit(
        "FAIL: cogneva-edge does not carry cogneva.io/startup-policy: measured "
        f"(found {policy!r}); the workload-resources law would never revise its budget"
    )

container = edge["spec"]["template"]["spec"]["containers"][0]
startup = container.get("startupProbe") or {}
if startup.get("failureThreshold") != app_startup.get("failureThreshold"):
    sys.exit(
        "FAIL: edge startupProbe.failureThreshold "
        f"{startup.get('failureThreshold')!r} is not the declared floor "
        f"{app_startup.get('failureThreshold')!r} (healthProbes.appStartup)"
    )
for key in ("periodSeconds", "timeoutSeconds"):
    if startup.get(key) != app_startup.get(key):
        sys.exit(f"FAIL: edge startupProbe.{key} does not follow healthProbes.appStartup.{key}")

live = container.get("livenessProbe") or {}
ready = container.get("readinessProbe") or {}
if live.get("failureThreshold") != liveness.get("failureThreshold"):
    sys.exit("FAIL: edge livenessProbe budget must come from healthProbes.liveness")
if ready.get("failureThreshold") != readiness.get("failureThreshold"):
    sys.exit("FAIL: edge readinessProbe budget must come from healthProbes.readiness")

print("ok: the edge's startup budget follows its measured starts; liveness stays the probe contract")
PY
