#!/usr/bin/env bash
# lane: static
# 宿主文档访问默认必须是关的：交付清单里不许出现 HOST_DOCS_SCOPES 或宿主目录挂载。
#
# chart 退役前这条测试渲染两种取值；渲染器只交付默认（关）形态，所以判据收成
# 默认形态这一条：任何一份渲染产物与静态清单里出现宿主文档能力都是红线。
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
fail() { echo "FAIL: $*" >&1; exit 1; }

bash "${here}/../lib/rendered-cache.sh" --ensure "${repo}" \
  || { echo "真树的渲染产物生成失败：deploy/rendered" >&2; exit 2; }

if grep -rq "HOST_DOCS_SCOPES" "${repo}/deploy/rendered" "${repo}/deploy/k3s"; then
  fail "delivery hands HOST_DOCS_SCOPES to the executor or static baselines; the capability must be off by default"
fi
if grep -rq "host-docs-" "${repo}/deploy/rendered" "${repo}/deploy/k3s"; then
  fail "delivery mounts a host directory by default; nothing from the host may be mounted by default"
fi

echo "host-documents-wiring: default delivery keeps host document access off"
