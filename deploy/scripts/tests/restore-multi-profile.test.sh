#!/usr/bin/env bash
# lane: static
# The restore script has to follow the profile the live cluster declares: the
# multi-site profile stores PostgreSQL on the Patroni StatefulSet with a
# `postgres` superuser, Qdrant on its StatefulSet, the application data on
# app-data-new and the evolution repository on its v2 claim. A transcribed
# single-profile name stops the restore at wait time or authenticates with the
# wrong role, so the script must read those targets from the live objects.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
script="${repo}/deploy/scripts/restore-from-package.sh"
fail() { echo "FAIL: $*" >&2; exit 1; }

grep -Fq 'wait_ready_workload deployment/postgres statefulset/postgres statefulset/patroni' "${script}" \
    || fail "restore does not accept the single-node or Patroni StatefulSet as the postgres target"
grep -Fq 'wait_ready_workload deployment/qdrant statefulset/qdrant-cluster' "${script}" \
    || fail "restore does not accept the Qdrant StatefulSet as the qdrant target"
grep -Fq 'get statefulset patroni' "${script}" \
    || fail "restore does not detect the Patroni profile before choosing the database credentials"
grep -Fq 'patroni-credentials' "${script}" \
    || fail "restore does not reference the Patroni superuser secret"
grep -Fq 'superuser-password' "${script}" \
    || fail "restore does not use the Patroni superuser password key"
grep -Fq 'volumes[?(@.name=="app-data")].persistentVolumeClaim.claimName' "${script}" \
    || fail "restore does not follow the live cogneva app-data claim"
grep -Fq '拒绝猜测恢复目标卷' "${script}" \
    || fail "restore guesses a data claim when the live deployment does not name one"
grep -Fq 'cogneva-evolution' "${script}" \
    || fail "restore does not follow the live evolution app-data claim"
grep -Fq 'claimName: $DATA_CLAIM' "${script}" \
    || fail "restore Job still mounts a transcribed data claim"
grep -Fq 'emptyDir: {}' "${script}" \
    || fail "restore Job still needs a node-local package claim"
grep -Fq 'touch /backups/.restore-ready' "${script}" \
    || fail "restore Job does not wait for the package copied into its pod"
grep -Fq 'COGNEVA_RESTORE_SEAWEEDFS_OBJECT_STORE' "${script}" \
    || fail "restore does not write SeaweedFS objects through the object API"
if grep -Fq 'COGNEVA_RESTORE_SEAWEEDFS_DIR' "${script}"; then
    fail "restore still copies a raw SeaweedFS volume tree instead of logical object keys"
fi
if grep -Fq 'claimName: cogneva-backup-pvc' "${script}"; then
    fail "restore Job still hardcodes the backup claim"
fi
grep -Fq 'cronjob evolution-standby-reconcile' "${script}" \
    || fail "restore does not suspend the standby reconciler while the primary is down"
grep -Fq '未能解除 evolution-standby-reconcile 的 suspend' "${script}" \
    || fail "restore silently ignores a failed standby-reconciler unsuspend"
if grep -Fq 'render/manifests.yaml' "${script}"; then
    fail "restore still applies the stale packaged control-plane manifests instead of the rendered install path"
fi
grep -Fq 'raise SystemExit(2)' "${script}" \
    || fail "restore does not surface an unreadable manifest when checking credentials loss"
grep -Fq 'm.get("revision") or ""' "${script}" \
    || fail "restore parses the package revision with sed instead of JSON"
grep -Fq 'manifest.json 不是合法 JSON' "${script}" \
    || fail "restore does not reject a malformed manifest before applying secrets"
manifest_check_at="$(grep -n 'manifest.json 不是合法 JSON' "${script}" | head -1 | cut -d: -f1)"
secrets_at="$(grep -n 'restore_instance_identity "$PKG_DIR"' "${script}" | head -1 | cut -d: -f1)"
[ -n "${manifest_check_at}" ] && [ -n "${secrets_at}" ] && [ "${manifest_check_at}" -lt "${secrets_at}" ] \
    || fail "manifest validation must happen before secrets are applied"

data_at="$(grep -n 'wait_ready_workload deployment/postgres' "${script}" | head -1 | cut -d: -f1)"
[ -n "${secrets_at}" ] && [ -n "${data_at}" ] \
    || fail "restore stages missing: secrets=${secrets_at:-?} data=${data_at:-?}"
[ "${secrets_at}" -lt "${data_at}" ] \
    || fail "restore order must be secrets -> data plane"
echo "restore multi-profile OK"
