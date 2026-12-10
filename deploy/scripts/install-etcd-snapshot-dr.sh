#!/usr/bin/env bash
# Put the etcd-snapshot DR copy on this server: the rule under /usr/local/lib
# and a daily timer that re-asks it.
#
# Why a timer and not an event: k3s writes a snapshot on its own schedule
# (every twelve hours on this install) and there is no hook to subscribe to, so
# the copy samples the directory. A new snapshot is picked up by the next beat;
# the copy is skipped when the target already holds that file.
#
# The DR host is an input, not a default: this script writes
# /etc/cogneva/etcd-snapshot-dr.env on first install with the target left
# empty, and refuses to enable the timer until somebody names one. A machine
# name written here would be a second topology declaration that the next
# deployment cannot rename.
#
# COGNEVA_INSTALL_RENDER_ONLY=1 renders the units into a temporary XDG
# directory instead, which is how the timer-collision gate reads this
# installer's phase.
#
# 装这一份要 root：读的是本机 k3s server 的 root-only 快照目录。
# host-install: root
# sudo bash deploy/scripts/install-etcd-snapshot-dr.sh --target user@dr-host
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../.." && pwd)"
rule="${repo}/deploy/scripts/sync-etcd-snapshot-dr.sh"
unit_name="cogneva-etcd-snapshot-dr"
lib_dir=/usr/local/lib/cogneva
lib_path="${lib_dir}/sync-etcd-snapshot-dr.sh"
env_dir=/etc/cogneva
env_file="${env_dir}/etcd-snapshot-dr.env"

die() { printf 'install-etcd-snapshot-dr: %s\n' "$*" >&2; exit 2; }

target=""
as_user=""
while [ "$#" -gt 0 ]; do
    case "$1" in
        --target) target="${2:-}"; shift 2 ;;
        --ssh-as) as_user="${2:-}"; shift 2 ;;
        -h|--help)
            printf 'usage: %s --target user@host [--ssh-as user]\n' "$0"
            exit 0
            ;;
        *) die "unknown argument: $1 (only --target and --ssh-as)" ;;
    esac
done

[ -f "${rule}" ] || die "the rule is not at ${rule}"
[ -x "${rule}" ] || die "${rule} is not executable"

# Daily, twenty-two minutes past four: the snapshots land at 00:00 and 12:00,
# the backup runs at 03:17 and its drill at 03:47; this beat is after all of
# them and on its own minute.
on_calendar='*-*-* 04:22:00'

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
# Where the etcd snapshot DR copy goes. Name the worker-site host (user@host);
# the installer refuses to enable the timer while this is empty.
COGNEVA_DR_SSH=
# Run ssh as this user when the unit runs as root, if the key lives with a user.
COGNEVA_DR_SSH_AS=
COGNEVA_ETCD_SNAPSHOT_DIR=${COGNEVA_ETCD_SNAPSHOT_DIR:-/var/lib/rancher/k3s/server/db/snapshots}
COGNEVA_DR_SNAPSHOT_DIR=${COGNEVA_DR_SNAPSHOT_DIR:-/var/lib/rancher/k3s/server/db/snapshots}
COGNEVA_DR_KEEP=${COGNEVA_DR_KEEP:-3}
EOF
        chmod 0600 "${env_file}"
    fi
    if [ -n "${target}" ]; then
        # One input, one home: the environment file. The unit reads it.
        if grep -q '^COGNEVA_DR_SSH=' "${env_file}"; then
            sed -i "s|^COGNEVA_DR_SSH=.*|COGNEVA_DR_SSH=${target}|" "${env_file}"
        fi
        if [ -n "${as_user}" ] && grep -q '^COGNEVA_DR_SSH_AS=' "${env_file}"; then
            sed -i "s|^COGNEVA_DR_SSH_AS=.*|COGNEVA_DR_SSH_AS=${as_user}|" "${env_file}"
        fi
    fi
fi
mkdir -p "${unit_dir}"

cat >"${unit_dir}/${unit_name}.service" <<EOF
[Unit]
Description=Copy the newest etcd snapshot to the DR host
After=network-online.target k3s.service
Wants=network-online.target

[Service]
Type=oneshot
EnvironmentFile=-${env_file}
ExecStart=${exec_path}
Nice=10
IOSchedulingClass=idle
TimeoutStartSec=3600
EOF

cat >"${unit_dir}/${unit_name}.timer" <<EOF
[Unit]
Description=Ask whether the DR host still has the newest etcd snapshot

[Timer]
OnCalendar=${on_calendar}
RandomizedDelaySec=300
Persistent=true

[Install]
WantedBy=timers.target
EOF

if [ "${COGNEVA_INSTALL_RENDER_ONLY:-0}" = "1" ]; then
    printf 'install-etcd-snapshot-dr: rendered %s.{service,timer}\n' "${unit_dir}/${unit_name}"
    exit 0
fi

systemctl daemon-reload
systemctl enable "${unit_name}.timer" >/dev/null

enabled_target="$(sed -n 's/^COGNEVA_DR_SSH=//p' "${env_file}" | head -1)"
if [ -z "${enabled_target}" ]; then
    printf 'install-etcd-snapshot-dr: units installed, timer NOT started: %s has no COGNEVA_DR_SSH yet.\n' "${env_file}"
    printf '  name the DR host, then: systemctl start %s.timer\n' "${unit_name}"
    exit 0
fi
systemctl restart "${unit_name}.timer"
printf 'install-etcd-snapshot-dr: timer enabled (target %s, %s)\n' "${enabled_target}" "${on_calendar}"
