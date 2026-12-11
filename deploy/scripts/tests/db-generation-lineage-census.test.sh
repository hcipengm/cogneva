#!/usr/bin/env bash
# lane: local
# `scripts/db-generation-lineage-census.py` 的离线标本：有意图祖先的生成任务放行，
# 没有的逐条点名并非零；夹具走文件，不碰库。
set -uo pipefail
root=$(git rev-parse --show-toplevel)
census="$root/scripts/db-generation-lineage-census.py"
[ -f "$census" ] || { echo "FAIL: 普查器不在：$census" >&2; exit 1; }

fx=$(mktemp -d)
trap 'rm -rf "$fx"' EXIT

cat >"$fx/ok" <<'ROWS'
ev-1|task-1|generate_change|t
ev-2|task-2|generate_change|t
ROWS
since=2026-12-10T00:00:00Z
if python3 -I "$census" --tasks-file "$fx/ok" --since "$since" --check >/dev/null 2>&1; then
  echo "ok   tasks with an intent ancestor pass"
else
  echo "FAIL clean lineage red" >&2
  exit 1
fi

cat >"$fx/bad" <<'ROWS'
ev-1|task-1|generate_change|t
ev-9|task-9|generate_change|f
ROWS
out=$(python3 -I "$census" --tasks-file "$fx/bad" --since "$since" --check 2>&1) && {
  echo "FAIL bypass green: $out" >&2
  exit 1
}
grep -q "ev-9" <<<"$out" || { echo "FAIL bypass not named: $out" >&2; exit 1; }
grep -q "without_intent=1" <<<"$out" || { echo "FAIL count not reported: $out" >&2; exit 1; }
echo "ok   a task without an intent ancestor is named"

# 没有判据起点：判不了，不是全过。接线之前的历史任务没有可追的边，把它们算进红
# 只会让一条永远红的门替掉真信号。
out=$(python3 -I "$census" --tasks-file "$fx/ok" --check 2>&1)
rc=$?
[ "$rc" -eq 3 ] || { echo "FAIL no-since rc=$rc, want 3: $out" >&2; exit 1; }
grep -q "判不了" <<<"$out" || { echo "FAIL no-since reason: $out" >&2; exit 1; }
echo "ok   no start is unjudged (3), not green"

# 读不到库：量不到，不是 0 条。
out=$(COGNEVA_DB_CENSUS_PSQL=/bin/false python3 -I "$census" --check 2>&1)
rc=$?
[ "$rc" -ne 0 ] || { echo "FAIL unreadable DB exited 0: $out" >&2; exit 1; }
grep -q "量不到" <<<"$out" || { echo "FAIL unreadable DB reason: $out" >&2; exit 1; }
echo "ok   an unreadable database is unmeasured, not empty"
