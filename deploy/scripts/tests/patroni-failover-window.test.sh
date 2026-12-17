#!/usr/bin/env bash
# lane: static
# The failover-window script scales the Patroni StatefulSet to 3 only while
# the primary is down and a synchronous standby remains, and returns to the
# declared pair once a leader is back.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
script="${repo}/deploy/scripts/patroni-failover-window.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

cat >"${work}/kubectl" <<'FAKE'
#!/usr/bin/env bash
case "$*" in
  *"patronictl list"*) cat "$FAKE_READING" ;;
  *"get statefulset"*) if [ -n "${FAKE_GET_FAIL:-}" ]; then exit 1; fi; printf '%s' "${FAKE_CURRENT:-2}" ;;
  *"scale statefulset"*) printf '%s\n' "$*" >>"$FAKE_LOG" ;;
  *) exit 0 ;;
esac
FAKE
chmod +x "${work}/kubectl"
export PATH="${work}:$PATH" FAKE_LOG="${work}/scale.log"
: >"$FAKE_LOG"

export FAKE_READING="${work}/pair.json"
cat >"$FAKE_READING" <<'JSON'
[{"Member":"patroni-0","Role":"Leader"},{"Member":"patroni-1","Role":"Sync Standby"}]
JSON
bash "$script" >/dev/null
! grep -q "scale statefulset" "$FAKE_LOG" || { echo "FAIL: scaled while leader healthy" >&2; exit 1; }

: >"$FAKE_LOG"
FAKE_CURRENT=3 bash "$script" >/dev/null
grep -q -- "--replicas=2" "$FAKE_LOG" || { echo "FAIL: healthy leader did not return to pair" >&2; exit 1; }
echo "ok: healthy leader returns to the pair"

FAKE_READING="${work}/failover.json"
cat >"$FAKE_READING" <<'JSON'
[{"Member":"patroni-0","Role":"Replica","State":"streaming"},{"Member":"patroni-1","Role":"Sync Standby"}]
JSON
FAKE_CURRENT=2 bash "$script" >/dev/null
grep -q -- "--replicas=3" "$FAKE_LOG" || { echo "FAIL: failover window did not scale to 3" >&2; exit 1; }
echo "ok: patroni failover window scaling"

FAKE_READING="${work}/broken.json"
printf 'not-json' >"$FAKE_READING"
: >"$FAKE_LOG"
bash "$script" >/dev/null
! grep -q "scale statefulset" "$FAKE_LOG" || { echo "FAIL: unreadable reading changed replicas" >&2; exit 1; }
echo "ok: unreadable reading leaves replicas unchanged"

FAKE_READING="${work}/pair.json"
export FAKE_GET_FAIL=1
: >"$FAKE_LOG"
bash "$script" >/dev/null 2>&1
! grep -q "scale statefulset" "$FAKE_LOG" || { echo "FAIL: unreadable replicas changed statefulset" >&2; exit 1; }
echo "ok: unreadable statefulset replicas leave replicas unchanged"

FAKE_READING="${work}/no-sync.json"
printf '[{"Member":"patroni-0","Role":"Replica"}]' >"$FAKE_READING"
: >"$FAKE_LOG"
bash "$script" >/dev/null
! grep -q "scale statefulset" "$FAKE_LOG" || { echo "FAIL: window without sync standby changed replicas" >&2; exit 1; }
echo "ok: no-sync window leaves replicas unchanged"

FAKE_READING="${work}/failover.json"
: >"$FAKE_LOG"
FAKE_CURRENT=3 bash "$script" >/dev/null
! grep -q "scale statefulset" "$FAKE_LOG" || { echo "FAIL: idempotent failover rewrote replicas" >&2; exit 1; }
echo "ok: failover at 3 replicas is idempotent"
