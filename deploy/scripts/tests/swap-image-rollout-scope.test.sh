#!/usr/bin/env bash
# lane: static
# deps: fake-kubectl
# 判据：换版滚动集必须来自本次渲染的 profile；滚动后校验只能核对本次交付的
# 工作负载，不能把命名空间里其他工作负载/遗留 Pod 读成旧镜像；digest 读不到
# 必须中止，不能被当成旧镜像触发全量重启；同版本重跑只重启真正过期的工作负载。
set -euo pipefail
_obs_root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
while [ "${_obs_root}" != "/" ] && [ ! -f "${_obs_root}/deploy/scripts/lib/rendered-cache.sh" ]; do
  _obs_root="$(dirname "${_obs_root}")"
done
if [ -f "${_obs_root}/deploy/scripts/lib/rendered-cache.sh" ]; then
  bash "${_obs_root}/deploy/scripts/lib/rendered-cache.sh" --ensure "${_obs_root}" >/dev/null 2>&1 || true
fi

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
script="${repo}/deploy/observability/ops/swap-image.sh"
[ -f "$script" ] || { echo "找不到换版脚本 ${script}" >&2; exit 1; }

pass=0
fail=0
ok()  { printf 'ok    %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL  %s\n' "$1" >&2; fail=$((fail + 1)); }

require_line() {
  if grep -qF -- "$1" "$script"; then
    ok "$2"
  else
    bad "$2：脚本里找不到 $1"
  fi
}

require_line 'workloads="$(platform_image_workloads "$manifest_dir")"' \
  "滚动集取本次实际渲染的 profile（多节点不会漏掉 k3s-multi 工作负载）"
require_line 'kubectl apply -f "$manifest_dir/41-deployment-cogneva-evolution.yaml"' \
  "换版同步 evolution 渲染模板（站点 volume-walker 镜像输入不漂移）"
require_line 'patch deployment evolution-standby' \
  "换版同步 standby Pod 模板但不覆盖协调器拥有的副本数"
require_line 'kubectl -n "$NS" get pods,replicasets -o json' \
  "校验按 Pod 的真实归属（ownerReferences）匹配工作负载"
require_line 'replicaset_owner.get' \
  "ReplicaSet 归属先解到 Deployment，再由 Pod ownerReferences 认领"
if grep -qF 'matchLabels' "$script"; then
  bad "校验仍按 matchLabels 猜 Pod 归属（多站 cache 与写仓 selector 重叠会串台）"
else
  ok "校验不再按 matchLabels 猜 Pod 归属"
fi
require_line 'stale="$(stale_containers "$workloads")" || {' \
  "digest 核对失败时中止，不把读不到当成旧镜像"
require_line '"$wanted"' \
  "校验函数只接收本次交付工作负载集合"
if grep -qF 'UNRESOLVED' "$script" || grep -qF 'rid="MISSING"' "$script"; then
  bad "脚本仍把无法解析的镜像当作旧镜像（UNRESOLVED/MISSING）"
else
  ok "无法解析的镜像不再被归入旧镜像"
fi
if grep -qF 'for attempt in 1 2 3' "$script"; then
  ok "registry manifest 解析带重试，瞬时不可用不误判为旧镜像"
else
  bad "registry manifest 解析没有重试"
fi
if grep -qF 'done <<<"$stale"' "$script"; then
  ok "同版本重跑只重启真正过期的工作负载"
else
  bad "重启循环没有收敛到过期工作负载集合"
fi

if [ "$fail" -ne 0 ]; then
  echo "${fail} 条判据未通过" >&2
  exit 1
fi
echo "换版滚动范围与 digest 核对判据：全部通过"
