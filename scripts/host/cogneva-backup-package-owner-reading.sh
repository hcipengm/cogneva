#!/usr/bin/env bash
# reading: producer=backup_package
# reading: series=cogneva_backup_package_age_seconds,cogneva_backup_package_owner_uid,cogneva_backup_package_reading_state=verdict
# reading: note=持久化存储面：最近一份已完成备份包的属主与年龄（属主不是 1001 即红；账本读不动与没有包分开判）。判词：cogneva_backup_package_reading_state（备份包读不动与包不是属主的、与「刚备好」必须分开）
# 持久化存储面：最近一份**已完成**的备份包是谁写的、多旧。
#
# 为什么需要这条：备份包是恢复那天唯一能读的东西，而它的属主决定「恢复时以谁的身份
# 去读」。2026-10-20 实测现网：卷根 `drwx------ root root`，最新包 `0:0`、`0600`——
# 应用用户（1001）连 `ls` 都拿到 Permission denied。这不是「包坏了」，是「包在那儿
# 但恢复的人读不到」，而备份面此前所有判据都不读属主，所以它一直是绿的。
#
# 「哪一份算完成」认**账本**不认 `ls`：写端直接写最终文件名（`tar_package` 把
# `package_name(now)` 当目标路径），所以卷上从第一秒起就有那个 `.tar.zst`，写到收尾
# 要几分钟；`ls -t` 的第一份可能正是那份半成品，按 mtime 猜「写没写完」猜不准。
# `backup_runs` 里 `outcome='ok'` 且 `package` 非空的行才是完成的证据，这里按
# `started_at` 取最新一条，再去 stat **它点名的那个文件**：账本说有的包文件没了，
# 同样要红——那不是「还没写」，是账与卷对不上。
#
# 判据形状（三态互不重叠，读不到与没有包分开）：
#   cogneva_backup_package_owner_uid         最近那份已完成包的属主 uid（裸 gauge）
#   cogneva_backup_package_age_seconds       那份包有多旧（秒，从账本的 finished_at 算）
#   cogneva_backup_package_reading_state{state="ok"|"unreadable"|"empty"} 1
# 前三格里**不拿包名当标签**：包名一天一条，是「一个值一天」的形状，标签最不该长这样。
# 是哪一份写在 key=value 输出的 `package=` 与日志里。
#
# 为什么需要 sudo（或挂卷的 Pod）：卷根是 0700 root，宿主上的 cogneva 用户读不到。
# 目录可读时直接读（测试与离线复跑走这条路），读不到才用 `sudo -n`。
#
# 用法：
#   bash scripts/host/cogneva-backup-package-owner-reading.sh              # key=value
#   bash scripts/host/cogneva-backup-package-owner-reading.sh --prometheus # 文本暴露格式
# 退出码：0 有已完成包且属主是 1001；1 有包但属主不是 1001、或一份完成的包都没有；
#         3 读不到（账本或卷问不出来，这一跑什么都没量）。
#
# 注入（只替掉「从哪儿读」，不替任何判据）：
#   COGNEVA_BACKUP_PACKAGE_DIR    包所在目录（默认从 k3s 的 PVC 路径推）
#   COGNEVA_BACKUP_PACKAGE_PVC    PVC 名（默认 cogneva-backup-pvc）
#   COGNEVA_BACKUP_PACKAGE_NS     命名空间（默认 cogneva）
#   COGNEVA_BACKUP_PACKAGE_UID    期望属主（默认 1001）
#   COGNEVA_BACKUP_PACKAGE_NOW    现在（默认 `date +%s`，测试用它把时间钉住）
#   COGNEVA_BACKUP_PACKAGE_LEDGER 账本读取命令（默认 kubectl exec postgres-0 psql；
#                                 测试把它换成一个打印夹具的脚本）
set -uo pipefail

case "${1:-}" in
  ""|--key-value|--prometheus) ;;
  # 不接 `--serve`：暴露给 Prometheus 由聚合器统一个端口做，生产者再带一个服务模式，
  # 端口就成了每加一面抢一次的稀缺资源。
  *) echo "usage: $0 [--key-value|--prometheus]" >&2; exit 2 ;;
esac

MODE="${1:---key-value}"
DIR="${COGNEVA_BACKUP_PACKAGE_DIR:-}"
PVC="${COGNEVA_BACKUP_PACKAGE_PVC:-cogneva-backup-pvc}"
NS="${COGNEVA_BACKUP_PACKAGE_NS:-cogneva}"
EXPECT_UID="${COGNEVA_BACKUP_PACKAGE_UID:-1001}"
NOW="${COGNEVA_BACKUP_PACKAGE_NOW:-$(date +%s)}"
STORAGE_ROOT="${COGNEVA_BACKUP_PACKAGE_STORAGE_ROOT:-/var/lib/rancher/k3s/storage}"

note() { printf '%s\n' "$*" >&2; }

emit_state() { # $1 = ok|unreadable|empty
  [ "$MODE" = --prometheus ] || return 0
  printf '# HELP cogneva_backup_package_reading_state Whether this reading could measure the newest completed package.\n'
  printf '# TYPE cogneva_backup_package_reading_state gauge\n'
  printf 'cogneva_backup_package_reading_state{state="%s"} 1\n' "$1"
}

# 最近一份已完成的包：账本 `backup_runs` 里 outcome='ok' 且 package 非空的最新一行。
# 输出两列：文件名、finished_at 的 epoch。读不出来退 3——账本问不出与「没有包」是两件事。
ledger() {
  if [ -n "${COGNEVA_BACKUP_PACKAGE_LEDGER:-}" ]; then
    bash -c "$COGNEVA_BACKUP_PACKAGE_LEDGER" 2>/dev/null
    return $?
  fi
  sudo -n kubectl -n "$NS" exec postgres-0 -- \
    psql -U cog_user -d cogneva -A -F $'\t' -t -c \
    "select package, extract(epoch from finished_at)::bigint
       from backup_runs
      where outcome = 'ok' and package is not null and finished_at is not null
      order by started_at desc limit 1" 2>/dev/null
}

row="$(ledger)"; ledger_rc=$?
# 账本读不动（rc 非零）与「账本里一条完成的包都没有」（rc 0、无行）是两件事：
# 前者这一跑什么都没量，后者是「没有可恢复的包」这个事实。
if [ "$ledger_rc" -ne 0 ]; then
  note "unreadable (账本读不动，rc=$ledger_rc：${NS}/postgres-0)"
  emit_state unreadable
  exit 3
fi
if [ -z "$row" ]; then
  note "empty (账本里没有 outcome=ok 且带包名的备份：一份能恢复的包都没有)"
  emit_state empty
  exit 1
fi

package="$(printf '%s' "$row" | head -1 | cut -f1)"
finished="$(printf '%s' "$row" | head -1 | cut -f2 | tr -dc '0-9')"
case "$finished" in ''|*[!0-9]*)
  note "unreadable (账本里那一行的 finished_at 解不开：$row)"
  emit_state unreadable
  exit 3 ;;
esac
age=$(( NOW - finished )); [ "$age" -lt 0 ] && age=0

# 找包目录：显式给了就用；没给就从 PVC 的 volumeName 推 local-path 的宿主路径。
if [ -z "$DIR" ]; then
  vol="$(sudo -n kubectl -n "$NS" get pvc "$PVC" -o jsonpath='{.spec.volumeName}' 2>/dev/null)"
  if [ -z "$vol" ]; then
    note "unreadable (PVC $NS/$PVC 的 volumeName 读不出来)"
    emit_state unreadable
    exit 3
  fi
  DIR="$STORAGE_ROOT/${vol}_${NS}_${PVC}"
fi

# 能直接读就不借 sudo：测试与「以挂卷的 Pod 身份跑」都走这条；不能读才借。
if [ -r "$DIR" ]; then RUN=(); else RUN=(sudo -n); fi

stat_line="$("${RUN[@]}" stat -c '%u %g %s' "$DIR/$package" 2>/dev/null)"
if [ -z "$stat_line" ]; then
  note "FAIL (账本说 $package 已完成，卷上却没有这个文件：$DIR/$package)"
  # 文件不在就没有属主可报：两格**都不印**，让「没有这个量」与「属主是某个值」分开。
  # 状态记 empty 而不是 ok——卷上确实没有一份能用来恢复的包。
  emit_state empty
  [ "$MODE" = --prometheus ] || printf 'package=%s missing=yes age_seconds=%s\n' "$package" "$age"
  exit 1
fi
uid="$(printf '%s' "$stat_line" | awk '{print $1}')"
gid="$(printf '%s' "$stat_line" | awk '{print $2}')"
size="$(printf '%s' "$stat_line" | awk '{print $3}')"

red=0
[ "$uid" = "$EXPECT_UID" ] || red=1
[ "$uid" = "0" ] && red=1

if [ "$MODE" = --prometheus ]; then
  emit_state ok
  printf '# HELP cogneva_backup_package_owner_uid Uid that owns the newest completed backup package.\n'
  printf '# TYPE cogneva_backup_package_owner_uid gauge\n'
  printf 'cogneva_backup_package_owner_uid %s\n' "$uid"
  printf '# HELP cogneva_backup_package_age_seconds How old the newest completed backup package is.\n'
  printf '# TYPE cogneva_backup_package_age_seconds gauge\n'
  printf 'cogneva_backup_package_age_seconds %s\n' "$age"
else
  printf 'package=%s owner_uid=%s owner_gid=%s size_bytes=%s age_seconds=%s expected_uid=%s\n' \
    "$package" "$uid" "$gid" "$size" "$age" "$EXPECT_UID"
fi

if [ "$red" = 1 ]; then
  note "FAIL (最新完成的包 $package 属主是 $uid，期望 $EXPECT_UID；属主 0 一律算错)"
  exit 1
fi
exit 0
