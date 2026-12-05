#!/usr/bin/env bash
# 面主表的归属判据：由规格点名的那几格，从平台投影里现算。
#
# 为什么要有这一份：这些判据原先都是写在规格里的一条 awk，读的是仓里的
# `scripts/data/faces.tsv`。2026-11-14 起面搬进了任务图，仓里没有那张表了——规格的
# 判据不能指向一个不存在的文件，也不能各自再抄一份「怎么读投影」。这一份是那几格的
# 唯一读法：读 `governance project` 写出的 13 列投影，判完退 0／1，读不到退 3。
#
# 判据（与规格的验收项一一对应）：
#   --a1  13 个 `kind=face` 行；每行要么有 owner，要么是具名缺位（owner 空而
#         vacancy_until 与 vacancy_assigner 都非空）。
#   --a2  五条横切线各有 owner，且 owner 不是 witness。
#   --a3  没有一面的 owner 与 deputy 是同一个会话（`-` 是「没人」，不是一个人）。
#   --a6  `alert_notifications_channel_none` 恰好一面把它写成第一读数。
#   --a7  `安全与凭证` 有 owner 且不是见证人。
#   --a13 `写操作窗口` 的审批人（第 11 列 entry_path）非空且不是它的 owner。
#
# 退出码：0 过 / 1 不过（印 NAMED 说明）/ 2 用法不对 / 3 读不到投影（这一格没判）。
#
# 注入：COGNEVA_FACES_TABLE / COGNEVA_FACES_TSV 点名一份（夹具用），否则走
#       `scripts/faces-table.sh` 的推断（平台投影，13 列）。
set -uo pipefail

which="${1:-}"
case "$which" in
    ""|-h|--help)
        sed -n '2,25p' "${BASH_SOURCE[0]}"
        exit 2
        ;;
    --a1|--a2|--a3|--a6|--a7|--a13) ;;
    *) echo "usage: $0 --a1|--a2|--a3|--a6|--a7|--a13" >&2; exit 2 ;;
esac

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=../faces-table.sh
source "$HERE/../faces-table.sh"
faces_table_resolve
if [ "$FACE_TABLE_SOURCE" = projection_unusable ]; then
    echo "face-ownership-check: check 面表投影读不到（$FACE_TABLE_PATH）——$which 这一格没判，不是判过" >&2
    exit 3
fi

python3 -I - "$FACE_TABLE_PATH" "$which" <<'PY'
import sys

path, which = sys.argv[1], sys.argv[2]
rows = []
try:
    with open(path, encoding="utf-8") as fh:
        for line in fh:
            if line.lstrip().startswith("#") or not line.strip():
                continue
            rows.append(line.rstrip("\n").split("\t"))
except OSError as exc:
    print(f"face-ownership-check: check 面表读不到（{path}：{exc}）——{which} 这一格没判，不是判过",
          file=sys.stderr)
    sys.exit(3)


def cell(row, i):
    return row[i].strip() if len(row) > i else ""


def has(row, i):
    # `-` 是这套表的空占位，不是一个会话名，也不是一个审批人。
    value = cell(row, i)
    return bool(value) and value != "-"


def face_rows():
    return [r for r in rows if cell(r, 1) == "face"]


def report(bad, text):
    if bad:
        print(f"NAMED {path}: {text}")
        sys.exit(1)
    print(f"{path}: {which} ok")
    sys.exit(0)


if which == "--a1":
    bad = []
    faces = face_rows()
    if len(faces) != 13:
        bad.append(f"面行 {len(faces)} 条，契约是 13")
    for r in faces:
        if has(r, 2):
            continue
        if not (has(r, 6) and has(r, 7) and has(r, 8)):
            bad.append(f"{cell(r, 0)} 没有面主，也不是具名缺位（缺到期日、承接人或承接任务）")
    report(bad, "；".join(bad))

if which == "--a2":
    bad = []
    cross = [r for r in rows if cell(r, 1) == "cross"]
    if len(cross) != 5:
        bad.append(f"横切线 {len(cross)} 条，契约是 5")
    for r in cross:
        if not has(r, 2):
            bad.append(f"{cell(r, 0)} 没有面主")
        elif not has(r, 4):
            bad.append(f"{cell(r, 0)} 没有见证人")
        elif cell(r, 2) == cell(r, 4):
            bad.append(f"{cell(r, 0)} 的面主就是见证人")
    report(bad, "；".join(bad))

if which == "--a3":
    bad = [f"{cell(r, 0)} 的面主与副手是同一个会话"
           for r in rows
           if cell(r, 2) not in ("", "-") and cell(r, 2) == cell(r, 3)]
    report(bad, "；".join(bad))

if which == "--a6":
    n = sum(1 for r in rows if cell(r, 1) == "face" and cell(r, 9) == "alert_notifications_channel_none")
    msg = f"channel=none 的第一读数有 {n} 面声明（应为 1）"
    report([] if n == 1 else [msg], msg)

if which == "--a7":
    bad = []
    hit = [r for r in rows if cell(r, 0) == "安全与凭证"]
    if not hit:
        bad.append("面表里没有 安全与凭证")
    for r in hit:
        if not has(r, 2):
            bad.append("安全与凭证 没有面主")
        elif has(r, 4) and cell(r, 2) == cell(r, 4):
            bad.append("安全与凭证 的面主就是见证人")
    report(bad, "；".join(bad))

if which == "--a13":
    bad = []
    hit = [r for r in rows if cell(r, 0) == "写操作窗口"]
    if not hit:
        bad.append("面表里没有 写操作窗口")
    for r in hit:
        approver = cell(r, 10)
        if not has(r, 10):
            bad.append("写操作窗口 的审批人（entry_path）空着")
        elif has(r, 2) and approver == cell(r, 2):
            bad.append("写操作窗口 的审批人就是面主本人（写者自批）")
    report(bad, "；".join(bad))

print(f"face-ownership-check: 不认识的判据 {which}", file=sys.stderr)
sys.exit(2)
PY
