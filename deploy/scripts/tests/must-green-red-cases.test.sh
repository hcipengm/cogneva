#!/usr/bin/env bash
# lane: static
# N126 普查门的夹具：must-green 的每道门要么有测试、要么在基线里；有测试的
# 必须在头部声明它把什么改坏（`# red-case:`）；基线只许减。
#
# 判的是三件读数的分开：「没测试」「有测试但没声明红反例」「基线过期」——
# 三者的修法不同，合成一句「缺红反例」就分不出该写夹具还是该删基线。
# red-case: 有测试但没声明红反例 / 基线里的条目已过期 / ci.yml 读不到 → 普查器分别判红、红、3
set -uo pipefail
# Generated observability tree: regenerate at read time (never committed).
_obs_root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
while [ "${_obs_root}" != "/" ] && [ ! -f "${_obs_root}/deploy/scripts/lib/rendered-cache.sh" ]; do
  _obs_root="$(dirname "${_obs_root}")"
done
if [ -f "${_obs_root}/deploy/scripts/lib/rendered-cache.sh" ]; then
  bash "${_obs_root}/deploy/scripts/lib/rendered-cache.sh" --ensure "${_obs_root}" >/dev/null 2>&1 || true
fi


here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
census_src="${here}/../check-must-green-red-cases.py"
[ -f "${census_src}" ] || { echo "FAIL: 普查器不在：${census_src}" >&2; exit 1; }

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
failures=0
fail() {
    echo "FAIL: $*" >&2
    failures=$((failures + 1))
}
ok() { echo "ok   - $1"; }

mk_tree() { # <dir> — 一份最小树：workflow + 普查器 + 一条带红反例的门
    local dir="$1"
    mkdir -p "${dir}/.github/workflows" "${dir}/deploy/scripts/tests"
    cp "${census_src}" "${dir}/deploy/scripts/check-must-green-red-cases.py"
    cat >"${dir}/.github/workflows/ci.yml" <<'YML'
jobs:
  check:
    steps:
      - run: bash deploy/scripts/check-foo.sh
YML
    printf '#!/usr/bin/env bash\n# red-case: a value without a source\nbash deploy/scripts/check-foo.sh --broken\n' \
        >"${dir}/deploy/scripts/tests/foo.test.sh"
    mkdir -p "${dir}/deploy/observability/ops/baselines"
    : >"${dir}/deploy/observability/ops/baselines/must-green-red-cases.baseline"
}

run_census() { # <dir>
    python3 -I "${1}/deploy/scripts/check-must-green-red-cases.py" 2>&1
}

# 1) 声明了红反例 ⇒ 绿。
tree="${work}/green"
mk_tree "${tree}"
out="$(run_census "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 0 ] && ok "有测试且声明了红反例 ⇒ 绿" || fail "该绿的跑红了（rc=${rc}）：${out}"

# 1b) 测试保留 `check-` 前缀也是合法命名（`check-bar.sh` 对应的测试文件名保留前缀）。
tree="${work}/prefixed"
mk_tree "${tree}"
sed -i 's|check-foo.sh|check-bar.sh|' "${tree}/.github/workflows/ci.yml"
rm -f "${tree}/deploy/scripts/tests/foo.test.sh"
printf '#!/usr/bin/env bash\n# red-case: a value without a source\nexit 0\n' \
    >"${tree}/deploy/scripts/tests/check-bar.test.sh"
out="$(run_census "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 0 ] && ok "保留 check- 前缀的测试命名也认" ||
    fail "保留前缀的测试没被认成「有测试」（rc=${rc}）：${out}"

# 1c) 测试名与门名对不上、但测试里点名了这道门，也是「有测试」：名字不是锚点，调用才是。
tree="${work}/referenced"
mk_tree "${tree}"
sed -i 's|check-foo.sh|check-baz.sh|' "${tree}/.github/workflows/ci.yml"
rm -f "${tree}/deploy/scripts/tests/foo.test.sh"
printf '#!/usr/bin/env bash\n# red-case: a value without a source\nbash deploy/scripts/check-baz.sh --broken\nexit 0\n' \
    >"${tree}/deploy/scripts/tests/renamed.test.sh"
out="$(run_census "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 0 ] && ok "测试按路径点名门时也算有测试（名字可以不同）" ||
    fail "按引用匹配的测试没被认出来（rc=${rc}）：${out}"

# 2) 有测试但没声明 ⇒ 红，并且点名缺的是那一格。
tree="${work}/empty-marker"
mk_tree "${tree}"
printf '#!/usr/bin/env bash\nexit 0\n' >"${tree}/deploy/scripts/tests/foo.test.sh"
out="$(run_census "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q 'GAP no-red-case deploy/scripts/check-foo.sh' <<<"${out}" &&
    ok "有测试但没有 # red-case： ⇒ 红并点名" ||
    fail "缺声明没有判红或没点名（rc=${rc}）：${out}"

# 3) 同一条写进基线 ⇒ 允许（老账），但基线过期时会回去要求删掉。
printf 'deploy/scripts/check-foo.sh\tno-red-case\n' \
    >"${tree}/deploy/observability/ops/baselines/must-green-red-cases.baseline"
out="$(run_census "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 0 ] && ok "基线里的老账不拦" || fail "基线里的老账被拦了（rc=${rc}）：${out}"

# 4) 基线过期：声明补上了，基线那行还在 ⇒ 红（棘轮只许减，不许留过期条目）。
printf '#!/usr/bin/env bash\n# red-case: a value without a source\nexit 0\n' \
    >"${tree}/deploy/scripts/tests/foo.test.sh"
out="$(run_census "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q 'BASELINE-STALE' <<<"${out}" &&
    ok "基线过期 ⇒ 红并要求删掉那一行" ||
    fail "过期基线没有被拒（rc=${rc}）：${out}"

# 5) 连测试都没有 ⇒ no-test，与「有测试没声明」分开点名。
tree="${work}/no-test"
mk_tree "${tree}"
rm -f "${tree}/deploy/scripts/tests/foo.test.sh"
out="$(run_census "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q 'GAP no-test deploy/scripts/check-foo.sh' <<<"${out}" &&
    ok "没有测试 ⇒ no-test，单独一类" ||
    fail "没有测试没有单独点名（rc=${rc}）：${out}"

# 6) workflow 读不到 ⇒ 3（未判），不是 0。
tree="${work}/unreadable"
mk_tree "${tree}"
rm -f "${tree}/.github/workflows/ci.yml"
out="$(run_census "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 3 ] && grep -q 'not judged' <<<"${out}" &&
    ok "ci.yml 读不到 ⇒ 3，不是绿" ||
    fail "读不到 workflow 时退 ${rc}，不是 3：${out}"

if [ "${failures}" -gt 0 ]; then
    printf '%d 条不满足\n' "${failures}" >&2
    exit 1
fi
echo "must-green-red-cases.test: all checks passed"
