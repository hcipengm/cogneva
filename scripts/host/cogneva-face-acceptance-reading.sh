#!/usr/bin/env bash
# reading: producer=face_acceptance
# reading: series=cogneva_face_acceptance_down,cogneva_face_acceptance_faces,cogneva_face_acceptance_not_up_by_cause,cogneva_face_acceptance_rows,cogneva_face_up
# reading: note=商用交付面：十二面里此刻有几面四环齐全（判 HEAD 里的收口表，分母单列）
# 十二个面里，此刻有几面真的打通了——把「一天后没打通就下线」变成一条常驻读数。
#
# 判的是 `scripts/gates/check-face-links.sh --list` 的逐面判词（它读 HEAD 里那张表，
# 不读盘：一张多人共写的表在等槽时排二十位，按盘判会把「刚填完」读成「没填」）。
# 这条读数只做两件事：把逐行判词变成按面的 0/1，以及给出分母（表里有几面）。
#
# 为什么要有它：截止时刻逐行判一次，靠的是**有个会话记得去做**。忘了就没有判词，而
# 「没判」与「全通」在报告里同形。接进宿主聚合器之后，这件事每分钟被量一次，历史里
# 留得下「哪一面是什么时候变绿的」——这正是「面绿了没」与「面一直绿」分开的地方。
#
# 三态，与别处同形：
#   0  判出来了（每一面 0/1 都印）
#   1  有一面没打通（不是失败，是判词；聚合器按「判出来了」处理）
#   3  判不了（判据脚本不在、表读不出、一面都没找到）—— 一条序列都不印，不用 0 冒充
#
# 用法：
#   bash scripts/host/cogneva-face-acceptance-reading.sh                # key=value
#   bash scripts/host/cogneva-face-acceptance-reading.sh --prometheus   # 聚合器用
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="${COGNEVA_FACE_ACCEPTANCE_ROOT:-$(cd "$HERE/../.." && pwd)}"
GATE="${COGNEVA_FACE_LINKS_GATE:-$ROOT/scripts/gates/check-face-links.sh}"

# 参数按闭集收：不认识的参数是用法错，退 2。这条不是形式主义——聚合器的夹具对**登记表里
# 每一份生产者**跑 `--serve`，要求全部退 2（端口只归聚合器）。参数分支没处理时它会顺着
# 默认模式跑下去、退 1，读起来像「这一面没通」，实际是「这个脚本不接受这个参数」。
case "${1:-kv}" in
--prometheus) mode=--prometheus ;;
kv | "") mode=kv ;;
*)
    echo "用法：bash $0 [--prometheus]" >&2
    exit 2
    ;;
esac

if [ ! -f "$GATE" ]; then
    echo "face_acceptance=unreadable (判据脚本不在：$GATE)" >&2
    exit 3
fi

# 判词行只有两种：`up<TAB>面名` 与 `not-up<TAB>面名<TAB>缺什么`。
# 出口码不参与判断：`--list` 有失败也退 0，这里的 0/1 由逐行判词算出，不由那个码转述。
out="$(bash "$GATE" --list 2>/dev/null)"
rc=$?
if [ "$rc" -eq 3 ] || [ -z "$out" ]; then
    echo "face_acceptance=unreadable (判据脚本没判：rc=$rc)" >&2
    exit 3
fi

up_rows=0
down_rows=0
wait_land_rows=0
unbuilt_rows=0
other_rows=0
body=""
down_names=""
wait_land_names=""
unbuilt_names=""
other_names=""
while IFS='	' read -r verdict face why; do
    [ -n "${face:-}" ] || continue
    case "$verdict" in
    up)
        up_rows=$((up_rows + 1))
        body="${body}cogneva_face_up{face=\"$face\"} 1"$'\n'
        ;;
    not-up)
        down_rows=$((down_rows + 1))
        body="${body}cogneva_face_up{face=\"$face\"} 0"$'\n'
        down_names="${down_names}${down_names:+,}$face:${why// /+}"
        # 一条 `not-up` 盖着两种**相反**的事，而它们在截止时刻导向相反的动作：
        #   - 缺环（`unfilled`／`missing_ring:*`／`no_consumer`／`no_red_proof`）＝没人做完，
        #     该按交付令下线；
        #   - 只有 `unlanded:<路径>`＝做完了、文件在盘上、卡在提交队列，**不是下线依据**，
        #     是延迟上线。
        # 只印一个 `faces_down` 时这两类同形，读的人只能得出「十面没做」。2026-10-20 实测：
        # 十面 not-up 里有七面是纯排队造成的（HEAD 2 通 vs 工作树 9 通）。
        # 缺环优先：一面同时缺环又卡着落地时，它首先是一个没做完的面。
        _structural=0
        _pending=0
        for _t in $why; do
            case "$_t" in
            unfilled | no_consumer | no_red_proof | missing_ring:*) _structural=1 ;;
            unlanded:*) _pending=1 ;;
            esac
        done
        if [ "$_structural" -eq 1 ]; then
            unbuilt_rows=$((unbuilt_rows + 1))
            unbuilt_names="${unbuilt_names}${unbuilt_names:+,}$face"
        elif [ "$_pending" -eq 1 ]; then
            wait_land_rows=$((wait_land_rows + 1))
            wait_land_names="${wait_land_names}${wait_land_names:+,}$face"
        else
            # 认不出的判词不塞进上面两桶：塞进 `wait_land` 会把「判不了」读成「快好了」，
            # 塞进 `unbuilt` 会拿一个没读懂的词去下线一面。第三桶自己有一个名字。
            other_rows=$((other_rows + 1))
            other_names="${other_names}${other_names:+,}$face"
        fi
        ;;
    *) continue ;;
    esac
done <<<"$out"

total=$((up_rows + down_rows))
if [ "$total" -eq 0 ]; then
    echo "face_acceptance=unreadable (表里一面都没判出来)" >&2
    exit 3
fi

if [ "$mode" = "--prometheus" ]; then
    printf '# HELP cogneva_face_up Whether a delivery face meets all four links, read from the table in HEAD.\n'
    printf '# TYPE cogneva_face_up gauge\n'
    printf '%s' "$body"
    printf '# HELP cogneva_face_acceptance_rows Faces the table judged.\n'
    printf '# TYPE cogneva_face_acceptance_rows gauge\n'
    printf 'cogneva_face_acceptance_rows{verdict="up"} %s\n' "$up_rows"
    printf 'cogneva_face_acceptance_rows{verdict="not_up"} %s\n' "$down_rows"
    # 分母单列一格：只印「几面通了」时，表被删掉几行会让通过率凭空变好。
    printf '# HELP cogneva_face_acceptance_faces Faces found in the table (the denominator).\n'
    printf '# TYPE cogneva_face_acceptance_faces gauge\n'
    printf 'cogneva_face_acceptance_faces %s\n' "$total"
    if [ -n "$down_names" ]; then
        printf '# HELP cogneva_face_acceptance_down The faces that are down, with what each is missing.\n'
        printf '# TYPE cogneva_face_acceptance_down gauge\n'
        printf 'cogneva_face_acceptance_down{faces="%s"} 1\n' "$down_names"
    fi
    # `not_up` 再按「为什么」拆三格：截止时刻的处置不同（下线／延迟上线／未测），
    # 合成一格时读者只能看到「没通」，而这三类里只有第一类该被下线。
    printf '# HELP cogneva_face_acceptance_not_up_by_cause Down faces by what would have to change.\n'
    printf '# TYPE cogneva_face_acceptance_not_up_by_cause gauge\n'
    printf 'cogneva_face_acceptance_not_up_by_cause{cause="unbuilt"} %s\n' "$unbuilt_rows"
    printf 'cogneva_face_acceptance_not_up_by_cause{cause="waiting_land"} %s\n' "$wait_land_rows"
    printf 'cogneva_face_acceptance_not_up_by_cause{cause="unclassified"} %s\n' "$other_rows"
else
    echo "face_acceptance=judged"
    echo "faces_total=$total"
    echo "faces_up=$up_rows"
    echo "faces_down=$down_rows"
    echo "faces_down_detail=${down_names:-<none>}"
    echo "faces_unbuilt=$unbuilt_rows"
    echo "faces_unbuilt_names=${unbuilt_names:-<none>}"
    echo "faces_waiting_land=$wait_land_rows"
    echo "faces_waiting_land_names=${wait_land_names:-<none>}"
    echo "faces_unclassified=$other_rows"
    echo "faces_unclassified_names=${other_names:-<none>}"
fi

[ "$down_rows" -eq 0 ] && exit 0
exit 1
