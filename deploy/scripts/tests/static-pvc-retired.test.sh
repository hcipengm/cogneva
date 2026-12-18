#!/usr/bin/env bash
# lane: static
# A44 / CC37：仓库静态交付面不再携带任何 PV/PVC；唯一正本是渲染器。
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
fail() { echo "FAIL: $*" >&2; exit 1; }

bash "${repo}/deploy/scripts/sync-static-manifests.sh" --check "${repo}" >/dev/null \
  || fail "sync-static-manifests 退场门禁判红"

while IFS= read -r -d '' f; do
    if grep -qE '^kind:[[:space:]]*(PersistentVolume|PersistentVolumeClaim)[[:space:]]*$' "$f"; then
        fail "静态目录仍含 PV/PVC：${f#${repo}/}"
    fi
done < <(find "${repo}/deploy" -type f \( -name '*.yaml' -o -name '*.yml' \) \
           -not -path "${repo}/deploy/rendered/*" -print0)
[ ! -e "${repo}/deploy/k3s/kustomization.yaml" ] || fail "deploy/k3s/kustomization.yaml 仍在"
echo "static PVC retirement OK"
