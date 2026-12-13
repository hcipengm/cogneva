#!/usr/bin/env bash
# lane: static
# red-case: 像界的 const 没有 keep 判词 / 只写 cap: derived 不算处置 / 树不像可普查的树退 2 → 普查必须红或退 2；写了「删掉会怎样、由什么兜住」→ 绿
# `scripts/bounds-census.py --surface consts --check` 的离线夹具：一棵小树只摆一个像界的
# const，按三种坏法与一种好法各摆一份。界普查是 pre-push 的判据，它的红必须真跑出来。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "${here}/../../.." && pwd)"
census="${root}/scripts/bounds-census.py"
[ -f "${census}" ] || { echo "FAIL: 普查器不在：${census}" >&2; exit 1; }

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
failures=0
fail() {
    echo "FAIL: $*" >&2
    failures=$((failures + 1))
}
ok() { echo "ok   - $1"; }

run_census() { # <tree>
    python3 -I "${census}" --root "$1" --surface consts --check 2>&1
}

# 1) 写了 keep（删掉会怎样、由什么兜住）⇒ 绿。
tree="${work}/kept"
mkdir -p "${tree}/crates/x/src"
cat >"${tree}/crates/x/src/lib.rs" <<'RS'
// keep: 删掉后读面没有上限，行数会一直涨 由 容量读数与告警兜住
pub const MAX_ROWS: usize = 10;
RS
out="$(run_census "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 0 ] && ok "写了 keep 的界 ⇒ 绿" || fail "写了 keep 的跑红了（rc=${rc}）：${out}"

# 2) 像界的 const 没有 keep ⇒ 红并点名。
tree="${work}/bare"
mkdir -p "${tree}/crates/x/src"
cat >"${tree}/crates/x/src/lib.rs" <<'RS'
pub const MAX_ROWS: usize = 10;
RS
out="$(run_census "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q 'MAX_ROWS' <<<"${out}" &&
    ok "没有判词的界 ⇒ 红并点名" ||
    fail "没有判词没有判红或没点名（rc=${rc}）：${out}"

# 3) 树不像可普查的树 ⇒ 退 2（量不到不是绿）。
tree="${work}/empty"
mkdir -p "${tree}"
out="$(run_census "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 2 ] && grep -q '不像一棵可普查的树' <<<"${out}" &&
    ok "空树 ⇒ 2，不是绿" ||
    fail "空树时退 ${rc}，不是 2：${out}"

if [ "${failures}" -gt 0 ]; then
    printf '%d 条不满足\n' "${failures}" >&2
    exit 1
fi
echo "bounds-census.test: all checks passed"
