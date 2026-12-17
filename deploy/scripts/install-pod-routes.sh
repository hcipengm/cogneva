#!/usr/bin/env bash
# Put the pod-route publisher on this node: one script under /usr/local/lib and
# a timer that re-asks it.
#
# The publisher belongs to the `flannel-backend=none` shape. A host still on
# VXLAN has flannel writing its own routes, so installing this there would put
# two writers on one table; this installer refuses unless the k3s config says
# `flannel-backend: none` (or COGNEVA_POD_ROUTE_BACKEND=none names it). The
# render-only path is exempt so the timer-collision gate can read the schedule.
#
# COGNEVA_INSTALL_RENDER_ONLY=1 renders the units into a temporary XDG
# directory instead.
#
# 装这一份要 root：改本机路由表、读 k3s 的 root-only kubeconfig。
# host-install: root
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../.." && pwd)"
rule="${repo}/deploy/scripts/ensure-pod-routes.sh"
unit_name="cogneva-pod-routes"
lib_dir=/usr/local/lib/cogneva
lib_path="${lib_dir}/ensure-pod-routes.sh"
k3s_config="${COGNEVA_K3S_CONFIG:-/etc/rancher/k3s/config.yaml}"
kubeconfig="${COGNEVA_KUBECONFIG:-${k3s_config%/*}/k3s.yaml}"
k3s_config="$(printf '%s' "$k3s_config" | sed 's/^[[:space:]]*//;s/[[:space:]]*$//')"
kubeconfig="$(printf '%s' "$kubeconfig" | sed 's/^[[:space:]]*//;s/[[:space:]]*$//')"

die() { printf 'install-pod-routes: %s\n' "$*" >&2; exit 2; }

# Half an hour, phase 11: a route table changes only when the node set changes,
# and the phase stays clear of the half-hour units at 3, 7, 9, 12 and 13. The
# collision gate compares rendered schedules from the tree, not this comment.
cadence_minutes=30
phase_minute=11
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

backend="${COGNEVA_POD_ROUTE_BACKEND:-}"
if [ -z "$backend" ] && [ -f "$k3s_config" ]; then
    backend="$(sed -n 's/^flannel-backend:[[:space:]]*//p' "$k3s_config" | head -1 | sed 's/[[:space:]]*#.*$//; s/[[:space:]]*$//')"
fi
backend="${backend%\"}"
backend="${backend#\"}"
if [ "${COGNEVA_INSTALL_RENDER_ONLY:-0}" != "1" ] && [ "$backend" != "none" ]; then
    die "this publisher owns the table only with flannel-backend: none; found '${backend:-unset}' in ${k3s_config}"
fi
if [ "${COGNEVA_INSTALL_RENDER_ONLY:-0}" != "1" ] && [ ! -r "$kubeconfig" ]; then
    die "no readable kubeconfig at ${kubeconfig}; k3s agents do not normally carry the server admin config. Name one with COGNEVA_KUBECONFIG or publish the node set another way before installing."
fi

if [ "${COGNEVA_INSTALL_RENDER_ONLY:-0}" = "1" ]; then
    unit_dir="${XDG_CONFIG_HOME:-${HOME:?}/.config}/systemd/user"
    exec_path="${rule}"
else
    unit_dir=/etc/systemd/system
    exec_path="${lib_path}"
fi
mkdir -p "${unit_dir}"

cat >"${unit_dir}/${unit_name}.service" <<EOF
[Unit]
Description=Publish pod routes from the node set (no VXLAN)
After=network-online.target k3s.service
Wants=network-online.target

[Service]
Type=oneshot
Environment=KUBECONFIG=${kubeconfig}
ExecStart=${exec_path}
Nice=10
TimeoutStartSec=120
EOF

cat >"${unit_dir}/${unit_name}.timer" <<EOF
[Unit]
Description=Ask whether the pod route table still matches the node set

[Timer]
OnCalendar=${on_calendar}
RandomizedDelaySec=60
Persistent=true

[Install]
WantedBy=timers.target
EOF

if [ "${COGNEVA_INSTALL_RENDER_ONLY:-0}" = "1" ]; then
    printf 'install-pod-routes: rendered %s.{service,timer} into %s\n' "${unit_name}" "${unit_dir}"
    exit 0
fi

install -d -m 0755 "${lib_dir}"
install -m 0755 "${rule}" "${lib_path}"
systemctl daemon-reload
systemctl enable --now "${unit_name}.timer"
printf 'install-pod-routes: %s.timer active (%s), script %s\n' "${unit_name}" "${on_calendar}" "${lib_path}"
