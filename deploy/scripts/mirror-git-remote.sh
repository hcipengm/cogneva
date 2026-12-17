#!/usr/bin/env bash
# Refresh the worker site's bare mirror of the release repository.
#
# The worker answers a site-level failure by rebuilding from what it has, and
# what it has for the source is a bare mirror updated from a remote -- not a
# second copy of the server's repository. The server's repository is a working
# area the deployer and the evolution loop write to; a mirror of it would be a
# mirror of uncommitted state. The remote is the one source both sides share.
#
# The path priority is 本机 -> 同站 -> 公网 -> 跨站隧道: the remotes are tried
# in the order given, and the first one that answers wins. The fetch is
# incremental; a mirror that is already current costs one round trip.
#
# The freshness reading is written next to the mirror: `mirrored_at` (epoch
# seconds of the last successful fetch) and the rev it holds. A reader that
# cannot see the file reads "not measured", not "zero lag".
#
# Inputs are environment only:
#   COGNEVA_GIT_MIRROR_DIR      the bare repository (required)
#   COGNEVA_GIT_MIRROR_REMOTES  comma-separated remote URLs, in priority order
#   COGNEVA_GIT_MIRROR_BRANCH   branch to mirror (default main)
#   COGNEVA_GIT_MIRROR_LOWSPEED_BYTES_PER_SEC
#   COGNEVA_GIT_MIRROR_LOWSPEED_SECS
set -euo pipefail

dir="${COGNEVA_GIT_MIRROR_DIR:-}"
remotes="${COGNEVA_GIT_MIRROR_REMOTES:-}"
branch="${COGNEVA_GIT_MIRROR_BRANCH:-main}"
low_bytes="${COGNEVA_GIT_MIRROR_LOWSPEED_BYTES_PER_SEC:-1000}"
low_secs="${COGNEVA_GIT_MIRROR_LOWSPEED_SECS:-120}"
stamp="${dir}/last-fetch"

say() { printf '[%s] %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$*"; }
die() { printf 'mirror-git-remote: %s\n' "$*" >&2; exit 2; }

[ -n "${dir}" ] || die "COGNEVA_GIT_MIRROR_DIR is empty"
[ -d "${dir}" ] || die "mirror directory does not exist: ${dir}"
[ -n "${remotes}" ] || die "COGNEVA_GIT_MIRROR_REMOTES is empty: name at least one remote"

fetched=0
for url in $(printf '%s' "${remotes}" | tr ',' ' '); do
    [ -n "${url}" ] || continue
    say "fetching ${branch} from ${url}"
    if git --git-dir="${dir}" \
        -c "http.lowSpeedLimit=${low_bytes}" \
        -c "http.lowSpeedTime=${low_secs}" \
        fetch --prune "${url}" "+refs/heads/${branch}:refs/heads/${branch}" "+refs/tags/*:refs/tags/*"; then
        fetched=1
        break
    fi
    say "remote ${url} did not answer; trying the next one"
done
[ "${fetched}" = 1 ] || die "no remote answered; the mirror keeps its previous state"

rev="$(git --git-dir="${dir}" rev-parse "${branch}")"
now="$(date +%s)"
lag=""
prev=""
prev_rev=""
if [ -f "${stamp}" ]; then
    prev="$(sed -n 's/^mirrored_at=//p' "${stamp}" | head -1)"
    prev_rev="$(sed -n 's/^rev=//p' "${stamp}" | head -1)"
fi
if [ -n "${prev_rev}" ] && [ "${rev}" = "${prev_rev}" ]; then
    # The last refresh already held the upstream rev; the mirror is current
    # now regardless of how long ago that refresh happened.
    lag=0
elif [ -n "${prev_rev}" ]; then
    case "${prev}" in
    ''|*[!0-9]*) ;;
    *)
        lag=$((now - prev))
        [ "${lag}" -ge 0 ] || lag=0
        ;;
    esac
fi
{
    printf 'mirrored_at=%s\nrev=%s\nsource=%s\n' "${now}" "${rev}" "${url}"
    # Between two successful refreshes the mirror lags the upstream by the
    # interval since the previous stamp; this is the published RPO reading.
    [ -z "${lag}" ] || printf 'mirror_lag_seconds=%s\n' "${lag}"
} > "${stamp}.partial"
mv "${stamp}.partial" "${stamp}"
say "mirror holds ${rev} (${stamp})"
