#!/usr/bin/env bash
# Gate for A7: the chart must expose a values-driven placement face. Empty
# values render exactly as before (single-node path unchanged); setting the
# stateful class selector puts every stateful workload on that nodeSelector.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
chart="${repo}/deploy/helm/cogneva"
profile="${chart}/profiles/k3s-multi.yaml"
quota="${chart}/values.resource-governance.k3s-multi.yaml"
fail() { echo "FAIL: $*"; exit 1; }

command -v helm >/dev/null || { echo "missing dependency: helm" >&2; exit 2; }
command -v python3 >/dev/null || { echo "missing dependency: python3" >&2; exit 2; }

render() {
  helm template t "${chart}" -f "${profile}" -f "${quota}" "$@" 2>/dev/null
}

if render | grep -q 'nodeSelector:'; then
  fail "empty placement values must not render a nodeSelector"
fi

tmp="$(mktemp)"
trap 'rm -f "${tmp}"' EXIT
render --set 'placement.stateful.nodeSelector.cogneva\.site=server' > "${tmp}"
python3 - "${tmp}" <<'PY'
import sys, yaml
docs = [d for d in yaml.safe_load_all(open(sys.argv[1])) if isinstance(d, dict)]
want = {"postgres", "redis", "qdrant", "nats", "meilisearch", "seaweedfs", "cogneva-evolution"}
seen = set()
for d in docs:
    name = (d.get("metadata") or {}).get("name")
    if d.get("kind") not in {"StatefulSet", "Deployment"}:
        continue
    if name in want:
        seen.add(name)
        spec = (((d.get("spec") or {}).get("template") or {}).get("spec") or {})
        if (spec.get("nodeSelector") or {}).get("cogneva.site") != "server":
            sys.exit(f"FAIL: {name} missing stateful nodeSelector")
missing = want - seen
if missing:
    sys.exit(f"FAIL: workloads not rendered: {sorted(missing)}")
print("PASS: placement face renders empty by default and pins stateful workloads when set")
PY
