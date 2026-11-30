#!/usr/bin/env bash
# reading: producer=table_census_gap
# reading: series=table_census_declared,table_census_live,table_census_declared_missing,table_census_undeclared
# reading: note=登记（`TABLE_CENSUS`）与现网的差：`TABLE_CENSUS` 只与**树里的 DDL** 对账，现网多出来的表（分区子表、手工副本）与登记里留着却没建的表都不在任何一道门里。2026-11-27 实测：现网 119 张基础表、登记 105 行，39 张现网表未被登记（分区子表＋旧任务表的手工副本）。
# 登记与现网的对账：数量与时差都印出来，名字逐条落在注释里。
#
# 为什么要有它：`TABLE_CENSUS` 的判据是「树里的 DDL 里每张表都在名单上、名单上的每张
# 表都在 DDL 里」——它不知道**运行中的库**长什么样。分区子表由维护器按月建、手工副本由
# 人建，两者都不会出现在树里；而登记里有的表也可能在一个还没迁到的实例上不存在。
# 两种差都只在这一格里读得到。
#
# 判词：这一格只印值（差几张、差哪几张），不判红绿——「现网多一张分区子表」与
# 「现网多一张没人管的副本」是两件事，要看名字才知道是哪一种。
#
# 注入（测试用）：`COGNEVA_TABLE_CENSUS_DECLARED`（每行一个表名）、
# `COGNEVA_TABLE_CENSUS_LIVE`（同）。
set -uo pipefail

case "${1:-}" in
  ""|--key-value|--prometheus) ;;
  *) echo "usage: $0 [--key-value|--prometheus]" >&2; exit 2 ;;
esac

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
REPO="${COGNEVA_PRODUCT_REPO:-${COGNEVA_REPO:-$ROOT}}"
SHAPES="$REPO/crates/cog-storage/src/table_shapes.rs"
NS="${COGNEVA_NS:-cogneva}"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

unreadable() {
  printf 'table-census-gap reading: %s\n' "$*" >&2
  exit 3
}

if [ -n "${COGNEVA_TABLE_CENSUS_DECLARED+x}" ]; then
  printf '%s\n' "$COGNEVA_TABLE_CENSUS_DECLARED" >"$work/declared.txt"
else
  [ -f "$SHAPES" ] || unreadable "登记文件不在：$SHAPES"
  # `TABLE_CENSUS` 的每一行：`table: "名字",`。分区子表也在名单里（它们各自有一行），
  # 所以两边可以直接逐名比。
  awk '/&\[CensusRow\]/{on=1} on && /table: "/{gsub(/.*table: "|".*/, ""); print} /^\];/{if(on) exit}' \
    "$SHAPES" | sort -u >"$work/declared.txt"
fi

if [ -n "${COGNEVA_TABLE_CENSUS_LIVE+x}" ]; then
  printf '%s\n' "$COGNEVA_TABLE_CENSUS_LIVE" >"$work/live.txt"
else
  # shellcheck disable=SC2024  # 重定向落在用户自己的临时目录里，sudo 只包住 psql 那一趟
  sudo -n kubectl -n "$NS" exec postgres-0 -- psql -U cog_user -d cogneva -A -t -c \
    "select relname from pg_class c join pg_namespace n on n.oid=c.relnamespace
      where n.nspname='public' and c.relkind='r' order by 1" \
    >"$work/live.txt" 2>"$work/err" ||
    unreadable "cannot list the live tables: $(grep -v '^Defaulted container' "$work/err" | head -1)"
  sed -i '/^[[:space:]]*$/d' "$work/live.txt"
fi

sed -i '/^[[:space:]]*$/d' "$work/declared.txt"
# 两边都空 ⇒ 读不到，不是「差 0 张」：一个 0 张表的库与一次没读成的库在数上同形。
[ -s "$work/declared.txt" ] || unreadable "the declared list is empty"
[ -s "$work/live.txt" ] || unreadable "the live table list is empty"
declared="$(wc -l <"$work/declared.txt" | tr -d ' ')"
live="$(wc -l <"$work/live.txt" | tr -d ' ')"
comm -13 "$work/declared.txt" "$work/live.txt" >"$work/undeclared.txt"
comm -23 "$work/declared.txt" "$work/live.txt" >"$work/missing.txt"
undeclared="$(wc -l <"$work/undeclared.txt" | tr -d ' ')"
missing="$(wc -l <"$work/missing.txt" | tr -d ' ')"

values=$(cat <<EOF
table_census_declared $declared
table_census_live $live
table_census_undeclared $undeclared
table_census_declared_missing $missing
EOF
)

if [ "${1:-}" = "--prometheus" ]; then
  printf '%s\n' "$values" | while read -r name value; do
    printf '# HELP %s Table-registry gap against the live database (see the note in the producer header).\n' "$name"
    printf '# TYPE %s gauge\n' "$name"
    printf '%s %s\n' "$name" "$value"
  done
  while IFS= read -r table; do
    printf '# undeclared table=%s\n' "$table"
  done <"$work/undeclared.txt"
  while IFS= read -r table; do
    printf '# declared-but-absent table=%s\n' "$table"
  done <"$work/missing.txt"
else
  printf '%s\n' "$values" | tr '\n' ' '; echo
fi
exit 0
