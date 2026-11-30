#!/usr/bin/env bash
# reading: producer=image_wiring
# reading: series=image_wiring_behind_commits,image_wiring_live_commit_age_seconds,image_wiring_workload_revs,image_wiring_yes
# reading: note=现网在跑的那一版是不是主线那一版、差多少笔、上了多久。判词：image_wiring_workload_revs（现网跑的镜像版本号与期望版本的差就是「改了没生效」）**不标判词**（理由：常红 ＋ 指不出新修法）：`image_wiring_workload_revs` 2026-10-22 实测是 1，可立的规则只能是 `> 1`——而那个数在每次落地的滚动窗口里就是 2（端到端第 6 环实测的正是这一形态），常红；「改了没生效」真正的判据是同一行的 `image_wiring_yes=0`，而它的界（六小时没落地）已由 `live_image_too_old` 持有，所以这一格指不出新修法。摘标记不动任何一条读数，也不让任何告警少一条
# 读「落地≠生效」：项目主线那一版、部署器认为已经上线的那一版、现网 Pod 真正在跑的那一版，
# 是不是同一个；不是的话差多少笔、现网那一版是多久以前提交的。
#
# `live_commit_age_seconds` 量的是**那一版提交到现在**，不是它在现网待了多久——起算点是
# 提交时刻，里面同时装着「流水线从提交走到上市」的那段滞后。要「现网多久没换」得用两次
# 采样夹（同一 live_rev 的连续两拍）或规则里 `changes()` 一类的时间序列判据，不能拿这个数
# 冒充，否则每条流水线的滞后都会被读成「它在现网不动」。
#
# 为什么需要：这三者平时相等，于是「落地了」与「生效了」在任何读数上逐字同形。2026-10-20
# 实测：现网从 08:17 起停在 `main-d08777ef592f`，之后 20 多笔提交一笔没进集群，而所有以
# 「部署器这一拍追了哪版」为口径的读数都是绿的——它追过，只是没追上。这个面的全部理由就是
# 把这段差读出来，尤其要在**镜像滚不上去**的时候仍然有值：正因为它滚不上去，它才该有值。
#
# 三个输入各有各的出处，不许互相替代：
#   - 现网那版：集群里各工作负载的镜像 tag。这是「生效」的唯一事实，部署器的记录不算。
#   - 主线那版：bare 仓库的 main 头。项目线走到哪。
#   - 部署器那版：部署器自己的状态文件。它说的是「我以为」，与前两者都不是一回事；
#     它等于现网而落后主线 ≠ 它落后现网，两种情形处置相反（改部署器 vs 改集群）。
#
# 读不出来的一律**不印序列**（absent），不印 0：0 在这里是有意义的值（差 0 笔 = 已对齐），
# 与「没量到」必须不同形。
#
# 用法：
#   bash scripts/host/cogneva-image-wiring-reading.sh                 # key=value
#   bash scripts/host/cogneva-image-wiring-reading.sh --prometheus    # 文本暴露格式
#
# **这里刻意没有 `--serve`**：暴露给 Prometheus 的活儿由聚合器
# （`cogneva-host-readings.sh`）统一个端口做。生产者各自开端口时，端口就是每加一面都要
# 抢一次的稀缺资源——这一面原来的默认端口 9464 与聚合器撞的正是一个例子。要读这一面，
# 在这份脚本头里写一行自声明。
# 退出码：0 三者对齐 / 1 漂移 / 3 判不了（至少一个输入读不到）。
#
# 注入（只替掉「从哪儿读」，不替掉任何一条判据；测试与离线复跑用它）：
#   COGNEVA_IMAGE_WIRING_IMAGES   每行一个镜像引用，代替 kubectl
#   COGNEVA_MAINLINE_TIP          主线头，代替 git rev-parse
#   COGNEVA_MAINLINE_STATE_JSON   部署器状态文件内容
#   COGNEVA_GIT_DIR               bare 仓库路径
set -uo pipefail

NS="${COGNEVA_NS:-cogneva}"
KUBECTL="${COGNEVA_KUBECTL:-sudo -n kubectl}"
GIT_DIR="${COGNEVA_GIT_DIR-}"
BRANCH="${COGNEVA_MAINLINE_BRANCH:-main}"
STATE_PATH="${COGNEVA_MAINLINE_STATE:-/opt/cogneva/sandbox/mainline/state.json}"

short() { printf '%s' "${1:0:12}"; }

# bare 仓库在哪：Pod 里是固定的挂载点，宿主上只有集群知道——部署器把一个叫
# git-remote 的 hostPath 挂进自己，那个路径就是这条读数要读的那棵树。写死一个
# 宿主路径在这里，换一台机器就指空，而「指空」会退化成「主线读不到」。
resolve_git_dir() {
    local p
    if [ -n "$GIT_DIR" ]; then printf '%s' "$GIT_DIR"; return 0; fi
    if [ -d /host-git/refs ]; then printf '%s' /host-git; return 0; fi
    p="$($KUBECTL -n "$NS" get deploy cogneva-evolution \
        -o jsonpath='{.spec.template.spec.volumes[?(@.name=="git-remote")].hostPath.path}' 2>/dev/null)"
    if [ -n "$p" ] && [ -d "$p" ]; then printf '%s' "$p"; return 0; fi
    return 1
}
GIT="$(resolve_git_dir)" || GIT=""

# 现网那版：把各工作负载的镜像 tag 收成一个集合。同一版的多份副本只算一版；出现两版就是
# 滚动到一半，那本身是**要报的读数**，不是可以取其一的情况。
read_live_revs() {
    if [ -n "${COGNEVA_IMAGE_WIRING_IMAGES+x}" ]; then
        printf '%s\n' "$COGNEVA_IMAGE_WIRING_IMAGES"
        return 0
    fi
    $KUBECTL -n "$NS" get deploy -o jsonpath='{range .items[*]}{.spec.template.spec.containers[0].image}{"\n"}{end}' 2>/dev/null
}

read_main_rev() {
    if [ -n "${COGNEVA_MAINLINE_TIP+x}" ]; then
        printf '%s' "$COGNEVA_MAINLINE_TIP"
        return 0
    fi
    [ -n "$GIT" ] || return 1
    git --git-dir "$GIT" rev-parse "$BRANCH" 2>/dev/null
}

read_deployer_rev() {
    local json="${COGNEVA_MAINLINE_STATE_JSON-}"
    if [ -z "${COGNEVA_MAINLINE_STATE_JSON+x}" ]; then
        json="$($KUBECTL -n "$NS" exec deploy/cogneva-evolution -- cat "$STATE_PATH" 2>/dev/null)"
    fi
    printf '%s' "$json" | python3 -c '
import json, sys
try:
    state = json.load(sys.stdin)
except ValueError:
    sys.exit(1)
rev = state.get("last_good_rev")
print(rev if isinstance(rev, str) else "")
'
}

# 主线头与某一版之间隔了多少笔（first-parent）。只在「那一版是当前头的祖先」时有意义；
# 不是祖先（历史被改写 / 那一版根本不在这个仓库里）时返回非零，调用方印 absent。
commits_between() { # $1 = from, $2 = to
    [ -n "$GIT" ] || return 1
    git --git-dir "$GIT" merge-base --is-ancestor "$1" "$2" 2>/dev/null || return 1
    git --git-dir "$GIT" rev-list --count --first-parent "$1..$2" 2>/dev/null
}

commit_unix() { # $1 = rev
    [ -n "$GIT" ] || return 1
    git --git-dir "$GIT" show -s --format=%ct "$1" 2>/dev/null
}

# 一次取数，返回一行 shell 变量式的赋值，由调用方 eval——两个输出模式共用同一份取值，
# 免得「印出来的」与「暴露出去的」各算一遍而漂。
collect() {
    local images live_list live_rev main_rev deployer_rev behind age revs
    images="$(read_live_revs)"
    live_list="$(printf '%s\n' "$images" | sed -n 's/.*:main-\([0-9a-f]\{12\}\).*/\1/p' | sort -u)"
    revs="$(printf '%s\n' "$live_list" | sed '/^$/d' | wc -l | tr -d ' ')"
    live_rev="$(printf '%s\n' "$live_list" | sed '/^$/d' | head -1)"
    main_rev="$(short "$(read_main_rev)")"
    deployer_rev="$(short "$(read_deployer_rev)")"

    if [ -z "$live_rev" ]; then
        echo "unreadable=live"
        return 3
    fi
    if [ -z "$main_rev" ]; then
        echo "unreadable=main"
        return 3
    fi

    # 差几笔：以现网那一版为起点。混合滚动时 `live_rev` 取哪一个都不对，所以那时只印
    # 工作负载的版本数，不印差——一个从两版里任取一版算出来的差是编的。
    if [ "$revs" = "1" ]; then
        behind="$(commits_between "$live_rev" "$main_rev")" || behind=""
    else
        behind=""
    fi
    # 提交年龄：起算点是这一版的提交时刻，不含它在现网待了多久（后者要两次采样才夹得出）。
    age=""
    local unix_ts
    unix_ts="$(commit_unix "$live_rev")"
    if [ -n "$unix_ts" ]; then
        age=$(( $(date +%s) - unix_ts ))
        [ "$age" -lt 0 ] && age=0
    fi

    local yes=0
    [ "$revs" = "1" ] && [ "$live_rev" = "$main_rev" ] && yes=1

    printf 'live_rev=%s\nmain_rev=%s\ndeployer_rev=%s\nworkload_revs=%s\nbehind_commits=%s\nlive_commit_age_seconds=%s\nimage_wiring_yes=%s\n' \
        "$live_rev" "$main_rev" "${deployer_rev:-<none>}" "$revs" \
        "${behind:-<unreadable>}" "${age:-<unreadable>}" "$yes"
}

kv() { # $1 = 键
    printf '%s\n' "$RESULT" | sed -n "s/^$1=//p"
}

print_kv() {
    printf '%s\n' "$RESULT"
}

print_prom() {
    local live main deployer behind age revs
    case "$RESULT" in
        unreadable=*)
            # 读不到就不印序列：`# HELP` 也不印，避免一个只有 HELP 没有样本的名字看起来
            # 像「刚重启还没采到」。
            return 3 ;;
    esac
    live="$(kv live_rev)"; main="$(kv main_rev)"; deployer="$(kv deployer_rev)"
    behind="$(kv behind_commits)"; age="$(kv live_commit_age_seconds)"; revs="$(kv workload_revs)"
    printf '# HELP image_wiring_yes Whether the image every workload runs is the revision main is on.\n'
    printf '# TYPE image_wiring_yes gauge\n'
    printf 'image_wiring_yes{live_rev="%s",main_rev="%s",deployer_rev="%s"} %s\n' \
        "$live" "$main" "$deployer" "$(kv image_wiring_yes)"
    printf '# HELP image_wiring_behind_commits How many commits the line is ahead of the image running.\n'
    printf '# TYPE image_wiring_behind_commits gauge\n'
    case "$behind" in
        ''|'<unreadable>') ;;
        *) printf 'image_wiring_behind_commits{live_rev="%s",main_rev="%s"} %s\n' \
               "$live" "$main" "$behind" ;;
    esac
    printf '# HELP image_wiring_live_commit_age_seconds Seconds since the commit the live revision names; not how long it has run in the cluster.\n'
    printf '# TYPE image_wiring_live_commit_age_seconds gauge\n'
    case "$age" in
        ''|'<unreadable>') ;;
        *) printf 'image_wiring_live_commit_age_seconds{live_rev="%s"} %s\n' "$live" "$age" ;;
    esac
    printf '# HELP image_wiring_workload_revs How many distinct main revisions the workloads carry.\n'
    printf '# TYPE image_wiring_workload_revs gauge\n'
    printf 'image_wiring_workload_revs %s\n' "$revs"
}

case "${1:-}" in
    ""|--key-value|--prometheus) ;;
    *) echo "usage: $0 [--key-value|--prometheus]" >&2; exit 2 ;;
esac

# 一次取数，两个输出模式共用：分别取一次会让「印出来的」与「暴露出去的」各算一遍。
RESULT="$(collect)"; collect_rc=$?

if [ "${1:-}" = "--prometheus" ]; then
    print_prom || exit 3
else
    print_kv
fi

# 判词只有三档：对齐（0）、漂移（1）、判不了（3）。`image_wiring_yes` 缺席就是判不了，
# 不许落到「漂移」那一档，否则读不到与真的不一致同形。
if [ "$collect_rc" -ne 0 ]; then
    exit 3
fi
case "$(kv image_wiring_yes)" in
    1) exit 0 ;;
    0) exit 1 ;;
    *) exit 3 ;;
esac
