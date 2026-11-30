#!/usr/bin/env bash
# reading: producer=reading_witness
# reading: series=reading_producer_consumer_witness,reading_witness_face_resolved,reading_witness_faces,reading_witness_unresolved=verdict
# reading: note=读数正确性面：面表每一面欠的读数按它写的名字取不取得到（几面接上／几面没接上），查法直接复用读面。判词：reading_producer_consumer_witness（逐面：这条读数的消费者接上了没有）；reading_witness_unresolved（有哪个面拿不出证人；它红时缺读数会被读成「没有事情发生」）**不标判词**（理由：指不出修法（聚合判词的逐面明细））：`reading_producer_consumer_witness` 是同一行 `reading_witness_unresolved` 的逐面明细（后者已有规则读）。它红了只是把 Summary 里那一面点名，修法就是那条聚合判词说的修法
# 读「面欠的读数到底接上没有」：面表每一面第 10 列写的是它欠的那条读数名，这里把它交给
# 读面自己的两种查法（裸名、`{readout="<名字>"}`），看能不能落成一条真序列。
#
# 为什么需要这一面：面判词绿只说明归属与派工，不说明它欠的读数读得到。2026-10-19 实测
# 17 面里只有 1 面的第 10 列能取到值——那一列写的是读数的**说法**（如
# `enforced_unenforced_retired_never_measured`），不是序列名，于是 16 面露着 `absent`，
# 每一行都像「这一面恰好没有数据」。这件事在面判词里没有位置（判词不该被读数绑架），
# 只能靠一条自己数自己的读数露出来。
#
# **查法只此一份**：这里不自己拼 PromQL，直接跑读面（`cogneva-governance-face-reading.sh
# --json`）并取它的结论。2026-10-20 栽过一次——拿面表里的名字去 grep 生产者脚本，把
# 「两种查法都试过、只是读法不同」读成「名字写错了」，结论反了。
#
# **这一格只盖名字那一半**：拿面表里的说法去查，取得到序列＝消费侧写的名字在生产侧存在。
# 它**答不了「这条读数有没有真的读者」**——面板与告警规则各消费一批，那一半没有普查。
# 序列名（`reading_producer_consumer_witness`）比这个脚本量的东西宽，读的人可能把它读成
# 「两半都见证过了」；宁可在这里写清楚，也不要把名字改成只盖一半而让面表那一格失去地址
# （面表点名的就是这个名字，改了要连面表一起改，那是面主的事）。
#
# 分母只有一种：**读面报回来的面**（面表里的那些）。登记表里的生产者数是另一个
# 数，两者不许混着当分母：同一时刻 9/17 说的是面，7 说的是生产者，并排放会被读成
# 「还差两个」。
#
# 读面自己判「读不到」（退 3）时这里**一条序列都不印**，连 `# HELP` 也不印：这一面的
# 读数停发必须长得像停发，不能长得像「每一面都没接上」。
#
# 用法：
#   bash scripts/host/cogneva-reading-witness-reading.sh               # key=value
#   bash scripts/host/cogneva-reading-witness-reading.sh --prometheus  # 文本暴露格式
#
# 退出码：0 每一面都接上了 / 1 有面接不上 / 3 读面本身读不到。
#
# 注入（测试与离线复跑用它，只替掉「从哪儿读」，不替掉任何一条判据）：
#   COGNEVA_READING_WITNESS_JSON   读面那份一行 JSON；给了就不再跑读面
#   COGNEVA_READER                 读面脚本路径
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="${COGNEVA_HOST_READINGS_ROOT:-$(cd "$HERE/../.." && pwd)}"
READER="${COGNEVA_READER:-$ROOT/scripts/host/cogneva-governance-face-reading.sh}"

mode="${1:-}"
case "$mode" in
    ""|--key-value|--prometheus) ;;
    *) echo "usage: $0 [--key-value|--prometheus]" >&2; exit 2 ;;
esac

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

json="$work/reader.json"
rc=0
if [ -n "${COGNEVA_READING_WITNESS_JSON:-}" ]; then
    cp "$COGNEVA_READING_WITNESS_JSON" "$json" 2>/dev/null || rc=3
else
    [ -f "$READER" ] || rc=3
    if [ "$rc" -eq 0 ]; then
        # 读面自己维护连续红拍与「上一次是几点」这两个状态；**给它一份私有的状态文件**，
        # 否则这一面每拍替它推进一次计数，它自己的红拍数就再也说不清是谁推的。
        COGNEVA_FACE_STATE="$work/reader.state" bash "$READER" --json \
            >"$json" 2>/dev/null
        rc=$?
    fi
fi

# 读面的判词码：0 绿 / 1 红 / 2 连红到线 / 3 读不到。**只有 3（以及本包装自己的失败）
# 是「这一面没量到」**；1 与 2 说明它读到了、只是读到了坏消息，那份 JSON 是完整的。
[ "$rc" -eq 3 ] && exit 3
[ -f "$json" ] || exit 3
head -1 "$json" | python3 -I -c 'import json,sys
try:
    json.loads(sys.stdin.readline())
except Exception:
    raise SystemExit(1)' 2>/dev/null || exit 3

python3 -I - "$json" "$mode" <<'PY'
import json, sys

path, mode = sys.argv[1], sys.argv[2]
with open(path, encoding="utf-8") as fh:
    doc = json.loads(fh.readline())

faces = doc.get("faces") or []

def resolved(row):
    """这一面欠的读数此刻取到值了没有。

    读面把这一格印成 `first_reading=<名字>=<值>`（整行是给人看的 key=value 形状，JSON 里
    照抄了一份），这一刻没有值时是 `quiet`（名字接上了、最近这一段有过样点），名字根本
    没有时是 `absent`，面表没写名字时是 `first_reading=-`。后两种才算没接上，但要与
    「取到 0」分开——0 是量到的值。
    """
    cell = (row.get("first_reading") or "").strip()
    if cell.startswith("first_reading="):
        cell = cell[len("first_reading="):]
    if not cell or cell == "-" or "=" not in cell:
        return False
    value = cell.split("=", 1)[1].strip()
    # `quiet` 落到这一行时是接上的（它不是 `absent`），这份判断按值判就够了；
    # 只把两种名字写在这里，免得下一个人把 `quiet` 也读成没接上。
    return value != "" and value != "absent"

flags = [(row.get("face", "?"), resolved(row)) for row in faces]
total = len(flags)
ok = sum(1 for _, good in flags if good)
bad = total - ok

if mode == "--prometheus":
    if total == 0:
        # 面表读空也是「没量到」：0/0 会被读成「每一面都接上了」。
        raise SystemExit(3)
    print('# HELP reading_producer_consumer_witness 面表里每一面欠的读数，此刻能按它写的名字取到值的有几面（分母是面表里的面）。')
    print('# TYPE reading_producer_consumer_witness gauge')
    print(f'reading_producer_consumer_witness{{readout="reading_producer_consumer_witness",denominator="face_roster"}} {ok}')
    print('# HELP reading_witness_faces 面表里的面数，即上面那格的分母。')
    print('# TYPE reading_witness_faces gauge')
    print(f'reading_witness_faces{{readout="reading_witness_faces"}} {total}')
    print('# HELP reading_witness_unresolved 面表里欠的读数此刻取不到值的面数；每面一格见 reading_witness_face_resolved。')
    print('# TYPE reading_witness_unresolved gauge')
    print(f'reading_witness_unresolved{{readout="reading_witness_unresolved"}} {bad}')
    print('# HELP reading_witness_face_resolved 逐面一格：1 这一面欠的读数按它写的名字取得到，0 取不到。')
    print('# TYPE reading_witness_face_resolved gauge')
    for face, good in sorted(flags):
        # 主读数只发一格：按名字取时多格会被拼成 `1,0,1`，读的人既看不出方向也看不出
        # 是哪一面。逐面的格放在另一个名字下，按 face 标签取。
        print(f'reading_witness_face_resolved{{face="{face.replace(chr(34), "")}"}} {1 if good else 0}')
else:
    print(f"reading_producer_consumer_witness={ok}")
    print(f"reading_witness_faces={total}")
    print(f"reading_witness_unresolved={bad}")
    for face, good in sorted(flags):
        print(f"reading_witness_face_resolved={1 if good else 0} face={face}")

raise SystemExit(0 if bad == 0 else 1)
PY
