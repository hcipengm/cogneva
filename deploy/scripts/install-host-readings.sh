#!/usr/bin/env bash
# Wire the host readings aggregator into this user's systemd instance.
#
# 这条读数的脚本与读取器住在本仓 `scripts/host/`：宿主读数是公开的东西，判它的离线用例
# 也在同一棵树里，由 CI 跑。安装只需要把「它在这台机器上的哪一份克隆里」与「还可以去哪里
# 找生产者脚本」写成事实——路径从**这个安装脚本自己的位置**算出来，不从任何登记表里查：
#
#   repo  = 本文件所在 `deploy/scripts/` 的上两级；
#   额外根 = 调用方显式给的 `--extra-root <路径>`（可多给、可给空）。
#
# 额外根是给「生产者落在别的检出里」用的（私有仓、邻仓）。不给就只有本树；聚合器会用
# 名册与 `producer_missing` 把那几格说明白，而不是替谁猜一个目录。
#
# 它是一支**常驻**服务（不是 timer）：进程自己每 `INTERVAL` 秒拍一次，并把上一份表
# 缓存着发；卡住的生产者由 `stuck` 秒数归因，不靠外部的超时去砍。
#
# 装这一份不需要 root。install-host-units.sh 只认下面那一行来决定装哪些。
# host-install: user
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../.." && pwd)"
readings="${repo}/scripts/host/cogneva-host-readings.sh"
unit_dir="${XDG_CONFIG_HOME:-${HOME:?}/.config}/systemd/user"
unit_name="cogneva-host-readings"
addr="${COGNEVA_HOST_READINGS_ADDR:-0.0.0.0:9464}"
interval="${COGNEVA_HOST_READINGS_INTERVAL:-60}"

die() { printf 'install-host-readings: %s\n' "$*" >&2; exit 1; }

extra_roots=()
while [ "$#" -gt 0 ]; do
    case "$1" in
        --extra-root)
            [ "$#" -ge 2 ] || die "--extra-root 要跟一个路径"
            extra_roots+=("$2")
            shift 2
            ;;
        -h|--help)
            printf 'usage: %s [--extra-root <路径>]...\n' "$0"
            exit 0
            ;;
        *) die "不认识的参数：$1（只认 --extra-root <路径>）" ;;
    esac
done

[ -f "${readings}" ] || die "聚合器不在：${readings}"
[ -x "${readings}" ] || die "${readings} 没有执行位"
case "${interval}" in ''|*[!0-9]*|0) die "INTERVAL 要是正整数秒：${interval}" ;; esac

extra=""
for root in ${extra_roots[@]+"${extra_roots[@]}"}; do
    [ -d "${root}/scripts" ] || die "额外根下面没有 scripts/：${root}"
    extra="${extra:+${extra}:}${root}"
done

mkdir -p "${unit_dir}"
cat >"${unit_dir}/${unit_name}.service" <<EOF
[Unit]
Description=cogneva host readings (one process, one port, one roster)
# 生产者读的是本机与集群的形状，网络与集群接口就绪之前跑一拍只会得到一片 absent；
# 与其在单元上写时间界，不如等网络真起来再拍第一拍（wait-online 不设超时）。
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
# 路径由这个安装脚本按自己的位置现算，装在哪份克隆里就指哪份。
ExecStart=${readings} --serve
Environment=COGNEVA_HOST_READINGS_ADDR=${addr}
Environment=COGNEVA_HOST_READINGS_INTERVAL=${interval}
Environment=COGNEVA_HOST_READINGS_ROOT=${repo}
EOF
if [ -n "${extra}" ]; then
    printf 'Environment=COGNEVA_HOST_READINGS_EXTRA_ROOTS=%s\n' "${extra}" >>"${unit_dir}/${unit_name}.service"
fi
cat >>"${unit_dir}/${unit_name}.service" <<'EOF'
# 聚合器自己的进程死掉时，重启是唯一诚实的东西：它不承载数据，重启后的第一拍就会重新
# 采集；「进程在、拍子停了」由 `beat_seconds` 与 `served_age_seconds` 两格读数看得见。
Restart=always
RestartSec=5

[Install]
WantedBy=default.target
EOF

if [ "${COGNEVA_INSTALL_RENDER_ONLY:-0}" = 1 ]; then
    printf 'install-host-readings: 只渲染（COGNEVA_INSTALL_RENDER_ONLY=1）：%s\n' "${unit_dir}"
    exit 0
fi

systemctl --user daemon-reload
systemctl --user enable --now "${unit_name}.service"

state="$(systemctl --user is-active "${unit_name}.service" 2>/dev/null || true)"
printf 'install-host-readings: %s %s（%s）\n' "${unit_name}.service" "${state:-unknown}" "${readings}"
