#!/usr/bin/env bash
# 读者该读哪一份面表：平台投影（`governance project` 写出的 13 列 `faces.tsv`）。
#
# 为什么要有这一层：面是任务图里的节点（`governance import-faces` 写、`governance project`
# 读）。2026-11-14 起仓里不再有手写的面表——声明搬进了图，读者拿到的是图的机器写副本。
# 于是这里只剩「投影够不够宽」一条判据：`project` 曾经只写 9 列，而读者要的第 10 列
# `first_reading` 在那时候不存在；不判宽度就切过去，每条读 `first_reading` 的判据都会
# 静默读空。投影撑不起这一读法时**不回落**到任何手写文件（没有可回落的那一份了）：
# 路径仍指向投影，读者自己按 3／`check` 报「这份表读不出」，别让残缺的表冒充空表。
#
# 用法（source 之后用，也可直接跑）：
#   source scripts/faces-table.sh
#   faces_table_resolve            # 落 FACE_TABLE_PATH 与 FACE_TABLE_SOURCE
#   bash scripts/faces-table.sh    # 印路径
#
# **不要用命令替换调 `faces_table_resolve`**：它是给自己赋值，`x="$(...)"` 里的那次调用改的
# 是子 shell 的变量，外面拿到的还是空的。要路径就读 `FACE_TABLE_PATH`。
#
# 注入（只替掉「从哪儿读」，不替掉任何判据）：
#   COGNEVA_FACES_TABLE / COGNEVA_FACES_TSV   直接点名一份，不再推断
#   COGNEVA_FACE_PROJECTION_TSV               投影路径（默认 $COGNEVA_GOVERNANCE_STATE/faces.tsv）
#   COGNEVA_GOVERNANCE_STATE                  投影目录
set -uo pipefail

# 读者要的列数。读者要的是 `first_reading` 这类列，所以投影的行必须与导出格式同宽才算能用。
FACES_TABLE_COLUMNS=13

# 投影撑不撑得起这一读法。只有形状判据：内容对不对是各条读数自己的事，
# 新鲜不新鲜是投影新鲜度门的事，这里重复判会把两处结论叠成一个谁也说不清的判词。
#
# 一个形状：13 列的数据行。（2026-11-14 前还有第二层「读者额外要的表头行」，唯一的用户是
# 面名对称读数要的 `# uncovered_ceiling=N`；那个数搬进图里的 `carrier` 豁免之后，没有读者
# 再需要一份手写表头，这一层随之删除。）
faces_projection_usable() { # <path>
    [ -s "$1" ] || return 1
    local width
    width="$(awk -F'\t' '!/^[[:space:]]*#/ && NF > 0 { print NF; exit }' "$1")"
    [ "${width:-0}" -eq "$FACES_TABLE_COLUMNS" ]
}

faces_table_resolve() {
    local roster
    roster="${COGNEVA_FACE_PROJECTION_TSV:-${COGNEVA_GOVERNANCE_STATE:-${XDG_STATE_HOME:-$HOME/.local/state}/cogneva/governance}/faces.tsv}"

    if [ -n "${COGNEVA_FACES_TABLE:-}" ]; then
        FACE_TABLE_PATH="$COGNEVA_FACES_TABLE"
        FACE_TABLE_SOURCE=override
        return 0
    fi
    if [ -n "${COGNEVA_FACES_TSV:-}" ]; then
        FACE_TABLE_PATH="$COGNEVA_FACES_TSV"
        FACE_TABLE_SOURCE=override
        return 0
    fi
    FACE_TABLE_PATH="$roster"
    if faces_projection_usable "$roster"; then
        FACE_TABLE_SOURCE=projection
        return 0
    fi
    FACE_TABLE_SOURCE=projection_unusable
    # 说出了原因才叫「读不出」：一声不响地把一份 9 列的表交出去，读者会以为自己拿到了
    # 图里那份，然后在 `first_reading` 那一格读空。
    if [ -e "$roster" ]; then
        printf 'faces-table: 投影 %s 不是 %s 列，这一读法读不出（仓里没有可回落的名册）\n' \
            "$roster" "$FACES_TABLE_COLUMNS" >&2
    fi
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
    faces_table_resolve
    printf '%s\n' "$FACE_TABLE_PATH"
    printf 'FACE_TABLE_SOURCE=%s\n' "$FACE_TABLE_SOURCE" >&2
fi
