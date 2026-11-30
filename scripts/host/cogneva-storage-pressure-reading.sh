#!/usr/bin/env bash
# reading: producer=storage_pressure
# reading: series=storage_pressure_measured,storage_pressure_unread_total,storage_pressure_raised_unanswered,storage_pressure_raised_age_seconds=conditional:storage_pressure_measured,storage_pressure_triggered=conditional:storage_pressure_measured,storage_pressure_decided_age_seconds=conditional:storage_pressure_measured,storage_pressure_last_decision=conditional:storage_pressure_measured
# reading: note=`raised_age_seconds`／`triggered`／`decided_age_seconds`／`last_decision` 只在有那条事实时才印；它们的在场证明是 `measured`（这一拍读得到事件流）——「没有提出过」是数据空，不是序列消失，所以四条都挂在 measured 上
# reading: note=存储压力的两条事实（提出 `raised` / 处置 `decided`）的读面：四条件判词只在有人问 `cogneva storage-pressure` 时才存在，问过之后「该换存储了」这条事实必须有人能回头读到——否则「提出过」与「没提出」在读数面上同形。这个生产者只印值，不下判词：提出之后多久必须处置是一个要由处置节奏导出的界，今天还没有那条读数，不在这里编一个。
# 存储压力的读面：`storage_pressure` 这一族两条事实的最近一格。
#
# 为什么需要它：判词（`cog_storage::append_pressure`）只在 `cogneva storage-pressure`
# 被调用时算一次，「该换存储了」以一条 `StoragePressureRaised` 事实留在流上，处置以
# `StoragePressureDecided` 留下。两条事实此前**没有读者**——提出过、没人处置、以及
# 「从来没提出过」在读数面上是同一种空白。
#
# 印什么（只印值，不下判词）：
#   storage_pressure_raised_age_seconds        最近一次提出的年龄（秒）；没有提出过就不印
#   storage_pressure_triggered{pressure}       那次提出里为真的条件（每条 1）
#   storage_pressure_unread_total              那次提出里量不到的条件数
#   storage_pressure_decided_age_seconds       最近一次处置的年龄（秒）
#   storage_pressure_last_decision{decision}   最近一次处置是 keep 还是 front（值恒 1）
#   storage_pressure_raised_unanswered         1＝最近一次提出晚于最近一次处置（提出还在等人回答）
#
# 判词留给读者：提出之后多久必须有人处置，那个界要由处置节奏导出，今天还没有那条读数，
# 所以这里不编一个窗口；`raised_unanswered` 与两条年龄并排印出来，规则自己决定用哪个。
#
# 读不到与没有事实是两件事：问不动库 ⇒ 一条序列都不印、退 3（缺席长得像缺席）；
# 库答得上来但没有提出过 ⇒ 只印 `decided_*`（如果有）并印一条 `measured 1`。
#
# 注入（测试用）：`COGNEVA_STORAGE_PRESSURE_ROWS`，每行
# `step|at_epoch|triggered|unread|decision`（step 为 raised/decided，未用的列留空）。
set -uo pipefail

case "${1:-}" in
  ""|--key-value|--prometheus) ;;
  *) echo "usage: $0 [--key-value|--prometheus]" >&2; exit 2 ;;
esac

NS="${COGNEVA_NS:-cogneva}"
POD="${COGNEVA_STORAGE_PRESSURE_POD:-postgres-0}"
DB="${COGNEVA_STORAGE_PRESSURE_DB:-cogneva}"
USER_="${COGNEVA_STORAGE_PRESSURE_USER:-cog_user}"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

unreadable() {
  printf 'storage-pressure reading: %s\n' "$*" >&2
  exit 3
}

if [ -n "${COGNEVA_STORAGE_PRESSURE_ROWS+x}" ]; then
  printf '%s\n' "$COGNEVA_STORAGE_PRESSURE_ROWS" >"$work/rows.txt"
else
  # shellcheck disable=SC2024  # 重定向落在用户自己的临时目录里，sudo 只包住 psql 那一趟
  sudo -n kubectl -n "$NS" exec "$POD" -- psql -U "$USER_" -d "$DB" -A -F'|' -t -c "
    select step,
           extract(epoch from at)::bigint,
           coalesce((attributes::jsonb)->>'triggered', ''),
           coalesce((attributes::jsonb)->>'unread', ''),
           coalesce((attributes::jsonb)->>'decision', '')
      from cogneva_event
     where kind = 'storage_pressure'
     order by at desc
     limit 50" >"$work/rows.txt" 2>"$work/err" ||
    unreadable "cannot read the event stream: $(grep -v '^Defaulted container' "$work/err" | head -1)"
fi

python3 -I - "$work/rows.txt" "${1:-}" <<'PY'
import sys, time

rows_path, mode = sys.argv[1], sys.argv[2]
now = int(time.time())

raised = None
decided = None
measured = 1
for line in open(rows_path, encoding="utf-8", errors="replace"):
    line = line.strip()
    if not line:
        continue
    fields = line.split("|")
    if len(fields) != 5:
        print("storage-pressure reading: unparsable row: %r" % line, file=sys.stderr)
        sys.exit(3)
    step, at_raw, triggered, unread, decision = fields
    try:
        at = int(at_raw)
    except ValueError:
        print("storage-pressure reading: at is not a number: %r" % at_raw, file=sys.stderr)
        sys.exit(3)
    if step == "raised" and (raised is None or at > raised["at"]):
        raised = {"at": at,
                  "triggered": [p for p in triggered.split(",") if p],
                  "unread": [p for p in unread.split(",") if p]}
    if step == "decided" and (decided is None or at > decided["at"]):
        decided = {"at": at, "decision": decision}

values = [("measured", measured,
           "Whether this beat could read the storage-pressure facts.")]
if raised is not None:
    values.append(("raised_age_seconds", now - raised["at"],
                   "How long ago storage pressure was last proposed (the judge only exists when asked)."))
values.append(("unread_total", len(raised["unread"]) if raised is not None else 0,
               "How many of the four conditions could not be read in the last proposal (0 = none or nothing proposed yet)."))
if decided is not None:
    values.append(("decided_age_seconds", now - decided["at"],
                   "How long ago the last storage-pressure decision was recorded."))

unanswered = 1 if (raised is not None and (decided is None or raised["at"] > decided["at"])) else 0
values.append(("raised_unanswered", unanswered,
               "1 = the latest proposal is newer than the latest decision, i.e. it is still waiting for an answer."))

if mode == "--prometheus":
    for name, value, help_text in values:
        print("# HELP storage_pressure_%s %s" % (name, help_text))
        print("# TYPE storage_pressure_%s gauge" % name)
        print("storage_pressure_%s %s" % (name, value))
    if raised is not None:
        print("# HELP storage_pressure_triggered Conditions that were true in the last proposal.")
        print("# TYPE storage_pressure_triggered gauge")
        for pressure in raised["triggered"]:
            print('storage_pressure_triggered{pressure="%s"} 1' % pressure)
    if decided is not None and decided["decision"] in ("keep", "front"):
        print("# HELP storage_pressure_last_decision The last recorded decision (keep or front).")
        print("# TYPE storage_pressure_last_decision gauge")
        print('storage_pressure_last_decision{decision="%s"} 1' % decided["decision"])
else:
    print(" ".join("%s=%s" % (name, value) for name, value, _ in values))
    if raised is not None:
        print("triggered=" + ",".join(raised["triggered"]))
    if decided is not None:
        print("last_decision=" + decided["decision"])

sys.exit(0)
PY
rc=$?
case "$rc" in
  0) exit 0 ;;
  *) unreadable "the verdict step exited $rc" ;;
esac
