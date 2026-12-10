#!/usr/bin/env bash
# Put the local-volume grower on this node: one script under /usr/local/lib, one
# timer that asks it every ten minutes.
#
# The grower has to run as root and on the node that owns the directory: it reads
# the claims bound to this node and extends the logical volume under each local
# mount. It is not a cluster workload -- lvextend lives on the host, and the
# reading pods deliberately drop every capability but read.
#
# The tree is the only source of the script; the installed copy is taken from it
# and refreshed on every run, so a node follows the checkout it was installed
# from. Nothing about which volumes exist is written here: the grower reads that
# from the PV objects and the mount table each time.
#
# COGNEVA_INSTALL_RENDER_ONLY=1 renders the units into a temporary XDG directory
# instead, which is how the timer-collision gate reads this installer's phase.
#
# 装这一份要 root：lvextend 与 systemd 都在宿主层，读数的 Pod 按设计只剩读权。
# host-install: root
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../.." && pwd)"
grower="${repo}/deploy/scripts/grow-local-volumes.sh"
unit_name="cogneva-local-volume-grow"
lib_dir=/usr/local/lib/cogneva
lib_path="${lib_dir}/grow-local-volumes.sh"

die() { printf 'install-local-volume-grow: %s\n' "$*" >&2; exit 1; }

# Ten minutes: a shortfall is a size, not a race -- the declaration it follows is
# recomputed on the volume-capacity loop's own cadence, and an extension that
# lands a few minutes later still lands. The phase avoids the half-hour timers
# this tree installs (their minutes are 3, 13, 23, 33, 43, 53 here).
cadence_minutes=10
phase_minute=7
if [ $((60 % cadence_minutes)) -ne 0 ] || [ "${cadence_minutes}" -ge 60 ]; then
    die "cadence ${cadence_minutes} min does not divide 60: the layout would silently drop a beat"
fi
calendar_of() { # <first beat's minute> -> OnCalendar string
    local minute="$1" out="" m
    for ((m = minute; m < 60; m += cadence_minutes)); do
        out+=$(printf ',%02d' "$m")
    done
    printf '*-*-* *:%s:00' "${out#,}"
}
on_calendar="$(calendar_of "${phase_minute}")"

[ -f "${grower}" ] || die "the grower is not at ${grower}"
[ -x "${grower}" ] || die "${grower} is not executable"

if [ "${COGNEVA_INSTALL_RENDER_ONLY:-0}" = "1" ]; then
    unit_dir="${XDG_CONFIG_HOME:-${HOME:?}/.config}/systemd/user"
    exec_path="${grower}"
else
    unit_dir=/etc/systemd/system
    exec_path="${lib_path}"
fi
mkdir -p "${unit_dir}"

cat >"${unit_dir}/${unit_name}.service" <<EOF
[Unit]
Description=Grow the LV under a local-path claim to the size the claim declares
After=network-online.target k3s.service
Wants=network-online.target

[Service]
Type=oneshot
ExecStart=${exec_path}
# The grower reads the cluster and a volume group; neither is a burst. Keeping
# it at idle I/O and low CPU means an extension never competes with the workload
# whose volume it is making room for.
Nice=10
IOSchedulingClass=idle
TimeoutStartSec=300
EOF

cat >"${unit_dir}/${unit_name}.timer" <<EOF
[Unit]
Description=Ask the local-volume grower whether a claim outgrew its filesystem

[Timer]
OnCalendar=${on_calendar}
RandomizedDelaySec=60
Persistent=true

[Install]
WantedBy=timers.target
EOF

if [ "${COGNEVA_INSTALL_RENDER_ONLY:-0}" = "1" ]; then
    printf 'rendered %s.{service,timer} into %s\n' "${unit_name}" "${unit_dir}"
    exit 0
fi

install -d -m 0755 "${lib_dir}"
install -m 0755 "${grower}" "${lib_path}"
systemctl daemon-reload
systemctl enable --now "${unit_name}.timer"
printf 'installed %s.timer (%s) running %s\n' "${unit_name}" "${on_calendar}" "${lib_path}"
