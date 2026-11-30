#!/usr/bin/env bash
# census-keep: shapes=truncations — 只印前 printed 行是显示上限，全量留在 work/sorted 且总数另印；删掉只会让一份报告撑满终端
# reading: producer=db_size_census
# reading: series=cogneva_db_size_census_database_bytes,cogneva_db_size_census_floor_bytes,cogneva_db_size_census_growth_bytes_per_day=conditional:cogneva_db_size_census_measured,cogneva_db_size_census_growth_window_hours=conditional:cogneva_db_size_census_measured,cogneva_db_size_census_measured,cogneva_db_size_census_printed,cogneva_db_size_census_relations,cogneva_db_size_census_sample_age_seconds=conditional:cogneva_db_size_census_measured,cogneva_db_size_census_table_bytes,cogneva_db_size_census_table_growth_bytes_per_day=conditional:cogneva_db_size_census_measured,cogneva_db_size_census_tables_above_floor,cogneva_db_size_census_tables_bytes,cogneva_db_size_census_tables_omitted,cogneva_db_size_census_unexplained_bytes=conditional:cogneva_db_size_census_measured
# reading: note=持久化存储面·资源管理面：平台自己的那个库**字节被谁占着、谁在长**——整库多大、越过地板的每个表各多大、残差（整库减各表：系统目录、地板以下的表、关系文件里的空闲空间），以及两次采样之间的日增速。**不标判词**：界已经在 `disk_trend` 那条链上（到写满还有几天、到刹车线还有几天），这一格再发明一个「表超过多少 GB 就红」就是同一件事两处各说各话；而盘往下走的时候真正缺的是归因——「删东西还是扩盘」不指向原因，「哪个表在长」才指向。2026-10-27 实测整库 3.9 GB、前十六个表占 98.9%；**只有四个表读得出字节**——`cog_observability_events`／`cog_snapshots`／`gateway_llm_exchange`／`cog_metrics_samples`，各自的 cap 读 `pg_total_relation_size` 量自己那一张；其余十二个一个字节都读不出来（`cog_events` 234 MB 只印行数与年龄，当天 19:54 才补上按龄回收；`schema_entries` 217 MB 连按龄回收都没有），而 `pg_database_size` 全仓没人读过。基线**不是每拍刷新**：聚合器每分钟跑一趟，每拍覆盖基线会让间隔永远是 60 秒、速率永远落不进窗口——那会是一族写好了却从不亮的读数；间隔不到 30 分钟只读不写，超过 36 小时丢弃窗口、只重置基线。残差为负时不印：各部分加起来比整库还大，说明两次读的不是同一批字节，而印一个负的「解释不了的字节」比不印更坏。
# 持久化存储面／资源管理面：**平台自己的那个库，字节被谁占着、谁在长**。
#
# 为什么需要这一格：这条链上已经有人在盯着「盘要满了」（`disk_trend` 印到写满还有几天），
# 也有人盯着「备份还在不在」（`backup_package`），但没有人答得出**是哪个表**。于是盘往下走
# 的时候，唯一能做的动作是删东西或者扩盘——两个都不指向原因。2026-10-27 实测：整库 3.9 GB，
# 前十六个表占 98.9%（`cog_observability_events` 1683 MB、`cog_snapshots` 978 MB、
# `gateway_llm_exchange` 322 MB、`cog_events` 234 MB、`schema_entries` 217 MB、
# `cog_metrics_samples` 131 MB、`gateway_llm_usage` 86 MB）。**其中只有四个读得出字节**——
# `cog_observability_events`／`cog_snapshots`／`gateway_llm_exchange`／`cog_metrics_samples`
# 各自的 cap 会读 `pg_total_relation_size` 量自己那一张表；其余十二个一个字节都读不出来
# （`cog_events` 只印行数与年龄，今天 19:54 才补上按龄回收；`schema_entries` 连按龄回收都
# 没有），而 `pg_database_size` 全仓没人读过。没有这一格，「哪个表在长」只能靠人手进容器
# 敲 psql——那不是读数，是现场。
#
# 两件事分开量，因为它们回答不同的问题：
#   快照（这一拍有多大）  —— 「盘要满了」的时候用得上，但离开原因就不成话；
#   速率（一天长多少）    —— 泄漏的形状是「没人动它、它自己往上走」，累计值答不了这个问题。
#                            所以速率取**两次采样之间的差**，并且只在两次采样都读得出来、
#                            间隔落在合理窗口（默认 0.5～36 小时）时才印。窗口外不印速率，
#                            `sample_age_seconds` 照印——「这一拍没算速率」与「速率是 0」
#                            必须不同形。
#
# 为什么界不在这里：这里的每一格都只答「谁占着、谁在长」，不答「超了没有」。上界已经在
# `disk_trend` 那条链上定过（到写满还有几天、到刹车线还有几天），本格再发明一个「表超过
# 多少 GB 就红」，就是同一件事两处各说各话。所以**不标判词**：红了没人能动手，动手的判据
# 在那条链上。这一格给的是归因。
#
# 三个 0 不许混成一句：
#   库读不回来      ⇒ 一条序列都不印，退 3（聚合器落成 producer_unreadable）；
#   读回来了但没表  ⇒ 印真的 0（这套部署确实还没有任何表越过地板）；
#   表越小越不印    ⇒ 地板以下的不印，但数在 `relations` 与 `unexplained_bytes` 里。
#
# 系列：
#   cogneva_db_size_census_measured             这一拍有没有读到（1＝读到了）
#   cogneva_db_size_census_database_bytes       整库大小（`pg_database_size`）
#   cogneva_db_size_census_table_bytes{table=…} 越过地板的每个表（含索引与 TOAST）
#   cogneva_db_size_census_tables_bytes         越过地板的表加起来多少（与上一格对得上）
#   cogneva_db_size_census_unexplained_bytes    整库减去「越过地板的表」的残差：系统目录、
#                                               地板以下的表、关系文件里的空闲空间都在这里。
#                                               它是残差，**不是**「还剩多少可用」
#   cogneva_db_size_census_relations            库里的基表个数（全部，不分大小）
#   cogneva_db_size_census_tables_above_floor   越过地板的表个数
#   cogneva_db_size_census_tables_omitted       越过地板、但超出打印上限没印出来的表个数
#   cogneva_db_size_census_floor_bytes          这一拍的地板（多少字节以下的表不单独印）
#   cogneva_db_size_census_printed              印出来的表行数
#   cogneva_db_size_census_sample_age_seconds   上一次采样的年龄（还没有基线时不印）
#   cogneva_db_size_census_growth_window_hours  上一次采样到这一拍隔了几小时
#   cogneva_db_size_census_growth_bytes_per_day 整库在这一段的日增速（负值＝在缩小）
#   cogneva_db_size_census_table_growth_bytes_per_day{table=…}
#                                               每个表在这一段的日增速
#                                               （后三格只在窗口内印，见上）
#
# 用法：
#   bash scripts/host/cogneva-db-size-census-reading.sh                 # key=value
#   bash scripts/host/cogneva-db-size-census-reading.sh --prometheus    # 文本暴露格式
# 退出码：0 读到 / 2 用法不对 / 3 读不到。
#
# 环境：
#   COGNEVA_NS                     命名空间，默认 cogneva
#   COGNEVA_KUBECTL / COGNEVA_KUBECTL_SUDO
#   COGNEVA_DB_SIZE_CENSUS_FLOOR_BYTES  地板，默认 16777216（16 MiB）
#   COGNEVA_DB_SIZE_CENSUS_MAX_TABLES   打印上限，默认 40（按大小降序取前 N）
#   COGNEVA_DB_SIZE_CENSUS_STATE        基线文件，默认 ~/.local/state/cogneva/db-size-census.tsv
#   COGNEVA_DB_SIZE_CENSUS_MIN_WINDOW_SECONDS  算速率的最小间隔，默认 1800
#   COGNEVA_DB_SIZE_CENSUS_MAX_WINDOW_SECONDS  算速率的最大间隔，默认 129600（36 小时）
#
# 注入（只替掉「从哪儿读」，不替掉任何一条判据）：
#   COGNEVA_DB_SIZE_CENSUS_ROWS   psql 的原始输出，一行三列 `tag|name|bytes`，
#                                 tag 取 database／relations／sized／sized_bytes／table
set -uo pipefail

case "${1:-}" in
  ""|--key-value|--prometheus) ;;
  *)
    echo "usage: $0 [--key-value|--prometheus]" >&2
    exit 2
    ;;
esac
mode="${1:---key-value}"

NS="${COGNEVA_NS:-cogneva}"
kubectl_bin="${COGNEVA_KUBECTL:-kubectl}"
floor="${COGNEVA_DB_SIZE_CENSUS_FLOOR_BYTES:-16777216}"
max_tables="${COGNEVA_DB_SIZE_CENSUS_MAX_TABLES:-40}"
min_window="${COGNEVA_DB_SIZE_CENSUS_MIN_WINDOW_SECONDS:-1800}"
max_window="${COGNEVA_DB_SIZE_CENSUS_MAX_WINDOW_SECONDS:-129600}"
state="${COGNEVA_DB_SIZE_CENSUS_STATE:-${XDG_STATE_HOME:-$HOME/.local/state}/cogneva/db-size-census.tsv}"

case "$floor" in ''|*[!0-9]*) echo "floor must be an integer" >&2; exit 2 ;; esac
case "$max_tables" in ''|*[!0-9]*) echo "max_tables must be an integer" >&2; exit 2 ;; esac

kubectl_sudo="${COGNEVA_KUBECTL_SUDO:-}"
if [ -z "$kubectl_sudo" ]; then
  if sudo -n true 2>/dev/null; then kubectl_sudo=1; else kubectl_sudo=0; fi
fi
kube() {
  if [ "$kubectl_sudo" = 1 ]; then sudo -n "$kubectl_bin" "$@"; else "$kubectl_bin" "$@"; fi
}

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

unreadable() {
  printf 'db-size census: %s\n' "$*" >&2
  exit 3
}

# 一条语句取全部格子：同一次快照，各表的大小与整库大小才互相对得上（分几条查会让
# 「各表之和不等于整库」来自两个瞬间，残差就不再是残差）。
#
# 只数 `relkind in ('r','p')` 且 `not relispartition`：分区子表各自有大小，把它们与分区
# 父表一起数，同一批字节会被算两遍；父表的 `pg_total_relation_size` 已经把子树加进去了。
# 系统目录（`pg_catalog`）与 `information_schema` 不单独成行——它们落在残差里。
read_rows() {
  if [ -n "${COGNEVA_DB_SIZE_CENSUS_ROWS+x}" ]; then
    printf '%s\n' "$COGNEVA_DB_SIZE_CENSUS_ROWS"
    return 0
  fi
  local sql="
    with base as (
      select c.relname as name, pg_total_relation_size(c.oid) as bytes
        from pg_class c
        join pg_namespace n on n.oid = c.relnamespace
       where c.relkind in ('r','p')
         and not c.relispartition
         and n.nspname not in ('pg_catalog','information_schema')
    ), sized as (
      select name, bytes from base where bytes >= $floor
    )
    select 'database', '', pg_database_size(current_database())::text
    union all select 'relations', '', (select count(*)::text from base)
    union all select 'sized', '', (select count(*)::text from sized)
    union all select 'sized_bytes', '', (select coalesce(sum(bytes),0)::text from sized)
    union all select 'table', name, bytes::text from sized
    order by 1, 3 desc;"
  # 凭据用容器内的环境变量取，不写死在命令行上：进程表是全局可读的。
  kube -n "$NS" exec postgres-0 -c postgres -- \
    sh -c 'psql -U "$POSTGRES_USER" -d "${POSTGRES_DB:-cogneva}" -A -F"|" -t -c "$1"' \
    sh "$sql" 2>"$work/err"
}

if ! raw="$(read_rows)"; then
  unreadable "$(head -1 "$work/err" 2>/dev/null || echo 'psql failed')"
fi
[ -n "$(printf '%s' "$raw" | tr -d '[:space:]')" ] || unreadable "the query returned nothing at all"

database=""; relations=""; sized=""; sized_bytes=""
: >"$work/tables"
while IFS='|' read -r tag name bytes; do
  [ -n "${tag:-}" ] || continue
  case "${bytes:-}" in
    ''|*[!0-9]*) unreadable "the query answered '${tag}|${name:-}|${bytes:-}', which is not three fields with a byte count" ;;
  esac
  case "$tag" in
    database)    [ -z "$database" ] || unreadable "two database rows"; database="$bytes" ;;
    relations)   [ -z "$relations" ] || unreadable "two relations rows"; relations="$bytes" ;;
    sized)       [ -z "$sized" ] || unreadable "two sized rows"; sized="$bytes" ;;
    sized_bytes) [ -z "$sized_bytes" ] || unreadable "two sized_bytes rows"; sized_bytes="$bytes" ;;
    table)
      [ -n "${name:-}" ] || unreadable "a table row with no name"
      printf '%s\t%s\n' "$bytes" "$name" >>"$work/tables"
      ;;
    *) unreadable "unknown row tag '${tag}'" ;;
  esac
done <<EOF
$raw
EOF

for required in database relations sized sized_bytes; do
  eval "[ -n \"\$$required\" ]" || unreadable "the query did not answer '$required'"
done

# 按大小降序；打印上限之外的只计数不印（最大的那些一定在）。
sort -rn -k1,1 "$work/tables" >"$work/sorted"
total_tables="$(wc -l <"$work/sorted" | tr -d ' ')"
printed="$total_tables"
[ "$printed" -le "$max_tables" ] || printed="$max_tables"
omitted=$((total_tables - printed))
head -n "$printed" "$work/sorted" >"$work/print"

# 残差：整库减去越过地板的表。负数说明两次读的不是同一批字节（并发写、表被删），
# 这一拍就不印残差——印一个负的「解释不了的字节」比不印更坏。
unexplained=$((database - sized_bytes))
explained=1
[ "$unexplained" -ge 0 ] || explained=0

# 速率：基线存在、且两次采样之间的间隔落在窗口内才算。窗口外不印速率，但采样年龄照印——
# 「这一拍没算速率」与「这一拍速率是 0」必须长得不一样。
#
# 基线**不是每拍都刷新**：聚合器每分钟跑一次，若每次都用这一拍覆盖基线，间隔永远是 60 秒，
# 永远落不进窗口，速率就一格也印不出来——那会是一格「写好了、从来不亮」的读数。所以基线
# 只在没有基线、或间隔已经够长（≥ min_window）时才推进；refresh=0 表示这一拍只读不写。
now="$(date +%s)"
sample_age=""; window_hours=""; db_rate=""; refresh=1
: >"$work/rates"
if [ -r "$state" ]; then
  prev_ts="$(sed -n '1s/^# *//p' "$state" 2>/dev/null | awk '{ print $1 }')"
  case "${prev_ts:-}" in
    ''|*[!0-9]*) prev_ts="" ;;
  esac
  if [ -n "$prev_ts" ] && [ "$prev_ts" -le "$now" ]; then
    age=$((now - prev_ts))
    sample_age="$age"
    if [ "$age" -lt "$min_window" ]; then
      refresh=0
    elif [ "$age" -le "$max_window" ]; then
      days="$(awk -v s="$age" 'BEGIN { printf "%.9f", s / 86400 }')"
      window_hours="$(awk -v s="$age" 'BEGIN { printf "%.2f", s / 3600 }')"
      prev_db="$(sed -n '1s/^# *[0-9]* *//p' "$state" 2>/dev/null)"
      case "${prev_db:-}" in ''|*[!0-9]*) prev_db="" ;; esac
      if [ -n "$prev_db" ]; then
        db_rate="$(awk -v a="$database" -v b="$prev_db" -v d="$days" \
          'BEGIN { printf "%.1f", (a - b) / d }')"
      fi
      # 逐表：两边都在的才算；新表没有增速（它没有上一拍），消失的表也不印。
      awk -F'\t' -v days="$days" '
        NR == FNR { if ($0 !~ /^#/ && NF >= 3) prev[$3] = $2; next }
        NF >= 2 && ($2 in prev) {
          printf "%.1f\t%s\n", ($1 - prev[$2]) / days, $2
        }' "$state" "$work/sorted" >"$work/rates"
    fi
  fi
fi

# 写下这一拍的基线。原子替换：读它的人（下一拍）永远看到一整份，看不到写了一半的。
if [ "$refresh" = 1 ]; then
  mkdir -p "$(dirname "$state")" 2>/dev/null
  {
    printf '# %s %s\n' "$now" "$database"
    while IFS=$'\t' read -r bytes name; do
      printf 'table\t%s\t%s\n' "$bytes" "$name"
    done <"$work/sorted"
  } >"$work/state.new" 2>/dev/null &&
    mv -f "$work/state.new" "$state" 2>/dev/null || true
fi

# 标签值按文本暴露格式转义：表名里真能出现反斜杠与双引号（`create table "a""b"`），
# 不转义的话那一行不是「表名怪」，而是整条抓取解析失败——一个名字会把所有面打哑。
label_escape() { printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g'; }

if [ "$mode" = "--prometheus" ]; then
  {
    printf 'cogneva_db_size_census_database_bytes %s\n' "$database"
    while IFS=$'\t' read -r bytes name; do
      printf 'cogneva_db_size_census_table_bytes{table="%s"} %s\n' "$(label_escape "$name")" "$bytes"
    done <"$work/print"
    printf 'cogneva_db_size_census_tables_bytes %s\n' "$sized_bytes"
    [ "$explained" = 1 ] &&
      printf 'cogneva_db_size_census_unexplained_bytes %s\n' "$unexplained"
    printf 'cogneva_db_size_census_relations %s\n' "$relations"
    printf 'cogneva_db_size_census_tables_above_floor %s\n' "$sized"
    printf 'cogneva_db_size_census_tables_omitted %s\n' "$omitted"
    printf 'cogneva_db_size_census_printed %s\n' "$printed"
    printf 'cogneva_db_size_census_floor_bytes %s\n' "$floor"
    [ -n "$sample_age" ] &&
      printf 'cogneva_db_size_census_sample_age_seconds %s\n' "$sample_age"
    if [ -n "$window_hours" ]; then
      printf 'cogneva_db_size_census_growth_window_hours %s\n' "$window_hours"
      [ -n "$db_rate" ] &&
        printf 'cogneva_db_size_census_growth_bytes_per_day %s\n' "$db_rate"
      while IFS=$'\t' read -r rate name; do
        printf 'cogneva_db_size_census_table_growth_bytes_per_day{table="%s"} %s\n' \
          "$(label_escape "$name")" "$rate"
      done <"$work/rates"
    fi
    printf 'cogneva_db_size_census_measured 1\n'
  }
  exit 0
fi

human() { # $1 = bytes
  awk -v b="$1" 'BEGIN {
    split("B KiB MiB GiB TiB", unit, " ");
    i = 1;
    while (b >= 1024 && i < 5) { b /= 1024; i++ }
    if (i == 1) printf "%d %s", b, unit[i]; else printf "%.1f %s", b, unit[i]
  }'
}
share() { # $1 = part, $2 = whole
  if [ "${2:-0}" -eq 0 ]; then echo "n/a"; else
    awk -v a="$1" -v b="$2" 'BEGIN { printf "%.1f%%", (a / b) * 100 }'
  fi
}
signed_human() { # $1 = 有符号字节数
  if awk -v r="$1" 'BEGIN { exit !(r < 0) }'; then
    printf -- '-%s' "$(human "$(awk -v r="$1" 'BEGIN { printf "%d", -r }')")"
  else
    printf '+%s' "$(human "$(awk -v r="$1" 'BEGIN { printf "%d", r }')")"
  fi
}

printf 'db size census: database=%s (%s)\n' "$database" "$(human "$database")"
printf '  relations=%s tables_above_floor=%s printed=%s omitted=%s floor=%s\n' \
  "$relations" "$sized" "$printed" "$omitted" "$(human "$floor")"
if [ "$explained" = 1 ]; then
  printf '  unexplained_bytes=%s (%s, %s)\n' "$unexplained" \
    "$(human "$unexplained")" "$(share "$unexplained" "$database")"
else
  printf '  unexplained_bytes=n/a (the parts added up to more than the whole)\n'
fi
printf '  tables_bytes=%s (%s)\n' "$sized_bytes" "$(share "$sized_bytes" "$database")"
if [ -n "$sample_age" ]; then
  printf '  sample_age_seconds=%s\n' "$sample_age"
else
  printf '  sample_age_seconds=n/a (no baseline yet)\n'
fi
if [ -n "$window_hours" ]; then
  printf '  growth_window_hours=%s\n' "$window_hours"
  [ -n "$db_rate" ] && printf '  growth_bytes_per_day=%s (%s/day)\n' "$db_rate" \
    "$(signed_human "$db_rate")"
else
  printf '  growth_window_hours=n/a (no usable baseline window)\n'
fi
while IFS=$'\t' read -r bytes name; do
  rate="$(awk -F'\t' -v n="$name" '$2 == n { print $1; exit }' "$work/rates")"
  if [ -n "$rate" ]; then
    printf '  table_bytes{table=%s}=%s (%s, %s/day, %s)\n' "$name" "$bytes" \
      "$(human "$bytes")" "$(signed_human "$rate")" "$(share "$bytes" "$database")"
  else
    printf '  table_bytes{table=%s}=%s (%s, %s)\n' "$name" "$bytes" \
      "$(human "$bytes")" "$(share "$bytes" "$database")"
  fi
done <"$work/print"
exit 0
