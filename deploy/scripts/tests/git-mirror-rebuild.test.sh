#!/usr/bin/env bash
# lane: static
# A36/A44: the worker-site release mirror is an asynchronous copy of the
# declared upstream. Refreshing it publishes the mirror lag (RPO); deleting the
# local mirror and rebuilding it from the declared source gives the same rev
# and tree digest (the discardable-class rebuild proof).
set -euo pipefail
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_COMMON_DIR COGNEVA_COMMIT_INDEX

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
script="${repo}/deploy/scripts/mirror-git-remote.sh"
fail() { echo "FAIL: $*" >&2; exit 1; }

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
src="${work}/source"
git init -q -b main "${src}"
git -C "${src}" -c user.name=test -c user.email=test@example.invalid commit -q --allow-empty -m one

mirror="${work}/mirror"
git init -q --bare "${mirror}"
COGNEVA_GIT_MIRROR_DIR="${mirror}" COGNEVA_GIT_MIRROR_REMOTES="${src}" \
    COGNEVA_GIT_MIRROR_BRANCH=main bash "${script}" >/dev/null
want_rev="$(git -C "${src}" rev-parse main)"
want_tree="$(git -C "${src}" rev-parse 'main^{tree}')"
[ "$(git --git-dir="${mirror}" rev-parse main)" = "${want_rev}" ] || fail "first mirror rev differs"
grep -qx "rev=${want_rev}" "${mirror}/last-fetch" || fail "last-fetch does not name the mirrored rev"

COGNEVA_GIT_MIRROR_DIR="${mirror}" COGNEVA_GIT_MIRROR_REMOTES="${src}" \
    COGNEVA_GIT_MIRROR_BRANCH=main bash "${script}" >/dev/null
grep -qx 'mirror_lag_seconds=0' "${mirror}/last-fetch" \
    || fail "an unchanged mirror must publish zero lag, not the refresh interval"

git -C "${src}" -c user.name=test -c user.email=test@example.invalid commit -q --allow-empty -m two
COGNEVA_GIT_MIRROR_DIR="${mirror}" COGNEVA_GIT_MIRROR_REMOTES="${src}" \
    COGNEVA_GIT_MIRROR_BRANCH=main bash "${script}" >/dev/null
grep -Eq '^mirror_lag_seconds=[0-9]+$' "${mirror}/last-fetch" \
    || fail "a changed mirror does not publish its refresh-interval lag"

want_rev="$(git -C "${src}" rev-parse main)"
want_tree="$(git -C "${src}" rev-parse 'main^{tree}')"

# Delete the mirror and rebuild it from the declared source.
rm -rf "${mirror}"
git init -q --bare "${mirror}"
COGNEVA_GIT_MIRROR_DIR="${mirror}" COGNEVA_GIT_MIRROR_REMOTES="${src}" \
    COGNEVA_GIT_MIRROR_BRANCH=main bash "${script}" >/dev/null
[ "$(git --git-dir="${mirror}" rev-parse main)" = "${want_rev}" ] || fail "rebuilt mirror rev differs"
[ "$(git --git-dir="${mirror}" rev-parse 'main^{tree}')" = "${want_tree}" ] || fail "rebuilt mirror tree differs"
if bash "${repo}/deploy/scripts/install-git-mirror.sh" --dir 2>"${work}/missing.err"; then
    echo "FAIL: installer accepted a missing --dir value" >&2; exit 1
fi
grep -q -- '--dir needs a directory argument' "${work}/missing.err" \
    || { echo "FAIL: installer did not name the missing --dir value" >&2; exit 1; }
echo "git mirror rebuild and lag proof OK"
