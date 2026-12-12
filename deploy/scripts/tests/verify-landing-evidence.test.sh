#!/usr/bin/env bash
# lane: local
# deps: none
# 带内落地的证据步：CI 在该 rev 的结论 + self-hosted 在该 rev 的最近一拍。
# 判的是「缺席不是绿」与「绿/红/未判分开」这两件事——夹具替掉联网与集群，
# 判词只由退出码和那一行输出决定。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="${here}/../hooks/verify-landing-evidence.sh"
[ -f "${script}" ] || script="${here}/../../../scripts/hooks/verify-landing-evidence.sh"
fail() { echo "FAIL: $*" >&2; exit 1; }

tmp="$(mktemp -d)"
trap 'rm -rf "${tmp}"' EXIT

rev=0123456789abcdef0123456789abcdef01234567
other=89abcdef0123456789abcdef0123456789abcdef

runs_json() { # <conclusion|in_progress|none>
    local c="$1"
    case "${c}" in
    none)
        printf '{"workflow_runs":[]}\n'
        ;;
    *)
        local status=completed
        [ "${c}" = in_progress ] && status=in_progress
        printf '{"workflow_runs":[{"name":"CI","head_sha":"%s","status":"%s","conclusion":%s}]}\n' \
            "${rev}" "${status}" "$([ "${c}" = in_progress ] && printf 'null' || printf '"%s"' "${c}")"
        ;;
    esac
}

run() { # <ci-mode> <reading-content|-> <rev-arg>
    local mode="$1" reading="$2" arg="$3"
    runs_json "${mode}" >"${tmp}/runs.json"
    local readfile="${tmp}/none"
    if [ "${reading}" != "-" ]; then
        printf '%s\n' "${reading}" >"${tmp}/reading"
        readfile="${tmp}/reading"
    fi
    COGNEVA_CI_REPO=acme/repo \
    COGNEVA_CI_JSON_FILE="${tmp}/runs.json" \
    COGNEVA_SELFHOSTED_READING="${readfile}" \
        bash "${script}" "${arg}"
}

# 1. CI success + self-hosted ok@同一 rev -> 0。
out="$(run success "$(printf '%s\tok\t2026-12-12T08:00Z' "${rev}")" "${rev}")" || fail "双绿被拒：${out}"
printf '%s' "${out}" | grep -q "CI=success self-hosted=ok" || fail "双绿没有印出判词：${out}"

# 2. CI failure -> 1（判了，红了）。
run failure "$(printf '%s\tok\tx' "${rev}")" "${rev}" >/dev/null 2>&1; rc=$?
[ "${rc}" -eq 1 ] || fail "CI failure 的退出码是 ${rc}，不是 1"

# 3. CI in_progress -> 2（未判，不记绿）。
run in_progress "$(printf '%s\tok\tx' "${rev}")" "${rev}" >/dev/null 2>&1; rc=$?
[ "${rc}" -eq 2 ] || fail "CI in_progress 的退出码是 ${rc}，不是 2"

# 4. 没有该 rev 的 CI run -> 2。
run none "$(printf '%s\tok\tx' "${rev}")" "${rev}" >/dev/null 2>&1; rc=$?
[ "${rc}" -eq 2 ] || fail "没有 CI run 的退出码是 ${rc}，不是 2"

# 5. self-hosted 的 rev 不匹配 -> 2（缺席不是绿）。
run success "$(printf '%s\tok\tx' "${other}")" "${rev}" >/dev/null 2>&1; rc=$?
[ "${rc}" -eq 2 ] || fail "self-hosted rev 不匹配的退出码是 ${rc}，不是 2"

# 6. self-hosted 红 -> 1。
run success "$(printf '%s\tred\tx' "${rev}")" "${rev}" >/dev/null 2>&1; rc=$?
[ "${rc}" -eq 1 ] || fail "self-hosted 红的退出码是 ${rc}，不是 1"

# 7. 短 SHA -> 2，并点名。
out="$(run success "$(printf '%s\tok\tx' "${rev}")" "${rev:0:9}" 2>&1)"; rc=$?
[ "${rc}" -eq 2 ] || fail "短 SHA 的退出码是 ${rc}，不是 2"
printf '%s' "${out}" | grep -q "不是完整 SHA" || fail "短 SHA 没有被点名：${out}"

echo "verify-landing-evidence: ok"
