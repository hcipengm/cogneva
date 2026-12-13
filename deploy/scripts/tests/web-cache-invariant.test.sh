#!/usr/bin/env bash
# lane: services
# deps: node
# red-case: 分母函数重新收协议名 / 分母只取 input / 零分母印成 0% / 悬停只印一个数 → 门必须红
# `check-web-cache-invariant.sh` 的离线夹具：一份可被 node 单独加载的 usageRows.ts，
# 按四种坏法各改一处。这道门的判据是可跑的断言，所以它的「红」也必须真跑出来。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
gate="${here}/../check-web-cache-invariant.sh"
[ -f "${gate}" ] || { echo "FAIL: 门不在：${gate}" >&2; exit 1; }
command -v node >/dev/null 2>&1 || { echo "没判：本机没有 node"; exit 4; }

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
failures=0
fail() {
    echo "FAIL: $*" >&2
    failures=$((failures + 1))
}
ok() { echo "ok   - $1"; }

mk_tree() { # <dir> — 一份能单独加载的 usageRows.ts
    local dir="$1"
    mkdir -p "${dir}/web/src/observability"
    cat >"${dir}/web/src/observability/usageRows.ts" <<'TS'
export function cacheBase(input: number, cached: number): number {
  return input + cached;
}

export function hitRate(input: number, cached: number): string {
  const base = cacheBase(input, cached);
  if (base === 0) return '—';
  return `${Math.round((cached * 100) / base)}%`;
}

export function cacheFormula(_style: string, input: number, cached: number): string {
  return `${cached.toLocaleString('en-US')} / ${cacheBase(input, cached).toLocaleString('en-US')}`;
}
TS
}

run_gate() { # <dir>
    bash "${gate}" "$1" 2>&1
}

# 1) 归一口径 ⇒ 绿。
tree="${work}/green"
mk_tree "${tree}"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 0 ] && ok "归一分母 ⇒ 绿" || fail "该绿的跑红了（rc=${rc}）：${out}"

# 2) 分母函数重新收协议名 ⇒ 红，判词先说形状。
tree="${work}/style-arg"
mk_tree "${tree}"
sed -i 's/export function cacheBase(input: number, cached: number): number {/export function cacheBase(input: number, cached: number, _style?: string): number {/' \
    "${tree}/web/src/observability/usageRows.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '分母不许由协议名决定' <<<"${out}" &&
    ok "分母收协议名 ⇒ 红并点名形状" ||
    fail "收协议名没有判红或没点名（rc=${rc}）：${out}"

# 3) 分母只取 input（旧的 OpenAI 写法）⇒ 红。
tree="${work}/input-only"
mk_tree "${tree}"
sed -i 's/  return input + cached;/  return input;/' "${tree}/web/src/observability/usageRows.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '实际' <<<"${out}" &&
    ok "只取 input ⇒ 红并报实际值" ||
    fail "旧分母没有判红（rc=${rc}）：${out}"

# 4) 零分母印成 0% ⇒ 红（「算不出来」不是读数）。
tree="${work}/zero"
mk_tree "${tree}"
sed -i "s/  if (base === 0) return '—';/  if (base === 0) return '0%';/" \
    "${tree}/web/src/observability/usageRows.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '应印「—」' <<<"${out}" &&
    ok "零分母印 0% ⇒ 红" ||
    fail "零分母没有判红（rc=${rc}）：${out}"

# 5) 悬停只印一个数 ⇒ 红。
tree="${work}/formula"
mk_tree "${tree}"
sed -i 's|  return `${cached.toLocaleString(.en-US.)} / ${cacheBase(input, cached).toLocaleString(.en-US.)}`;|  return `${cached.toLocaleString("en-US")}`;|' \
    "${tree}/web/src/observability/usageRows.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '悬停没同时印出' <<<"${out}" &&
    ok "悬停缺一端 ⇒ 红" ||
    fail "悬停缺一端没有判红（rc=${rc}）：${out}"

if [ "${failures}" -gt 0 ]; then
    printf '%d 条不满足\n' "${failures}" >&2
    exit 1
fi
echo "web-cache-invariant.test: all checks passed"
