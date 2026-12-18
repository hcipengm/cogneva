#!/usr/bin/env bash
# lane: static
# The membership reading compares etcd members with the control-plane node
# set and publishes ok/drift/unmeasured instead of guessing.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
script="${repo}/deploy/scripts/etcd-membership-reading.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

cat >"${work}/kubectl" <<'FAKE'
#!/usr/bin/env bash
case "$*" in
  *"get pods"*) if [ -z "${FAKE_NO_POD:-}" ]; then printf 'etcd-0'; fi ;;
  *"member list"*) cat "$FAKE_MEMBERS" ;;
  *"endpoint health"*) cat "$FAKE_HEALTH" ;;
  *"get nodes"*) if [ -n "${FAKE_CP_FAIL:-}" ]; then exit 1; fi; printf 'cp-alpha\ncp-beta\ncp-gamma\n' ;;
  *) exit 0 ;;
esac
FAKE
chmod +x "${work}/kubectl"
export PATH="${work}:$PATH"

printf '{"members":[{"name":"cp-alpha"},{"name":"cp-beta"},{"name":"cp-gamma"}]}' >"${work}/members.json"
printf '[{"health":true},{"health":true},{"health":true}]' >"${work}/health.json"
log="${work}/migration.jsonl"
out="$(FAKE_MEMBERS="${work}/members.json" FAKE_HEALTH="${work}/health.json" COGNEVA_ETCD_MIGRATION_LOG="${log}" bash "$script")"
grep -q '"status": "ok"' "${log}" || { echo "FAIL: migration log missing reading" >&2; exit 1; }
python3 -I - "$out" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
assert d["status"] == "ok", d
assert d["members"] == ["cp-alpha", "cp-beta", "cp-gamma"], d
PY

out="$(FAKE_NO_POD=1 FAKE_MEMBERS="${work}/members.json" FAKE_HEALTH="${work}/health.json" COGNEVA_ETCD_MIGRATION_LOG="${log}" bash "$script")"
python3 -I - "$out" "${log}" <<'CHECK'
import json, sys
d = json.loads(sys.argv[1])
assert d["status"] == "unmeasured", d
assert d["reason"] == "no etcd pod found", d
assert d["observed_at"], d
with open(sys.argv[2]) as fh:
    logged = [json.loads(line) for line in fh if line.strip()]
assert logged[-1]["status"] == "unmeasured", logged
CHECK

printf '{"members":[{"name":"cp-alpha"},{"name":"cp-beta"}]}' >"${work}/members.json"
out="$(FAKE_MEMBERS="${work}/members.json" FAKE_HEALTH="${work}/health.json" bash "$script")"
python3 -I - "$out" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
assert d["status"] == "drift", d
PY

printf 'not-json' >"${work}/health.json"
out="$(FAKE_MEMBERS="${work}/members.json" FAKE_HEALTH="${work}/health.json" bash "$script")"
python3 -I - "$out" <<'CHECK'
import json, sys
d = json.loads(sys.argv[1])
assert d["status"] == "unmeasured", d
assert d["reason"] == "endpoint health unreadable", d
CHECK

printf '{"health":true}' >"${work}/health.json"
out="$(FAKE_MEMBERS="${work}/members.json" FAKE_HEALTH="${work}/health.json" bash "$script")"
python3 -I - "$out" <<'CHECK'
import json, sys
d = json.loads(sys.argv[1])
assert d["status"] == "unmeasured", d
assert d["reason"] == "endpoint health unreadable", d
CHECK

printf '[{"health":true},{"health":true},{"health":true}]' >"${work}/health.json"
out="$(FAKE_CP_FAIL=1 FAKE_MEMBERS="${work}/members.json" FAKE_HEALTH="${work}/health.json" bash "$script")"
python3 -I - "$out" <<'CHECK'
import json, sys
d = json.loads(sys.argv[1])
assert d["status"] == "unmeasured", d
assert d["reason"] == "control-plane node list command failed", d
CHECK

printf '{"members":[{"name":"cp-alpha"},{"name":"cp-beta"},{"name":"cp-gamma"}]}' >"${work}/members.json"
printf '{"members":{"bad":true}}' >"${work}/members.json"
out="$(FAKE_MEMBERS="${work}/members.json" FAKE_HEALTH="${work}/health.json" bash "$script")"
python3 -I - "$out" <<'CHECK'
import json, sys
d = json.loads(sys.argv[1])
assert d["status"] == "unmeasured", d
assert d["reason"] == "member list unread", d
CHECK

printf 'not-json' >"${work}/members.json"
out="$(FAKE_MEMBERS="${work}/members.json" FAKE_HEALTH="${work}/health.json" bash "$script")"
python3 -I - "$out" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
assert d["status"] == "unmeasured", d
PY
echo "ok: etcd membership reading"
