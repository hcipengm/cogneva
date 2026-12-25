#!/usr/bin/env bash
# lane: static
# deps: none
# 身份历史门：当前 ∪ 历史对得上才绿；库读不到是 exit 2（没判成），不是空集。
#
# 这条测试不连真库：假 psql 按夹具输出与库相同的六列（event_id、at、kind、step、
# agent_id、attributes），门对行的判据与真库那一跑相同。真库那一半由
# `postgres::employee_events` 里 ignored 的 join/rename/retire 用例回答。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "${here}/../../.." && pwd)"
gate="${here}/../check-identity-history.sh"
fail() { echo "FAIL: $*" >&2; exit 1; }

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT

fake="${work}/psql"
cat >"${fake}" <<'FAKE'
#!/usr/bin/env bash
[ "${FAKE_RC:-0}" -eq 0 ] || exit "${FAKE_RC}"
[ -n "${FAKE_ROWS:-}" ] && cat "${FAKE_ROWS}"
exit 0
FAKE
chmod +x "${fake}"

run() { # [env...] -- args...
    env COGNEVA_PSQL="${fake}" COGNEVA_DATABASE_URL="postgres://probe/identity" "$@" \
        bash "${gate}" "${root}" >"${work}/out" 2>"${work}/err"
    echo $?
}

row() { printf '%s\x1f%s\x1f%s\x1f%s\x1f%s\x1f%s\n' "$1" "$2" "$3" "$4" "$5" "$6"; }

joined="${work}/joined.tsv"
{
    row e-1 2026-12-11T00:00:00Z employee registered employee:7 \
        '{"role":"worker","hostname":"pod-a","number":7}'
} >"${joined}"

renamed="${work}/renamed.tsv"
{
    row e-1 2026-12-11T00:00:00Z employee registered employee:7 \
        '{"role":"worker","hostname":"pod-a","number":7}'
    row e-2 2026-12-11T00:01:00Z employee renamed employee:7 \
        '{"previous_name":"pod-a","next_name":"pod-b"}'
    row e-3 2026-12-11T00:02:00Z employee_retired retired employee:7 '{}'
} >"${renamed}"

# 1) 注册 → 更名 → 退场：当前行、旧名、退场都能在流里找到。
rc=$(FAKE_ROWS="${renamed}" run env)
[ "${rc}" -eq 0 ] || fail "healthy history should pass, rc=${rc}: $(cat "${work}/err")"
grep -q 'PASS: identity history covers current union history' "${work}/out" \
    || fail "pass line missing: $(cat "${work}/out")"
grep -q '3 facts' "${work}/out" || fail "fact count missing: $(cat "${work}/out")"

# 2) 调用方给出的当前身份在旧名里：仍算有出处（历史不丢）。
rc=$(FAKE_ROWS="${renamed}" run env COGNEVA_CURRENT_IDENTITIES='pod-a')
[ "${rc}" -eq 0 ] || fail "a current identity that is a historical name should pass, rc=${rc}: $(cat "${work}/err")"

# 3) 当前身份在流里完全没有：红，并点名。
rc=$(FAKE_ROWS="${renamed}" run env COGNEVA_CURRENT_IDENTITIES='pod-z')
[ "${rc}" -eq 1 ] || fail "an unknown current identity should be red, rc=${rc}: $(cat "${work}/err")"
grep -q 'neither in the current rows nor in history' "${work}/err" \
    || fail "missing-current reason absent: $(cat "${work}/err")"

# 4) 退场之前没有加入：红。
{
    row e-1 2026-12-11T00:00:00Z employee_retired retired employee:9 '{}'
} >"${work}/orphan-retire.tsv"
rc=$(FAKE_ROWS="${work}/orphan-retire.tsv" run env)
[ "${rc}" -eq 1 ] || fail "retirement without join should be red, rc=${rc}: $(cat "${work}/err")"
grep -q 'before any join' "${work}/err" || fail "orphan-retire reason absent: $(cat "${work}/err")"

# 5) 更名从一个这个人没有过的名字开始：红。
{
    row e-1 2026-12-11T00:00:00Z employee registered employee:7 \
        '{"hostname":"pod-a","number":7}'
    row e-2 2026-12-11T00:01:00Z employee renamed employee:7 \
        '{"previous_name":"pod-z","next_name":"pod-b"}'
} >"${work}/foreign-rename.tsv"
rc=$(FAKE_ROWS="${work}/foreign-rename.tsv" run env)
[ "${rc}" -eq 1 ] || fail "a rename from a foreign name should be red, rc=${rc}: $(cat "${work}/err")"
grep -q 'never had' "${work}/err" || fail "foreign-rename reason absent: $(cat "${work}/err")"

# 5b) 更名之前没有加入：红（同一个人不能在出现之前就改名）。
{
    row e-1 2026-12-11T00:00:00Z employee renamed employee:8 \
        '{"previous_name":"pod-a","next_name":"pod-b"}'
} >"${work}/rename-before-join.tsv"
rc=$(FAKE_ROWS="${work}/rename-before-join.tsv" run env)
[ "${rc}" -eq 1 ] || fail "a rename before any join should be red, rc=${rc}: $(cat "${work}/err")"
grep -q 'rename of #' "${work}/err" || fail "rename-before-join reason absent: $(cat "${work}/err")"

# 6) 库读失败：exit 2，不是绿、也不是红。
rc=$(FAKE_RC=1 FAKE_ROWS="${renamed}" run env)
[ "${rc}" -eq 2 ] || fail "a failed psql should be exit 2, rc=${rc}: $(cat "${work}/err")"
grep -q 'could not be read' "${work}/err" || fail "psql-failure reason absent: $(cat "${work}/err")"

# 7) 没有 DSN：exit 2。
rc=$(env -u COGNEVA_DATABASE_URL -u COGNEVA_TEST_DATABASE_URL COGNEVA_PSQL="${fake}" \
    bash "${gate}" "${root}" >"${work}/out" 2>"${work}/err"; echo $?)
[ "${rc}" -eq 2 ] || fail "no DSN should be exit 2, rc=${rc}: $(cat "${work}/err")"
grep -q 'no COGNEVA_DATABASE_URL' "${work}/err" || fail "no-DSN reason absent: $(cat "${work}/err")"

# 8) 库读得到但一条员工事实都没有：exit 2（读到零不等于绿）。
: >"${work}/empty.tsv"
rc=$(FAKE_ROWS="${work}/empty.tsv" run env)
[ "${rc}" -eq 2 ] || fail "zero facts should be exit 2, rc=${rc}: $(cat "${work}/err")"
grep -q 'zero employee facts' "${work}/err" || fail "zero-facts reason absent: $(cat "${work}/err")"

# 9) 员工族里出现本版读不懂的 step：exit 2，不是丢掉那一行。
{
    row e-1 2026-12-11T00:00:00Z employee promoted employee:7 '{}'
} >"${work}/unknown-step.tsv"
rc=$(FAKE_ROWS="${work}/unknown-step.tsv" run env)
[ "${rc}" -eq 2 ] || fail "an unknown step should be exit 2, rc=${rc}: $(cat "${work}/err")"
grep -q 'cannot judge' "${work}/err" || fail "unknown-step reason absent: $(cat "${work}/err")"

echo "PASS: identity history gate reads current union history and fails closed"
