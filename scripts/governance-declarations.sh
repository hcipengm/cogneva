#!/usr/bin/env bash
# 声明表读哪一份：平台投影（`governance project` 写出的 `<kind>.tsv`）。
#
# 为什么要有这一层：这两份表是**决定**，不是读数——哪个原则主题归哪个面（面普查用），
# 一面欠的那条读数怎么算失败（面读面用）。2026-11-14 起仓里不再有手写副本：声明搬进
# 任务图（`governance import-declarations` 写、`governance declarations` 读），
# 读者拿到的是图的机器写副本。于是这里只判「投影够不够宽」——够宽才交出去，
# 撑不起这一读法时**不回落**到任何手写文件（没有可回落的那一份了）：路径仍指向投影，
# 读者自己按 3／`check` 报「这份表读不出」，别让残缺的表冒充空表。
#
# 用法（source 之后用，也可直接跑）：
#   source scripts/governance-declarations.sh
#   declarations_table_resolve face-reading-criteria   # 落三个变量
#   bash scripts/governance-declarations.sh <kind>     # 印路径
#
# **不要用命令替换调 `declarations_table_resolve`**：它是给自己赋值，`x="$(...)"` 里的
# 那次调用改的是子 shell 的变量，外面拿到的还是空的。要路径就读 `DECLARATION_TABLE_PATH`。
#
# 列的宽是区间：`face-reading-criteria` 的行可以止于 probe 或 hours（尾随列是细化，
# 中空一格不是），所以允许 2..4；`principle-face-map` 每行都是三列。
#
# 注入（只替掉「从哪儿读」，不替掉任何判据）：
#   COGNEVA_DECLARATION_TABLE   直接点名一份表，不再推断（所有 kind 共用这一个入口）
#   COGNEVA_DECLARATION_TSV     同上，旧写法
#   COGNEVA_GOVERNANCE_STATE    投影目录（默认 $XDG_STATE_HOME/cogneva/governance）
set -uo pipefail

# 每个 kind 的行宽：最少几列、最多几列。与 `governance_declarations::KINDS` 的
# `required` / `columns` 同值——两边一起改，改一边读者就会把一份合法的表判成读不出。
declarations_table_width() { # <kind>
    case "$1" in
        face-reading-criteria) printf '2 4\n' ;;
        principle-face-map) printf '3 3\n' ;;
        *) return 2 ;;
    esac
}

# 投影撑不撑得起这一读法。只有形状判据：内容对不对是各条读数自己的事。
declarations_table_usable() { # <path> <min> <max>
    [ -s "$1" ] || return 1
    awk -F'\t' -v min="$2" -v max="$3" '
        !/^[[:space:]]*#/ && NF > 0 { if (NF < min || NF > max) bad = 1 }
        END { exit bad ? 1 : 0 }
    ' "$1"
}

declarations_table_resolve() { # <kind>
    local kind="${1:-}" limits
    limits="$(declarations_table_width "$kind")" || {
        printf 'governance-declarations: `%s` 不是声明表的一种\n' "${kind:-}" >&2
        return 2
    }
    local min max
    read -r min max <<<"$limits"

    local projected
    projected="${COGNEVA_GOVERNANCE_STATE:-${XDG_STATE_HOME:-$HOME/.local/state}/cogneva/governance}/$kind.tsv"
    # 这三格是给 source 本文件的调用方用的输出，函数自己不用；SC2034 在这里是误报。
    # shellcheck disable=SC2034
    DECLARATION_TABLE_KIND="$kind"
    # shellcheck disable=SC2034
    DECLARATION_TABLE_MIN="$min"
    # shellcheck disable=SC2034
    DECLARATION_TABLE_MAX="$max"

    if [ -n "${COGNEVA_DECLARATION_TABLE:-}" ]; then
        DECLARATION_TABLE_PATH="$COGNEVA_DECLARATION_TABLE"
        DECLARATION_TABLE_SOURCE=override
        return 0
    fi
    if [ -n "${COGNEVA_DECLARATION_TSV:-}" ]; then
        DECLARATION_TABLE_PATH="$COGNEVA_DECLARATION_TSV"
        DECLARATION_TABLE_SOURCE=override
        return 0
    fi
    DECLARATION_TABLE_PATH="$projected"
    if declarations_table_usable "$projected" "$min" "$max"; then
        DECLARATION_TABLE_SOURCE=projection
        return 0
    fi
    DECLARATION_TABLE_SOURCE=projection_unusable
    # 说出了原因才叫「读不出」：一声不响地把一份窄表交出去，读者会在缺的那一列读空。
    if [ -e "$projected" ]; then
        printf 'governance-declarations: 投影 %s 的行不是 %s..%s 列，这一读法读不出（仓里没有可回落的副本）\n' \
            "$projected" "$min" "$max" >&2
    fi
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
    declarations_table_resolve "${1:-}" || exit 2
    printf '%s\n' "$DECLARATION_TABLE_PATH"
    printf 'DECLARATION_TABLE_SOURCE=%s\n' "$DECLARATION_TABLE_SOURCE" >&2
fi
