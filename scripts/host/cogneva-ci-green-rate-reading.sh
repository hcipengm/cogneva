#!/usr/bin/env bash
# census-keep: shapes=truncations — main tip 的十位前缀只是打印格式，完整 SHA 由同一条读数的其它字段与 CI 连接兜住；取最新一条 rev 是选哪一条，删掉前缀只会让一行变长
# reading: producer=ci_green_rate
# reading: series=ci_blocking_check=conditional:ci_queries_this_run,ci_green_ratio,ci_queries_this_run,ci_revs_green,ci_revs_judged,ci_revs_red,ci_revs_unjudged,ci_revs_without_checks,ci_sample_size
# reading: note=CI/构建面：主线最近 N 笔里有几笔 CI 是绿的、哪几个 check 在挡（部署按设计只滚 CI 绿的 rev，这个数就是它吞吐的上界）
# 「最近 N 笔里有几笔 CI 是绿的」。部署器的推进条件正是这个：CI 红的 rev 它按设计不滚。
#
# 为什么需要这一面：部署落后 main 37 笔、停了三个多小时，能读到的数只有「差距=37」——
# 谁都没有在量**差距是怎么来的**。2026-10-20 实测（`cogneva-evolution` 部署器心跳 +
# 逐 rev 查 check-runs）：近 80 笔按步长取 20 笔，`Code Coverage` 这个 check 11 红 8 绿
# 1 无；抽两笔看失败内容，tip 是 `change_pipeline::tests::a_change_that_writes_a_lint_is_
# refused_for_it`，往回 10 笔是 `observability_alert_rule_contract_test` 的两条。原因不是
# 一条 flake——`Code Coverage` 跑的是整个工作区套件，任何一条红都落在它头上。于是这个
# 平台**吞吐的上界不是构建槽数，是「绿 rev 的到达率」**；槽再宽也只能推进已经绿的那些。
#
# 为什么按「最近 N 笔」而不是按时间窗：rev 的到达节奏本身就是被量的东西之一，用时间窗
# 会把「落得多」与「落得少」两段不可比地混在一张表里。
#
# **逐 rev 查是有成本的**（每次一条经安全网关的 GitHub 调用，约 1–2 秒），而这个读数会挂
# 在每分钟一跑的聚合器后面。所以按 rev 缓存：查过的落盘，下一拍只查没查过的。每拍最多
# 查 `COGNEVA_CI_GREEN_MAX_QUERIES`（默认 5）笔，样本分几拍填满；`ci_revs_judged` 与
# `ci_sample_size` 一起印，读数的人看得见样本还没填满。
#
# 只报数、只判一条：**最新那一笔（main tip）红了**才红。它红了部署就停在那里，这是这一面
# 唯一有终局权的结论。样本里其它 rev 红只进比例，不判——历史红已经过去了。
#
# 只读。每行一个 key=value（或 `--prometheus` 的暴露格式）。退出码：
#   0 采样成功、tip 不是红的
#   1 采样成功、tip 红（部署被它挡着）
#   3 采不到（网关读不回来 / 一笔都判不出来）——一条序列都不印
#
# 用法：
#   cogneva-ci-green-rate-reading.sh
#   cogneva-ci-green-rate-reading.sh --prometheus
#   COGNEVA_CI_GREEN_REVS=20 cogneva-ci-green-rate-reading.sh
set -uo pipefail

mode=keyvalue
case "${1:-}" in
    '' | --key-value) ;;
    --prometheus) mode=prometheus ;;
    -h | --help) awk 'NR > 1 && /^set -uo pipefail/{exit} NR > 1' "${BASH_SOURCE[0]}"; exit 0 ;;
    *) printf 'cogneva-ci-green-rate-reading: 不认识的参数 %s\n' "$1" >&2; exit 2 ;;
esac
exec 3>&1
if [ "$mode" = prometheus ]; then exec 1>&2; fi

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="${COGNEVA_CI_GREEN_REPO:-/home/cogneva/work/cogneva}"
sample="${COGNEVA_CI_GREEN_REVS:-12}"
budget="${COGNEVA_CI_GREEN_MAX_QUERIES:-5}"
reader="${COGNEVA_CI_READER:-$here/cogneva-ci-reading.sh}"
cache_dir="${COGNEVA_CI_GREEN_STATE_DIR:-$HOME/.local/state/cogneva}"
cache="$cache_dir/ci-rev-conclusions.tsv"

case "$sample" in '' | *[!0-9]* | 0*) printf 'cogneva-ci-green-rate-reading: 样本量不是正整数：%s\n' "$sample" >&2; exit 2 ;; esac
case "$budget" in '' | *[!0-9]*) printf 'cogneva-ci-green-rate-reading: 查询预算不是整数：%s\n' "$budget" >&2; exit 2 ;; esac
[ -f "$reader" ] || { printf 'cogneva-ci-green-rate-reading: 单 rev 读数不在：%s\n' "$reader" >&2; exit 3; }

# 样本：main 上最近的 N 笔。读不到分支就叫 unread——拿别的分支的 rev 去跟部署比是两件事。
revs="$(git -C "$repo" log --format=%H -n "$sample" refs/heads/main 2>/dev/null)"
if [ -z "$revs" ]; then
    printf 'ci_green_reading=unread (%s 上读不到 main)\n' "$repo" >&2
    exit 3
fi
tip="$(printf '%s\n' "$revs" | head -n 1)"

mkdir -p "$cache_dir" 2>/dev/null || { printf 'ci_green_reading=unread (建不出 %s)\n' "$cache_dir" >&2; exit 3; }
touch "$cache" 2>/dev/null || { printf 'ci_green_reading=unread (写不了 %s)\n' "$cache" >&2; exit 3; }

# 缓存格式：sha <TAB> verdict <TAB> failing（逗号分隔）。只缓存**已 conclude** 的 rev：
# 还在跑的记下来会让下一拍拿一个中途的读数当结论，而 CI 的中途读数是有方向的
# （未完成的会被读成「没失败」）。
lookup() { awk -F'\t' -v s="$1" '$1==s{print $2"\t"$3; found=1; exit} END{if(!found) exit 1}' "$cache"; }

queried=0
unreadable=0
for sha in $revs; do
    lookup "$sha" >/dev/null 2>&1 && continue
    [ "$queried" -lt "$budget" ] || continue
    queried=$((queried + 1))
    out="$(bash "$reader" "$sha" 2>/dev/null)"
    rc=$?
    # 2 = 网关读不回来，3 = 还没 conclude：两种都不落盘，下一拍再问。
    [ "$rc" -eq 0 ] || { [ "$rc" -eq 2 ] && unreadable=$((unreadable + 1)); continue; }
    line="$(printf '%s\n' "$out" | grep -m1 '^sha=')"
    [ -n "$line" ] || continue
    runs="$(printf '%s\n' "$line" | sed -n 's/.* runs=\([0-9]*\).*/\1/p')"
    ns="$(printf '%s\n' "$line" | sed -n 's/.* not_success=\([0-9]*\).*/\1/p')"
    [ -n "$runs" ] && [ -n "$ns" ] || continue
    # 0 个 check 的 rev 既不是绿也不是红：GitHub 没跑它就是没判它。单独记，
    # 把它算成绿会让「绿的比例」在没人跑 CI 的时候反而上升。
    if [ "$runs" -eq 0 ]; then
        printf '%s\tno-checks\t\n' "$sha" >>"$cache"
        continue
    fi
    if [ "$ns" -eq 0 ]; then
        printf '%s\tgreen\t\n' "$sha" >>"$cache"
    else
        # check 名里**可以有空格**（`Code Coverage` 就是），所以不能按空白取第一个词：
        # 掐掉末尾那个结论词，剩下的整行才是名字。第一版按第一个词取，现网印出来的是
        # `ci_blocking_check{check="Code"} 6`——一个不存在的 check，而且它还是最多票的那个。
        failing="$(printf '%s\n' "$out" | sed -n 's/^NOT-SUCCESS //p' \
                   | sed -E 's/ (success|failure|cancelled|timed_out|skipped|neutral|action_required|stale|startup_failure)$//' \
                   | paste -sd, -)"
        printf '%s\tred\t%s\n' "$sha" "$failing" >>"$cache"
    fi
done

# --- 统计 -----------------------------------------------------------------
green=0; red=0; nochecks=0; judged=0; unjudged=0; tip_verdict=""
for sha in $revs; do
    row="$(lookup "$sha" 2>/dev/null)" || { unjudged=$((unjudged + 1)); [ "$sha" = "$tip" ] && tip_verdict="unknown"; continue; }
    verdict="${row%%$'\t'*}"
    case "$verdict" in
        green) green=$((green + 1)); judged=$((judged + 1)) ;;
        red) red=$((red + 1)); judged=$((judged + 1)) ;;
        *) nochecks=$((nochecks + 1)) ;;
    esac
    [ "$sha" = "$tip" ] && tip_verdict="$verdict"
done

# 一笔都判不出来：「0/0」不是「全绿」。这是这条读数最容易犯的错，所以单独一支。
if [ "$judged" -eq 0 ]; then
    printf 'ci_green_reading=unread (最近 %s 笔里一笔 CI 结论都没读到；本轮新查 %s 笔，网关失败 %s 笔)\n' \
        "$sample" "$queried" "$unreadable" >&2
    exit 3
fi

printf 'ci_sample_size %s\n' "$sample" >&3
printf 'ci_revs_judged %s\n' "$judged" >&3
printf 'ci_revs_green %s\n' "$green" >&3
printf 'ci_revs_red %s\n' "$red" >&3
printf 'ci_revs_without_checks %s\n' "$nochecks" >&3
printf 'ci_revs_unjudged %s\n' "$unjudged" >&3
printf 'ci_queries_this_run %s\n' "$queried" >&3
# 比例只在分母非空时印：judged==0 已经在上面退 3 了，这里只是把口径写在旁边。
awk -v g="$green" -v j="$judged" 'BEGIN{printf "ci_green_ratio %.3f\n", g/j}' >&3

# 挡着部署的是**具名的 check**，不是「CI 红」这个说法：按名字计数，读的人才知道去修什么。
# 计数范围是**这一份样本**，不是整张缓存：缓存跨窗口累积，拿它直接数会让上一次窗口里的
# rev 混进这一次的分母，而这个数唯一的用途是「现在该修哪个 check」。
if [ "$red" -gt 0 ]; then
    sample_file="$(mktemp)"
    printf '%s\n' "$revs" >"$sample_file"
    awk -F'\t' 'NR==FNR {want[$1]=1; next} NF>=3 && $2=="red" && ($1 in want) {n=split($3,a,","); for(i=1;i<=n;i++) if(a[i]!="") c[a[i]]++} END{for(k in c) printf "ci_blocking_check{check=\"%s\"} %d\n", k, c[k]}' \
        "$sample_file" "$cache" >&3
    rm -f "$sample_file"
fi

case "$tip_verdict" in
    red) printf 'ci_green_verdict=red (main tip %s 的 CI 是红的：部署器按设计不滚，见 ci_blocking_check)\n' "${tip:0:10}" >&2; exit 1 ;;
    green) printf 'ci_green_verdict=clear (main tip %s 绿；最近 %s 笔里 %s 绿 %s 红)\n' "${tip:0:10}" "$judged" "$green" "$red" >&2; exit 0 ;;
    *) printf 'ci_green_verdict=unknown (main tip %s 还没有结论：CI 在跑或本轮没轮到查它)\n' "${tip:0:10}" >&2; exit 0 ;;
esac
