#!/usr/bin/env bash
# lane: static
# A39：评测不能由宿主上的评测臂拉起。终态是「评测与 sandbox 共用一套队列/租约/资源账」，
# 那条臂（宿主评测子命令与 `scripts/eval/` 下那几支脚本）连同部署面的对端登记一起
# 退场，判据是 `gone` 该子命令名在 `deploy/ scripts/` 的落点为零。
#
# 宿主评测臂已经退场（基线为空）；这份门禁保留下来防止回流：
#
#   1. deploy/scripts/ 里重新出现 eval-table 引用 ⇒ 红，提示新的入口应走平台队列。
#   2. 基线不再保留已退场的路径名单，空基线即终态。
#
# 渲染产物（deploy/rendered）是生成物、不进仓，不参与判面；这份测试自己不参与判面。
#
# 判词里的子命令名由两段拼接，避免测试文件自己成为 `deploy/ scripts/` 里的一处字面落点。
# 用法：bash deploy/scripts/tests/eval-host-arm-footprint.test.sh
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
baseline="${repo}/deploy/observability/ops/baselines/eval-host-arm-footprint.baseline"

cd "${repo}" || exit 2
bash "${repo}/deploy/scripts/lib/rendered-cache.sh" --ensure "${repo}" >/dev/null 2>&1 || true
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

if [ -e "${repo}/crates/cogneva/src/eval_container.rs" ]; then
    echo "FAIL: 宿主 buildah 评测臂文件 crates/cogneva/src/eval_container.rs 回流" >&2
    fail=1
fi
if grep -R -l -E 'SweProContainerBackend|BuildahRuntime|swe_pro_container_backend' "${repo}/crates/cogneva/src" >/dev/null 2>&1; then
    echo "FAIL: 宿主 buildah 评测臂代码回流" >&2
    fail=1
fi
[ "${fail}" -eq 0 ] || exit 1
printf 'ok: 宿主评测臂的落点仍是基线里那 %d 处（A39：只许缩小）\n' "$(wc -l <"${listed}")"
