#!/usr/bin/env bash
# lane: static
# `scripts/gates/check-hand-tables.py` 的离线标本：人口现扫、交代两种形态、归档整片跳过。
# red-case: 一张 .tsv/.csv 既没有写者也没有新鲜度门（或表放错归档片没跳过）→ 红并点名
set -uo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
gate="$repo/deploy/scripts/check-hand-tables.py"
[ -f "$gate" ] || { echo "FAIL: 门不在：$gate" >&2; exit 1; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

pass=0; fail=0
ok()  { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL  - %s\n' "$1" >&2; fail=$((fail + 1)); }
ck_rc() { if [ "$2" = "$3" ]; then ok "$1"; else
  printf 'FAIL  - %s（期望退出码 %s，实得 %s）\n' "$1" "$2" "$3" >&2; fail=$((fail + 1)); fi; }
ck_has() { if grep -qF -- "$2" < <(printf '%s\n' "$3"); then ok "$1"; else
  printf 'FAIL  - %s\n        期望含：%s\n' "$1" "$2" >&2
  printf '%s\n' "$3" | sed 's/^/        实得: /' | head -20 >&2; fail=$((fail + 1)); fi; }

run() { python3 -I "$gate" --root "$work/tree" "$@" 2>&1; }
mk() { mkdir -p "$(dirname "$work/tree/$1")"; cat >"$work/tree/$1"; }
mkdir -p "$work/tree/scripts"

# 没有表：人口为零。
mk scripts/plain.sh <<'SH'
#!/usr/bin/env bash
echo hi
SH
out=$(run --report); rc=$?
ck_rc "没有表 ⇒ 0" 0 "$rc"
ck_has "人口是零" "tables=0" "$out"

# 一份表没有交代：红，点名该写哪两种形态。
mk scripts/x.tsv <<'TSV'
a	b
TSV
out=$(run --report); rc=$?
ck_rc "没交代 ⇒ 1" 1 "$rc"
ck_has "点名文件" "scripts/x.tsv" "$out"
ck_has "印两种形态" "hand-table: fixed" "$out"

# fixed：点名约定即可。
mk scripts/x.tsv <<'TSV'
# hand-table: fixed — 抽一次就归档的评测子集（seed 20261011，40 例），运行读它、从不重抽
a	b
TSV
out=$(run --report); rc=$?
ck_rc "fixed 且理由成形 ⇒ 0" 0 "$rc"
ck_has "数得出 fixed" "fixed=1" "$out"

# fixed 理由太短：红。
mk scripts/x.tsv <<'TSV'
# hand-table: fixed — 就这样
a	b
TSV
out=$(run --report); rc=$?
ck_rc "fixed 理由不成形 ⇒ 1" 1 "$rc"

# generated：要点名写者与新鲜度门。
mk scripts/x.tsv <<'TSV'
# hand-table: generated — scripts/render-x.py — deploy/scripts/tests/hand-tables.test.sh
a	b
TSV
out=$(run --report); rc=$?
ck_rc "generated 两段齐 ⇒ 0" 0 "$rc"
ck_has "数得出 generated" "generated=1" "$out"

mk scripts/x.tsv <<'TSV'
# hand-table: generated — scripts/render-x.py
a	b
TSV
out=$(run --report); rc=$?
ck_rc "generated 缺新鲜度门 ⇒ 1" 1 "$rc"

# 归档类整片不进人口：账投影与现场记录不许被重算。
rm -f "$work/tree/scripts/x.tsv"
mk specs/ledger/changes.tsv <<'TSV'
a	b
TSV
mk internal-docs/site.tsv <<'TSV'
a	b
TSV
out=$(run --report); rc=$?
ck_rc "归档不算活表 ⇒ 0" 0 "$rc"
ck_has "人口仍是零" "tables=0" "$out"

# 读不到根：3。
python3 -I "$gate" --root "$work/nothing" >/tmp/hand-tables-out 2>&1; rc=$?
ck_rc "根不在 ⇒ 3" 3 "$rc"
ck_has "说清是看不了" "没判" "$(cat /tmp/hand-tables-out)"

# 真树：这棵树上每一份活表都有交代（人口现扫，不点名）。
real="$repo"
out="$(python3 -I "$gate" --root "$real" --report 2>&1)"; rc=$?
ck_rc "真树上的表都有交代" 0 "$rc"
ck_has "真树人口照印" "tables=" "$out"

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
