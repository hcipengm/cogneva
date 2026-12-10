#!/usr/bin/env bash
# 生成谱系普查的离线标本：判词只来自事件链，不来自任务行上的自称。
#
# 真库那一腿在 deploy/scripts/check-live-services.sh（`--check`，起点由库里第一条
# 带 input.intent_id 的 task_defined 现算）。这里判的是判据本身：夹具里给
# 「有意图祖先/没有」两种行，红绿必须各就各位；没有起点时退 3 而不是 0。
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
census="${repo}/scripts/db-generation-lineage-census.py"
work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT

pass=0; fail=0
ok()  { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL- %s\n' "$1" >&2; fail=$((fail + 1)); }

printf 'E1|T1|change_ledger|t\nE2|T2|change_ledger|f\n' >"${work}/rows.tsv"
printf 'E1|T1|change_ledger|t\nE3|T3|change_ledger|t\n' >"${work}/all-with.tsv"

# 有一条没有祖先：红，并点名那一条（不是笼统报数）。
out="$(python3 "${census}" --tasks-file "${work}/rows.tsv" --since 2026-12-10T00:00:00Z --check 2>&1)"
rc=$?
[ "${rc}" -eq 1 ] && ok "没有意图祖先：退 1" || bad "没有意图祖先：退 ${rc}，应为 1"
grep -q 'task=T2' <<<"${out}" && ok "点名了没有祖先的那一条" || bad "没有点名 T2：${out}"
grep -q 'task=T1 ' <<<"${out}" && bad "把有祖先的 T1 也点名了" || ok "有祖先的 T1 不进判词"

out="$(python3 "${census}" --tasks-file "${work}/all-with.tsv" --since 2026-12-10T00:00:00Z --check 2>&1)"
rc=$?
[ "${rc}" -eq 0 ] && ok "全部有祖先：退 0" || bad "全部有祖先却退 ${rc}：${out}"

# 没有判据起点：判不了不是全过。
out="$(python3 "${census}" --tasks-file "${work}/rows.tsv" --check 2>&1)"
rc=$?
[ "${rc}" -eq 3 ] && ok "没有起点：退 3" || bad "没有起点退了 ${rc}，应为 3"
grep -q '判不了' <<<"${out}" && ok "没有起点时说清判不了" || bad "没有起点时的说明读不到：${out}"

# 读不到库：非零退出并说明，不是 0 条。
out="$(COGNEVA_DB_CENSUS_PSQL=/bin/false python3 "${census}" --check 2>&1)"
rc=$?
[ "${rc}" -ne 0 ] && ok "库问不动：非零退出" || bad "库问不动却退 0"
grep -q '量不到' <<<"${out}" && ok "库问不动时说清量不到" || bad "库问不动时的说明读不到：${out}"

echo "generation-lineage-census.test: ${pass} passed / ${fail} failed"
[ "${fail}" -eq 0 ]
