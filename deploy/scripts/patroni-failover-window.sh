#!/usr/bin/env bash
# Failover-window replica floor for the Patroni pair.
#
# While the primary is down but a synchronous standby is still present, one more
# member is added (3 replicas) so the next failure still leaves a synchronous
# standby. Outside that window the declared pair (2) is kept. The decision is a
# reading of `patronictl list -f json`; a failed read changes nothing.
set -euo pipefail

ns="${COGNEVA_NAMESPACE:-cogneva}"
sts="${COGNEVA_PATRONI_STS:-patroni}"
# cap: fixed — declared synchronous pair; the failover window raises it to the
# three-member quorum floor and returns to the pair once a leader is back.
pair_replicas=2
failover_replicas=3
reading="$(kubectl -n "$ns" exec "${COGNEVA_PATRONI_POD:-patroni-0}" -- \
    patronictl list -f json 2>/dev/null)" || {
    echo "patroni-failover-window: patronictl list unreadable; leaving replicas unchanged" >&2
    exit 0
}
decision="$(printf '%s' "$reading" | python3 -I -c '
import json, sys
try:
    rows = json.load(sys.stdin)
except Exception:
    print("unreadable")
    raise SystemExit(0)
has_leader = any(str(r.get("Role", "")).strip() == "Leader" for r in rows)
sync = any(
    "sync standby" in str(r.get("Role", "")).lower()
    or "sync standby" in str(r.get("State", "")).lower()
    for r in rows
)
print("pair" if has_leader else ("failover" if sync else "hold"))
')"
case "$decision" in
    pair) want="$pair_replicas" ;;
    failover) want="$failover_replicas" ;;
    *)
        echo "patroni-failover-window: failover window not measurable; leaving replicas unchanged"
        exit 0
        ;;
esac
current="$(kubectl -n "$ns" get statefulset "$sts" -o jsonpath='{.spec.replicas}' 2>/dev/null)" || {
    echo "patroni-failover-window: statefulset replicas unreadable; leaving replicas unchanged" >&2
    exit 0
}
if [ -z "$current" ]; then
    echo "patroni-failover-window: statefulset replicas empty; leaving replicas unchanged" >&2
    exit 0
fi
if [ "$current" = "$want" ]; then
    echo "patroni-failover-window: replicas=${want} (${decision})"
    exit 0
fi
kubectl -n "$ns" scale statefulset "$sts" --replicas="$want" >/dev/null
echo "patroni-failover-window: replicas ${current:-unknown} -> ${want} (${decision})"
