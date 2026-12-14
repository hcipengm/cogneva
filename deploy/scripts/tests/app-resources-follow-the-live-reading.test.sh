#!/usr/bin/env bash
# lane: services
# deps: helm,pyyaml
# The app and security-gateway containers take their resources from the live
# workload reading the projector records, not from a constant in the template.
# A constant would be applied on the next roll and would drop a container the
# adaptive loop had raised (8 CPU/16Gi, measured live on 2026-12-14) back to that constant; the render
# must instead carry the reading, and change when the reading changes.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "${here}/../../.." && pwd)"
chart="${root}/deploy/helm/cogneva"
gov="${chart}/values.resource-governance.k3s-single.yaml"
[ -f "${gov}" ] || { echo "FAIL: 缺 ${gov}" >&2; exit 1; }
work="$(mktemp -d)"; trap 'rm -rf "${work}"' EXIT

render() { # <workloads-yaml-block-or-empty> <out>
    python3 - "${gov}" "$1" "$2" <<'PY'
import sys, yaml
gov, block, out = sys.argv[1:4]
doc = yaml.safe_load(open(gov))
rg = doc["resourceGovernance"]
if block:
    rg["workloads"] = yaml.safe_load(block)
else:
    rg.pop("workloads", None)
yaml.safe_dump(doc, open(out + ".gov.yaml", "w"), sort_keys=False)
PY
    helm template cogneva "${chart}" \
        -f "${chart}/values.yaml" -f "${chart}/profiles/k3s-single.yaml" \
        -f "$2.gov.yaml" >"$2" 2>"$2.err" || { echo "FAIL: helm template 失败：$(tail -3 "$2.err")" >&2; return 1; }
}

resources() { # <manifest> <deployment> <container>
    python3 - "$1" "$2" "$3" <<'PY'
import sys, yaml
docs=[d for d in yaml.safe_load_all(open(sys.argv[1])) if d]
for d in docs:
    if d.get("kind")=="Deployment" and d.get("metadata",{}).get("name")==sys.argv[2]:
        for c in d["spec"]["template"]["spec"]["containers"]:
            if c.get("name")==sys.argv[3]:
                print(yaml.safe_dump(c.get("resources"), sort_keys=True)); raise SystemExit
raise SystemExit(f"no {sys.argv[2]}/{sys.argv[3]}")
PY
}

block='{cogneva: {requests: {cpu: "230m", memory: "1104Mi"}, limits: {cpu: "8", memory: "16Gi"}}, cogneva-security-gateway: {requests: {cpu: "10m", memory: "32Mi"}, limits: {cpu: "900m", memory: "1Gi"}}}'
render "${block}" "${work}/live.yaml" || exit 1
app="$(resources "${work}/live.yaml" cogneva cogneva)"
sg="$(resources "${work}/live.yaml" cogneva-security-gateway security-gateway)"
grep -q "cpu: '8'" <<<"${app}" || { echo "FAIL: app limits 没按活读数 8：${app}" >&2; exit 1; }
grep -q 'memory: 16Gi' <<<"${app}" || { echo "FAIL: app limits 没按活读数 16Gi：${app}" >&2; exit 1; }
grep -q 'cpu: 900m' <<<"${sg}" || { echo "FAIL: 安全网关没按活读数 900m：${sg}" >&2; exit 1; }
grep -q 'memory: 1Gi' <<<"${sg}" || { echo "FAIL: 安全网关没按活读数 1Gi：${sg}" >&2; exit 1; }

block2='{cogneva: {requests: {cpu: "230m", memory: "1104Mi"}, limits: {cpu: "10", memory: "20Gi"}}}'
render "${block2}" "${work}/changed.yaml" || exit 1
grep -q "cpu: '10'" <<<"$(resources "${work}/changed.yaml" cogneva cogneva)" \
    || { echo "FAIL: 换读数后 app limits 没跟着变" >&2; exit 1; }

# 首启没有活工作负载：回落 limitRange 的 equal-share 默认层（这是默认层的用途）。
render "" "${work}/first-boot.yaml" || exit 1
app0="$(resources "${work}/first-boot.yaml" cogneva cogneva)"
grep -q "cpu: 1437m" <<<"${app0}" || { echo "FAIL: 首启没有回落默认层：${app0}" >&2; exit 1; }

echo "app-resources-follow-the-live-reading: ok"
