#!/usr/bin/env bash
# 库大小普查（`scripts/host/cogneva-db-size-census-reading.sh`）的定向测试。
#
# 这一格量的是「平台自己的库，字节被谁占着、谁在长」。它要发现的形状是：盘在往下走，
# 而读数答不出是哪个表——2026-10-27 实测整库 3.3 GB，前七个表占 3.1 GB，其中三个表
# 一个字节都读不出来，全仓也没有任何一处生产者读过 `pg_total_relation_size`。
#
# 测试钉住的几件事，每一条都是这份读数写错时的样子：
#   - 半张表照印 ⇒ 缺一格就退 3，一个数都不许印；
#   - 差两个数就印成负的「解释不了的字节」⇒ 残差为负时不印，那说明两次读的不是同一批字节；
#   - 基线每拍都刷新 ⇒ 间隔永远 60 秒、速率永远印不出来（写了却从不亮的读数）；
#   - 「没有基线」印成 0 速率 ⇒ 速率与「没算」必须不同形；
#   - 分区子表与父表一起数 ⇒ 同一批字节算两遍。
# 夹具全部走注入：这份生产者只做「读一段行、印出来、记一份基线」，判它不需要真集群。
set -uo pipefail
unset GIT_INDEX_FILE COGNEVA_COMMIT_INDEX

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PRODUCER="$HERE/cogneva-db-size-census-reading.sh"
pass=0
fail=0
ok() { printf 'ok    %s\n' "$1"; pass=$((pass + 1)); }
no() { printf 'FAIL  %s\n' "$1"; [ -n "${2:-}" ] && printf '        %s\n' "$2"; fail=$((fail + 1)); }
ck() { if [ "$2" = "$3" ]; then ok "$1"; else no "$1" "expected [$3] got [$2]"; fi; }
ck_has() { if grep -qF -- "$3" < <(printf '%s\n' "$2"); then ok "$1"; else no "$1" "missing [$3] in [$2]"; fi; }
ck_not() { if grep -qF -- "$3" < <(printf '%s\n' "$2"); then no "$1" "unexpected [$3] in [$2]"; else ok "$1"; fi; }
ck_rc() { if [ "$2" = "$3" ]; then ok "$1"; else no "$1" "exit $2, expected $3"; fi; }

STATE_DIR="$(mktemp -d)"
trap 'rm -rf "$STATE_DIR"' EXIT
STATE="$STATE_DIR/census.tsv"

# 今天的样子：3.2 GiB 的库，两个大表吃掉 76.9%。
ROWS='database||3489660928
relations||120
sized||2
sized_bytes||2684354560
table|cog_observability_events|1682964480
table|cog_snapshots|978321408'

run() { # $1=注入行 其余=额外 env 赋值
  local rows="$1"; shift
  env COGNEVA_DB_SIZE_CENSUS_ROWS="$rows" COGNEVA_DB_SIZE_CENSUS_STATE="$STATE" "$@" \
    bash "$PRODUCER" 2>/dev/null
}
run_prom() { # $1=注入行；始终走 --prometheus
  env COGNEVA_DB_SIZE_CENSUS_ROWS="$1" COGNEVA_DB_SIZE_CENSUS_STATE="$STATE" \
    bash "$PRODUCER" --prometheus 2>/dev/null
}

# 1. 今天的样子。
rm -f "$STATE"
out="$(run "$ROWS")"; rc=$?
ck_rc "读得到 ⇒ 退 0" "$rc" 0
ck_has "整库大小" "$out" "database=3489660928"
ck_has "整库换算成人读的单位" "$out" "3.2 GiB"
ck_has "基表个数" "$out" "relations=120"
ck_has "越过地板的表个数" "$out" "tables_above_floor=2"
ck_has "残差" "$out" "unexplained_bytes=805306368"
ck_has "占比跟着数一起给" "$out" "76.9%"
ck_has "逐表一行" "$out" "table_bytes{table=cog_observability_events}=1682964480"
ck_has "没有基线时说没有，不印 0" "$out" "sample_age_seconds=n/a"

# 2. Prometheus 模式：族名、标签、measured。
out="$(run_prom "$ROWS")"
ck_has "整库序列" "$out" "cogneva_db_size_census_database_bytes 3489660928"
ck_has "逐表序列带 table 标签" "$out" 'cogneva_db_size_census_table_bytes{table="cog_snapshots"} 978321408'
ck_has "合计序列" "$out" "cogneva_db_size_census_tables_bytes 2684354560"
ck_has "残差序列" "$out" "cogneva_db_size_census_unexplained_bytes 805306368"
ck_has "地板自己也是一格" "$out" "cogneva_db_size_census_floor_bytes 16777216"
ck_has "读到了" "$out" "cogneva_db_size_census_measured 1"
ck_not "没有基线时不印速率" "$out" "growth_bytes_per_day"

# 3. 空库是一个答案：越过地板的表 0 个，照印 0，退 0。
out="$(env COGNEVA_DB_SIZE_CENSUS_ROWS='database||8192
relations||0
sized||0
sized_bytes||0' COGNEVA_DB_SIZE_CENSUS_STATE="$STATE_DIR/empty.tsv" bash "$PRODUCER" --prometheus 2>/dev/null)"
rc=$?
ck_rc "空库 ⇒ 退 0" "$rc" 0
ck_has "空库照印 0" "$out" "cogneva_db_size_census_tables_above_floor 0"
ck_not "空库不印任何表行" "$out" "table_bytes{"

# 4. 打印上限：越过地板的比印出来的多，差额要单独成格。
out="$(env COGNEVA_DB_SIZE_CENSUS_ROWS="$ROWS
table|cog_events|234881024" COGNEVA_DB_SIZE_CENSUS_MAX_TABLES=2 \
  COGNEVA_DB_SIZE_CENSUS_STATE="$STATE_DIR/cap.tsv" bash "$PRODUCER" --prometheus 2>/dev/null)"
ck_has "印出来的表行数" "$out" "cogneva_db_size_census_printed 2"
ck_has "没印出来的表数" "$out" "cogneva_db_size_census_tables_omitted 1"
ck_not "上限外的不印" "$out" 'table="cog_events"'

# 5. 缺一行 ⇒ 读不到（3），一个数都不许印：半张表拼出来的数比没有数更坏。
out="$(env COGNEVA_DB_SIZE_CENSUS_ROWS='relations||120
sized||0
sized_bytes||0' COGNEVA_DB_SIZE_CENSUS_STATE="$STATE_DIR/bad.tsv" bash "$PRODUCER" 2>/dev/null)"; rc=$?
ck_rc "缺 database 行 ⇒ 退 3" "$rc" 3
ck_not "读不到时不印任何一格" "$out" "database="

# 6. 同一行来两次同样是读不到：两个整库大小，取哪个都是猜。
env COGNEVA_DB_SIZE_CENSUS_ROWS='database||1
database||2
relations||0
sized||0
sized_bytes||0' COGNEVA_DB_SIZE_CENSUS_STATE="$STATE_DIR/dup.tsv" bash "$PRODUCER" >/dev/null 2>&1
ck_rc "重复的整库行 ⇒ 退 3" "$?" 3

# 7. 非数字 ⇒ 读不到，不许把 psql 的报错行当成一个数印出去。
env COGNEVA_DB_SIZE_CENSUS_ROWS='ERROR: relation "pg_class" does not exist' \
  COGNEVA_DB_SIZE_CENSUS_STATE="$STATE_DIR/err.tsv" bash "$PRODUCER" --prometheus >/dev/null 2>&1
ck_rc "报错行 ⇒ 退 3" "$?" 3

# 8. 完全空的输出也是读不到，不是「零个表」。
env COGNEVA_DB_SIZE_CENSUS_ROWS='' COGNEVA_DB_SIZE_CENSUS_STATE="$STATE_DIR/e.tsv" \
  bash "$PRODUCER" >/dev/null 2>&1
ck_rc "空输出 ⇒ 退 3" "$?" 3

# 9. 未知标签不是已知的几个格子之一：宁可读不到，也不许猜它是什么。
env COGNEVA_DB_SIZE_CENSUS_ROWS='database||1
relations||0
sized||0
sized_bytes||0
wal|pg_wal|4096' COGNEVA_DB_SIZE_CENSUS_STATE="$STATE_DIR/t.tsv" bash "$PRODUCER" >/dev/null 2>&1
ck_rc "不认识的标签 ⇒ 退 3" "$?" 3

# 10. 用法不对是 2，不是 1 也不是 3。
bash "$PRODUCER" --nonsense >/dev/null 2>&1
ck_rc "未知参数 ⇒ 2" "$?" 2

# 11. 残差为负时不印：各部分加起来比整库还大，说明两次读的不是同一批字节，不是一个负数。
out="$(env COGNEVA_DB_SIZE_CENSUS_ROWS='database||1000
relations||1
sized||1
sized_bytes||2000
table|big|2000' COGNEVA_DB_SIZE_CENSUS_STATE="$STATE_DIR/neg.tsv" \
  bash "$PRODUCER" --prometheus 2>/dev/null)"; rc=$?
ck_rc "残差为负仍然读到了" "$rc" 0
ck_not "残差为负时不印" "$out" "unexplained_bytes"
out="$(env COGNEVA_DB_SIZE_CENSUS_ROWS='database||1000
relations||1
sized||1
sized_bytes||2000
table|big|2000' COGNEVA_DB_SIZE_CENSUS_STATE="$STATE_DIR/neg2.tsv" bash "$PRODUCER" 2>/dev/null)"
ck_has "人读的那版同样说 n/a" "$out" "unexplained_bytes=n/a"

# 12. 基线太新时不推进、也不算速率：否则聚合器每分钟一趟，间隔永远是 60 秒，
#     速率那一族写好了却一格也印不出来。
now="$(date +%s)"
printf '# %s %s\n' "$now" 3000000000 >"$STATE_DIR/young.tsv"
printf 'table\t1500000000\tcog_observability_events\n' >>"$STATE_DIR/young.tsv"
out="$(env COGNEVA_DB_SIZE_CENSUS_ROWS="$ROWS" COGNEVA_DB_SIZE_CENSUS_STATE="$STATE_DIR/young.tsv" \
  bash "$PRODUCER" --prometheus 2>/dev/null)"
ck_has "太新的基线仍然报出年龄" "$out" "cogneva_db_size_census_sample_age_seconds"
ck_not "太新时不算速率" "$out" "growth_bytes_per_day"
ck "太新时基线不动" "$(head -1 "$STATE_DIR/young.tsv" | awk '{print $2}')" "$now"

# 13. 基线够老时算速率，并把基线推进到这一拍。
old=$((now - 7200))
printf '# %s %s\n' "$old" 3400000000 >"$STATE_DIR/old.tsv"
printf 'table\t1600000000\tcog_observability_events\n' >>"$STATE_DIR/old.tsv"
printf 'table\t1000000000\tcog_snapshots\n' >>"$STATE_DIR/old.tsv"
printf 'table\t5000000\tgone_table\n' >>"$STATE_DIR/old.tsv"
out="$(env COGNEVA_DB_SIZE_CENSUS_ROWS="$ROWS" COGNEVA_DB_SIZE_CENSUS_STATE="$STATE_DIR/old.tsv" \
  bash "$PRODUCER" --prometheus 2>/dev/null)"
ck_has "整库日增速" "$out" 'cogneva_db_size_census_growth_bytes_per_day'
ck_has "逐表日增速" "$out" 'cogneva_db_size_census_table_growth_bytes_per_day{table="cog_observability_events"}'
ck_has "窗口也是读数" "$out" "cogneva_db_size_census_growth_window_hours 2.00"
ck_not "消失的表没有增速" "$out" 'table_growth_bytes_per_day{table="gone_table"}'
ck "算完就把基线推进到这一拍" \
  "$(head -1 "$STATE_DIR/old.tsv" | awk '{print ($2 > '"$old"') ? "advanced" : "stuck"}')" "advanced"
ck_has "新基线里记着整库大小" "$(cat "$STATE_DIR/old.tsv")" "3489660928"

# 14. 窗口太老（超过上限）时不算速率、只重置基线：拿一场早就结束的窗口去算日增速，
#     得到的是一个谁也不认的数。
stale=$((now - 60 * 86400))
printf '# %s %s\n' "$stale" 3400000000 >"$STATE_DIR/stale.tsv"
out="$(env COGNEVA_DB_SIZE_CENSUS_ROWS="$ROWS" COGNEVA_DB_SIZE_CENSUS_STATE="$STATE_DIR/stale.tsv" \
  bash "$PRODUCER" --prometheus 2>/dev/null)"
ck_not "隔了 60 天不算速率" "$out" "growth_bytes_per_day"
ck "隔了 60 天仍重置基线" \
  "$(head -1 "$STATE_DIR/stale.tsv" | awk '{print ($2 > '"$stale"') ? "advanced" : "stuck"}')" "advanced"

# 15. 表名里的反斜杠与双引号要转义。表名确实可以带引号（`create table "a""b"`），不转义
#     的后果不是「这个表名怪」，而是整条抓取解析失败——一个名字把所有面一起打哑。
out="$(env COGNEVA_DB_SIZE_CENSUS_ROWS='database||100
relations||1
sized||1
sized_bytes||90
table|a"b\c|90' COGNEVA_DB_SIZE_CENSUS_STATE="$STATE_DIR/esc.tsv" \
  bash "$PRODUCER" --prometheus 2>/dev/null)"
ck_has "标签值转义" "$out" 'table="a\"b\\c"} 90'

# 16. 语句的形状：分区子表与父表一起数，同一批字节会被算两遍；系统目录不该单独成行。
#
# 这一格不是形式主义：上面 1–14 全部走注入，替掉了「从哪儿读」，于是它们**看不见
# 查询本身写错了**。这一格直接判语句的文本形状，粗，但它红的时候正对应「有人照着
# 想象的 pg_catalog 重写了这条查询」。
prod="$(cat "$PRODUCER")"
ck_has "读整库大小" "$prod" "pg_database_size(current_database())"
ck_has "读表大小" "$prod" "pg_total_relation_size(c.oid)"
ck_has "排除分区子表" "$prod" "not c.relispartition"
ck_has "只数基表与分区父表" "$prod" "c.relkind in ('r','p')"
ck_has "排除系统目录" "$prod" "n.nspname not in ('pg_catalog','information_schema')"

printf '\ncogneva-db-size-census-reading.test: %d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
