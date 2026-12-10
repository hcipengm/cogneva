#!/usr/bin/env bash
# Gate for A7: the chart must expose a values-driven placement face. Empty
# values render exactly as before (single-node path unchanged); setting a class
# selector puts every workload of that class on that nodeSelector.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
chart="${repo}/deploy/helm/cogneva"
profile="${chart}/profiles/k3s-multi.yaml"
quota="${chart}/values.resource-governance.k3s-multi.yaml"
fail() { echo "FAIL: $*"; exit 1; }

command -v helm >/dev/null || { echo "missing dependency: helm" >&2; exit 2; }
command -v python3 >/dev/null || { echo "missing dependency: python3" >&2; exit 2; }

render() { helm template t "${chart}" -f "${profile}" -f "${quota}" "$@" 2>/dev/null; }

if render | grep -q 'nodeSelector:'; then
  fail "empty placement values must not render a nodeSelector"
fi

tmp="$(mktemp)"
trap 'rm -f "${tmp}"' EXIT

check_class() {
  local class="$1" site="$2"; shift 2
  render --set "placement.${class}.nodeSelector.cogneva\\.site=${site}" > "${tmp}"
  python3 - "${tmp}" "${site}" "$@" <<'PY'
import sys, yaml
path, site, *want = sys.argv[1:]
docs = [d for d in yaml.safe_load_all(open(path)) if isinstance(d, dict)]
seen = set()
for d in docs:
    if d.get("kind") not in {"StatefulSet", "Deployment"}:
        continue
    name = (d.get("metadata") or {}).get("name")
    if name not in want:
        continue
    seen.add(name)
    spec = (((d.get("spec") or {}).get("template") or {}).get("spec") or {})
    if (spec.get("nodeSelector") or {}).get("cogneva.site") != site:
        sys.exit(f"FAIL: {name} missing nodeSelector cogneva.site={site}")
missing = set(want) - seen
if missing:
    sys.exit(f"FAIL: workloads not rendered: {sorted(missing)}")
PY
}

# §1.5 splits the old "stateless" class in two now that a second site exists:
# the request face follows the stateful腹地 to site=server by default, while
# sandbox and the per-site registry stay free to land by site. This list is the
# registry of that split; a workload changing class must change its row here.
check_class stateful server postgres redis qdrant nats meilisearch seaweedfs cogneva-evolution
check_class server server cogneva cogneva-security-gateway crawl4ai searxng
check_class stateless worker cogneva-sandbox-executor cogneva-registry

echo "PASS: placement face renders empty by default and pins both classes when set"
