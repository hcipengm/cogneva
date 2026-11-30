#!/usr/bin/env bash
# reading: producer=file_axis_census
# reading: series=file_axis_multi_root,file_axis_one_axis,file_axis_multi_axis,file_axis_unanswered,file_axis_unread,file_axis_measured=verdict
# reading: note=文件拆分普查：多运行实体的文件、回答了一轴的、未回答的
#
# 文件拆分普查（`deploy/scripts/check-file-axis-census.py`）对这一份检出跑一遍，
# 把人口与未回答数报成读数。判据是**变更轴**（会不会因为不同原因而改），由人在文件头
# 回答；机器只数「被问到的有几处、回答了几处」。
#
# 读数分两格，不许合成一格：`file_axis_unanswered` 是「问了没答」（判词，有东西要补），
# `file_axis_unread` 是「这一拍没量到」（校验器不在或跑不起来），两者修法相反。
set -uo pipefail

MODE=""
case "${1:-}" in
    ""|--prometheus|--key-value) MODE="${1:-}" ;;
    *) echo "usage: $0 [--prometheus|--key-value]" >&2; exit 2 ;;
esac

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="${COGNEVA_FILE_AXIS_REPO:-$(cd "$HERE/../.." && pwd)}"
CHECKER="${COGNEVA_FILE_AXIS_CENSUS_CHECKER:-$REPO/deploy/scripts/check-file-axis-census.py}"

unreadable() { # $1 = 原因
    case "$MODE" in
        --prometheus)
            printf '# HELP cogneva_file_axis_census_measured Whether this beat could run the census\n'
            printf '# TYPE cogneva_file_axis_census_measured gauge\n'
            printf 'cogneva_file_axis_census_measured 0\n'
            printf 'cogneva_file_axis_census_unread{reason="%s"} 1\n' "$1"
            ;;
        *)
            printf 'file_axis_measured=0 file_axis_unread=%s\n' "$1"
            ;;
    esac
    exit 3
}

[ -f "$CHECKER" ] || unreadable checker-missing
command -v python3 >/dev/null 2>&1 || unreadable python-missing
out="$(python3 -I "$CHECKER" --root "$REPO" --report 2>&1)" || {
    # 校验器自己红（有人没回答）：读数照报人口，未回答数从输出里取。
    :
}
line="$(printf '%s\n' "$out" | sed -n 's/^file-axis //p' | head -1)"
[ -n "$line" ] || unreadable census-unreadable
val() { printf '%s\n' "$line" | tr ' ' '\n' | sed -n "s/^$1=//p" | head -1; }
multi_root="$(val multi_root_files)"
one_axis="$(val one_axis)"
multi_axis="$(val multi_axis)"
unanswered="$(val unanswered)"
case "$multi_root$one_axis$multi_axis$unanswered" in
    ''|*[!0-9]*) unreadable census-shape ;;
esac

case "$MODE" in
    --prometheus)
        printf '# HELP cogneva_file_axis_census_measured Whether this beat could run the census\n'
        printf '# TYPE cogneva_file_axis_census_measured gauge\n'
        printf 'cogneva_file_axis_census_measured 1\n'
        printf '# HELP cogneva_file_axis_census_multi_root Files that carry more than one runtime entity (the probe, not a verdict)\n'
        printf '# TYPE cogneva_file_axis_census_multi_root gauge\n'
        printf 'cogneva_file_axis_census_multi_root %s\n' "$multi_root"
        printf '# HELP cogneva_file_axis_census_one_axis Files answered as one change axis\n'
        printf '# TYPE cogneva_file_axis_census_one_axis gauge\n'
        printf 'cogneva_file_axis_census_one_axis %s\n' "$one_axis"
        printf '# HELP cogneva_file_axis_census_multi_axis Files answered as several axes and not split, with a reason from the closed set\n'
        printf '# TYPE cogneva_file_axis_census_multi_axis gauge\n'
        printf 'cogneva_file_axis_census_multi_axis %s\n' "$multi_axis"
        printf '# HELP cogneva_file_axis_census_unanswered Multi-entity files with no answer yet (a verdict: something to fill in)\n'
        printf '# TYPE cogneva_file_axis_census_unanswered gauge\n'
        printf 'cogneva_file_axis_census_unanswered %s\n' "$unanswered"
        ;;
    *)
        printf 'file_axis_measured=1 multi_root=%s one_axis=%s multi_axis=%s unanswered=%s\n' \
            "$multi_root" "$one_axis" "$multi_axis" "$unanswered"
        ;;
esac

[ "$unanswered" = 0 ] || exit 1
exit 0
