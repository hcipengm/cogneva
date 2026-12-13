#!/usr/bin/env bash
# lane: static
# `ready-servers.sh` 是「就绪 server 节点数」的唯一实现：渲染链与引导器都读它，
# 两处各写一份解析就是两个答案。这条门判它的四种输入形态，以及离线入口的边界
# （`--offline` 没有夹具时拒跑，而不是把空值当 0 传下去——0 是"读失败"，两者不同）。
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="${here}/../ready-servers.sh"
fail() { echo "FAIL: $*"; exit 1; }

command -v python3 >/dev/null || { echo "缺少依赖：python3" >&2; exit 2; }

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT

nodes() { # <file> <json>
    printf '%s' "$2" > "${work}/$1"
}

nodes two.json '{"items":[
  {"metadata":{"labels":{"cogneva.site":"server"}},
   "status":{"conditions":[{"type":"Ready","status":"True"}]}},
  {"metadata":{"labels":{"cogneva.site":"server"}},
   "status":{"conditions":[{"type":"Ready","status":"True"}]}},
  {"metadata":{"labels":{"cogneva.site":"server"}},
   "status":{"conditions":[{"type":"Ready","status":"False"}]}},
  {"metadata":{"labels":{"cogneva.site":"worker"}},
   "status":{"conditions":[{"type":"Ready","status":"True"}]}},
  {"metadata":{"labels":{}},
   "status":{"conditions":[{"type":"Ready","status":"True"}]}}
]}'
nodes none.json '{"items":[]}'
nodes broken.json 'not json'

[ "$(bash "${script}" --from-file "${work}/two.json")" = 2 ] || fail "两台就绪 server 应读成 2"
[ "$(bash "${script}" --from-file "${work}/none.json")" = 0 ] || fail "空列表应读成 0"
[ "$(bash "${script}" --from-file "${work}/broken.json")" = 0 ] || fail "读不懂的输入应读成 0（0 由 chart 拒绝，不在这里猜）"

[ "$(COGNEVA_READY_SERVERS=3 bash "${script}" --offline)" = 3 ] || fail "--offline 应读夹具值"
if COGNEVA_READY_SERVERS='' bash "${script}" --offline >/dev/null 2>&1; then
    fail "--offline 没有夹具时必须拒跑，不能把空值当 0"
fi

# 生产入口（不带 --offline）不认 COGNEVA_READY_SERVERS：这是测试/离线夹具，
# 生产路径读的是集群。用一个 PATH 里没有 kubectl 的环境判这一条。
mkdir -p "${work}/bin"
if command -v python3 >/dev/null; then ln -sf "$(command -v python3)" "${work}/bin/python3"; fi
ln -sf "$(command -v bash)" "${work}/bin/bash"
out="$(PATH="${work}/bin" COGNEVA_READY_SERVERS=9 bash "${script}")"
[ "$out" = "0" ] || fail "没有 kubectl 时生产路径应给 0（由 chart 拒绝），而不是读夹具：${out}"

echo "ready-servers: ok"
