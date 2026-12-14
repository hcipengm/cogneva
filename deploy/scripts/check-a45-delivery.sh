#!/usr/bin/env bash
# lane: services
# deps: pyyaml
# A45 delivery gate: one CI-green revision, with the self-hosted lane green,
# and every cogneva container on that one image. Absence is never green: a
# read failure or an unjudged self-hosted cell holds the delivery (exit 2).
#
# Usage: check-a45-delivery.sh --rev <40-hex> --image REPO:TAG --rendered FILE|DIR
# Exit: 0 all green / 1 red / 2 unjudged or unreadable
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "${here}/../.." && pwd)"
rev=""; image=""; rendered=""; evidence_only=0
while [ "$#" -gt 0 ]; do
    case "$1" in
        --rev) rev="${2:-}"; shift 2 ;;
        --image) image="${2:-}"; shift 2 ;;
        --rendered) rendered="${2:-}"; shift 2 ;;
        --evidence-only) evidence_only=1; shift ;;
        *) echo "usage: $0 --rev <40-hex> [--image REPO:TAG --rendered FILE|DIR] [--evidence-only]" >&2; exit 2 ;;
    esac
done
case "${rev}" in
    [0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]) ;;
    *) echo "A45 gate: --rev 必须是完整 40 位 SHA（短哈希会把没有 run 读成未判）" >&2; exit 2 ;;
esac
evidence="${COGNEVA_VERIFY_LANDING_EVIDENCE:-${root}/scripts/hooks/verify-landing-evidence.sh}"
[ -f "${evidence}" ] || { echo "A45 gate: 证据门不在：${evidence}" >&2; exit 2; }
single="${here}/check-single-cogneva-image.sh"
[ -f "${single}" ] || { echo "A45 gate: 单镜像门不在：${single}" >&2; exit 2; }

rc=0
bash "${evidence}" "${rev}" 1>&2 || rc=$?
case "${rc}" in
    0) ;;
    1) echo "A45 gate: ${rev} 的 CI+self-hosted 证据是红——不构建/不 apply" >&2; exit 1 ;;
    *) echo "A45 gate: ${rev} 的 CI+self-hosted 证据未判（rc=${rc}）——hold，不构建/不 apply" >&2; exit 2 ;;
esac
if [ "${evidence_only}" = 1 ]; then
    printf 'A45 gate: rev=%s CI+self-hosted=green (evidence-only)\n' "${rev}"
    exit 0
fi

# Full gate: the single-image leg needs the image and the export about to be
# applied. The picker asks --evidence-only before an export exists; here a
# missing input is a hold, never a pass.
[ -n "${image}" ] || { echo "A45 gate: 缺少 --image（唯一 CI 绿镜像）" >&2; exit 2; }
[ -n "${rendered}" ] || { echo "A45 gate: 缺少 --rendered（本次要 apply 的清单）" >&2; exit 2; }
rc=0
bash "${single}" --image "${image}" --rendered "${rendered}" 1>&2 || rc=$?
case "${rc}" in
    0) ;;
    1) echo "A45 gate: 清单里的 cogneva 镜像不是唯一输入 ${image}——不 apply" >&2; exit 1 ;;
    *) echo "A45 gate: 单镜像门读不到清单（rc=${rc}）——hold，不 apply" >&2; exit 2 ;;
esac

printf 'A45 gate: rev=%s image=%s CI+self-hosted=green single-tag=ok\n' "${rev}" "${image}"
