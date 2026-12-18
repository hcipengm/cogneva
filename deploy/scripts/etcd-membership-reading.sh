#!/usr/bin/env bash
# Read the embedded-etcd membership and endpoint health, and publish one
# timestamped reading. A member set that does not equal the control-plane node
# set is reported as a disagreement rather than silently summarized.
set -euo pipefail

ns="${COGNEVA_ETCD_NAMESPACE:-${COGNEVA_NS:-cogneva}}"
if [ -n "${COGNEVA_ETCD_MIGRATION_LOG:-}" ]; then
    mkdir -p "$(dirname "$COGNEVA_ETCD_MIGRATION_LOG")"
fi
NOW="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
pod="${COGNEVA_ETCD_POD:-}"
if [ -z "$pod" ]; then
    pod="$(kubectl -n "$ns" get pods -l app=etcd -o jsonpath='{.items[0].metadata.name}' 2>/dev/null || true)"
fi
if [ -z "$pod" ]; then
    printf '{"observed_at":"%s","reason":"no etcd pod found","status":"unmeasured"}\n' "$NOW" \
        | tee "${COGNEVA_ETCD_MIGRATION_LOG:-/dev/null}"
    exit 0
fi
ca="${COGNEVA_ETCD_CA:-/var/lib/rancher/k3s/server/tls/etcd/server-ca.crt}"
cert="${COGNEVA_ETCD_CERT:-/var/lib/rancher/k3s/server/tls/etcd/server-client.crt}"
key="${COGNEVA_ETCD_KEY:-/var/lib/rancher/k3s/server/tls/etcd/server-client.key}"
endpoints="${COGNEVA_ETCD_ENDPOINTS:-https://127.0.0.1:2379}"
members_rc=0
members="$(kubectl -n "$ns" exec "$pod" -- etcdctl --cacert "$ca" --cert "$cert" --key "$key" --endpoints "$endpoints" member list -w json 2>/dev/null)" || members_rc=$?
health_rc=0
health="$(kubectl -n "$ns" exec "$pod" -- etcdctl --cacert "$ca" --cert "$cert" --key "$key" --endpoints "$endpoints" endpoint health --cluster -w json 2>/dev/null)" || health_rc=$?
cp_rc=0
control_planes="$(kubectl get nodes -l node-role.kubernetes.io/control-plane -o jsonpath='{range .items[*]}{.metadata.name}{"\n"}{end}' 2>/dev/null)" || cp_rc=$?
NOW="$NOW" MEMBERS="$members" HEALTH="$health" CP="$control_planes" \
    MEMBERS_RC="$members_rc" HEALTH_RC="$health_rc" CP_RC="$cp_rc" python3 -I -c '
import json, os, sys
now = os.environ.get("NOW")
def unmeasured(reason):
    print(json.dumps({"observed_at": now, "status": "unmeasured", "reason": reason}, sort_keys=True))
    raise SystemExit(0)
if os.environ.get("MEMBERS_RC", "0") != "0":
    unmeasured("member list command failed")
try:
    payload = json.loads(os.environ.get("MEMBERS", ""))
    members = payload.get("members") if isinstance(payload, dict) else None
    if not isinstance(members, list) or not all(isinstance(m, dict) for m in members):
        raise ValueError("member answer has no member list")
except Exception:
    unmeasured("member list unread")
if os.environ.get("CP_RC", "0") != "0":
    unmeasured("control-plane node list command failed")
cp = sorted(x for x in os.environ.get("CP", "").splitlines() if x.strip())
if os.environ.get("HEALTH_RC", "0") != "0":
    unmeasured("endpoint health command failed")
try:
    health = json.loads(os.environ.get("HEALTH", ""))
    if not isinstance(health, list) or not all(isinstance(h, dict) for h in health):
        raise ValueError("health answer is not a list of objects")
except Exception:
    unmeasured("endpoint health unreadable")
names = sorted(str(m.get("name", "")) for m in members)
healthy = all(bool(h.get("health")) for h in health) and bool(health)
print(json.dumps({
    "observed_at": os.environ.get("NOW"),
    "status": "ok" if len(names) == len(cp) and set(names) == set(cp) and healthy else "drift",
    "members": names,
    "control_planes": cp,
    "healthy": healthy,
}, sort_keys=True))
' | tee "${COGNEVA_ETCD_MIGRATION_LOG:-/dev/null}"
