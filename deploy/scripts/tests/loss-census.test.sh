#!/usr/bin/env bash
# lane: static
# red-case: 截断没有处置 / 删文件的候选没有处置 / 处置的理由太短没说清 → 普查必须红并点名；带足够理由的文件级处置 → 绿
# `scripts/loss-census.py --check` 的离线夹具：一棵小树，只摆普查认的那几种形状，
# 按三种坏法与一种好法各摆一份。有损普查是 pre-push 的判据，它的「红」必须真跑出来。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "${here}/../../.." && pwd)"
census="${root}/scripts/loss-census.py"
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
    python3 -I "${census}" --root "$1" --check 2>&1
}

# 1) 有处置（文件头的 census-keep 说清了为什么删）⇒ 绿。
tree="${work}/resolved"
mkdir -p "${tree}/crates/x/src"
cat >"${tree}/crates/x/src/lib.rs" <<'RS'
// census-keep: shapes=truncations — 删掉这一截只会让报告撑满终端，由源文件与行号兜住
pub fn cut(text: &str) -> &str {
    &text[..8]
}
RS
out="$(run_census "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 0 ] && ok "带足够理由的文件级处置 ⇒ 绿" || fail "已处置的跑红了（rc=${rc}）：${out}"

# 2) 截断没有处置 ⇒ 红并点名文件、行号、面。
tree="${work}/truncated"
mkdir -p "${tree}/crates/x/src"
cat >"${tree}/crates/x/src/lib.rs" <<'RS'
pub fn cut(text: &str) -> &str {
    &text[..8]
}
RS
out="$(run_census "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q 'crates/x/src/lib.rs:2' <<<"${out}" && grep -q 'truncations' <<<"${out}" &&
    ok "未处置的截断 ⇒ 红并点名文件、行号、面" ||
    fail "未处置的截断没有判红或没点名（rc=${rc}）：${out}"

# 3) 删文件的候选没有处置 ⇒ 红，面是 file-destroys。
tree="${work}/destroy"
mkdir -p "${tree}/crates/x/src"
cat >"${tree}/crates/x/src/cleanup.rs" <<'RS'
pub fn tidy(path: &std::path::Path) {
    std::fs::remove_file(path);
}
RS
out="$(run_census "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q 'file-destroys' <<<"${out}" &&
    ok "未处置的删除 ⇒ 红并点名面" ||
    fail "未处置的删除没有判红或没点名（rc=${rc}）：${out}"

if [ "${failures}" -gt 0 ]; then
    printf '%d 条不满足\n' "${failures}" >&2
    exit 1
fi
echo "loss-census.test: all checks passed"
