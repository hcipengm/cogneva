#!/usr/bin/env bash
# lane: static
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
# The chart's own defaults, without any profile: every placement class is empty
# there, so the render must not invent a selector. Read it through a file --
# `helm | grep -q` under pipefail reports helm's SIGPIPE status (grep exits as
# soon as it matches), so an assertion written that way can never fire.
render_default() { helm template t "${chart}" -f "${quota}" 2>/dev/null; }

tmp="$(mktemp)"
trap 'rm -f "${tmp}" "${tmp}.default"' EXIT
render_default > "${tmp}.default"
if grep -q 'nodeSelector:' "${tmp}.default"; then
  fail "empty placement values must not render a nodeSelector"
fi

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
#
# Evolution and the backup jobs are their own class: their local volumes are
# still on the worker site, and a site selector there would contradict the PV's
# node affinity and leave the pod Pending forever. The class stays empty in the
# profile until the rebuild/standby path moves their durable state behind PG and
# the object store; the set below proves it is a real class, not an exemption.
# The k3s-multi profile disables the chart's single-pod postgres (`backends.postgres.enabled:
# false`): the multi-site data plane is the Patroni pair the renderer emits (A31). Reading
# `postgres` here would demand a workload that profile deliberately does not render.
check_class stateful server redis qdrant nats meilisearch seaweedfs
check_class server server cogneva cogneva-security-gateway crawl4ai searxng
check_class stateless worker cogneva-sandbox-executor cogneva-registry
check_class volumeBound worker cogneva-evolution

echo "PASS: placement face renders empty by default and pins both classes when set"
