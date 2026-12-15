#!/usr/bin/env bash
# lane: static
# test-package.sh resolves a workspace package and runs its full suite through
# the build slot with `--no-fail-fast`; it refuses unknown packages and
# propagates cargo's exit code.
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
script="${repo}/deploy/scripts/test-package.sh"

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT

stub="${work}/cargo"
log="${work}/cargo.log"
cat > "${stub}" <<'SH'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "${STUB_CARGO_LOG}"
exit "${STUB_CARGO_RC:-0}"
SH
chmod +x "${stub}"

pass=0
fail=0
ok() { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL- %s\n' "$1" >&2; fail=$((fail + 1)); }

run_pkg() {
    COGNEVA_CARGO="${stub}" STUB_CARGO_LOG="${log}" STUB_CARGO_RC="${1:-0}" \
    COGNEVA_BUILD_GATE_LOCK_DIR="${work}/no-gate" \
    COGNEVA_BUILD_LOCK_FILE="${work}/build.lock" \
    COGNEVA_BUILD_SLOT_WAIT_SECS=1 \
    bash "${script}" "${@:2}" >"${work}/out" 2>&1
}

: > "${log}"
run_pkg 0 cog-core
rc=$?
if [ "${rc}" -eq 0 ] && grep -qF -- "-p cog-core" "${log}" && grep -qF -- "--no-fail-fast" "${log}" \
    && grep -qE '^test -p cog-core --no-fail-fast$' "${log}"; then
    ok "crate directory name runs cargo test -p cog-core --no-fail-fast"
else
    bad "expected cargo test -p cog-core --no-fail-fast, rc=${rc}, log=$(cat "${log}")"
fi

: > "${log}"
run_pkg 0 crates/cog-core
rc=$?
if [ "${rc}" -eq 0 ] && grep -qE '^test -p cog-core --no-fail-fast$' "${log}"; then
    ok "crates/<dir> path resolves to the same package"
else
    bad "crates/cog-core did not resolve (rc=${rc}, log=$(cat "${log}"))"
fi

: > "${log}"
run_pkg 0 cog-core cog-reflection
rc=$?
if [ "${rc}" -eq 0 ] && grep -qE '^test -p cog-core -p cog-reflection --no-fail-fast$' "${log}"; then
    ok "multiple packages share one cargo invocation"
else
    bad "multiple packages wrong (rc=${rc}, log=$(cat "${log}"))"
fi

: > "${log}"
run_pkg 0 does-not-exist
rc=$?
if [ "${rc}" -eq 2 ] && [ ! -s "${log}" ] && grep -qF "没有包 does-not-exist" "${work}/out"; then
    ok "unknown package refused before cargo"
else
    bad "unknown package should exit 2 without cargo (rc=${rc}, log=$(cat "${log}"))"
fi

: > "${log}"
run_pkg 0
rc=$?
if [ "${rc}" -eq 2 ] && grep -qF "usage:" "${work}/out"; then
    ok "missing argument prints usage and exits 2"
else
    bad "missing argument rc=${rc}"
fi

: > "${log}"
run_pkg 7 cog-core
rc=$?
if [ "${rc}" -eq 7 ]; then
    ok "cargo exit code propagates"
else
    bad "cargo exit 7 became ${rc}"
fi

if [ -f "${script}" ]; then ok "script exists at deploy/scripts/test-package.sh"; else bad "script missing"; fi

if [ "${fail}" -ne 0 ]; then
    echo "test-package.test: ${pass} passed, ${fail} failed" >&2
    exit 1
fi
echo "test-package.test: ${pass} passed, 0 failed"
