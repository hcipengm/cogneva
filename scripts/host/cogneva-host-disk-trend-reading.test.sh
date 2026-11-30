#!/usr/bin/env bash
# principle: feedback_a_bound_whose_only_raise_me_signal_is_pass_failure_never_asks_to_be_raised
# principle: feedback_a_line_split_by_a_scrape_gap_must_be_merged_not_picked
# principle: feedback_a_line_that_stopped_three_beats_ago_must_read_unread_not_growing
# principle: feedback_the_reading_must_print_the_statistic_the_verdict_names
# principle: feedback_a_water_level_answers_whether_to_act_not_how_long_is_left
# principle: feedback_a_net_rate_hides_the_churn_that_produces_it
# principle: feedback_a_failure_the_producer_shows_by_printing_nothing_is_not_a_label_value
# principle: feedback_a_window_and_its_recent_segment_must_use_one_estimator
# principle: feedback_two_rulers_for_one_percentage_must_meet_at_the_actor
# `cogneva-host-disk-trend-reading.sh` 的离线测试：Prometheus 响应换成文件，不碰集群。
#
# 判三件事：
#   一（方向与可读性）：每天吃掉固定量 ⇒ growing 且天数自洽；不动 ⇒ flat 且**不许**印天数；
#       在涨 ⇒ shrinking；只有一点／没有 avail.json ⇒ unread（退出码 3）而不是 flat；
#       size 取不回来 ⇒ 触发线那几行整块不印；多条序列 ⇒ 取样本最多那条并印条数；
#       中间一个孤立尖峰不改方向（最小二乘，不是首尾两点）。
#   二（净值要拆）：锯齿形状下毛消耗与回收分别记，回收不抵掉写的量。
#   三（最近一段）：加速段里最近 24 小时的斜率必须大于整窗斜率，写满天数必须更短。
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SCRIPT="$HERE/cogneva-host-disk-trend-reading.sh"
[ -f "$SCRIPT" ] || { echo "FAIL: 读数脚本不在：$SCRIPT" >&2; exit 1; }

pass=0; fail=0
ok()  { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL- %s\n' "$1" >&2; fail=$((fail + 1)); }
ck_has() {
  if grep -qF -- "$2" < <(printf '%s\n' "$3"); then ok "$1"; else
    printf 'FAIL- %s\n        期望含：%s\n' "$1" "$2" >&2
    printf '%s\n' "$3" | sed 's/^/        实得: /' | head -25 >&2
    fail=$((fail + 1))
  fi
}
ck_absent() {
  if grep -qF -- "$2" < <(printf '%s\n' "$3"); then
    printf 'FAIL- %s\n        不该出现：%s\n' "$1" "$2" >&2; fail=$((fail + 1))
  else ok "$1"; fi
}
ck_rc() { if [ "$2" = "$3" ]; then ok "$1"; else
  printf 'FAIL- %s（期望退出码 %s，实得 %s）\n' "$1" "$2" "$3" >&2; fail=$((fail + 1)); fi; }
field() { printf '%s\n' "$1" | awk -F= -v k="$2" '$1==k {sub(/^[^=]*=/,""); print; exit}'; }
nearly() { awk -v a="$2" -v b="$3" 'BEGIN{d=a-b; if(d<0)d=-d; ex=(a<0?-a:a)*0.02+0.05; exit !(d<=ex)}'; }
nearly_ck() { if nearly x "$2" "$3"; then ok "$1"; else bad "$1（期望 $2，实得 $3）"; fi; }

WORK="$(mktemp -d)"; trap 'rm -rf "$WORK"' EXIT
run() { COGNEVA_DISK_TREND_DIR="$1" bash "$SCRIPT" 2>&1; }
run_at() { COGNEVA_DISK_TREND_DIR="$1" COGNEVA_DISK_TREND_NOW="$2" bash "$SCRIPT" 2>&1; }
GiB=1073741824
GIB=1073741824

# 造一份 query_range 响应：vals = "t:v" 若干，逗号分隔。
mk() { # $1=目录 $2=avail 点列 $3=size 点列（可为空） $4=保留块 GiB（默认 size 的 5%）
  mkdir -p "$1"
  python3 -I - "$1" "$2" "$3" "${4:-}" <<'PY'
import json, sys
d, avail, size, reserved = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
def vals(spec):
    out = []
    for pair in spec.split(","):
        t, v = pair.split(":")
        out.append([int(t), str(float(v))])
    return out
def write(name, pts):
    payload = {"status": "success", "data": {"resultType": "matrix", "result": [
        {"metric": {"__name__": name, "device": "/dev/mapper/ubuntu--vg-ubuntu--lv",
                    "mountpoint": "/", "fstype": "ext4"}, "values": pts}]}}
    fname = {"avail": "avail.json", "size": "size.json", "free": "free.json"}[name.split("_")[2]]
    with open(d + "/" + fname, "w") as f:
        json.dump(payload, f)
av = vals(avail)
write("node_filesystem_avail_bytes", av)
if size:
    sv = vals(size)
    write("node_filesystem_size_bytes", sv)
    # free 与 avail 差的是 root 保留块。刹车读 df 的 Use%，它的分母要把保留块排除，
    # 所以夹具必须给出 free，否则触发线落不到刹车那把尺子上。
    r = float(reserved) if reserved else float(sv[-1][1]) * 0.05
    write("node_filesystem_free_bytes", [[t, str(float(v) + r)] for t, v in av])
PY
}

# ---- 一、方向与可读性 ----

# 1. 每天吃掉 40 GiB：7 天前 600 GiB，今天 320 GiB。
mk "$WORK/grow" "1700000000:$((600*GiB)),1700086400:$((560*GiB)),1700172800:$((520*GiB)),1700259200:$((480*GiB)),1700345600:$((440*GiB)),1700432000:$((400*GiB)),1700518400:$((360*GiB)),1700604800:$((320*GiB))" "1700000000:$((936*GiB)),1700604800:$((936*GiB))"
out="$(run "$WORK/grow")"; rc=$?
ck_rc "容器在长时退出码 0" 0 "$rc"
ck_has "判词是 growing" "disk_trend=growing" "$out"
ck_has "首点" "avail_start_gib=600.0" "$out"
ck_has "末点" "avail_now_gib=320.0" "$out"
ck_has "七天少了 280 GiB" "delta_gib=-280.0" "$out"
ck_has "最小二乘速率＝每天吃 40 GiB" "used_growth_gib_per_day=40.0" "$out"
# 触发线落在**刹车那把尺子**上（df 的 Use%，分母不含 root 保留块），不是 size 的 30%。
# 夹具的保留块是 size 的 5%（46.8 GiB），所以 70% 处 avail = 0.3/0.7*(936-46.8-320)=243.9。
ck_has "触发线在刹车那把尺子上" "avail_at_trigger_gib=243.9" "$out"
ck_has "两把尺子都印出来" "used_pct_node_exporter=65.8" "$out"
ck_has "两把尺子都印出来（刹车）" "used_pct_brake=64.0" "$out"
ck_has "到触发线还有 76.1 GiB" "days_to_trigger=1.9" "$out"
ck_has "写满还有 8 天" "days_to_full=8.0" "$out"
ck_has "多条序列时印条数" "series_matched=1" "$out"

# 1b. 提前期是**一条读数**，界由它减出来：余量 = 提前期 − 到满／到线还剩几天。
# 判的是关系不是常数——换一个提前期，余量必须跟着换（常数在这里会两格同值、红不出来）。
ck_has "到期提前期自己是一条读数" "full_lead_days=7" "$out"
ck_has "触发线提前期自己是一条读数" "trigger_lead_days=1" "$out"
nearly_ck "到期余量＝到满天数−提前期（负数即不够）" \
  "$(awk -v a="$(field "$out" days_to_full_recent)" -v b="$(field "$out" full_lead_days)" 'BEGIN{printf "%.1f", a-b}')" \
  "$(field "$out" days_to_full_recent_margin)"
nearly_ck "触发线余量＝到线天数−提前期（负数即不够）" \
  "$(awk -v a="$(field "$out" days_to_trigger)" -v b="$(field "$out" trigger_lead_days)" 'BEGIN{printf "%.1f", a-b}')" \
  "$(field "$out" days_to_trigger_margin)"
nearly_ck "最近一段的触发线余量同一条关系" \
  "$(awk -v a="$(field "$out" days_to_trigger_recent)" -v b="$(field "$out" trigger_lead_days)" 'BEGIN{printf "%.1f", a-b}')" \
  "$(field "$out" days_to_trigger_recent_margin)"
out2="$(COGNEVA_DISK_TREND_DIR="$WORK/grow" COGNEVA_HOST_DISK_FULL_LEAD_DAYS=30 bash "$SCRIPT" 2>&1)"
nearly_ck "换一个提前期，余量跟着换（到满天数−30）" \
  "$(awk -v a="$(field "$out2" days_to_full_recent)" -v b="$(field "$out2" full_lead_days)" 'BEGIN{printf "%.1f", a-b}')" \
  "$(field "$out2" days_to_full_recent_margin)"
ck_has "换的提前期印在读数上" "full_lead_days=30" "$out2"

# 1c. 提前期这个政策输入自己的守卫：0 不是「立刻到」的意思，是写错了。
out3="$(COGNEVA_HOST_DISK_FULL_LEAD_DAYS=0 bash "$SCRIPT" 2>&1)"; rc3=$?
ck_rc "提前期 0 ⇒ 退 2" 2 "$rc3"
ck_has "提前期 0 说清是哪个输入、错在哪" "到期提前期不是正整数" "$out3"

# 2. 可用空间不动 ⇒ flat，且不许印 days_to_full。
mk "$WORK/flat" "1700000000:$((300*GiB)),1700086400:$((300*GiB)),1700172800:$((300*GiB)),1700259200:$((300*GiB))" "1700259200:$((936*GiB))"
out="$(run "$WORK/flat")"; rc=$?
ck_rc "不动时退出码 0" 0 "$rc"
ck_has "判词是 flat" "disk_trend=flat" "$out"
ck_absent "没有斜率就不印天数" "days_to_full=" "$out"
ck_absent "没有斜率就没有到期余量（不补 0）" "days_to_full_recent_margin=" "$out"

# 3. 可用空间在涨 ⇒ shrinking。
mk "$WORK/shrink" "1700000000:$((300*GiB)),1700086400:$((340*GiB)),1700172800:$((380*GiB)),1700259200:$((420*GiB))" ""
out="$(run "$WORK/shrink")"; rc=$?
ck_has "判词是 shrinking" "disk_trend=shrinking" "$out"
ck_absent "缩的时候不印写满天数" "days_to_full=" "$out"

# 4. 只有一点 ⇒ 量不出方向。
mk "$WORK/one" "1700000000:$((300*GiB))" ""
out="$(run "$WORK/one")"; rc=$?
ck_rc "只有一点退出码 3" 3 "$rc"
ck_has "只有一点判读不到" "disk_trend=unread" "$out"
ck_has "说清是两点不够" "两点以上" "$out"

# 5. 注入目录里没有 avail.json。
out="$(run "$WORK/does-not-exist")"; rc=$?
ck_rc "没有 avail.json 退出码 3" 3 "$rc"
ck_has "没有 avail.json 判读不到" "disk_trend=unread" "$out"

# 6. size 取不回来 ⇒ size_gib=n/a，触发线那几块整块不印。
out="$(run "$WORK/shrink")"
ck_has "size 取不到就印 n/a" "size_gib=n/a" "$out"
ck_absent "size 取不到时不猜触发线" "days_to_trigger=" "$out"

# 6b. size 在、free 不在 ⇒ 触发线落不到刹车那把尺子上，明说，不许拿 size 顶替。
d="$WORK/nofree"
mk "$d" "1700000000:$((600*GiB)),1700604800:$((320*GiB))" "1700000000:$((936*GiB)),1700604800:$((936*GiB))"
rm -f -- "$d/free.json"
out="$(run "$d")"; rc=$?
ck_rc "缺 free 退 0（趋势照读）" 0 "$rc"
ck_has "缺 free：刹车那把尺子印 n/a" "used_pct_brake=n/a" "$out"
ck_has "缺 free：说清触发线落不下来" "avail_at_trigger_gib=n/a" "$out"
ck_absent "缺 free：不拿 size 顶替触发线" "days_to_trigger=" "$out"

# 7. 两个文件系统 ⇒ 取样本多的那个，并把条数印出来（同一挂载点上不同 device 是两台文件系统）。
mkdir -p "$WORK/multi"
python3 -I - "$WORK/multi" "$GiB" <<'PY'
import json, sys
d, gib = sys.argv[1], float(sys.argv[2])
def entry(dev, pts):
    return {"metric": {"device": dev, "mountpoint": "/"},
            "values": [[t, str(v)] for t, v in pts]}
short = entry("/dev/sdb1", [(1700000000, 100 * gib), (1701814400, 90 * gib)])
long = entry("/dev/mapper/ubuntu--vg-ubuntu--lv",
             [(1700000000, 600 * gib), (1700777600, 500 * gib),
              (1701296000, 400 * gib), (1701814400, 300 * gib)])
json.dump({"status": "success", "data": {"resultType": "matrix", "result": [short, long]}},
          open(d + "/avail.json", "w"))
PY
out="$(run "$WORK/multi")"; rc=$?
ck_has "两条序列印条数" "series_matched=2" "$out"
ck_has "两个文件系统印组数" "filesystems_matched=2" "$out"
ck_has "取样本多的那条（600→300）" "avail_now_gib=300.0" "$out"
ck_has "取样本多的那条的设备" "device=/dev/mapper/ubuntu--vg-ubuntu--lv" "$out"

# 7b. 同标签的两条序列（抓取断过一次）⇒ 按时间戳并起来，不挑一条。
# 挑样本多的一条＝读到断点前的世界（2026-10-22 实测差 20 GiB、差四小时）；
# 挑最新的一条＝只剩断点之后那几小时，斜率成了三小时的斜率。两样都不许。
mkdir -p "$WORK/split"
python3 -I - "$WORK/split" "$GiB" <<'PY'
import json, sys
d, gib = sys.argv[1], float(sys.argv[2])
dev = "/dev/mapper/ubuntu--vg-ubuntu--lv"
def entry(pts):
    return {"metric": {"device": dev, "fstype": "ext4", "mountpoint": "/"},
            "values": [[t, str(v)] for t, v in pts]}
old = entry([(1700000000, 600 * gib), (1700086400, 570 * gib),
             (1700172800, 540 * gib), (1700259200, 510 * gib)])
new = entry([(1700345600, 480 * gib), (1700432000, 450 * gib)])
json.dump({"status": "success", "data": {"resultType": "matrix", "result": [old, new]}},
          open(d + "/avail.json", "w"))
PY
out="$(run "$WORK/split")"; rc=$?
ck_has "同标签两条＝一个文件系统" "filesystems_matched=1" "$out"
ck_has "断点前后并起来：现在读到的是最新那段" "avail_now_gib=450.0" "$out"
ck_has "断点前后并起来：历史不丢（六点、五天）" "samples=6 step_seconds=3600" "$out"
ck_has "断点前后并起来：斜率按并起来的六点算" "used_growth_gib_per_day=30.0" "$out"

# 8. 中间一个孤立尖峰不改方向：最小二乘不是首尾两点。
mk "$WORK/spike" "1700000000:$((600*GiB)),1700086400:$((560*GiB)),1700172800:$((900*GiB)),1700259200:$((480*GiB)),1700345600:$((440*GiB)),1700432000:$((400*GiB)),1700518400:$((360*GiB)),1700604800:$((320*GiB))" ""
out="$(run "$WORK/spike")"
ck_has "尖峰不改方向" "disk_trend=growing" "$out"

# ---- 二、净值要拆成毛消耗与回收 ----

# 造一段等步长的序列：fixture <目录> <起始 GiB> <每小时增量 GiB，负数=在吃盘>
fixture() {
    mkdir -p "$1"
    python3 - "$1" "$2" "$3" "$GIB" <<'PY'
import json, sys
d, start_gib, step_gib, gib = sys.argv[1], float(sys.argv[2]), float(sys.argv[3]), int(sys.argv[4])
t0 = 1791500000
vals = [[t0 + i * 3600, str(int((start_gib + i * step_gib) * gib))] for i in range(7 * 24 + 1)]
json.dump({"data": {"result": [{"metric": {"device": "/dev/x", "mountpoint": "/"}, "values": vals}]}},
          open(d + "/avail.json", "w"))
vals = [[t, str(1000 * gib)] for t, _ in vals]
json.dump({"data": {"result": [{"metric": {"device": "/dev/x", "mountpoint": "/"}, "values": vals}]}},
          open(d + "/size.json", "w"))
PY
}

# 9. 稳定下降，没有回收。
fixture "$WORK/steady" 800 -1
out="$(run "$WORK/steady")"; rc=$?
ck_rc "稳定下降：退出码 0" 0 "$rc"
nearly_ck "毛消耗＝24 GiB/天" 24 "$(field "$out" gross_rate_gib_per_day)"
nearly_ck "回收≈0" 0 "$(field "$out" reclaim_rate_gib_per_day)"
ck_has "没有大回收" "big_reclaims_over_10gib=0" "$out"
nearly_ck "最近 24 小时斜率＝24 GiB/天" 24 "$(field "$out" recent_rate_gib_per_day)"

# 10. 锯齿——中途一次大回收，净仍是下降。
mkdir -p "$WORK/sawtooth"
python3 - "$WORK/sawtooth" "$GIB" <<'PY'
import json, sys
d, gib = sys.argv[1], int(sys.argv[2])
t0 = 1791500000
vals = []
for i in range(7 * 24 + 1):
    v = 1200 - i * 3.0           # 每小时吃 3 GiB
    if i >= 48:
        v += 200                 # 一次 +200 GiB 的成批回收（此后一直在这条新台阶上）
    vals.append([t0 + i * 3600, str(int(v * gib))])
json.dump({"data": {"result": [{"metric": {"device": "/dev/x"}, "values": vals}]}}, open(d + "/avail.json", "w"))
json.dump({"data": {"result": [{"metric": {"device": "/dev/x"}, "values": [[t, str(900 * gib)] for t, _ in vals]}]}}, open(d + "/size.json", "w"))
PY
out="$(run "$WORK/sawtooth")"
ck_has "锯齿：认出一条 >10 GiB 的回收" "big_reclaims_over_10gib=1" "$out"
nearly_ck "锯齿：毛消耗仍是 72 GiB/天（回收不抵掉写的量）" 72 "$(field "$out" gross_rate_gib_per_day)"
nearly_ck "锯齿：回收被单独记下来" 200 "$(field "$out" reclaimed_gib)"
if awk -v g="$(field "$out" gross_rate_gib_per_day)" -v u="$(field "$out" used_growth_gib_per_day)" 'BEGIN{exit !(u < g && u > 0)}'; then
  ok "锯齿：净斜率小于毛消耗"
else bad "锯齿：净斜率小于毛消耗（毛=$(field "$out" gross_rate_gib_per_day) 净=$(field "$out" used_growth_gib_per_day)）"; fi

# ---- 三、最近一段明显快于整窗 ----

# 11. 前六天每天慢、最后 24 小时猛吃：整窗斜率会把它抹平，最近斜率不会。
mkdir -p "$WORK/accelerate"
python3 - "$WORK/accelerate" "$GIB" <<'PY'
import json, sys
d, gib = sys.argv[1], int(sys.argv[2])
t0 = 1791500000
vals = []
for i in range(7 * 24 + 1):
    v = 900.0
    if i <= 7 * 24 - 24:
        v -= i * 0.2             # 前面每小时吃 0.2
    else:
        v = (900 - (7 * 24 - 24) * 0.2) - (i - (7 * 24 - 24)) * 4.0   # 最后 24 小时每小时吃 4
    vals.append([t0 + i * 3600, str(int(v * gib))])
json.dump({"data": {"result": [{"metric": {"device": "/dev/x"}, "values": vals}]}}, open(d + "/avail.json", "w"))
json.dump({"data": {"result": [{"metric": {"device": "/dev/x"}, "values": [[t, str(1200 * gib)] for t, _ in vals]}]}}, open(d + "/size.json", "w"))
# 保留块 5%：触发线要落在刹车那把尺子上，没有 free 就落不下来（days_to_trigger 不印）。
json.dump({"data": {"result": [{"metric": {"device": "/dev/x"}, "values": [[t, str(int(float(v) + 1200 * gib * 0.05))] for t, v in vals]}]}}, open(d + "/free.json", "w"))
PY
out="$(run "$WORK/accelerate")"
nearly_ck "加速段：最近 24 小时斜率≈96 GiB/天" 96 "$(field "$out" recent_rate_gib_per_day)"
if awk -v r="$(field "$out" recent_rate_gib_per_day)" -v w="$(field "$out" used_growth_gib_per_day)" 'BEGIN{exit !(r > w)}'; then
  ok "加速段：最近斜率大于整窗斜率"
else bad "加速段：最近斜率大于整窗斜率（最近=$(field "$out" recent_rate_gib_per_day) 整窗=$(field "$out" used_growth_gib_per_day)）"; fi
if awk -v r="$(field "$out" days_to_full_recent)" -v f="$(field "$out" days_to_full)" 'BEGIN{exit !(r < f)}'; then
  ok "加速段：days_to_full_recent 小于 days_to_full"
else bad "加速段：days_to_full_recent 小于 days_to_full（最近=$(field "$out" days_to_full_recent) 整窗=$(field "$out" days_to_full)）"; fi
# 触发线是「今天要不要动手」的那条线，它的 ETA 也一样会被整窗拟合推远。
if awk -v r="$(field "$out" days_to_trigger_recent)" -v f="$(field "$out" days_to_trigger)" 'BEGIN{exit !(r < f)}'; then
  ok "加速段：days_to_trigger_recent 小于 days_to_trigger"
else bad "加速段：days_to_trigger_recent 小于 days_to_trigger（最近=$(field "$out" days_to_trigger_recent) 整窗=$(field "$out" days_to_trigger)）"; fi

# 停住的线：最新一点在四小时前（三拍以上）。旧值照样能拟出漂亮的斜率，那正是
# 「停住的读数」最危险的地方——判 unread，不判 growing。
out="$(run_at "$WORK/flat" 1700259200)"; rc=$?
ck_rc "样本新鲜：按此刻判" 0 "$rc"
out="$(run_at "$WORK/flat" $((1700259200 + 4 * 3600)))"; rc=$?
ck_rc "停住的线退出码 3" 3 "$rc"
ck_has "停住的线判 unread" "disk_trend=unread" "$out"
ck_has "停住的线说清停多久" "sample_age_s=14400" "$out"
ck_absent "停住的线不印趋势" "disk_trend=growing" "$out"

# 暴露面：在脚本头里自声明之后，每拍被宿主读数聚合器并进一条抓取，
# 所以它的 stdout 只能是序列。句子（`n/a (...)`）在这一模式下整条不印——没量到与量到 0
# 必须不同形，而 `n/a` 进抓取会让整段解析失败。
run_prom() { COGNEVA_DISK_TREND_DIR="$1" bash "$SCRIPT" --prometheus 2>&1; }
out="$(run_prom "$WORK/grow")"; rc=$?
ck_rc "暴露：读得到时退 0" 0 "$rc"
ck_has "暴露：触发线可读印成 1" 'disk_trend_trigger_line_readable{mountpoint="/"} 1' "$out"
ck_has "暴露：判词印成 one-hot" 'disk_trend_state{mountpoint="/",state="growing"} 1' "$out"
ck_has "暴露：天数是一条序列" 'disk_trend_days_to_trigger{mountpoint="/"} 1.9' "$out"
# 余量与提前期也要出现在抓取面上，否则规则只能读到一个写死的数（这正是要治的病）。
ck_has "暴露：提前期是一条序列" 'disk_trend_full_lead_days{mountpoint="/"} 7' "$out"
ck_has "暴露：到期余量是一条序列" 'disk_trend_days_to_full_recent_margin{mountpoint="/"}' "$out"
if grep -qvE '^(disk_trend_[a-z0-9_]+(\{[^}]*\})? [-+0-9.e]+)$' < <(printf '%s\n' "$out"); then
  bad "暴露：混进了非序列行（整段抓取会解析失败）"
else ok "暴露：每一行都是序列"; fi
if grep -q 'n/a' < <(printf '%s\n' "$out"); then bad "暴露：句子进了暴露面"; else ok "暴露：句子没进暴露面"; fi

out="$(run_prom "$WORK/nofree")"; rc=$?
ck_rc "暴露：触发线读不出来仍退 0（趋势可读）" 0 "$rc"
ck_has "暴露：触发线读不出来印 0" 'disk_trend_trigger_line_readable{mountpoint="/"} 0' "$out"
ck_absent "暴露：读不出来时没有天数序列" "disk_trend_days_to_trigger{" "$out"

out="$(run_prom "$WORK/does-not-exist")"; rc=$?
ck_rc "暴露：读不到退 3" 3 "$rc"
if [ -z "$out" ]; then ok "暴露：读不到时一条序列都不印"; else bad "暴露：读不到时不该印任何序列"; fi

out="$(bash "$SCRIPT" --bogus 2>&1)"; rc=$?
ck_rc "陌生参数：退 2" 2 "$rc"

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
