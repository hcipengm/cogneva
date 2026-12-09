#!/usr/bin/env bash
# 树上的读数名册：**谁是一条读数，由脚本自己头里那句 `# reading: producer=` 说了算。**
#
# 从前这份名册是 `scripts/data/host-readings.tsv`：一份人写的表，与它点名的脚本分开维护。
# 于是「这条读数存在」与「写表的人当时记得它」是同一件事——改脚本忘了改表、改表忘了改
# 脚本，两边就分家，而分家的样子在读数面上是「某个生产者不见了」。自声明把这两件事并成
# 一件：加一条读数＝加一个脚本，删一条＝删一个脚本，没有第二个地方能手改。
#
# 认的是**内容不是文件名**：先按标记全树粗筛（一次 grep），再只对粗筛出来的那几十份文件
# 做「头 40 行」的细则。按文件名圈定会漏掉名字不带 `-reading.sh` 的读数——文件名是位置，
# 名字是身份，两者本来就不该绑在一起。40 行之外的同形状注释不算：脚本正文里提一句形状，
# 不该让人凭空多出一条读数。
#
# 输出的四列与图上那本账、与从前那张表逐字同形（名字 / 相对仓库根的路径 / 说明 / 序列列），
# 所以读它的地方不必知道名册换了源：
#   <producer>\t<相对路径>\t<note>\t<series>
#
# 退出码：0 找到至少一条／3 **一条都没有**。3 不是「名册是空的」——空名册交出去，聚合器会
# 用零个生产者算出「全都跑成了」，而「一条都没配」与「都很好」在读数面上逐字同形、修法相反。
#
# 用法：bash scripts/host/cogneva-readings-declared.sh
#       bash scripts/host/cogneva-readings-declared.sh --root <树的根>
# 注入：COGNEVA_READINGS_DECLARED_ROOT 换根（离线测试用；`--root` 优先）。
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="${COGNEVA_READINGS_DECLARED_ROOT:-$(cd "$HERE/../.." && pwd)}"

if [ "${1:-}" = "--root" ]; then
    [ -n "${2:-}" ] || { echo "usage: $0 [--root <树的根>]" >&2; exit 2; }
    ROOT="$2"
elif [ -n "${1:-}" ]; then
    echo "usage: $0 [--root <树的根>]" >&2
    exit 2
fi

if [ ! -d "$ROOT/scripts" ]; then
    printf 'readings: %s 下面没有 scripts/ —— 这不叫「没有自声明」，叫问错了地方\n' "$ROOT" >&2
    exit 3
fi

out=""
while IFS= read -r f; do
    [ -n "$f" ] && [ -f "$f" ] || continue
    producer=""; note=""; series=""
    while IFS= read -r line; do
        case "$line" in
            '# reading: '*) ;;
            *) continue ;;
        esac
        line="${line#'# reading: '}"
        key="${line%%=*}"
        val="${line#*=}"
        case "$key" in
            producer) producer="$val" ;;
            note) note="$val" ;;
            series) series="$val" ;;
        esac
    done < <(head -n 40 "$f")  # keep: 声明块按约定在文件前 40 行，其余行不是声明，原文仍在 $f，由文件本身兜住
    [ -n "$producer" ] || continue
    out="$out$producer"$'\t'"${f#"$ROOT"/}"$'\t'"$note"$'\t'"$series"$'\n'
done < <(grep -rIl --include='*.sh' --include='*.py' -e '^# reading: producer=' \
    "$ROOT/scripts" 2>/dev/null | LC_ALL=C sort)

if [ -z "$out" ]; then
    printf 'readings: 这棵树上一条自声明都没有（%s/scripts 下没有任何脚本的头 40 行里写着 `# reading: producer=`）\n' "$ROOT" >&2
    exit 3
fi

printf '%s' "$out"
