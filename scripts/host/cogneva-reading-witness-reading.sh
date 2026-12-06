#!/usr/bin/env bash
# 生产者那一环：面表第 10 列点名的「第一读数」，在生产侧接上了没有。
#
# 读法是**名册对数**：生产侧有哪些读数、各自发哪条序列，由每条脚本自己头里的
# `# reading: producer=` 声明，`cogneva-readings-declared.sh` 把名册吐出来（名字／路径／
# 说明／序列列）。面表第 10 列（或四环读面递进来的 json）给出每一面该接的那条序列；
# 名字在名册的序列列里出现就是 1，没有就是 0。不另读平台指标：指标面在抓取不到时是
# 空集，而空集会被读成「每一面都没接」，与「名册读不到」同形——这里把后者报成 3。
#
# 用法：bash cogneva-reading-witness-reading.sh [--prometheus]
# 输入：--prometheus 印 `reading_witness_face_resolved{face="…"} 0|1`（四环读面用这个）；
#       不带参数印 `face<TAB>resolved` 两列（人看）。
# 注入：COGNEVA_READINGS_DECLARED 名册脚本（默认同目录的 cogneva-readings-declared.sh）
#       COGNEVA_FACE_TABLE／COGNEVA_FACES_TSV 面表（默认走 ../faces-table.sh 的解析）
#       COGNEVA_READING_WITNESS_JSON 四环读面递进来的读面 json（有它就不读面表）
# 退出码：0 每一面都判了；3 名册或面表读不到（此刻一面都没判，不是「都没接」）。
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
MODE="${1:-}"
case "$MODE" in
"" | --prometheus) ;;
*)
    echo "usage: $0 [--prometheus]" >&2
    exit 2
    ;;
esac
ROSTER="${COGNEVA_READINGS_DECLARED:-$HERE/cogneva-readings-declared.sh}"

unreadable() {
    [ "$MODE" = "--prometheus" ] || printf 'reading_witness_face_resolved=0\n'
    printf 'reading-witness reading: %s\n' "$*" >&2
    exit 3
}

if [ ! -f "$ROSTER" ]; then
    unreadable "名册读法不在：$ROSTER"
fi

faces_source="table"
table=""
if [ -n "${COGNEVA_READING_WITNESS_JSON:-}" ]; then
    [ -f "$COGNEVA_READING_WITNESS_JSON" ] || unreadable "递进来的读面 json 不在：$COGNEVA_READING_WITNESS_JSON"
    faces_source="json"
else
    # shellcheck source=../faces-table.sh
    source "$HERE/../faces-table.sh"
    faces_table_resolve || unreadable "面表读法不在"
    [ -r "$FACE_TABLE_PATH" ] || unreadable "面表读不到：$FACE_TABLE_PATH"
    table="$FACE_TABLE_PATH"
fi

roster="$(bash "$ROSTER" --root "$ROOT" 2>&1)" || unreadable "名册读不到：$(printf '%s' "$roster" | tail -1)"
# 名册第四列是这条读数发的序列（逗号/空白分隔）。只留这一段：面名与其余列在这里用不上。
series="$(printf '%s\n' "$roster" | awk -F'\t' 'NF >= 4 && $1 !~ /^#/ { print $4 }')"

COGNEVA_READING_WITNESS_SERIES="$series" COGNEVA_READING_WITNESS_TABLE="$table" \
    exec python3 -I - "$MODE" "$faces_source" "${COGNEVA_READING_WITNESS_JSON:-}" <<'PY'
import json, os, sys

mode, source, witness_json = sys.argv[1], sys.argv[2], sys.argv[3]


def die(why):
    print(f"reading-witness reading: {why}", file=sys.stderr)
    sys.exit(3)


if source == "json":
    try:
        payload = json.load(open(witness_json, encoding="utf-8"))
    except OSError as error:
        die(f"the reading json is not readable: {error}")
    faces = [
        (str(row.get("face", "")), str(row.get("first_reading", "")))
        for row in payload.get("faces", [])
        if isinstance(row, dict)
    ]
else:
    table = os.environ.get("COGNEVA_READING_WITNESS_TABLE", "")
    try:
        lines = open(table, encoding="utf-8").read().splitlines()
    except OSError as error:
        die(f"the face table is not readable: {error}")
    faces = []
    for line in lines:
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        cells = line.split("\t")
        if len(cells) < 10 or cells[1].strip() != "face":
            continue
        faces.append((cells[0].strip(), cells[9].strip()))

if not faces:
    die("no face rows were read: the table or json names none")

declared = set()
for row in os.environ.get("COGNEVA_READING_WITNESS_SERIES", "").splitlines():
    for token in row.replace(",", " ").split():
        token = token.strip('\'"`')
        if token:
            declared.add(token)

if mode == "--prometheus":
    for face, first in faces:
        name = first.split("=", 1)[0].strip()
        print(f'reading_witness_face_resolved{{face="{face}"}} {1 if name in declared else 0}')
else:
    for face, first in faces:
        name = first.split("=", 1)[0].strip()
        print(f"{face}\t{1 if name in declared else 0}")
PY
