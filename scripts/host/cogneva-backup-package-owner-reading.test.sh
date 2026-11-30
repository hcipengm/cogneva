#!/usr/bin/env bash
# principle: feedback_a_value_that_arrives_once_a_day_is_not_a_label
# principle: feedback_a_writer_that_opens_the_final_name_makes_mtime_useless_as_a_completion_signal
# cogneva-backup-package-owner-reading.sh 的定向测试。
#
# 这条读数判的是「最近一份已完成的备份包是谁写的」，而它出错时的症状是**没有症状**：
# 备份照常跑、包照常在卷上、演练照常开，只有恢复那天才有人发现读不到。所以每一格都
# 断言的是**哪一个判据在什么输入下变红**，而不是「输出里有没有某个词」。
#
# 用例：
#   1. 绿：账本点名一份包，属主等于期望 uid；
#   2. 红：属主不等于期望 uid（换一个 uid 的夹具副本做不到 chown，所以用期望值翻转）；
#   3. 红：属主是 0（即使期望 uid 写 0，属主 0 也一律算错——备份写成 root 就是错）；
#   4. age 只从账本的 finished_at 算，不读文件 mtime：把 NOW 钉住，断言精确值；
#   5. empty：账本里没有 outcome=ok 的行 → 退 1，状态 empty；
#   6. 账本说有包、卷上没有那个文件 → 退 1，状态 empty（账与卷对不上同样不能算绿）；
#   7. unreadable：账本读不动 → 退 3，状态 unreadable（不许读成 empty）；
#   8. --serve 退 2（聚合器按这个前提判「这一面只有一条读数路径」）；
#   9. 未知参数退 2；
#   10. --prometheus 里两格裸 gauge **不带 package 标签**（包名一天一条，不是标签的形状）。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="${here}/cogneva-backup-package-owner-reading.sh"
work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
fail() { echo "FAIL: $*"; exit 1; }

pkgdir="${work}/packages"
mkdir -p "${pkgdir}"
pkg="cogneva-backup-20261020T031730Z.tar.zst"
: > "${pkgdir}/${pkg}"
now=1792000000
finished=$(( now - 3600 ))   # 一小时前完成

ledger_ok() { printf '%s\t%s\n' "$pkg" "$finished"; }

run() { # $1 = ledger 命令；其余 = 门参数
  local cmd="$1"; shift
  COGNEVA_BACKUP_PACKAGE_DIR="${pkgdir}" \
  COGNEVA_BACKUP_PACKAGE_NOW="${now}" \
  COGNEVA_BACKUP_PACKAGE_LEDGER="${cmd}" \
  bash "$script" "$@" 2>&1
}

me="$(id -u)"
# 「属主等于期望 uid」的绿方向需要一个**不是 0** 的属主：这条读数故意把 0 判成错（备份落成
# root 是事故），所以以 root 跑时夹具自己的属主（0）永远绿不了。root 可以 chown，就把夹具
# 的属主改成别人；非 root 造不出别人的属主，只能用自己的（此时它本来也不是 0）。
good_uid="$me"
if [ "$me" = 0 ]; then
  good_uid=4242
  chown "$good_uid" "${pkgdir}/${pkg}" || fail "root 下 chown 夹具失败：绿方向无法构造"
fi

# 1) 绿：属主就是期望的那个 uid
out="$(COGNEVA_BACKUP_PACKAGE_UID="$good_uid" run 'printf "%s\t%s\n" cogneva-backup-20261020T031730Z.tar.zst '"$finished"'' )" \
  || fail "属主等于期望 uid 时应当绿：${out}"
grep -q "owner_uid=${good_uid}" <<<"${out}" || fail "绿时没有报出属主：${out}"

# 2) 红：期望 uid 换成别的值
other_uid=$(( good_uid + 1 ))
rc=0
out="$(COGNEVA_BACKUP_PACKAGE_UID="$other_uid" run 'printf "%s\t%s\n" cogneva-backup-20261020T031730Z.tar.zst '"$finished"'' )" || rc=$?
[ "$rc" = 1 ] || fail "属主不等于期望 uid 时应当退 1，实得 ${rc}：${out}"
grep -q "FAIL" <<<"${out}" || fail "红时没有判词：${out}"

# 3) 属主是 0 时，即使期望 uid 写 0 也要红
if [ "$me" = 0 ]; then
  # root 能把夹具改成属主 0——这一格在 root 上才**真**判得了（以前反过来：root 上跳过，
  # 非 root 上用「期望写 0、属主是自己」造一个与 uid-0 规则无关的红）。
  chown 0 "${pkgdir}/${pkg}" || fail "chown 0 失败：属主 0 这一格无法构造"
  rc=0
  out="$(COGNEVA_BACKUP_PACKAGE_UID=0 run 'printf "%s\t%s\n" cogneva-backup-20261020T031730Z.tar.zst '"$finished"'' )" || rc=$?
  [ "$rc" = 1 ] || fail "属主 0 且期望写 0 时也应当退 1，实得 ${rc}：${out}"
  grep -q "属主 0 一律算错" <<<"${out}" || fail "属主 0 的红没有点名那条规则：${out}"
  chown "$good_uid" "${pkgdir}/${pkg}" || fail "恢复夹具属主失败，后面几格会连带红"
else
  echo "skip  3. 属主 0 的夹具要 root 才造得出——这一格今天没有样本（不是绿）"
fi

# 4) age 从 finished_at 算，不看 mtime
out="$(COGNEVA_BACKUP_PACKAGE_UID="$good_uid" run 'printf "%s\t%s\n" cogneva-backup-20261020T031730Z.tar.zst '"$finished"'' )" \
  || fail "第 4 格应当绿：${out}"
grep -q "age_seconds=3600" <<<"${out}" || fail "age 没有从 finished_at 算（应 3600）：${out}"

# 5) empty：账本没有行
rc=0
out="$(COGNEVA_BACKUP_PACKAGE_UID="$good_uid" run 'true')" || rc=$?
[ "$rc" = 1 ] || fail "账本空时应当退 1，实得 ${rc}：${out}"
grep -q "没有 outcome=ok" <<<"${out}" || fail "空账本没有点名原因：${out}"

# 6) 账本点名的包不在卷上
rc=0
out="$(COGNEVA_BACKUP_PACKAGE_UID="$good_uid" run 'printf "%s\t%s\n" not-there.tar.zst '"$finished"'' )" || rc=$?
[ "$rc" = 1 ] || fail "账本有包、卷上没有时应当退 1，实得 ${rc}：${out}"
grep -q "卷上却没有这个文件" <<<"${out}" || fail "缺文件时没有点名：${out}"

# 7) unreadable：账本读不动
rc=0
out="$(COGNEVA_BACKUP_PACKAGE_UID="$good_uid" run 'exit 7')" || rc=$?
[ "$rc" = 3 ] || fail "账本读不动时应当退 3，实得 ${rc}：${out}"
grep -q "unreadable" <<<"${out}" || fail "读不动没有判词：${out}"

# 8) --serve 退 2
rc=0
out="$(COGNEVA_BACKUP_PACKAGE_DIR="${pkgdir}" bash "$script" --serve 2>&1)" || rc=$?
[ "$rc" = 2 ] || fail "--serve 应当退 2，实得 ${rc}：${out}"

# 9) 未知参数退 2
rc=0
out="$(COGNEVA_BACKUP_PACKAGE_DIR="${pkgdir}" bash "$script" --bogus 2>&1)" || rc=$?
[ "$rc" = 2 ] || fail "--bogus 应当退 2，实得 ${rc}：${out}"

# 10) 裸 gauge 不带 package 标签
out="$(COGNEVA_BACKUP_PACKAGE_UID="$good_uid" run 'printf "%s\t%s\n" cogneva-backup-20261020T031730Z.tar.zst '"$finished"'' --prometheus)"
grep -qE '^cogneva_backup_package_owner_uid [0-9]+$' <<<"${out}" \
  || fail "owner_uid 不是裸 gauge（带了标签？）：${out}"
grep -qE '^cogneva_backup_package_age_seconds [0-9]+$' <<<"${out}" \
  || fail "age_seconds 不是裸 gauge（带了标签？）：${out}"
grep -q 'cogneva_backup_package_owner_uid{' <<<"${out}" && fail "owner_uid 带了标签：${out}"

echo "backup-package-owner-reading: 9 格全绿"
