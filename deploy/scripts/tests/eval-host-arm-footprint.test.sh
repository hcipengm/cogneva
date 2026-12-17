#!/usr/bin/env bash
# lane: static
# A39：评测不能由宿主上的评测臂拉起。终态是「评测与 sandbox 共用一套队列/租约/资源账」，
# 那条臂（宿主评测子命令与 `scripts/eval/` 下那几支脚本）连同部署面的对端登记一起
# 退场，判据是 `gone` 该子命令名在 `deploy/ scripts/` 的落点为零。
#
# 在退场完成之前，这份基线把这条臂**在仓里的落点**钉住：它只许缩小。
#
#   1. 基线外出现新的宿主评测臂引用 ⇒ 红。那是新长出来的一条宿主依赖，而 A39 的方向
#      恰好相反；它该走队列，而不是再多一处只有宿主才有的入口。
#   2. 基线段里有一处不再引用 ⇒ 红，提示把那一行从基线删掉。少了要人改基线才变绿，是故意
#      的：「退场推进了」与「有人手滑删错」在读数面上要分得开。
#
# 渲染产物（deploy/rendered）是生成物、不进仓，不参与判面；这份测试自己不参与判面。
#
# 判词里的子命令名由两段拼接，避免测试文件自己成为 `deploy/ scripts/` 里的一处字面落点。
# 用法：bash deploy/scripts/tests/eval-host-arm-footprint.test.sh
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
baseline="${here}/eval-host-arm-footprint.baseline"

cd "${repo}" || exit 2
[ -f "${baseline}" ] || { echo "缺少基线：${baseline}" >&2; exit 2; }

current="$(mktemp)"; listed="$(mktemp)"
trap 'rm -f "${current}" "${listed}"' EXIT

needle="eval-""table"
grep -rl "${needle}" deploy scripts \
    --exclude-dir=rendered --exclude-dir=node_modules \
    --exclude='eval-host-arm-footprint.baseline' \
    --exclude='eval-host-arm-footprint.test.sh' 2>/dev/null | sort >"${current}"
sed -e '/^[[:space:]]*$/d' -e '/^[[:space:]]*#/d' "${baseline}" | sort >"${listed}"

fail=0
while IFS= read -r path; do
    [ -n "${path}" ] || continue
    if ! grep -qxF "${path}" "${listed}"; then
        echo "FAIL: A39 的宿主评测臂多了一处落点：${path}" >&2
        echo "      这条臂只许缩小。新的能力走平台队列（沙箱笼或 Job），不要再多一个宿主入口。" >&2
        fail=1
    fi
done <"${current}"

while IFS= read -r path; do
    [ -n "${path}" ] || continue
    if ! grep -qxF "${path}" "${current}"; then
        echo "FAIL: 基线里的 ${path} 已经不再引用宿主评测臂（退场推进了）——把它从基线删掉。" >&2
        fail=1
    fi
done <"${listed}"

[ "${fail}" -eq 0 ] || exit 1
printf 'ok: 宿主评测臂的落点仍是基线里那 %d 处（A39：只许缩小）\n' "$(wc -l <"${listed}")"
