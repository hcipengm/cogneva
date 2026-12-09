#!/usr/bin/env bash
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
if python3 -I "$census" --tasks-file "$fx/ok" --check >/dev/null 2>&1; then
  echo "ok   tasks with an intent ancestor pass"
else
  echo "FAIL clean lineage red" >&2
  exit 1
fi

cat >"$fx/bad" <<'ROWS'
ev-1|task-1|generate_change|t
ev-9|task-9|generate_change|f
ROWS
out=$(python3 -I "$census" --tasks-file "$fx/bad" --check 2>&1) && {
  echo "FAIL bypass green: $out" >&2
  exit 1
}
grep -q "ev-9" <<<"$out" || { echo "FAIL bypass not named: $out" >&2; exit 1; }
grep -q "without_intent=1" <<<"$out" || { echo "FAIL count not reported: $out" >&2; exit 1; }
echo "ok   a task without an intent ancestor is named"
