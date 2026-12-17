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
if grep -R -n 'kind: PersistentVolumeClaim' "${k3s}"/*.yaml >/dev/null 2>&1; then
    fail "deploy/k3s still carries a static or commented PersistentVolumeClaim document"
fi
if grep -R -n '^kind: PersistentVolume$' "${k3s}"/*.yaml >/dev/null 2>&1; then
    fail "deploy/k3s still carries a static PersistentVolume document"
fi
! grep -q -E 'app-data-pvc.yaml|backup-pvc.yaml|evolution-pvc.yaml|git-mirror-pvc.yaml|pvcs-generated.yaml' "${k3s}/kustomization.yaml" \
    || fail "kustomization still references a static PVC baseline"
grep -Fq "A44: static PVC baseline is retired" "${repo}/deploy/scripts/check-deploy-parity.sh" \
    || fail "parity does not record renderer-owned PVC exception"
grep -Fq 'yml.unlink()' "${repo}/deploy/scripts/sync-static-manifests.sh" \
    || fail "sync does not remove static PVC baseline files"
echo "static PVC retirement OK"
