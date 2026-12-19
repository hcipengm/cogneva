#!/usr/bin/env bash
# lane: static
# red-case: 静态派生清单回潮、渲染对象重名、渲染树夹带 Secret、或渲染树为空 → check-deploy-parity 非零并点名
# check-deploy-parity.sh 的定向测试：静态树退场后，交付门判的是
#   (1) 静态树干净；(2) 每个 profile 现场渲染得出来且非空；(3) 渲染树自洽（无重名、无 Secret）。
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
gate="${repo}/deploy/scripts/check-deploy-parity.sh"
export COGNEVA_BIN="${COGNEVA_BIN:-${repo}/target/debug/cogneva}"
[ -x "${COGNEVA_BIN}" ] || { echo "缺少依赖：渲染器二进制 ${COGNEVA_BIN}" >&2; exit 2; }
fail() { echo "FAIL: $*" >&2; exit 1; }

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT

bash "${here}/../lib/rendered-cache.sh" --ensure "${repo}" >/dev/null 2>&1 || true

base="${work}/base"
mkdir -p "$base/deploy/k3s" "$base/deploy/k8s"
[ ! -d "${repo}/deploy/k3s" ] || cp -a "${repo}/deploy/k3s/." "$base/deploy/k3s/"
[ ! -d "${repo}/deploy/k8s" ] || cp -a "${repo}/deploy/k8s/." "$base/deploy/k8s/"
cp -a "${repo}/deploy/scripts" "$base/deploy/scripts"
cp -a "${repo}/deploy/rendered" "$base/deploy/rendered"
[ ! -d "${repo}/deploy/observability" ] || cp -a "${repo}/deploy/observability" "$base/deploy/observability"

case_dir() { local d="${work}/$1"; cp -a "$base" "$d"; printf '%s' "$d"; }
run() { bash "$gate" "$1" 2>&1; }

out="$(run "$base")" || fail "真树应当绿：${out}"
grep -q 'PARITY OK' <<<"$out" || fail "缺 PARITY OK 判词：${out}"
grep -qE 'PARITY OK：[0-9]+ 个资源 / [0-9]+ 类 / [0-9]+ 个 profile' <<<"$out" || fail "判词缺计数：${out}"

# 静态树回潮 -> 红
d="$(case_dir static-return)"
printf 'apiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: cogneva\n' > "$d/deploy/k3s/deployment.yaml"
if out="$(run "$d")"; then fail "静态派生清单回潮却判绿：${out}"; fi
grep -q 'deployment.yaml' <<<"$out" || fail "没有点名回潮文件：${out}"

# 渲染树重名 -> 红
d="$(case_dir duplicate)"
cp "$d/deploy/rendered/k3s-single/41-deployment-cogneva.yaml" "$d/deploy/rendered/k3s-single/99-duplicate.yaml"
if out="$(run "$d")"; then fail "同名渲染对象却判绿：${out}"; fi
grep -q '同名资源重复' <<<"$out" || fail "没有点名重名：${out}"

# 渲染树携带 Secret -> 红
d="$(case_dir secret)"
cat > "$d/deploy/rendered/k3s-single/99-secret.yaml" <<'YAML'
apiVersion: v1
kind: Secret
metadata:
  name: leaked
stringData:
  key: value
YAML
if out="$(run "$d")"; then fail "渲染树携带 Secret 却判绿：${out}"; fi
grep -q 'Secret' <<<"$out" || fail "没有点名 Secret：${out}"

# 没有可渲染树且 rendered 为空 -> 红
d="${work}/empty"
mkdir -p "$d/deploy/rendered"
if out="$(run "$d")"; then fail "空渲染树却判绿：${out}"; fi
grep -q 'FAIL' <<<"$out" || fail "空渲染树没有判词：${out}"

echo "DEPLOY PARITY GATE TESTS OK"
