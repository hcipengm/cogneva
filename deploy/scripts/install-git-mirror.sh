#!/usr/bin/env bash
# Put the worker site's git mirror on this host: the rule under /usr/local/lib
# and a timer that refreshes it.
#
# The mirror is how the worker site can rebuild the source without the server:
# a bare repository that follows the release remote, refreshed on a clock, with
# the freshness written beside it. The remotes and the directory are inputs --
# a hostname written here would be a second topology declaration.
#
# COGNEVA_INSTALL_RENDER_ONLY=1 renders the units into a temporary XDG
# directory instead, which is how the timer-collision gate reads this
# installer's phase.
#
# 装这一份要 root：写的是 /var/lib/cogneva-data 下的裸仓与宿主 unit。
# host-install: root
# sudo bash deploy/scripts/install-git-mirror.sh --dir /var/lib/cogneva-data/git-mirror --remotes url1,url2
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../.." && pwd)"
rule="${repo}/deploy/scripts/mirror-git-remote.sh"
unit_name="cogneva-git-mirror"
lib_dir=/usr/local/lib/cogneva
lib_path="${lib_dir}/mirror-git-remote.sh"
env_dir=/etc/cogneva
env_file="${env_dir}/git-mirror.env"

die() { printf 'install-git-mirror: %s\n' "$*" >&2; exit 2; }

mirror_dir=""
remotes=""
while [ "$#" -gt 0 ]; do
    case "$1" in
        --dir)
            [ "$#" -ge 2 ] || die "--dir needs a directory argument"
            mirror_dir="$(printf '%s' "$2" | sed 's/^[[:space:]]*//;s/[[:space:]]*$//')"
            shift 2
            ;;
        --remotes)
            [ "$#" -ge 2 ] || die "--remotes needs at least one URL"
            remotes="$(printf '%s' "$2" | sed 's/^[[:space:]]*//;s/[[:space:]]*$//')"
            shift 2
            ;;
        -h|--help)
            printf 'usage: %s --dir <bare repo> --remotes <url1,url2>\n' "$0"
            exit 0
            ;;
        *) die "unknown argument: $1 (only --dir and --remotes)" ;;
    esac
done

[ -f "${rule}" ] || die "the rule is not at ${rule}"
[ -x "${rule}" ] || die "${rule} is not executable"

# Every ten minutes, minute 6: the fetch is incremental and the lag this bounds
# is the same ten minutes. Phase 6 does not collide with the pod MTU beat
# (minute 2 of the same ten) or the half-hour units.
on_calendar='*-*-* *:06,16,26,36,46,56:00'

if [ "${COGNEVA_INSTALL_RENDER_ONLY:-0}" = "1" ]; then
    unit_dir="${XDG_CONFIG_HOME:-${HOME:?}/.config}/systemd/user"
    exec_path="${rule}"
else
    unit_dir=/etc/systemd/system
    exec_path="${lib_path}"
    mkdir -p "${lib_dir}" "${env_dir}"
    install -m 0755 "${rule}" "${lib_path}"
    if [ ! -f "${env_file}" ]; then
        cat >"${env_file}" <<EOF
# The worker site's bare mirror and the remotes it follows, in priority order.
COGNEVA_GIT_MIRROR_DIR=${mirror_dir:-/var/lib/cogneva-data/git-mirror}
COGNEVA_GIT_MIRROR_REMOTES=${remotes}
COGNEVA_GIT_MIRROR_BRANCH=main
EOF
        chmod 0600 "${env_file}"
    fi
    if [ -n "${remotes}" ] && grep -q '^COGNEVA_GIT_MIRROR_REMOTES=' "${env_file}"; then
        sed -i "s|^COGNEVA_GIT_MIRROR_REMOTES=.*|COGNEVA_GIT_MIRROR_REMOTES=${remotes}|" "${env_file}"
    fi
    if [ -n "${mirror_dir}" ] && grep -q '^COGNEVA_GIT_MIRROR_DIR=' "${env_file}"; then
        sed -i "s|^COGNEVA_GIT_MIRROR_DIR=.*|COGNEVA_GIT_MIRROR_DIR=${mirror_dir}|" "${env_file}"
    fi
fi
mkdir -p "${unit_dir}"

cat >"${unit_dir}/${unit_name}.service" <<EOF
[Unit]
Description=Refresh the worker site's bare git mirror
After=network-online.target
Wants=network-online.target

[Service]
Type=oneshot
EnvironmentFile=-${env_file}
ExecStart=${exec_path}
Nice=10
IOSchedulingClass=idle
TimeoutStartSec=1800
EOF

cat >"${unit_dir}/${unit_name}.timer" <<EOF
[Unit]
Description=Ask whether the worker's git mirror is still current

[Timer]
OnCalendar=${on_calendar}
RandomizedDelaySec=60
Persistent=true

[Install]
WantedBy=timers.target
EOF

if [ "${COGNEVA_INSTALL_RENDER_ONLY:-0}" = "1" ]; then
    printf 'install-git-mirror: rendered %s.{service,timer}\n' "${unit_dir}/${unit_name}"
    exit 0
fi

systemctl daemon-reload

enabled_remotes="$(sed -n 's/^COGNEVA_GIT_MIRROR_REMOTES=//p' "${env_file}" | head -1)"
if [ -z "${enabled_remotes}" ]; then
    printf 'install-git-mirror: units installed, timer NOT enabled: %s has no remotes yet.\n' "${env_file}"
    printf '  name them, then: systemctl enable --now %s.timer\n' "${unit_name}"
    exit 0
fi
systemctl enable "${unit_name}.timer" >/dev/null
systemctl restart "${unit_name}.timer"
printf 'install-git-mirror: timer enabled (remotes %s, %s)\n' "${enabled_remotes}" "${on_calendar}"
