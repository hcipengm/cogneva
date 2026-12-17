#!/usr/bin/env bash
# lane: static
# A44: the repository's static manifest baseline carries no PVC documents.
# Claims are renderer output (volumeClaimTemplates / dynamic claims), never
# static files checked into deploy/k3s.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
k3s="${repo}/deploy/k3s"
fail() { echo "FAIL: $*" >&2; exit 1; }

for f in app-data-pvc.yaml backup-pvc.yaml evolution-pvc.yaml git-mirror-pvc.yaml pvcs-generated.yaml; do
    [ ! -e "${k3s}/${f}" ] || fail "static PVC baseline still present: ${f}"
done
if grep -R -n '^kind: PersistentVolumeClaim$' "${k3s}"/*.yaml >/dev/null 2>&1; then
    fail "deploy/k3s still carries a static PersistentVolumeClaim document"
fi
for f in "${k3s}"/kustomization.yaml; do
    ! grep -q -E 'app-data-pvc.yaml|backup-pvc.yaml|evolution-pvc.yaml|git-mirror-pvc.yaml|pvcs-generated.yaml' "$f" \
        || fail "kustomization still references a static PVC baseline"
done
grep -Fq "A44: static PVC baseline is retired" "${repo}/deploy/scripts/check-deploy-parity.sh" \
    || fail "parity does not record renderer-owned PVC exception"
echo "static PVC retirement OK"
