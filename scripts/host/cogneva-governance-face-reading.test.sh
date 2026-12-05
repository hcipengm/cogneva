#!/usr/bin/env bash
# principle: feedback_a_shape_gate_that_pins_the_column_count_turns_every_new_column_into_a_violation
# principle: feedback_a_criterion_that_pins_the_current_shape_reds_on_the_next_legitimate_extension
# principle: feedback_a_cell_that_only_travels_in_stdout_is_read_by_nobody
# principle: feedback_a_cell_that_answers_who_must_not_name_scrape_coordinates
# principle: feedback_a_reason_that_repeats_every_beat_needs_an_age_or_it_becomes_wallpaper
# principle: feedback_a_state_that_never_changes_reads_like_one_that_just_changed_so_duration_needs_the_samples
# principle: feedback_an_instant_query_hands_back_the_query_clock_not_the_sample_time
# principle: feedback_an_observer_that_rewrites_the_state_file_resets_the_count_it_reads
# principle: feedback_an_instant_probe_must_measure_the_same_failure_with_the_window_removed
# principle: feedback_two_publishers_of_one_gauge_are_two_instants_not_two_opinions
# principle: feedback_a_threshold_on_a_cycling_quantity_needs_a_duration
# principle: feedback_a_duration_reading_must_say_exact_lower_bound_or_unreadable
# 面漂移主机读面的判据。夹具造假的 `kubectl`，把它当 Prometheus 代理原样吐一份
# 查询结果；被测脚本整条跑，不碰集群。
#
# 钉住六格，每一格都是「把没量到读成绿」的一种形状：
#   1. 两个发布者给出同一个判词 ⇒ 去重后照常判；
#   2. 红档判词 ⇒ 退出码 1，且红计数是 1 不是 2（去重不能把一面数成两面）；
#   3. 一条序列都没有 ⇒ unread、退出码 3，绝不印 ok；
#   4. 样本过期 ⇒ 该面 unread、退出码 3，且印出已过期多少秒；
#   5. 同一面两个抓取端点：同一秒取到不同判词 ⇒ publisher_conflict、红；隔了几秒
#      取到不同判词 ⇒ 取最新那份（真实的翻面不是红）。**条数不是发布者数**——
#      这个指标不带发布者身份标签，两条只是两个 Pod 各渲染一份；
#   6. 判词不在闭集 ⇒ unrecognized_state、红。
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SCRIPT="$HERE/cogneva-governance-face-reading.sh"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
FIX="$tmp/fix"
mkdir -p "$FIX/bin"
# 面主表的夹具，默认空：只在专测 `first_reading` 那一格时才写行。
: >"$FIX/faces.tsv"
# 库投影的夹具，默认空。`owner_unit=` 这一格读的是它（被判词评估的那条记录），
# 名册文件的值另印 `roster_owner=`——两份账不一致时两列都出现。
: >"$FIX/graph-faces.tsv"
# 判据表（面 → 失败的 expr）同样默认空：空表＝每一面都印 `-`（还没人写判据）。
: >"$FIX/criteria.tsv"

pass=0
fail=0
report() { # 实际 期望 说明
  if [ "$1" = "$2" ]; then
    printf 'ok    %s\n' "$3"; pass=$((pass + 1))
  else
    printf 'FAIL  %s\n        want %s\n        got  %s\n' "$3" "$2" "$1"; fail=$((fail + 1))
  fi
}

# 假 kubectl：面自己的查询原样吐 `result.json`；对 `query=<读数名>` 的额外查询，
# 有同名夹具就吐它，没有就吐一个空结果——**不能**回落到 `result.json`，那会把面序列
# 当成读数，让「读不到」伪装成「读到了个值」。
cat >"$FIX/bin/kubectl" <<EOF
#!/usr/bin/env bash
for arg in "\$@"; do
  case "\$arg" in
    *query_range*)
      # 持续时长的区间查询。`range-unread` 是「取不回来」，与「取回来了、没有样点」
      # 必须分开：前者是没量到，后者是量到了个空。
      if [ -f "$FIX/range-unread" ]; then exit 1; fi
      # 判据 hold 多久的区间查询按 probe 名取夹具（`hold-<probe>.json`）：同一次跑里
      # 有两条区间查询（面主停机的、判据 hold 的），共用一个 range.json 会让一条的
      # 样点替另一条作答。没有专用夹具时回落到 range.json，既有各格不受影响。
      hname="\${arg#*query_range?query=}"
      hname="\$(python3 -I -c 'import sys, urllib.parse
print(urllib.parse.unquote(sys.argv[1].split("&")[0]))' "\$hname")"
      # 只记判据 hold 的那几次：面主停机的区间查询每拍都发，混进来就数不清
      # 「判据不成立时有没有白花一次查询」。
      case "\$hname" in
        timestamp\(*) : ;;
        *) printf '%s\n' "\$hname" >>"$FIX/range.log" ;;
      esac
      if [ -f "$FIX/hold-\$hname.json" ]; then cat "$FIX/hold-\$hname.json"
      elif [ -f "$FIX/range.json" ]; then cat "$FIX/range.json"
      else printf '{"status":"success","data":{"resultType":"matrix","result":[]}}\n'; fi
      exit 0 ;;
    *query=timestamp\(*)
      # `empty-once`：这一次面查询吐空集并清掉标记。用来证明空集会被重取一次——
      # 没有重取，一拍的抖动就会丢一整拍的读数。
      if [ -f "$FIX/empty-once" ]; then
        rm -f "$FIX/empty-once"
        printf '{"status":"success","data":{"resultType":"vector","result":[]}}\n'
      else cat "$FIX/result.json"; fi
      exit 0 ;;
    *query=*)
      name="\${arg##*query=}"
      # 查询串是 URL 编码的，夹具按解码后的形状取。裸名字（本来就是这样的夹具键）
      # 编不编码都一样，所以既有各格不受影响。
      name="\$(python3 -I -c 'import sys, urllib.parse
print(urllib.parse.unquote(sys.argv[1]))' "\$name")"
      printf '%s\n' "\$name" >>"$FIX/queries.log"
      case "\$name" in
        timestamp\(last_over_time\(*)
          # 「最后一次样点是几点」：两种瞬时查法与 presence 都空之后才发。夹具按内层的
          # 名字取（裸名，或 readout 那一格（"<名字>"）里的读数值），没有夹具就是「窗口内没样点」。
          inner="\$(printf '%s' "\$name" | sed -n 's/^timestamp(last_over_time(\\([^[]*\\)\\[[^]]*\\]))\$/\\1/p')"
          label="\$(printf '%s' "\$inner" | sed -n 's/.*readout="\\([^"]*\\)".*/\\1/p')"
          key="\${label:-\$inner}"
          printf '%s\n' "\$name" >>"$FIX/lastsample.log"
          if [ -f "$FIX/lastsample-\$key.json" ]; then cat "$FIX/lastsample-\$key.json"
          else printf '{"status":"success","data":{"resultType":"vector","result":[]}}\n'; fi
          exit 0 ;;
        count_over_time\(*)
          # 「最近这一段有过样点吗」：两种瞬时查法都空之后才发。夹具按内层的名字取
          # （裸名，或 readout 那一格（"<名字>"）里的读数值），没有夹具就是「没有样点」。
          inner="\$(printf '%s' "\$name" | sed -n 's/^count_over_time(\\(.*\\)\\[[^]]*\\])\$/\\1/p')"
          label="\$(printf '%s' "\$inner" | sed -n 's/.*readout="\\([^"]*\\)".*/\\1/p')"
          key="\${label:-\$inner}"
          printf '%s\n' "\$name" >>"$FIX/presence.log"
          if [ -f "$FIX/presence-\$key.json" ]; then cat "$FIX/presence-\$key.json"
          else printf '{"status":"success","data":{"resultType":"vector","result":[]}}\n'; fi
          exit 0 ;;
        '{readout="'*)
          # 标签查法：名字是读数名（faces.tsv 第 10 列），不是指标名。夹具也按这个名字取。
          label="\$(printf '%s' "\$name" | sed -n 's/.*readout="\([^"]*\)".*/\1/p')"
          if [ -f "$FIX/label-\$label.json" ]; then cat "$FIX/label-\$label.json"
          else printf '{"status":"success","data":{"resultType":"vector","result":[]}}\n'; fi
          exit 0 ;;
      esac
      if [ -f "$FIX/criterion-\$name.json" ]; then
        cat "$FIX/criterion-\$name.json"
      elif [ -f "$FIX/unread-\$name" ]; then
        # 取不回来：空输出 + 非零退出。读面必须把它读成 unread，不能读成 clear。
        exit 1
      elif [ -f "$FIX/reading-\$name.json" ]; then
        cat "$FIX/reading-\$name.json"
      else
        printf '{"status":"success","data":{"resultType":"vector","result":[]}}\n'
      fi
      exit 0 ;;
  esac
done
cat "$FIX/result.json"
EOF
chmod +x "$FIX/bin/kubectl"

# series <face> <state> <age_seconds> [<other-state>] [<cause>] [<other-age>]
# 同一面写两行（两个发布者）；给了 other-state 就写两份不同判词。
# cause 两个发布者都带同一份——它是「哪一种」的说明，不是另一个判词。
# other-age 缺省与第一行同时刻（两个发布者在同一秒里评估），给了就是两次评估的先后。
series() {
  local face="$1" state="$2" age="$3" other="${4:-}" cause="${5:-}" other_age="${6:-$3}"
  # 钟**只取一次**。这两行原来各 `date +%s` 一次，于是「同一秒」那一格实际上是两次取钟之差：
  # 两次之间跨过一个整秒边界时，两条样点就差 1 秒，读者按先后判，判词从 publisher_conflict
  # 变成 drifted_binding——这正是并行负载下它偶尔红、单跑 171 条全绿的原因。同一秒的夹具
  # 必须是**真的同一秒**；「相差 4 秒」那一格也因此变成确定的 4，不再是 4 或 5。
  local now
  now=$(date +%s)
  local ts=$(( now - age ))
  local ots=$(( now - other_age ))
  local extra=""
  [ -n "$cause" ] && extra=",\"cause\":\"$cause\""
  # 响应形状照 `timestamp(...)` 的真实返回：`[查询时刻, "样点时刻"]`，查询时刻两条
  # 序列一样、样点时刻才是各发布者的评估时刻。
  printf '{"metric":{"face":"%s","state":"%s"%s},"value":[%s,"%s"]}\n' \
    "$face" "$state" "$extra" "$now" "$ts"
  printf '{"metric":{"face":"%s","state":"%s"%s},"value":[%s,"%s"]}\n' \
    "$face" "${other:-$state}" "$extra" "$now" "$ots"
}

# 按名字取一格，不按位置：行的字段会随读数增删而移动，位置写死的断言在第一次
# 加字段时读到的就是隔壁那格（这条断言自己踩过一次）。
field() { # $1 面名 $2 字段名
  printf '%s' "$out" | awk -F'\t' -v f="face=$1" -v k="$2=" '
    $1 == f { for (i = 1; i <= NF; i++) if (index($i, k) == 1) { print $i; exit } }'
}

write_result() { # 把 stdin 的若干行包成 Prometheus 的成功响应
  { printf '{"status":"success","data":{"resultType":"vector","result":['; \
    paste -sd, - 2>/dev/null || true; printf ']}}\n'; }
}

# matrix <face> <cause> <起始年龄秒> <结束年龄秒> [<步长秒>]
# 一条区间序列：从「多少秒前」到「多少秒前」每步一个样点。留断档就分两段写两条。
matrix() {
  local face="$1" cause="$2" fa="$3" la="$4" step="${5:-120}"
  local now; now=$(date +%s)
  local t=$(( now - fa )) end=$(( now - la )) vals=""
  while [ "$t" -le "$end" ]; do
    vals+="${vals:+,}[$t,\"1\"]"
    t=$(( t + step ))
  done
  printf '{"metric":{"face":"%s","state":"owner_idle","cause":"%s"},"values":[%s]}\n' \
    "$face" "$cause" "$vals"
}

write_matrix() { # 把 stdin 的若干条矩阵序列包成成功响应
  { printf '{"status":"success","data":{"resultType":"matrix","result":['; \
    paste -sd, - 2>/dev/null || true; printf ']}}\n'; }
}

# probe_matrix <起始年龄秒> <结束年龄秒> [<步长秒>]
# 判据 hold 时长用的区间：不带标签，**有样点 ⇔ 那一刻 probe 成立**（Prometheus
# 的空结果不产生样点）。留断档就分两段各写一次。
probe_matrix() {
  local fa="$1" la="$2" step="${3:-60}"
  local now; now=$(date +%s)
  local t=$(( now - fa )) end=$(( now - la )) vals=""
  while [ "$t" -le "$end" ]; do
    vals+="${vals:+,}[$t,\"1\"]"
    t=$(( t + step ))
  done
  printf '{"status":"success","data":{"resultType":"matrix","result":[{"metric":{},"values":[%s]}]}}\n' "$vals"
}

# probe_two <起1> <止1> <起2> <止2>：一条序列两段样点，中间留断档（年龄秒）。
probe_two() {
  local now; now=$(date +%s)
  local vals="" t end pair
  for pair in "$1:$2" "$3:$4"; do
    t=$(( now - ${pair%%:*} ))
    end=$(( now - ${pair##*:} ))
    while [ "$t" -le "$end" ]; do
      vals+="${vals:+,}[$t,\"1\"]"
      t=$(( t + 60 ))
    done
  done
  printf '{"status":"success","data":{"resultType":"matrix","result":[{"metric":{},"values":[%s]}]}}\n' "$vals"
}

# 时长的断言按形状比，不按精确秒数：跑一次要几秒，样点又按拍距对齐，钉死数字会
# 随机器快慢变红。取数与形状各一个函数，和 `field` 一样按面名找、不按位置。
hold_num() { # $1 面名 → 秒数（`>=` 被剥掉）
  printf '%s' "$out" | awk -F'\t' -v f="face=$1" '
    $1 == f { for (i = 1; i <= NF; i++) if ($i ~ /^first_reading_hold_s=/) {
      sub(/^first_reading_hold_s=/, "", $i); sub(/^>=/, "", $i); print $i; exit } }'
}
hold_ge() { # $1 面名 → yes|no（这个数是「至少」还是精确值）
  printf '%s' "$out" | awk -F'\t' -v f="face=$1" '
    $1 == f { for (i = 1; i <= NF; i++) if ($i ~ /^first_reading_hold_s=/) {
      print ($i ~ /^first_reading_hold_s=>=/) ? "yes" : "no"; exit } }'
}

run() {
  # 状态文件指进夹具：缺省那条路径是本机真实的缓存，测试不能去改它——否则跑一次测试
  # 就推进了生产那拍的连红计数，而且断言会随上一次跑过没有而变。
  # 面主表指进夹具：真实那张会随别人改表而变化，测试不能因为邻座加了一行就变色。
  # 空集的重取间隔在夹具里设 0：夹具的取数是幂等的，等两秒不会让空集变满，只会让每一格
  # 白花两秒。重取这一步本身仍照跑，`empty-once` 那一格就是它的判据。
  PATH="$FIX/bin:$PATH" COGNEVA_KUBECTL_SUDO=0 COGNEVA_KUBECTL=kubectl \
    COGNEVA_FACE_EMPTY_RETRY_SLEEP=0 \
    COGNEVA_FACE_STATE="$FIX/state.txt" COGNEVA_FACES_TSV="$FIX/faces.tsv" \
    COGNEVA_FACES_ROSTER_TSV="$FIX/faces.tsv" \
    COGNEVA_FACE_CRITERIA_TSV="$FIX/criteria.tsv" \
    COGNEVA_FACE_PROJECTION_TSV="$FIX/graph-faces.tsv" \
    bash "$SCRIPT" "$@"
}

# 定时器跑的那一拍：单元名由 systemd 的 `Environment=COGNEVA_RUN_BY=%n` 带进来。
# shellcheck disable=SC2120 # 参数有可选调用方（下文有带参调用），默认无参也要能跑
run_timer() {
  COGNEVA_RUN_BY=cogneva-governance-face-reading.service run "$@"
}

# ---- 1. 两个发布者、判词一致 -------------------------------------------------
{ series 任务管理 on_target 20; series 资源管理 owner_idle 20; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
# 汇总只把「有名字答得了这一面」的绿算进 on_target，所以这条用例要给库投影一份
# 带面主的行；否则那面绿会落到 on_target_staffing_unread，测的就不是去重了。
printf '# generated_at: 2026-10-21T03:10:00+00:00\n# source_revision: 1\nface\tkind\towner\tdeputy\twitness\tvacancy_until\tvacancy_assigner\tgap_task\trevision\n任务管理\tface\t8b\t-\t-\t-\t-\t-\t1\n资源管理\tface\tc2\t-\t-\t-\t-\t-\t1\n' \
  >"$FIX/graph-faces.tsv"
out="$(run)"; rc=$?
report "$rc" 0 "两个抓取端点一致 ⇒ 退出码 0"
report "$(printf '%s' "$out" | awk -F'\t' '/^face=任务管理/{print $2}')" "state=on_target" "面判词照原样带出"
report "$(field 任务管理 scrape_pods)" "scrape_pods=2" "同一面两条序列折成一行、抓取端点计 2（不是发布者）"
report "$(printf '%s' "$out" | grep -o 'faces=2 on_target=1 yellow=1 red=0 unread=0')" \
  "faces=2 on_target=1 yellow=1 red=0 unread=0" "合计按面去重，不是按序列"

# ---- 1b. 绿的两种含义：有人答 vs 没人答 ------------------------------------
# 面主缺位时 `on_target` 只说明「没有红规则判得动它」，不说明这一面好。汇总把它算进
# `on_target`，只读合计行的人就会以为有一面是好的——2026-10-24 实测就是这个形状：
# 唯一那一面绿的是「可评估」，而它自己的头号读数 eval_bench_score=absent。
: >"$FIX/rows"
{ series 可评估 on_target 20; series 通信 on_target 20; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
# 可评估在投影里有一行、面主空（具名缺位）；通信的面主是 8b。
printf '# generated_at: 2026-10-21T03:10:00+00:00\n# source_revision: 1\nface\tkind\towner\tdeputy\twitness\tvacancy_until\tvacancy_assigner\tgap_task\trevision\n可评估\tface\t-\t-\t-\t-\t-\t-\t1\n通信\tface\t8b\t-\t-\t-\t-\t-\t1\n' \
  >"$FIX/graph-faces.tsv"
out="$(run)"; rc=$?
report "$(printf '%s' "$out" | grep -o 'faces=2 on_target=1 yellow=0 red=0 unread=0')" \
  "faces=2 on_target=1 yellow=0 red=0 unread=0" "没有名字答得了的绿不计入 on_target"
report "$(printf '%s' "$out" | grep -o 'on_target_unstaffed=1 on_target_staffing_unread=0')" \
  "on_target_unstaffed=1 on_target_staffing_unread=0" "缺位的绿另计，不并进 on_target"
# 面主那一格读不到时不许替它说好话：投影缺这一行 ⇒ 不知道，也不是「缺位」。
printf '# generated_at: 2026-10-21T03:10:00+00:00\n# source_revision: 1\nface\tkind\towner\tdeputy\twitness\tvacancy_until\tvacancy_assigner\tgap_task\trevision\n通信\tface\t8b\t-\t-\t-\t-\t-\t1\n' \
  >"$FIX/graph-faces.tsv"
out="$(run)"; rc=$?
report "$(printf '%s' "$out" | grep -o 'on_target_unstaffed=0 on_target_staffing_unread=1')" \
  "on_target_unstaffed=0 on_target_staffing_unread=1" "投影里没有这一面 ⇒ 面主未知，不是缺位"
: >"$FIX/graph-faces.tsv"

# ---- 2. 红档 ---------------------------------------------------------------
{ series 通信 drifted_binding 20; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
out="$(run)"; rc=$?
report "$rc" 1 "红档 ⇒ 退出码 1"
report "$(printf '%s' "$out" | grep -o 'faces=1 on_target=0 yellow=0 red=1 unread=0')" \
  "faces=1 on_target=0 yellow=0 red=1 unread=0" "一面两条序列只计一个红"
report "$(printf '%s' "$out" | grep -o 'face_reading_verdict=red')" "face_reading_verdict=red" "判词是 red"

# ---- 3. 一条序列都没有 ------------------------------------------------------
printf '{"status":"success","data":{"resultType":"vector","result":[]}}\n' >"$FIX/result.json"
out="$(run)"; rc=$?
report "$rc" 3 "空结果 ⇒ 退出码 3"
report "$(printf '%s' "$out" | grep -o '没在测量，不是零漂移')" "没在测量，不是零漂移" "空结果印成没在测量"
report "$(printf '%s' "$out" | grep -c 'face_reading_verdict=ok')" 0 "空结果不许印 ok"

# ---- 3b. 空集但生产者都在：是取数抖了，不是没在测量 --------------------------
# 2026-10-26 实测的缺陷：05:46:33Z 与 05:46:46Z 连着两拍取回空集，每一拍都印
# 「一条面序列都没有：没在测量」，29 秒后同一条命令印出 18 个面。那两拍什么都没坏，
# 而「没在测量」是拿它去叫醒面主的结论——一次抖动冒充这条结论比读不出来更坏。
printf '{"status":"success","data":{"resultType":"vector","result":[]}}\n' >"$FIX/result.json"
printf '{"status":"success","data":{"resultType":"vector","result":[{"metric":{},"value":[%s,"18"]}]}}\n' \
  "$(date +%s)" >"$FIX/reading-count(cogneva_governance_face_state).json"
out="$(run)"; rc=$?
report "$rc" 3 "空集而这一族有序列 ⇒ 仍然是 3（这一拍没读到，不是绿）"
report "$(printf '%s' "$out" | grep -o '这一族有 18 条序列')" "这一族有 18 条序列" \
  "空集要问一次这一族有几条序列，数得出就点名"
# 断的是那句**结论**（「一条面序列都没有：没在测量」），不是裸子串：新的两句里都含着
# 「没在测量」四个字，一句是否定它、一句是把它当待选项列出。按裸子串断会断出错的红。
report "$(printf '%s' "$out" | grep -c '一条面序列都没有')" 0 "生产者都在时不许印「没在测量」"
rm -f "$FIX/reading-count(cogneva_governance_face_state).json"

# ---- 3c. 空集而这一族问不出来：照实说判不了，不替它选一种 --------------------
# 问不出来时既不能印「没在测量」（那是替它下结论），也不能印绿。
printf '{"status":"success","data":{"resultType":"vector","result":[]}}\n' >"$FIX/result.json"
: >"$FIX/unread-count(cogneva_governance_face_state)"
out="$(run)"; rc=$?
report "$rc" 3 "数不出生产者 ⇒ 3"
report "$(printf '%s' "$out" | grep -o '这一拍判不了')" "这一拍判不了" "问不出来就说判不了"
report "$(printf '%s' "$out" | grep -c '一条面序列都没有')" 0 "问不出来时不许猜成「没在测量」"
rm -f "$FIX/unread-count(cogneva_governance_face_state)"

# ---- 3d. 空集重取一次：抖一下就自愈，别丢这一拍的读数 ------------------------
# 夹具只在**下一次**面查询吐空集，所以这一格能跑绿靠的就是重取那一步。
{ series 任务管理 on_target 20; series 资源管理 owner_idle 20; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
printf '# generated_at: 2026-10-21T03:10:00+00:00\n# source_revision: 1\nface\tkind\towner\tdeputy\twitness\tvacancy_until\tvacancy_assigner\tgap_task\trevision\n任务管理\tface\t8b\t-\t-\t-\t-\t-\t1\n资源管理\tface\tc2\t-\t-\t-\t-\t-\t1\n' \
  >"$FIX/graph-faces.tsv"
: >"$FIX/empty-once"
out="$(run)"; rc=$?
report "$(test -f "$FIX/empty-once" && echo left || echo consumed)" consumed "空集确实触发了第二次取数"
report "$rc" 0 "首取空、重取有 ⇒ 退出码 0（这一拍照常给出读数）"
report "$(printf '%s' "$out" | grep -o 'faces=2 on_target=1 yellow=1 red=0 unread=0')" \
  "faces=2 on_target=1 yellow=1 red=0 unread=0" "重取拿回来的面照常判"
report "$(printf '%s' "$out" | grep -c 'face_reading_verdict=unread')" 0 "重取成功就不许印 unread"

# ---- 4. 样本过期 ------------------------------------------------------------
{ series 持久化存储 on_target 900; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
out="$(run)"; rc=$?
report "$rc" 3 "样本过期 ⇒ 退出码 3"
report "$(printf '%s' "$out" | awk -F'\t' '/^face=持久化存储/{print $2}')" "state=unread" "过期的面读成 unread"
report "$(printf '%s' "$out" | grep -o '循环停了')" "循环停了" "过期要说清是循环停了"
report "$(printf '%s' "$out" | grep -o 'face_reading_verdict=unread')" "face_reading_verdict=unread" "整体判词 unread"

# ---- 5. 两个发布者：同一秒不一致是红，先后不一致是旧的那次 --------------------
# 同一秒评估出两个判词：没有先后，只能是一个算错了。
{ series 变更管理 on_target 20 drifted_binding; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
out="$(run)"; rc=$?
report "$rc" 1 "同一秒两个判词 ⇒ 退出码 1"
report "$(printf '%s' "$out" | awk -F'\t' '/^face=变更管理/{print $2}')" "state=publisher_conflict" "同一秒不一致读成 publisher_conflict"
report "$(printf '%s' "$out" | grep -o '同一秒评估出两个判词：drifted_binding,on_target')" \
  "同一秒评估出两个判词：drifted_binding,on_target" "两个判词都点名，不替任何一个做主"

# 两次评估隔了 40 秒而判词不同：图在中间变了，新的一次覆盖旧的一次，不是红。
# 这条正是「真实的翻面被读成 publisher_conflict」那个缺陷的回归夹具。
{ series 变更管理 on_target 20 drifted_binding - 24; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
out="$(run)"; rc=$?
report "$rc" 0 "先后不一致、新的一次是绿 ⇒ 退出码 0"
report "$(printf '%s' "$out" | awk -F'\t' '/^face=变更管理/{print $2}')" "state=on_target" "判词取最新那次评估"
report "$(field 变更管理 lag_s)" "lag_s=4" "两次取样的间隔印出来（夹具里两份相差 4 秒）"
report "$(printf '%s' "$out" | grep -o '更早的一份（另一个抓取端点）早 4 秒给出 drifted_binding')" \
  "更早的一份（另一个抓取端点）早 4 秒给出 drifted_binding" "早的那份当背景印出来，不吞掉"

# 反过来：新的一次是红、旧的是绿，红的必须留下——取最新不能把红漂成绿。
{ series 变更管理 drifted_binding 20 on_target - 60; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
out="$(run)"; rc=$?
report "$rc" 1 "最新那次是红 ⇒ 退出码 1"
report "$(printf '%s' "$out" | awk -F'\t' '/^face=变更管理/{print $2}')" "state=drifted_binding" "取最新，不会把红读成绿"

# ---- 6. 判词不在闭集 --------------------------------------------------------
{ series 安装/升级/回滚 teleported 20; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
out="$(run)"; rc=$?
report "$rc" 1 "闭集外的判词 ⇒ 退出码 1"
report "$(printf '%s' "$out" | awk -F'\t' '/^face=安装/{print $2}')" "state=unrecognized_state" "闭集外读成 unrecognized_state"

# ---- 7. 读不回来 ------------------------------------------------------------
rm -f "$FIX/result.json"
out="$(run)"; rc=$?
report "$rc" 3 "kubectl 吐不出东西 ⇒ 退出码 3"
report "$(printf '%s' "$out" | grep -o 'face_reading_verdict=unread')" "face_reading_verdict=unread" "读不回来是 unread，不是 ok"

# 响应能解成 JSON、形状却不对（`result` 不是数组）：读数自己会崩。崩必须落成 unread，
# 不能落到 1——单元用 SuccessExitStatus 把 1 当读数收下，崩溃就会被读成一次成功的读数。
printf '{"status":"success","data":{"resultType":"vector","result":"nope"}}\n' >"$FIX/result.json"
out="$(run)"; rc=$?
report "$rc" 3 "响应形状不对、读数崩了 ⇒ 退出码 3"
report "$(printf '%s' "$out" | grep -o '读数自己崩了')" "读数自己崩了" "崩了要说清是崩了，不是读到红"

# ---- 8. 原因：三因同形，读面要把它分开 --------------------------------------
# `owner_idle` 压着「没人认领 / 心跳过期 / 这个名字不是单元」三件事。指标把它放进
# `cause` 标签，读面照抄；说不出原因的判词（on_target、红档）印 `-`，不印空。
{ series 任务管理 owner_idle 20 "" no_bound_task; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
out="$(run)"; rc=$?
report "$(field 任务管理 cause)" "cause=no_bound_task" "原因照原样带出，不用读者去猜"

{ series 任务管理 on_target 20; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
out="$(run)"
report "$(field 任务管理 cause)" "cause=-" "没有原因时印 -，不是空字段（空与没说同形）"

# 同一判词、两条不同的原因：不是两个面，是两条不同的修法。挑一条就是替另一条下结论。
{ ts=$(( $(date +%s) - 20 ));
  printf '{"metric":{"face":"任务管理","state":"owner_idle","cause":"heartbeat_old"},"value":[%s,"%s"]}\n' "$(date +%s)" "$ts"
  printf '{"metric":{"face":"任务管理","state":"owner_idle","cause":"unknown_unit"},"value":[%s,"%s"]}\n' "$(date +%s)" "$ts"; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
out="$(run)"; rc=$?
report "$(field 任务管理 cause)" "cause=disagree:heartbeat_old,unknown_unit" "两个发布者报不同原因 ⇒ 都印出来"
report "$rc" 0 "原因不一致不改判词档位：判词一致仍是黄，不是红"

# ---- 9. 连红升级：红的出口不能只有 journal -----------------------------------
# 一拍红是读数；连续三拍同一个红才是「没人管」。这台宿主上没有任何东西读 journal，
# 所以到线的那一拍必须退 2，让单元落 failed——`systemctl --user --failed` 是消费面。
# 人手跑那一拍不推进计数：排查不该把定时器推向 failed。
rm -f "$FIX/state.txt"
{ series 通信 drifted_binding 20; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"

out="$(run_timer)"; rc=$?
report "$rc" 1 "定时器第一拍红 ⇒ 仍是读数，退出码 1"
report "$(printf '%s' "$out" | grep -o 'red_streak=1')" "red_streak=1" "定时器那一拍推进连红计数"
report "$(printf '%s' "$out" | grep -o 'run_by=cogneva-governance-face-reading.service')" \
  "run_by=cogneva-governance-face-reading.service" "谁跑的照原样印出来"

out="$(run_timer)"; rc=$?
report "$rc" 1 "定时器第二拍红 ⇒ 退出码 1"
out="$(run_timer)"; rc=$?
report "$rc" 2 "定时器第三拍红 ⇒ 退出码 2，单元落 failed"
report "$(printf '%s' "$out" | grep -o 'red_streak=3')" "red_streak=3" "到线那拍印出连红 3"

# 人手跑一拍：不推进计数、也不改判词档位。
out="$(run)"; rc=$?
report "$rc" 1 "人手跑红 ⇒ 退出码 1"
report "$(printf '%s' "$out" | grep -o 'red_streak=3')" "red_streak=3" "人手跑不推进连红计数"
report "$(printf '%s' "$out" | grep -o 'run_by=hand')" "run_by=hand" "人手跑印 hand，不冒充定时器"

# 一拍绿把连红清掉：修好了，下一拍再从 1 起算。
{ series 通信 on_target 20; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
out="$(run_timer)"; rc=$?
report "$rc" 0 "定时器读到绿 ⇒ 退出码 0"
report "$(printf '%s' "$out" | grep -o 'red_streak=0')" "red_streak=0" "绿那一拍把连红清掉"

{ series 通信 drifted_binding 20; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
out="$(run_timer)"; rc=$?
report "$rc" 1 "清掉之后再红 ⇒ 又从 1 起算"
report "$(printf '%s' "$out" | grep -o 'red_streak=1')" "red_streak=1" "连红从绿那一拍重新数"

# 读不到不推进连红，也不清零：它既不是红也不是绿，账上什么都没发生。
rm -f "$FIX/state.txt"
write_result </dev/null >"$FIX/result.json"
out="$(run_timer)"; rc=$?
report "$rc" 3 "读不到 ⇒ 退出码 3，立刻落 failed，不等连拍"

# ---- 7. 面欠的读数（faces.tsv 第 10 列）必须与判词并排印出 -------------------
# 判词只判归属与派工，不读这一列；不印出来，「面绿而它欠的读数在失败」就没有人能看到。
# 2026-10-19 实测的形状：token 面 on_target，同一刻 llm_pool_available 全是 0。
printf 'token 管理\tface\t8b\t-\t-\t-\t-\t-\t-\tllm_pool_available\n' >"$FIX/faces.tsv"
printf '通信\tface\t8b\t-\t-\t-\t-\t-\t-\talert_notifications_channel_none\n' >>"$FIX/faces.tsv"
cat >"$FIX/reading-llm_pool_available.json" <<'EOF'
{"status":"success","data":{"resultType":"vector","result":[
  {"metric":{"pod":"a"},"value":[1792452802,"0"]},
  {"metric":{"pod":"b"},"value":[1792452802,"0"]}]}}
EOF
{ series 任务管理 on_target 20; series 通信 on_target 20; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
out="$(run)"; rc=$?
report "$rc" 0 "读数并排印出不影响判词：仍是退出码 0"
report "$(field 通信 first_reading)" "first_reading=alert_notifications_channel_none=absent" \
  "该读数一条序列都没有 ⇒ 印 absent，不印 0"
report "$(printf '%s' "$out" | awk -F'\t' '/^face=任务管理/{print $2}')" "state=on_target" \
  "面主表里没有这一面 ⇒ 判词照旧（判词不读这一列）"

# 有序列时就印值，且「读到 0」与「读不到」不同形。
printf '任务管理\tface\toperator\t-\t-\t-\t-\t-\t-\tllm_pool_available\n' >"$FIX/faces.tsv"
{ series 任务管理 on_target 20; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
out="$(run)"; rc=$?
report "$(field 任务管理 first_reading)" "first_reading=llm_pool_available=0" \
  "欠的读数读到 0 就印 0：与 absent 不同形"

# 面主表读不到 ⇒ 这一格是「-」，不是「读数正常」。
mv "$FIX/faces.tsv" "$FIX/faces.hidden"
out="$(run)"; rc=$?
mv "$FIX/faces.hidden" "$FIX/faces.tsv"
report "$(field 任务管理 first_reading)" "first_reading=-" "表读不到 ⇒ 印 -，不冒充读数"

# ---- 7b. 读不到时说明「是哪一种缺席」：从样点历史量，不查人写的旁表 -----------
# 两种相反的成因：名字从来没接上（要补），与接上过、后来静了（要等）。行上只印 absent
# 时两者同形。旧实现靠一张人手维护的旁表，表放几天就旧、没人记得回来改；样点历史自己
# 记得，而且「最后一次是什么时候」本身就是「这种沉默挂了多久」。
printf '通信\tface\t8b\t-\t-\t-\t-\t-\t-\talert_notifications_channel_none\n' >"$FIX/faces.tsv"
rm -f "$FIX"/lastsample-*.json "$FIX"/presence-*.json \
      "$FIX"/reading-llm_pool_available.json "$FIX"/reading-llm_pool_evidenced_recovery_unix.json
{ series 通信 on_target 20; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
out="$(run)"; rc=$?
report "$(field 通信 first_reading_why)" "first_reading_why=no-sample-in=720h" \
  "窗口里一条样点都没有 ⇒ 说清是哪个窗口里没有，不冒充「从来没有」"
report "$(printf '%s' "$out" | awk -F'\t' '/^face=通信/{for(i=1;i<=NF;i++)if($i~/^first_reading=/)print $i}')" \
  "first_reading=alert_notifications_channel_none=absent" \
  "带原因不改那一格的形状：仍按 = 切两刀能拿到名字与值"

# 有序列却取不出时刻 ⇒ 是**没量到**，不许写成「窗口里一条样点都没有」：那两句话处置相反，
# 一句是「去补生产者」，一句是「去看取数」。
printf '{"status":"success","data":{"resultType":"vector","result":[{"metric":{},"value":["bad"]}]}}\n' \
  >"$FIX/lastsample-alert_notifications_channel_none.json"
out="$(run)"; rc=$?
report "$(field 通信 first_reading_why)" "first_reading_why=last-sample=unread" \
  "最后样点取不回来 ⇒ 说没量到，不冒充「窗口里没有」"

# 有过样点、后来停了 ⇒ 印最后一条样点有多久，且这个数是量出来的（换一条更新的样点就跟着变）。
ts=$(( $(date +%s) - 7200 ))
printf '{"status":"success","data":{"resultType":"vector","result":[{"metric":{"pod":"a"},"value":[%s,"%s"]}]}}\n' \
  "$ts" "$ts" >"$FIX/lastsample-alert_notifications_channel_none.json"
out="$(run)"; rc=$?
report "$(field 通信 first_reading_why)" "first_reading_why=last-sample=2h0m" \
  "接上过、后来静了 ⇒ 说出多久没见到样点（这一条同时就是挂了多久）"
ts=$(( $(date +%s) - 1800 ))
printf '{"status":"success","data":{"resultType":"vector","result":[{"metric":{"pod":"a"},"value":[%s,"%s"]}]}}\n' \
  "$ts" "$ts" >"$FIX/lastsample-alert_notifications_channel_none.json"
out="$(run)"; rc=$?
report "$(field 通信 first_reading_why)" "first_reading_why=last-sample=30m" \
  "年龄跟着样点走，不靠盘上缓存：同一条缺席的年龄每拍重算"

# 池子关着（`llm_pool_available` 各条序列的最大值是 0）⇒ 补一条横切事实与它自报的复位时刻。
ts=$(( $(date +%s) - 7200 ))
printf '{"status":"success","data":{"resultType":"vector","result":[{"metric":{"pod":"a"},"value":[%s,"%s"]}]}}\n' \
  "$ts" "$ts" >"$FIX/lastsample-alert_notifications_channel_none.json"
cat >"$FIX/reading-llm_pool_available.json" <<'EOF'
{"status":"success","data":{"resultType":"vector","result":[
  {"metric":{"upstream":"gw"},"value":[1793807000,"0"]}]}}
EOF
cat >"$FIX/reading-llm_pool_evidenced_recovery_unix.json" <<'EOF'
{"status":"success","data":{"resultType":"vector","result":[
  {"metric":{"upstream":"ark"},"value":[1793807000,"1793807999"]}]}}
EOF
out="$(run)"; rc=$?
report "$(field 通信 first_reading_why)" \
  "first_reading_why=last-sample=2h0m,pool=closed,recovery=2026-11-04T15:59:59Z" \
  "池子关着 ⇒ 带上它自己报的复位时刻（不是编的，也不是宿主文件里的）"

# 池子是开的（有些序列可用）⇒ 不带 `pool=closed`：量到开着就不能写成关着。
cat >"$FIX/reading-llm_pool_available.json" <<'EOF'
{"status":"success","data":{"resultType":"vector","result":[
  {"metric":{"upstream":"gw"},"value":[1793807000,"0"]},
  {"metric":{"upstream":"ark"},"value":[1793807000,"1"]}]}}
EOF
out="$(run)"; rc=$?
report "$(field 通信 first_reading_why)" "first_reading_why=last-sample=2h0m" \
  "池子里还有上游可用 ⇒ 不写 pool=closed（最大值才是判据）"
rm -f "$FIX/reading-llm_pool_available.json" "$FIX/reading-llm_pool_evidenced_recovery_unix.json"

# 读到值的那一面不印原因：0 有判据，不需要解释。
cat >"$FIX/reading-alert_notifications_channel_none.json" <<'EOF'
{"status":"success","data":{"resultType":"vector","result":[
  {"metric":{"pod":"a"},"value":[1792452802,"1"]}]}}
EOF
out="$(run)"; rc=$?
report "$(printf '%s' "$out" | awk -F'\t' '/^face=通信/{c+=gsub(/first_reading_why=/,"&")}END{print c+0}')" 0 \
  "读到了（哪怕是同一个 0/1）就不印原因：读不到才是原因要回答的问题"
rm -f "$FIX/reading-alert_notifications_channel_none.json"

# ---- 8. 那列读数名有多少真能取到值：单独计数，不并进判词 -------------------
# 2026-10-19 现网实测 1/17：`faces.tsv` 第 10 列写的是读数的说法、不是 Prometheus 序列名，
# 16 个面欠的读数一条都取不到，而每行只印 `absent`——看起来像「这一面恰好没数据」。
# 逐面印 absent 时这个「整列没接上」没有位置可露；一行 n/m 才有。
printf '任务管理\tface\toperator\t-\t-\t-\t-\t-\t-\tllm_pool_available\n' >"$FIX/faces.tsv"
printf '通信\tface\t8b\t-\t-\t-\t-\t-\t-\talert_notifications_channel_none\n' >>"$FIX/faces.tsv"
cat >"$FIX/reading-llm_pool_available.json" <<'EOF'
{"status":"success","data":{"resultType":"vector","result":[{"metric":{"pod":"a"},"value":[1792452802,"0"]}]}}
EOF
{ series 任务管理 on_target 20; series 通信 on_target 20; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
out="$(run)"; rc=$?
report "$(printf '%s' "$out" | awk -F= '/^first_reading_resolved=/{print $2}')" "1/2" \
  "两个面各欠一条，只有一条能取到值 ⇒ 1/2"
report "$rc" 0 "这一格只是计数，不改判词、不改退出码"

# 两条都取得到 ⇒ 2/2（计数分子真的在动，不是写死的 1）。
cat >"$FIX/reading-alert_notifications_channel_none.json" <<'EOF'
{"status":"success","data":{"resultType":"vector","result":[{"metric":{},"value":[1792452802,"0"]}]}}
EOF
out="$(run)"; rc=$?
report "$(printf '%s' "$out" | awk -F= '/^first_reading_resolved=/{print $2}')" "2/2" \
  "两条都取得到 ⇒ 2/2"
rm -f "$FIX/reading-alert_notifications_channel_none.json"

# 表读不到 ⇒ `-`，不是 `0/N`：0 是「量过了、一条都没接上」，两种「没有」不同形。
mv "$FIX/faces.tsv" "$FIX/faces.hidden"
out="$(run)"; rc=$?
mv "$FIX/faces.hidden" "$FIX/faces.tsv"
report "$(printf '%s' "$out" | awk -F= '/^first_reading_resolved=/{print $2}')" "-" \
  "面主表读不到 ⇒ 这一格是 -，不是 0/N"

# ---- 8b. 读数名不是指标名：裸名字查空之后要按 readout 标签再查一次 ----------
# 上一格的 1/17 不是十七件事、是一件事：第 10 列写的是读数的说法，多数读数挂在一条指标上
# 当一个 `readout` 标签（`cogneva_backup_run_readings` 就是这种）。只查裸名字，每一面都印
# absent，而「没量到」与「查法不对」逐字同形。这一格钉住第二种查法真的被走到、值真的印出来。
printf '持久化存储\tface\tc4\t-\t-\t-\t-\t-\t-\tdrill_latest_age_seconds\n' >"$FIX/faces.tsv"
cat >"$FIX/label-drill_latest_age_seconds.json" <<'EOF'
{"status":"success","data":{"resultType":"vector","result":[{"metric":{"pod":"a"},"value":[1792452802,"1621"]}]}}
EOF
{ series 持久化存储 on_target 20; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
: >"$FIX/queries.log"
out="$(run)"; rc=$?
report "$(field 持久化存储 first_reading)" "first_reading=drill_latest_age_seconds=1621" \
  "裸名字查空、标签查得到 ⇒ 印出值，不是 absent"
report "$(printf '%s' "$out" | awk -F= '/^first_reading_resolved=/{print $2}')" "1/1" \
  "取到值的计数按「有没有取到」算，不按「第一种查法有没有取到」"
report "$(printf '%s' "$out" | grep -c 'readout="drill_latest_age_seconds"')" 0 \
  "查询串不进读数那一格（那一格只印值）"
report "$(grep -c 'readout="drill_latest_age_seconds"' "$FIX/queries.log")" 1 \
  "断言查询串里确实出现了 readout= 标签形式"
report "$(grep -c '_observed_timestamp_seconds' "$FIX/queries.log")" 1 \
  "标签查法排掉并列的时间戳序列：它记的是样点被采的时刻，不是读数"

# 裸名字本身取得到时不再查标签：表里写的形状先用，剩下的才轮到第二种。
printf '任务管理\tface\toperator\t-\t-\t-\t-\t-\t-\tllm_pool_available\n' >"$FIX/faces.tsv"
{ series 任务管理 on_target 20; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
: >"$FIX/queries.log"
out="$(run)"; rc=$?
report "$(field 任务管理 first_reading)" "first_reading=llm_pool_available=0" \
  "裸名字取得到 ⇒ 照旧印值"
report "$(grep -c 'readout=' "$FIX/queries.log")" 0 \
  "第一种查法就取到 ⇒ 不发第二次查询"
rm -f "$FIX/label-drill_latest_age_seconds.json"
rm -f "$FIX/reading-llm_pool_available.json"

# ---- 8c. 「这一刻没有值」≠「这个名字没有」：中间还有一格 `quiet` ------------
# 有的生产者按设计不肯编一个数：混合滚动时「现网差几笔」刻意不印（任取一版算出来的差
# 是编的），于是它每一次落地都消失一到四分钟（2026-10-31 三次实测）。把这种沉默印成
# `absent`，读数见证那一面就把它读成「这一面掉线了」——一次诚实的沉默换十分钟的红。
printf 'CI/构建/部署\tface\tf5\t-\t-\t-\t-\t-\t-\timage_wiring_behind_commits\n' >"$FIX/faces.tsv"
cat >"$FIX/presence-image_wiring_behind_commits.json" <<'EOF'
{"status":"success","data":{"resultType":"vector","result":[{"metric":{},"value":[1792452802,"7"]}]}}
EOF
{ series CI/构建/部署 on_target 20; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
: >"$FIX/presence.log"
out="$(run)"; rc=$?
report "$(field CI/构建/部署 first_reading)" "first_reading=image_wiring_behind_commits=quiet" \
  "两种瞬时查法都空、最近有过样点 ⇒ quiet，不是 absent"
report "$(printf '%s' "$out" | awk -F= '/^first_reading_resolved=/{print $2}')" "1/1" \
  "quiet 算接上了：名字接上、只是这一刻没有值"
report "$(grep -c '^count_over_time(' "$FIX/presence.log")" 2 \
  "两种查法各问一次「最近有没有样点」"

# 窗口里也没有样点 ⇒ 仍要印 absent：quiet 不是无条件印的，两种沉默必须分得开。
rm -f "$FIX/presence-image_wiring_behind_commits.json"
out="$(run)"; rc=$?
report "$(field CI/构建/部署 first_reading)" "first_reading=image_wiring_behind_commits=absent" \
  "窗口里一条样点都没有 ⇒ absent"

# `first_reading_why` 是给 absent 的注解：名字接上了（哪怕这一刻没有值）就不是缺席，
# 印上去会把一次按设计的沉默说成名字不见了。
cat >"$FIX/presence-image_wiring_behind_commits.json" <<'EOF'
{"status":"success","data":{"resultType":"vector","result":[{"metric":{},"value":[1792452802,"7"]}]}}
EOF
out="$(run)"
report "$(printf '%s' "$out" | awk -F'\t' '/^face=CI\/构建\/部署/{c+=gsub(/first_reading_why=[^-\t]/,"&")}END{print c+0}')" 0 \
  "quiet 时印缺席注解 = 把接上的名字说成不见了"
rm -f "$FIX/presence-image_wiring_behind_commits.json"

# ---- 9. 欠的读数怎么算失败：判据在旁表里，四种形状必须不同 -----------------
# faces.tsv 恰好 13 列、是 import-faces 的输入（加列要动 Rust 侧解析），所以判据走
# `face-reading-criteria.tsv`。判据 expr **返回非空 ⇔ 在失败**：PromQL 的 `==` 会过滤掉
# 不匹配的序列，所以判据写「失败态」天然就是「非空即坏」。
printf '任务管理\tface\toperator\t-\t-\t-\t-\t-\t-\tllm_pool_available\n' >"$FIX/faces.tsv"
printf '通信\tface\t8b\t-\t-\t-\t-\t-\t-\talert_notifications_channel_none\n' >>"$FIX/faces.tsv"
printf '任务管理\tcrit_hold\n' >"$FIX/criteria.tsv"
printf '通信\tcrit_unread\n' >>"$FIX/criteria.tsv"
printf '{"status":"success","data":{"resultType":"vector","result":[{"metric":{},"value":[1,"1"]}]}}\n' \
  >"$FIX/criterion-crit_hold.json"
: >"$FIX/unread-crit_unread"
{ series 任务管理 on_target 20; series 通信 on_target 20; series 写操作窗口 on_target 20; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
out="$(run)"; rc=$?
report "$(field 任务管理 first_reading_fail)" "first_reading_fail=hold" \
  "判据返回非空 ⇒ hold（这一面欠的读数此刻在失败）"
report "$(field 任务管理 first_reading_fail_at)" "first_reading_fail_at=-" \
  "判据行没有身份标签 ⇒ 是谁不明，印 -，不印一个空身份"
report "$(field 通信 first_reading_fail)" "first_reading_fail=unread" \
  "判据查询没取回来 ⇒ unread，不落成 clear"
report "$(field 写操作窗口 first_reading_fail)" "first_reading_fail=-" \
  "没写判据 ⇒ -，与「写了但没失败」不同形"
report "$(field 通信 first_reading_fail_at)" "first_reading_fail_at=-" \
  "判据取不回来时也印 -：这一格只答「是谁」，答不出就是空"
# hold 要说清**是哪一条链路**在 hold（属主审计）：身份在判据结果行的标签上，
# 抓取坐标（instance/pod/…）不算身份，同一行重复出现只印一次。
printf '%s\n' '{"status":"success","data":{"resultType":"vector","result":[{"metric":{"__name__":"llm_upstream_healthy","upstream":"kimi-k3","pod":"gw-7c9-0"},"value":[1,"0"]},{"metric":{"__name__":"llm_upstream_healthy","upstream":"ark plan","instance":"10.42.0.9:8080"},"value":[1,"0"]},{"metric":{"__name__":"llm_upstream_healthy","upstream":"kimi-k3","pod":"gw-7c9-1"},"value":[1,"0"]}]}}' \
  >"$FIX/criterion-crit_hold.json"
out="$(run)"
report "$(field 任务管理 first_reading_fail_at)" "first_reading_fail_at=upstream=kimi-k3;upstream=ark plan" \
  "判 hold 时点名是哪几条链路，抓取坐标被剥掉、重复的只留一次"
report "$(printf '%s' "$out" | awk -F= '/^first_reading_fail_hold=/{print $2}')" "1/2" \
  "合计：写了判据的 2 面里 1 面判 hold"
report "$rc" 3 "判据取不回来 ⇒ 退出码 3：这一面欠的读数成不成立，此刻不知道"

# 判据取回来了、结果为空 ⇒ clear（这是唯一一个「量到了、没失败」的形状）。
printf '{"status":"success","data":{"resultType":"vector","result":[]}}\n' \
  >"$FIX/criterion-crit_clear.json"
printf '任务管理\tcrit_clear\n' >"$FIX/criteria.tsv"
out="$(run)"; rc=$?
report "$(field 任务管理 first_reading_fail)" "first_reading_fail=clear" \
  "判据返回空 ⇒ clear"

# 判据表为空 ⇒ 每一面都是 -，合计是 0/0。`0/0` 与 `0/1` 不同：前者是还没人写判据。
: >"$FIX/criteria.tsv"
out="$(run)"; rc=$?
report "$(printf '%s' "$out" | awk -F= '/^first_reading_fail_hold=/{print $2}')" "0/0" \
  "表里没有判据 ⇒ 0/0，不冒充「都不失败」"

# ---- 9b. hold 必须能把退出码拉出 0 -----------------------------------------
# 这张表唯一的消费面是 `systemctl --user --failed`（看护者与 operator-stall 读的正是
# 退出码），不是 stdout。只印在行上的 hold 等于没人读：2026-10-20 那四小时停摆的每一拍，
# 行上都写着「池子读 0」，退出码都是 0，于是四面绿灯。
rm -f "$FIX/state.txt"
printf '任务管理\tface\toperator\t-\t-\t-\t-\t-\t-\tllm_pool_available\n' >"$FIX/faces.tsv"
printf '任务管理\tcrit_hold\n' >"$FIX/criteria.tsv"
printf '{"status":"success","data":{"resultType":"vector","result":[{"metric":{},"value":[1,"1"]}]}}\n' \
  >"$FIX/criterion-crit_hold.json"
{ series 任务管理 on_target 20; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
out="$(run)"; rc=$?
report "$rc" 1 "面判词绿、欠的读数判 hold ⇒ 退出码 1，不许退 0"
report "$(printf '%s' "$out" | grep -o 'face_reading_verdict=red')" "face_reading_verdict=red" \
  "这份读数的判词是 red（它读到了红）"
report "$(field 任务管理 state)" "state=on_target" \
  "面判词本身不改色：它仍只答归属与派工"
report "$(printf '%s' "$out" | awk -F= '/^first_reading_fail_held=/{print $2}')" "任务管理" \
  "红的那一行点名是哪一面欠的读数"

# 连红到线：定时器拍到第 3 拍退 2，单元落 failed——这是红唯一的出口。
rm -f "$FIX/state.txt"
r1=$(run_timer >/dev/null; echo $?)
r2=$(run_timer >/dev/null; echo $?)
r3=$(run_timer >/dev/null; echo $?)
report "$r1/$r2/$r3" "1/1/2" "连红三拍：前两拍是读数，第三拍落 failed"

# 看这份读数不许推进它自己数的东西：两拍之间插一次人手跑，定时器那条必须接着数。
# 2026-10-20 实测这会坏——09:23 那拍攒到 1，中间一次手跑把状态文件重写成只剩时刻，
# 09:53 的定时器那拍又从 1 开始，「连红三拍落 failed」在有人看的时候永远到不了线。
rm -f "$FIX/state.txt"
h1=$(run_timer >/dev/null; echo $?)
run >/dev/null
report "$(sed -n 's/^red_streak=//p' "$FIX/state.txt" | head -1)" "1" \
  "人手跑一次之后，上一拍的连红计数还在文件里"
h2=$(run_timer >/dev/null; echo $?)
h3=$(run_timer >/dev/null; echo $?)
report "$h1/$h2/$h3" "1/1/2" \
  "中间插一次人手跑：定时器那条仍接着数，第 3 拍照旧落 failed"

# 判据取不回来 ⇒ 3（不知道），不是「没失败」。
printf '通信\tface\t8b\t-\t-\t-\t-\t-\t-\talert_notifications_channel_none\n' >>"$FIX/faces.tsv"
printf '通信\tcrit_unread\n' >"$FIX/criteria.tsv"
: >"$FIX/unread-crit_unread"
{ series 任务管理 on_target 20; series 通信 on_target 20; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
out="$(run)"; rc=$?
report "$rc" 3 "判据取不回来、面判词绿 ⇒ 退出码 3，不当成没失败"

# 判据量到了、没失败 ⇒ 退出码 0。这一格证明把退出码拉出去的是 hold，不是「写了判据」。
rm -f "$FIX/unread-crit_unread"
printf '{"status":"success","data":{"resultType":"vector","result":[]}}\n' \
  >"$FIX/criterion-crit_clear.json"
printf '任务管理\tcrit_clear\n通信\tcrit_clear\n' >"$FIX/criteria.tsv"
out="$(run)"; rc=$?
report "$rc" 0 "判据 clear ⇒ 退出码 0"
: >"$FIX/criteria.tsv"

# `--json` 的 stdout 必须从头就是 JSON：抬头（run_by / run_at / previous_run）改走 stderr。
# 混在 JSON 前面时，`json.loads` 在第一个字节就失败，报错点离真正的原因（那两行抬头）很远。
out="$(run --json)"; rc=$?
report "$(printf '%s' "$out" | python3 -I -c 'import json,sys
try:
    json.load(sys.stdin); print("json")
except Exception:
    print("not-json")')" "json" \
  "--json 的 stdout 从头就是一份 JSON"
report "$rc" 0 "--json 那一拍仍按判据退 0"

# ---- 9c. 判据成立多久了：时长不在任何一拍里，只在样点历史里 -----------------
# 「刚失败五分钟」与「失败一整天」的处置相反，而 `first_reading_fail=hold` 对两者同形。
# 每行可以再写一格 `probe`（同一判据的瞬时形状），读面按它的**尾随连续段**算时长。
# 七格：有起点就印精确值、段首压在窗口边缘只能说「至少」、中间断过从断处算起、
# 最后一点不新鲜、probe 没样点、没写 probe、判据不成立；外加盟面：判据不成立时
# **不发**这次区间查询。
rm -f "$FIX/range.json" "$FIX/range-unread" "$FIX"/hold-*.json "$FIX/range.log"
printf '任务管理\tface\toperator\t-\t-\t-\t-\t-\t-\tllm_pool_available\n' >"$FIX/faces.tsv"
printf '{"status":"success","data":{"resultType":"vector","result":[{"metric":{},"value":[1,"1"]}]}}\n' \
  >"$FIX/criterion-crit_hold.json"
{ series 任务管理 on_target 20; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"

# 9c.1 有起点：probe 从 700 秒前一直成立到此刻 ⇒ 精确时长，读数长大它就跟着长。
printf '任务管理\tcrit_hold\tprobe_hold\n' >"$FIX/criteria.tsv"
probe_matrix 700 0 60 >"$FIX/hold-probe_hold.json"
out="$(run)"; rc=$?
report "$rc" 1 "判 hold ⇒ 退出码 1（时长不影响这条，判据已经拉红了）"
report "$(field 任务管理 first_reading_hold_why)" "first_reading_hold_why=timed" \
  "段首落在窗口之内 ⇒ 这个数是精确的，不是下界"
report "$(hold_ge 任务管理)" "no" "精确值不带 >=（带了就是把「刚失败」印成「多久都可能」）"
report "$(hold_num 任务管理 | awk '{print ($1 >= 600 && $1 <= 800) ? "in" : $1}')" "in" \
  "时长按样点算出来是 600–800 秒（700 秒的段首 ± 拍距与跑动时间）"

# 9c.2 段首压在窗口左边缘：查询窗口之前是什么样，读者不知道 ⇒ 只能说「至少」。
probe_matrix 2400 0 60 >"$FIX/hold-probe_hold.json"
out="$(run)"
report "$(hold_ge 任务管理)" "yes" "段首就在窗口起点 ⇒ 印 >=，不把它读成「刚发生」"
report "$(field 任务管理 first_reading_hold_why)" "first_reading_hold_why=at_least" \
  "why 点名这一格是下界"
# 下界与精确值必须能被**机器**分开读：`>=` 藏在字符串前缀里就退回成注释。所以 `why`
# 是闭集里的一格（`at_least`），并且两处不许各说一套——这一格同时验证形状与一致。
report "$(printf '%s' "$out" | awk -F'\t' '/^face=任务管理/{for(i=1;i<=NF;i++) if ($i ~ /^first_reading_hold_s=>=[0-9]+$/) print "shape-ok"}' | head -1)" \
  "shape-ok" "下界印成 \`>=<秒数>\`，正则就能单独取出来"
report "$(printf '%s' "$out" | awk -F'\t' '/^face=任务管理/{ge=(index($0,"first_reading_hold_s=>=")>0)?"yes":"no"; why=(index($0,"first_reading_hold_why=at_least")>0)?"yes":"no"; print (ge==why)?"agree":"split"}' | head -1)" \
  "agree" ">= 前缀与 why=at_least 是同一答案，不许只在一处说"
report "$(hold_num 任务管理 | awk '{print ($1 >= 2300) ? "in" : $1}')" "in" \
  "下界的数仍是量出来的（≥ 窗口长度）"

# 9c.3 中间断过：先 40 分钟前到 30 分钟前，再从 700 秒前到现在。中间它翻回过，
# 所以「持续」只从断处算起——只看首样点会读成 40 分钟。
probe_two 2400 1800 700 0 >"$FIX/hold-probe_hold.json"
out="$(run)"
report "$(hold_num 任务管理 | awk '{print ($1 >= 600 && $1 <= 800) ? "in" : $1}')" "in" \
  "中间断过 ⇒ 从断处算起，不是从窗口里第一条样点算起"
report "$(hold_ge 任务管理)" "no" "断过 ⇒ 段首不在窗口边缘，这一格是精确值"

# 9c.4 最后一点不新鲜（400 秒前 > 300 秒界）：读的是查询停摆前的旧照片 ⇒ 不知道。
probe_matrix 1200 400 60 >"$FIX/hold-probe_hold.json"
out="$(run)"
report "$(field 任务管理 first_reading_hold_s)" "first_reading_hold_s=unread" \
  "最后一点过期 ⇒ 不说时长（旧照片不是现在）"
report "$(field 任务管理 first_reading_hold_why)" "first_reading_hold_why=stale" \
  "why 点名是「样点过期」，与「没写 probe」分开"
# `stale` 说的是**这条 probe 表达式**给不出样点，不是生产者停了：probe 是过滤后的表达式
# （`x > 0`／`x == 0`／`absent(...)`），条件一变它的样点就整段消失，而生产者可能一直好好的。
# 2026-10-20 实测就有人（写这一格的人自己）把它读成「生产者停了 7~24 分钟」，而裸序列
# 一小时 88 点、15 秒一拍、无断。所以这两件事实必须同时在一行里：时长格说 unread/stale，
# 同一行的抓取端点仍是 2——谁也不许顶替谁。
report "$(field 任务管理 scrape_pods)" "scrape_pods=2" \
  "stale 只否掉时长，不否掉同一行的生产者新鲜度"

# 9c.5 probe 写了，但窗口里一条样点都没有：这一格量的不是这次失败。
printf '{"status":"success","data":{"resultType":"matrix","result":[]}}\n' >"$FIX/hold-probe_hold.json"
out="$(run)"
report "$(field 任务管理 first_reading_hold_s)" "first_reading_hold_s=unread" \
  "probe 没有样点 ⇒ unread，不印 0（0 只有一个含义：刚发生）"
report "$(field 任务管理 first_reading_hold_why)" "first_reading_hold_why=no_samples" \
  "why 把「probe 量错了东西」与「还没写 probe」分开——两种 unread 的修法不同"

# 9c.6 没写 probe（只有两格的老行）：判据成立，时长问不出来。
printf '任务管理\tcrit_hold\n' >"$FIX/criteria.tsv"
: >"$FIX/range.log"
out="$(run)"
report "$(field 任务管理 first_reading_hold_why)" "first_reading_hold_why=no_probe" \
  "没写 probe ⇒ 时长 unread，且点名是缺这一格"
report "$(field 任务管理 first_reading_hold_window_s)" "first_reading_hold_window_s=-" \
  "没发区间查询 ⇒ 窗印 -（印 1800 等于宣布问过一次它没问的查询）"
report "$(wc -l <"$FIX/range.log" | tr -d ' ')" 0 \
  "没有 probe 就不发区间查询（不为一条问不出东西的查询付钱）"

# 9c.7 判据不成立：不印时长，也不发查询。
printf '{"status":"success","data":{"resultType":"vector","result":[]}}\n' \
  >"$FIX/criterion-crit_hold.json"
printf '任务管理\tcrit_hold\tprobe_hold\n' >"$FIX/criteria.tsv"
: >"$FIX/range.log"
out="$(run)"; rc=$?
report "$(field 任务管理 first_reading_hold_s)" "first_reading_hold_s=-" \
  "判据 clear ⇒ 没有时长可问，印 -"
report "$(field 任务管理 first_reading_hold_why)" "first_reading_hold_why=-" \
  "why 同样印 -：这一面不在失败，没有「多久」这回事"
report "$(wc -l <"$FIX/range.log" | tr -d ' ')" 0 \
  "判据不成立 ⇒ 不发这一次区间查询（绿的面不付这个钱）"
report "$rc" 0 "clear ⇒ 退出码 0"

# 9c.8 窗是逐面的，必须跟着这一行走。判据表第 4 列写 24 小时时，`>=Ns` 里那个「至少」
# 覆盖的是 24 小时，不是默认的半小时。2026-10-28 实测：三面被同一个空池子 hold，
# 窗不同时长印成 `>=87005` / `>=2403` / `>=2404`——一场故障并排读成三个年纪，三个数
# 又都各自是「真的下界」。所以这一格不是格式偏好，是那个读法的前提。
printf '{"status":"success","data":{"resultType":"vector","result":[{"metric":{},"value":[1,"1"]}]}}\n' \
  >"$FIX/criterion-crit_hold.json"
printf '任务管理\tcrit_hold\tprobe_hold\t24\n' >"$FIX/criteria.tsv"
probe_matrix 86000 0 60 >"$FIX/hold-probe_hold.json"
: >"$FIX/range.log"
out="$(run)"
report "$(field 任务管理 first_reading_hold_window_s)" "first_reading_hold_window_s=86400" \
  "这一行印自己那个窗（24 小时），不是合计行上的默认半小时"
report "$(hold_num 任务管理 | awk '{print ($1 >= 85000) ? "in" : $1}')" "in" \
  "24 小时窗里 86000 秒的段首落在窗内 ⇒ 精确值"
report "$(hold_ge 任务管理)" "no" \
  "窗够长时不再印下界（这正是给长故障换长窗的意义）"
# 同一份样点，把窗换回默认半小时：段首落在窗外 ⇒ 只能说「至少」。
printf '任务管理\tcrit_hold\tprobe_hold\n' >"$FIX/criteria.tsv"
out="$(run)"
report "$(field 任务管理 first_reading_hold_window_s)" "first_reading_hold_window_s=1800" \
  "不写第 4 列 ⇒ 默认窗 1800 秒（消融：同一个段换了尺子）"
report "$(hold_ge 任务管理)" "yes" \
  "默认窗下同一段只能读出下界——两个窗读出两个答案，所以窗必须跟着行印"

# ---- 10. 面主「根本不是单元」持续多久 --------------------------------------
# 这一条问的是时间，不是瞬时：刚重启没注册的会话会自己好，从来没有心跳生产者的面主
# 不会，两者在瞬时判词上一样。六格：满窗判红、未满窗不判红、判词不是它时不判红、
# 中间断档不判红、样点取不回来算没量到、以及红的那格必须点出 unit。
rm -f "$FIX/range.json" "$FIX/range-unread"
printf '通信\tface\t8b\t-\t-\t-\t-\t-\t-\talert_notifications_channel_none\n' >"$FIX/faces.tsv"
printf '# generated_at: 2026-10-21T03:10:00+00:00\n# source_revision: 1\nface\tkind\towner\tdeputy\twitness\tvacancy_until\tvacancy_assigner\tgap_task\trevision\n通信\tface\t8b\t-\t-\t-\t-\t-\t1\n' \
  >"$FIX/graph-faces.tsv"
: >"$FIX/criteria.tsv"

# 10.1 满窗（7.5 小时）：派生判词、红、退出码 1、点名 unit。
{ series 通信 owner_idle 20 "" unknown_unit; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
matrix 通信 unknown_unit 27000 0 120 | write_matrix >"$FIX/range.json"
out="$(run)"; rc=$?
report "$rc" 1 "面主不是单元、已持续 7.5 小时 ⇒ 红，退出码 1"
report "$(field 通信 state)" "state=owner_idle_stuck" \
  "满窗 ⇒ 派生判词 owner_idle_stuck（红档）"
report "$(field 通信 owner_unit)" "owner_unit=8b" "红的那格点名 faces.tsv 第 3 列的 unit"
report "$(printf '%s' "$out" | grep -c 'why=.*已持续 7\.[0-9] 小时')" 1 \
  "why 印出已持续几小时与阈值（读数要能自己说明为什么红）"
report "$(printf '%s' "$out" | grep -c 'unit 8b 不是心跳登记里的单元')" 1 "why 里写清该叫醒谁"
report "$(printf '%s' "$out" | grep -o 'owner_idle_stuck=1')" "owner_idle_stuck=1" "合计里数得出来"

# 10.2 未满窗（2 小时）：只印时长，不判红。少了这一格，规则可能一上来就恒红。
matrix 通信 unknown_unit 7200 0 120 | write_matrix >"$FIX/range.json"
out="$(run)"; rc=$?
report "$rc" 0 "已持续 2 小时 ⇒ 不判红，退出码 0"
report "$(field 通信 state)" "state=owner_idle" "未满窗 ⇒ 判词仍是 owner_idle"
report "$(printf '%s' "$out" | awk -F'\t' '/^face=通信/{for(i=1;i<=NF;i++) if ($i ~ /^stuck_s=[0-9]+$/) print "held"}' | head -1)" \
  "held" "未满窗也印出已持续多少秒（时钟在走）"

# 10.3 判词不是 owner_idle：区间里就算有八小时的这种样点也不判——判据说的是
# 「此刻 + 持续」，只有「此刻」对上了才问历史。
{ series 通信 on_target 20; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
matrix 通信 unknown_unit 28800 0 120 | write_matrix >"$FIX/range.json"
out="$(run)"; rc=$?
report "$rc" 0 "此刻 on_target（面主在干活）⇒ 红规则不响"
report "$(field 通信 stuck_s)" "stuck_s=-" "不是这种状态的面不印时长"

# 10.4 中间断过：先从 8 小时前到 5 小时前，再从 3.5 小时前到现在。中间那 90 分钟
# 它翻回过别的状态，所以「持续」不成立——只看首样点会把它读成 8 小时。
{ series 通信 owner_idle 20 "" unknown_unit; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
{ matrix 通信 unknown_unit 28800 18000 120; matrix 通信 unknown_unit 12600 0 120; } \
  | write_matrix >"$FIX/range.json"
out="$(run)"; rc=$?
report "$rc" 0 "中间断档（翻过面又翻回来）⇒ 不判红"
report "$(field 通信 state)" "state=owner_idle" "断档 ⇒ 判词保持 owner_idle"

# 10.5 区间查询取不回来：有主体而答案是「不知道」，整份读数降为 unread，不许印绿。
: >"$FIX/range-unread"
out="$(run)"; rc=$?
report "$rc" 3 "区间查询取不回来 ⇒ 退出码 3，不判红也不判绿"
report "$(field 通信 stuck_s)" "stuck_s=unread" "没量到 ⇒ stuck_s=unread，与 0 不同形"
report "$(printf '%s' "$out" | grep -o 'face_reading_verdict=unread')" \
  "face_reading_verdict=unread" "不知道多久 ⇒ 判词 unread"
rm -f "$FIX/range-unread"

# 10.6 取回来了、但这个面在窗口里一条样点都没有（刚变成这样）：按 0 记，不判红。
printf '{"status":"success","data":{"resultType":"matrix","result":[]}}\n' >"$FIX/range.json"
out="$(run)"; rc=$?
report "$rc" 0 "区间里没有样点 ⇒ 不判红"
report "$(field 通信 stuck_s)" "stuck_s=0" "刚变成这样 ⇒ 已持续 0 秒"

# 10.8 两段之间翻回过绿：`stuck_s` 量的是**最后这一段**的长度，不是窗口里第一条黄
# 样点到现在。2026-10-22 实测：变更管理面先黄四分钟、转绿半个多小时、又黄回来，
# 印出来的却是 2289 秒——读的人以为已经卡了 38 分钟，实际只卡了两分钟。
{ series 通信 owner_idle 20 "" unknown_unit; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
{ matrix 通信 unknown_unit 2400 2160 120; matrix 通信 unknown_unit 120 0 60; } \
  | write_matrix >"$FIX/range.json"
out="$(run)"; rc=$?
report "$rc" 0 "两段都在窗口里、中间断过 ⇒ 不判红"
held="$(printf '%s' "$out" | awk -F'\t' '/^face=通信/{for(i=1;i<=NF;i++) if ($i ~ /^stuck_s=[0-9]+$/) {sub("stuck_s=","",$i); print $i}}' | head -1)"
report "$([ -n "$held" ] && [ "$held" -le 300 ] && echo yes || echo no)" yes \
  "stuck_s 只量最后一段连续样点（这里 ≤300 秒），不从窗口里第一条黄样点算起"

# 10.7 名册与库不一致：`owner_unit=` 必须是**被评估的那条记录**里的名字，名册值另起
# 一列。2026-10-21 的真实形状：`资源管理` 名册写 `operator`（活着，presence 600 秒
# 续一次），库里写着 `c2`（已退场）。旧版把名册值印在 `owner_unit=` 上，而判词与
# `cause` 取自库——一行里两个名字，读的人去叫醒一个正在船上的人，真正被问到的那一个
# 一个字都不在那一行里。判据：两格不等时两列都出现，且红句子点的是库里的名字。
printf '资源管理\tface\toperator\t-\t-\t-\t-\t-\t-\t-\n' >"$FIX/faces.tsv"
printf '# generated_at: 2026-10-21T03:10:00+00:00\n# source_revision: 1\nface\tkind\towner\tdeputy\twitness\tvacancy_until\tvacancy_assigner\tgap_task\trevision\n资源管理\tface\tc2\t-\t-\t-\t-\t-\t1\n' \
  >"$FIX/graph-faces.tsv"
{ series 资源管理 owner_idle 20 "" unknown_unit; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
matrix 资源管理 unknown_unit 27000 0 120 | write_matrix >"$FIX/range.json"
out="$(run)"; rc=$?
report "$rc" 1 "库里面主已退场、持续满窗 ⇒ 红，退出码 1"
report "$(field 资源管理 owner_unit)" "owner_unit=c2" \
  "owner_unit 取库投影：这一行判的是 c2，names 就得是 c2"
report "$(field 资源管理 roster_owner)" "roster_owner=operator" \
  "名册值另起一列（两格不等才出现），不并进 owner_unit"
report "$(printf '%s' "$out" | grep -c 'unit c2 不是心跳登记里的单元')" 1 \
  "why 点的是库里那个名字，不是名册里活着的那个"

# 两格相等时 `roster_owner=` 不出现：一列只在「不一致」时存在，常驻的话读的人要
# 每次自己去比两个名字，而这正是这一列要免掉的事。
printf '通信\tface\t8b\t-\t-\t-\t-\t-\t-\t-\n' >"$FIX/faces.tsv"
printf '# generated_at: 2026-10-21T03:10:00+00:00\n# source_revision: 1\nface\tkind\towner\tdeputy\twitness\tvacancy_until\tvacancy_assigner\tgap_task\trevision\n通信\tface\t8b\t-\t-\t-\t-\t-\t1\n' \
  >"$FIX/graph-faces.tsv"
{ series 通信 on_target 20; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
out="$(run)"; rc=$?
report "$(field 通信 owner_unit)" "owner_unit=8b" "一致时 owner_unit 照常印"
report "$(printf '%s' "$out" | grep -c 'roster_owner=')" 0 \
  "一致时不印 roster_owner（这一列只在两份账打架时存在）"

# ---- 11. 真判据表里每一行都接得上面 --------------------------------------
# 判据是「面 → 一条 expr」，面名是手写的整格（`token 管理` 这种带空格的整格写）。面名差
# 一个字，读面就永远不把这条判据贴到那一面上，该面印 `-`——与「还没人写判据」逐字同形，
# 「一条判据从来没生效过」于是在任何读数上都看不见。这一节读**真的**两份表，不造夹具：
# 夹具只能证明读面认得自己造的标本，证明不了表里那几行的面名拼得对。
# 判据表已不在仓里（2026-11-14 起），真表只在平台投影里；本机没有投影时本节整段
# 记 check——拿夹具顶替只能证明读面认得自造的 expr，证明不了表里那几行。
real_criteria=""
# shellcheck source=../governance-declarations.sh
if source "$HERE/../governance-declarations.sh" && declarations_table_resolve face-reading-criteria \
    && [ "$DECLARATION_TABLE_SOURCE" = projection ]; then
    real_criteria="$DECLARATION_TABLE_PATH"
else
    printf 'check %s\n' "判据表投影不在本机：判据表那几格与真 expr 没判（不是判过）"
fi
# 判的是**读面自己认的形状**，不是此刻表里恰好几格：读面只取第 1、2 列（面、expr），
# `probe`／`hours` 是可选的旁注——缺 `hours` 取默认窗、写坏了也取默认窗（`写坏不猜`）。
# 所以下界是「至少两格且 expr 非空」，不是「恰好 2 或 4 格」。写成后者是把今天的列数
# 钉进夹具：表下一次加列（`probe`、`hours` 之后还会有）这条判据会红第二次，而红的原因
# 不是有人写错了行。2026-10-20 实测过一次：上一版写死「恰好两格」，`probe`／`hours`
# 一进来就红，红的是判据不是表。
if [ -n "$real_criteria" ]; then
    report "$(awk -F'\t' '!/^#/ && NF>0 && (NF<2 || $2=="") {bad++} END{print bad+0}' "$real_criteria")" 0 \
      "判据表每一行至少两格（面、expr）且 expr 非空；多出来的列是旁注，不按列数判"
    # 面表已不在仓里（2026-11-14 起）：面名只有平台投影里有。本机没有投影时这一格
    # **没判**——拿一份手写夹具顶替只能证明「读面认得自造的名字」。
    # shellcheck source=../faces-table.sh
    if source "$HERE/../faces-table.sh" && faces_table_resolve && [ "$FACE_TABLE_SOURCE" = projection ]; then
        report "$(awk -F'\t' 'NR==FNR{if($0!~/^#/) known[$1]=1; next} !/^#/ && NF>0 && !($1 in known) {print $1}' \
          "$FACE_TABLE_PATH" "$real_criteria" | tr '\n' ' ')" "" \
          "判据表的每个面名都在面表里逐字存在（差一个字＝这条判据永远贴不上去）"
    else
        printf 'check %s\n' "面表投影不在本机：判据表面名与面表的对账没判（不是判过）"
    fi
    # 读面按面名建字典，后一行盖前一行：同一个面写两条判据时，前一条静默失效。
    report "$(awk -F'\t' '!/^#/ && NF>0 {print $1}' "$real_criteria" | sort | uniq -d | tr '\n' ' ')" "" \
      "同一个面没有两条判据（后一行会盖住前一行，没人知道哪条在判）"
    # 池子那一格按**短窗**算，不许回到 30 分钟。2026-10-20 的现网标本：`max(llm_pool_available)`
    # 与 1m/5m/10m 窗全是 0（池子干了、63,100 次调用被 circuit 拒），只有 30m 窗还是 1——那个 1
    # 来自两个**已经不在了的 Pod** 的最后一个样点，`max_over_time` 照算。于是判据返回空、读面印
    # `clear`，而同一行还印着 `first_reading=llm_pool_available=0`：一次枯竭最多 30 分钟看不见。
    # 「窗口里有样点、序列此刻不在」这一格的语义现在由真 promtool 求值钉住
    # （`cogneva-face-criteria-red-proof-token.test.sh`（待建：随 N84 面族搬）：三坏法＋一条健康基线＋两条窗宽消融）。
    # 这里钉的是窗宽这个**结构**——判据是表里的一条 PromQL，读面只认它的返回行，窗宽改了一个
    # 字读面看不出来，而两种窗宽在现网标本上给出相反的判词。
    token_expr="$(awk -F'\t' '$1=="token 管理"{print $2}' "$real_criteria")"
    report "$(printf '%s' "$token_expr" | grep -o 'max_over_time(llm_pool_available\[30m\])' | wc -l)" 0 \
      "token 判据不用 30 分钟的池子窗（已死序列的最后一个样点会被算成现在的值）"
    report "$(printf '%s' "$token_expr" | grep -o 'max_over_time(llm_pool_available\[5m\])' | wc -l)" 2 \
      "token 判据的两处池子窗都是 5 分钟（检测延迟上界＝窗宽＋一个抓取间隔）"
    report "$(printf '%s' "$token_expr" | grep -o 'absent_over_time(llm_pool_available\[5m\])' | wc -l)" 1 \
      "缺席腿也是 5 分钟：整族停了就是没读数（原来 30 分钟，会让停更 20 分钟读成 clear）"

    # ---- 11.1 可观测与告警欠的读数：真判据两边都要能走 --------------------------
    # 这一面欠的是「进程手里的规则集与 ConfigMap 声明的是不是同一份」。2026-10-20 之前它只有
    # 读数、没有判据：`cogneva_alert_rule_count{state="agrees"}` 读 0 时面板上只是少一格绿，
    # 没有任何东西会红。本节拿**真表里那一句**（不自造 expr，自造的标本只证明读面认得自己）
    # 走两个方向：喂一条命中行 ⇒ hold 且退出码 1；喂空结果 ⇒ clear 且退出码 0。只会红不会绿
    # 与只会绿不会红同样是坏的判据，所以两边各要一格。
    obs_expr="$(awk -F'\t' '$1=="可观测与告警"{print $2}' "$real_criteria")"
    report "$(printf '%s' "$obs_expr" | grep -c 'absent_over_time')" 1 \
      "缺样本自己占一条腿：没有样点时 max_over_time 返回空集、等零比较也返回空集，两处都不会触发"
    report "$(printf '%s' "$obs_expr" | grep -c 'state="agrees"')" 1 \
      "判据读的是发布侧真实的那一格（state=\"agrees\"），不是它自己的说法"
    printf '可观测与告警\tface\tworker\t-\t-\t-\t-\t-\t-\t-\t-\t-\t-\n' >"$FIX/faces.tsv"
    printf '可观测与告警\t%s\n' "$obs_expr" >"$FIX/criteria.tsv"
    { series 可观测与告警 on_target 20; } >"$FIX/rows"
    write_result <"$FIX/rows" >"$FIX/result.json"
    printf '{"status":"success","data":{"resultType":"vector","result":[{"metric":{"state":"agrees"},"value":[1,"0"]}]}}\n' \
      >"$FIX/criterion-$obs_expr.json"
    out="$(run)"; rc=$?
    report "$(field 可观测与告警 first_reading_fail)" "first_reading_fail=hold" \
      "判据命中（规则集对不上）⇒ hold：这一面欠的读数此刻在失败"
    report "$rc" 1 "判据命中 ⇒ 退出码 1，看护者从 systemctl 就能看见"
    report "$(printf '%s' "$out" | grep -o 'first_reading_fail_held=可观测与告警')" \
      "first_reading_fail_held=可观测与告警" "红的那一行点名是这一面"
    printf '{"status":"success","data":{"resultType":"vector","result":[]}}\n' \
      >"$FIX/criterion-$obs_expr.json"
    out="$(run)"; rc=$?
    report "$(field 可观测与告警 first_reading_fail)" "first_reading_fail=clear" \
      "判据返回空（规则集一致）⇒ clear：这一面不是恒红"
    report "$rc" 0 "clear ⇒ 退出码 0"
fi

# ---- N. 生产的那条读法：解析器选投影之后，名册仍要单独读 ---------------------
# `run()` 注入了 `COGNEVA_FACES_TSV` 与 `COGNEVA_FACES_ROSTER_TSV`，于是面表与名册是同一个
# 文件——`roster_owner=` 那一格在这个形状里当然会响。生产没有注入：投影 13 列时解析会
# **选投影**，而这一格要是也从那份表里取名册，就是投影比投影，永远相等、永远不印。
# 2026-10-26 现网实测正是这个形状：名册写 worker、投影写 f5，十六面都该印这一格，一行
# 也没印。所以这一节不给名册注入，让两份账真走不同的来源（2026-11-14 起仓里没有名册
# 文件，第二个来源由夹具自己给）。
# shellcheck disable=SC2120 # 同 run_timer：无参是一拍，带参是复算
run_prod() {
  PATH="$FIX/bin:$PATH" COGNEVA_KUBECTL_SUDO=0 COGNEVA_KUBECTL=kubectl \
    COGNEVA_FACE_EMPTY_RETRY_SLEEP=0 \
    COGNEVA_FACE_STATE="$FIX/state.txt" \
    COGNEVA_FACES_ROSTER_TSV="$FIX/roster.tsv" \
    COGNEVA_FACE_CRITERIA_TSV="$FIX/criteria.tsv" \
    COGNEVA_FACE_PROJECTION_TSV="$FIX/graph-wide.tsv" \
    bash "$SCRIPT" "$@"
}
# 13 列的库投影（解析器只认这个宽度），面主 f5；名册写 worker。
printf '# generated_at: 2026-10-26T19:40:26+00:00\n# source_revision: 4\nface\tkind\towner\tdeputy\twitness\ttime_share\tvacancy_until\tvacancy_assigner\tgap_task\tfirst_reading\tentry_path\tupdated_at\tsource_fronts\n通信\tface\tf5\t-\t-\t-\t-\t-\t-\t-\t-\t-\t-\n' \
  >"$FIX/graph-wide.tsv"
printf '通信\tface\tworker\t-\t-\t-\t-\t-\t-\t-\n' >"$FIX/roster.tsv"
{ series 通信 on_target 20; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"
out="$(run_prod)"; rc=$?
# 前提先钉住：这一格是 f5 才说明解析真的选了投影；若解析回落到名册，两列都会是 worker，
# 下一格就会因为「同一份文件」而假绿。
report "$(field 通信 owner_unit)" "owner_unit=f5" "生产形状：解析选了库投影（面主 f5）"
report "$(field 通信 roster_owner)" "roster_owner=worker" \
  "名册单独读：投影与名册不等时这一格必须响（这一格曾经永不出现）"
report "$rc" 0 "多印一格不改判词、不改退出码"

# 两份账一致 ⇒ 不印这一格（它回答的是「不一致」，不是「名册说了什么」）。
printf '通信\tface\tf5\t-\t-\t-\t-\t-\t-\t-\n' >"$FIX/roster.tsv"
out="$(run_prod)"; rc=$?
report "$(printf '%s' "$out" | grep -c 'roster_owner=')" 0 "两份账一致 ⇒ 不印 roster_owner"

# 名册读不到 ⇒ 没有这一格，也不是「一致」：缺席与相等长得一样，但这里只能印没有。
rm -f "$FIX/roster.tsv"
out="$(run_prod)"; rc=$?
report "$(printf '%s' "$out" | grep -c 'roster_owner=')" 0 "名册读不到 ⇒ 这一格没有（不编造一致）"
report "$rc" 0 "名册缺席不改判词"

# ---- N+1. 判据表是图里的声明：投影读不到时说「没判」，不说「没人写」 ----------
# 仓里没有判据表的副本了，读者只能读 `governance project` 写出的那份。读不到时每一面
# 印 `unread` 并点名——把机器的缺席印成 `-`（还没人写判据）会让欠账与故障分不开。
run_projection() { # <state-dir>
  local state="$1"
  shift
  PATH="$FIX/bin:$PATH" COGNEVA_KUBECTL_SUDO=0 COGNEVA_KUBECTL=kubectl \
    COGNEVA_FACE_EMPTY_RETRY_SLEEP=0 \
    COGNEVA_FACE_STATE="$FIX/state.txt" \
    COGNEVA_GOVERNANCE_STATE="$state" \
    COGNEVA_FACES_TSV="$FIX/faces.tsv" \
    COGNEVA_FACE_PROJECTION_TSV="$FIX/graph-faces.tsv" \
    bash "$SCRIPT" "$@"
}
mkdir -p "$tmp/state-empty" "$tmp/state-ok"
{ series 通信 on_target 20; } >"$FIX/rows"
write_result <"$FIX/rows" >"$FIX/result.json"

out="$(run_projection "$tmp/state-empty" 2>"$tmp/err")"; rc=$?
report "$(grep -c 'check 面判据投影读不到' "$tmp/err")" 1 "投影不在 ⇒ stderr 点名这一格没判"
report "$(printf '%s' "$out" | awk -F'\t' -v f="face=通信" '$1 == f { for (i = 1; i <= NF; i++) if ($i ~ /^first_reading_fail=/) print $i }')" \
  "first_reading_fail=unread" "判据表读不到 ⇒ unread（不是「没人写判据」的 -）"
report "$rc" 3 "判据表读不到 ⇒ 判词 unread、退出码 3（不知道不上报成 ok）"

# 投影在、这一面没有行 ⇒ 真的没人写判据：`-`，且不印 check。
printf '另一面\tx > 0\n' >"$tmp/state-ok/face-reading-criteria.tsv"
out="$(run_projection "$tmp/state-ok" 2>"$tmp/err")"; rc=$?
report "$(grep -c 'check 面判据' "$tmp/err")" 0 "投影读得出 ⇒ 不印 check"
report "$(printf '%s' "$out" | awk -F'\t' -v f="face=通信" '$1 == f { for (i = 1; i <= NF; i++) if ($i ~ /^first_reading_fail=/) print $i }')" \
  "first_reading_fail=-" "投影里没有这一面 ⇒ -（还没人写判据）"
report "$rc" 0 "退出码仍是 0"

printf '\n%d ok, %d fail\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
