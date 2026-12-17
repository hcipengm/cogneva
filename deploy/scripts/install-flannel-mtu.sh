#!/usr/bin/env bash
# Put the flannel MTU rule on this node: one script under /usr/local/lib and a
# timer that re-asks it.
#
# The rule measures the largest frame each overlay peer actually returns, takes
# the narrowest path, and keeps the tunnel device, flannel, the CNI subnet file
# and running pod interfaces at that bound. It runs on the node because that is
# where the interfaces are; k3s recreates flannel.1 on every start from the
# interface it was told to use, so a node that reboots comes back at the LAN
# size unless something puts the bound back.
#
# COGNEVA_INSTALL_RENDER_ONLY=1 renders the units into a temporary XDG directory
# instead, which is how the timer-collision gate reads this installer's phase.
#
# 装这一份要 root：改的是这台机器的链路 MTU。
# host-install: root
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../.." && pwd)"
rule="${repo}/deploy/scripts/ensure-flannel-mtu.sh"
unit_name="cogneva-flannel-mtu"
lib_dir=/usr/local/lib/cogneva
lib_path="${lib_dir}/ensure-flannel-mtu.sh"

k3s_config="${COGNEVA_K3S_CONFIG:-/etc/rancher/k3s/config.yaml}"
kubeconfig="${COGNEVA_KUBECONFIG:-${k3s_config%/*}/k3s.yaml}"

die() { printf 'install-flannel-mtu: %s\n' "$*" >&2; exit 2; }

# Ten minutes, phase 2: the path a relay hands out has no event to subscribe
# to, so the timer is the sampling; ten minutes bounds how long a bound may
# outlive the path it was measured from, and a restart is already minutes long.
# The phase avoids the grower (7) and the half-hour units (3, 13, 23, 33, 43,
# 53).
cadence_minutes=10
phase_minute=2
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

[ -f "${rule}" ] || die "the rule is not at ${rule}"
[ -x "${rule}" ] || die "${rule} is not executable"

if [ "${COGNEVA_INSTALL_RENDER_ONLY:-0}" = "1" ]; then
    unit_dir="${XDG_CONFIG_HOME:-${HOME:?}/.config}/systemd/user"
    exec_path="${rule}"
else
    unit_dir=/etc/systemd/system
    exec_path="${lib_path}"
fi
mkdir -p "${unit_dir}"
if [ -r "$kubeconfig" ]; then
    kubeconfig_env="Environment=KUBECONFIG=${kubeconfig}"
else
    kubeconfig_env="# no readable kubeconfig: local path probing still runs, cluster narrowest reading is skipped"
fi

cat >"${unit_dir}/${unit_name}.service" <<EOF
[Unit]
Description=Keep pod MTU inside the cross-site tunnel (VXLAN or one overlay)
After=network-online.target k3s.service
Wants=network-online.target

[Service]
Type=oneshot
ExecStart=${exec_path}
Nice=10
TimeoutStartSec=300
${kubeconfig_env}
EOF

cat >"${unit_dir}/${unit_name}.timer" <<EOF
[Unit]
Description=Ask whether flannel.1 still fits through the tunnel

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
install -m 0755 "${rule}" "${lib_path}"
systemctl daemon-reload
systemctl enable --now "${unit_name}.timer"
printf 'installed %s.timer (%s) running %s\n' "${unit_name}" "${on_calendar}" "${lib_path}"
