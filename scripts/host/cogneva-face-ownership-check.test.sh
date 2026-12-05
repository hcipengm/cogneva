#!/usr/bin/env bash
# `cogneva-face-ownership-check.sh` 的夹具：每条判据各给一格过、一格不过，外加读不到。
#
# 判据读的是平台投影，夹具用 COGNEVA_FACES_TABLE 点名一份同形的 13 列表；不碰
# `~/.local/state`，也不让这一格随这台机器上有没有集群而变。
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SCRIPT="$HERE/cogneva-face-ownership-check.sh"

pass=0; fail=0
ok()  { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL- %s\n' "$1"; fail=$((fail + 1)); }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

HEADER='# face	kind	owner	deputy	witness	time_share	vacancy_until	vacancy_assigner	gap_task	first_reading	entry_path	updated_at	source_fronts'
# 面 类型 owner deputy witness first_reading entry_path vacancy_until vacancy_assigner gap_task
# 空占位一律是 `-`（与投影同一个写法）；具名缺位才写真的到期日与承接任务。
row() {
    printf '%s\t%s\t%s\t%s\t%s\t-\t%s\t%s\t%s\t%s\t%s\t2026-11-14T00:00:00+08:00\t-\n' \
        "$1" "$2" "${3:--}" "${4:--}" "${5:--}" "${8:--}" "${9:--}" "${10:--}" "${6:--}" "${7:--}"
}
faces12=(任务管理 'token 管理' 资源管理 原则管理 变更管理 持久化存储 安全与凭证 可观测与告警 安装/升级/回滚 CI/构建/部署 商用交付 可评估)

good="$work/good.tsv"
{
    printf '%s\n' "$HEADER"
    row 通信 face worker - witness alert_notifications_channel_none - -
    for f in "${faces12[@]}"; do row "$f" face worker - witness - - -; done
    row 写操作窗口 cross operator - witness - approve - - -
    for c in 交付节奏 凭证轮换 容量 成本; do row "$c" cross operator - witness - - - -; done
} >"$good"

run() { # $1 判据 $2 面表
    out="$(COGNEVA_FACES_TABLE="$2" bash "$SCRIPT" "$1" 2>&1)"; rc=$?
}

# 夹具自己先钉形状：13 面 5 横切。夹具错了会让「过」变成假绿。
faces_n="$(awk -F'\t' '$1!~/^#/ && $2=="face"' "$good" | wc -l | tr -d ' ')"
cross_n="$(awk -F'\t' '$1!~/^#/ && $2=="cross"' "$good" | wc -l | tr -d ' ')"
if [ "$faces_n" = 13 ] && [ "$cross_n" = 5 ]; then ok "夹具形状：13 面 5 横切"; else bad "夹具形状不对：面 $faces_n 横切 $cross_n"; fi

for a in --a1 --a2 --a3 --a6 --a7 --a13; do
    run "$a" "$good"
    [ "$rc" -eq 0 ] && ok "$a 干净投影 ⇒ 过" || bad "$a 干净投影应过：rc=$rc $out"
done

# A1：面少一条 ⇒ 红并说出条数。
awk -F'\t' '!($1=="可评估")' "$good" >"$work/no-face.tsv"
run --a1 "$work/no-face.tsv"
if [ "$rc" -eq 1 ] && grep -q '面行 12 条' <<<"$out"; then ok "A1 少一面 ⇒ 红并点名条数"; else bad "A1 少一面应红：rc=$rc $out"; fi

# A1：面主空且缺位三件套不全 ⇒ 红；三件套齐 ⇒ 过；owner 是占位符 `-` 也算空。
{ printf '%s\n' "$HEADER"; for i in $(seq 1 12); do row "面$i" face worker - witness - -; done
  row 缺位面 face '' - witness - - - -; } >"$work/a1-bad.tsv"
run --a1 "$work/a1-bad.tsv"
if [ "$rc" -eq 1 ] && grep -q '缺位面' <<<"$out"; then ok "A1 无面主又非具名缺位 ⇒ 红"; else bad "A1 应红：rc=$rc $out"; fi
{ printf '%s\n' "$HEADER"; for i in $(seq 1 12); do row "面$i" face worker - witness - -; done
  row 缺位面 face - - witness - - 2026-12-01T00:00:00+08:00 operator T-缺位; } >"$work/a1-named.tsv"
run --a1 "$work/a1-named.tsv"
[ "$rc" -eq 0 ] && ok "A1 具名缺位（到期日+承接人+承接任务）⇒ 过" || bad "A1 具名缺位应过：rc=$rc $out"

# A2：横切线 owner 就是 witness ⇒ 红。
{ printf '%s\n' "$HEADER"; for i in 1 2 3 4 5; do row "横$i" cross w - w - -; done
  for f in "${faces12[@]}"; do row "$f" face worker - witness - -; done; } >"$work/a2-bad.tsv"
run --a2 "$work/a2-bad.tsv"
if [ "$rc" -eq 1 ] && grep -q '面主就是见证人' <<<"$out"; then ok "A2 owner=witness ⇒ 红"; else bad "A2 应红：rc=$rc $out"; fi

# A2：横切线没有 witness ⇒ 红（空占位 `-` 不算见证人）。
{ printf '%s\n' "$HEADER"; for i in 1 2 3 4 5; do row "横$i" cross w - - - -; done
  for f in "${faces12[@]}"; do row "$f" face worker - witness - -; done; } >"$work/a2-nowit.tsv"
run --a2 "$work/a2-nowit.tsv"
if [ "$rc" -eq 1 ] && grep -q '没有见证人' <<<"$out"; then ok "A2 无见证人 ⇒ 红"; else bad "A2 无见证人应红：rc=$rc $out"; fi

# A3：owner 与 deputy 同一人 ⇒ 红；deputy 是 `-` ⇒ 不算。
{ printf '%s\n' "$HEADER"; row 一人兼两面 face worker worker witness - -; } >"$work/a3-bad.tsv"
run --a3 "$work/a3-bad.tsv"
if [ "$rc" -eq 1 ] && grep -q '一人兼两面' <<<"$out"; then ok "A3 owner=deputy ⇒ 红"; else bad "A3 应红：rc=$rc $out"; fi

# A6：两面都声明 channel=none ⇒ 红；零面 ⇒ 也红（不能静默通过）。
{ printf '%s\n' "$HEADER"; row 甲 face w - x alert_notifications_channel_none -; row 乙 face w - x alert_notifications_channel_none -; } >"$work/a6-bad.tsv"
run --a6 "$work/a6-bad.tsv"
if [ "$rc" -eq 1 ] && grep -q '有 2 面声明' <<<"$out"; then ok "A6 两面声明 ⇒ 红"; else bad "A6 应红：rc=$rc $out"; fi
{ printf '%s\n' "$HEADER"; row 甲 face w - x other_reading -; } >"$work/a6-none.tsv"
run --a6 "$work/a6-none.tsv"
if [ "$rc" -eq 1 ] && grep -q '有 0 面声明' <<<"$out"; then ok "A6 零面声明 ⇒ 红"; else bad "A6 零面应红：rc=$rc $out"; fi

# A7：安全与凭证 面主空 ⇒ 红。
{ printf '%s\n' "$HEADER"; row 安全与凭证 face - - witness - -; } >"$work/a7-bad.tsv"
run --a7 "$work/a7-bad.tsv"
if [ "$rc" -eq 1 ] && grep -q '没有面主' <<<"$out"; then ok "A7 面主空 ⇒ 红"; else bad "A7 应红：rc=$rc $out"; fi

# A13：审批人就是面主 ⇒ 红（写者自批）；审批人空着 ⇒ 也红。
{ printf '%s\n' "$HEADER"; row 写操作窗口 cross operator - operator - operator; } >"$work/a13-bad.tsv"
run --a13 "$work/a13-bad.tsv"
if [ "$rc" -eq 1 ] && grep -q '写者自批' <<<"$out"; then ok "A13 写者自批 ⇒ 红"; else bad "A13 应红：rc=$rc $out"; fi
{ printf '%s\n' "$HEADER"; row 写操作窗口 cross operator - operator - -; } >"$work/a13-empty.tsv"
run --a13 "$work/a13-empty.tsv"
if [ "$rc" -eq 1 ] && grep -q '空着' <<<"$out"; then ok "A13 审批人空 ⇒ 红"; else bad "A13 审批人空应红：rc=$rc $out"; fi

# 读不到投影 ⇒ 3（这一格没判），不是 1，也不是 0。
run --a1 "$work/none.tsv"
if [ "$rc" -eq 3 ] && grep -q 'check 面表' <<<"$out" && grep -q '没判' <<<"$out"; then ok "投影读不到 ⇒ 3，说没判"; else bad "投影读不到应退 3：rc=$rc $out"; fi

# 不认识的判据 ⇒ 2。
bash "$SCRIPT" --a99 >/dev/null 2>&1; rc=$?
[ "$rc" -eq 2 ] && ok "不认识的判据 ⇒ 2" || bad "不认识的判据应退 2，实得 $rc"

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
