#!/usr/bin/env bash
# reading: producer=host_spin
# reading: series=host_spin_lifetime_cpu_ratio=error,host_spin_oldest_silent_age_seconds,host_spin_pegged_processes,host_spin_process=error,host_spin_sampled_processes,host_spin_silent_processes,host_spin_window_seconds
# reading: note=资源泄漏与长稳：宿主上占住整颗核却一次内核活动都没有、且一生几乎一直在占核的进程（点了名才知道该停谁）
# 宿主上「把一整颗核占住、却一次系统调用都不做」的进程。答案是**谁**在耗机器，
# 不是「机器很忙」。
#
# 为什么需要这一面：2026-10-20 宿主上有一个 `rev` 空转了三小时四十二分钟，98.4% 的单核，
# 它的 stdin 是一条写端早已关闭的管道。这期间 `cogneva_build_gate_ceiling` 的 cpu 维一直
# 贴着 1（`(24 − busy)/4.1`），也就是**所有构建槽都被一个与构建无关的进程压着**，而宿主
# 侧的六列红绿表、足迹读数、槽水位全都看不见它——它们量的都是容器与磁盘，没有一个数
# 回答得了「这颗核是谁在烧」。
#
# 判据为什么是**它动没动过内核**而不是占用率：占用率高本身不是坏消息，rustc 编译一跑就是
# 几分钟满核。真正的区别在于**它会不会自己结束**——正常的工作要读文件、写产物、等锁，会在
# 内核里挂起、会碰新的页；卡在用户态死循环里的进程既不挂起、也不碰内存，它既不产出也不
# 退出，只吃核。所以本读数同时量三件事，三件同时成立才算：
#   1. 窗口内 CPU 时间涨得够多（默认 ≥50% 的单核）；
#   2. 同一窗口内一次主动挂起都没有（`voluntary_ctxt_switches` 不动）；
#   3. 同一窗口内一次缺页都没有（`minflt + majflt` 不动）。
#
# 第 3 条是量出来的，不是推出来的：2026-10-20 用这条判据跑现网，只要求前两条时
# `k3s-server` 当场被判成静默空转（它在两秒窗口里也可以一次都不挂起）；加上缺页之后它
# 五秒内 278 次、而真正的空转循环是 0 次。**短窗口里的「零挂起」不区分忙与卡住，
# 零缺页才区分**——一个在算的进程多少要碰内存，一个在空转的循环碰不到。
#
# 这条判据的**已知盲区**，写在前面免得下一个人当成结论：一个纯计算、不碰新内存、也不
# 阻塞的进程（数值内核、紧凑循环里跑很久的那种）同样三条全中，会被标成 silent。所以
# `class` 是**候选**不是判决：它回答的是「这颗核是谁在烧」，而「该不该停」要人看一眼
# `comm`。真正不会误报的形状需要系统调用计数（`/proc/<pid>/io` 的 syscr/syscw），
# 那个文件对别人的进程只有 root 读得到，所以这一版没用它。
#
# 内核线程排除在样本之外：它们没有用户态、不会做系统调用，按这条判据它们全都是「静默空转」。
# 判据只对**用户态进程**有意义，所以 `/proc/<pid>/cmdline` 为空的一律不计入样本。
#
# 只报数、只判一条：静默空转的进程**存在时长**超过 `COGNEVA_HOST_SPIN_MAX_AGE`（默认
# 1800 秒）才红。选 1800 的理由不是「看起来久」：静默空转意味着这段时间里它一个字节都没
# 读过、没写过、没等过，也就没有任何产出；半小时这样的东西不可能是在干活。今天那只
# 1.3 万秒的标本是这条界的 7 倍多。这条界的**基础概率还没量过**（见下），所以它一旦红，
# 第一件要做的事是读 `host_spin_process` 上点名的 `comm`：如果是某种真在算的活，说明界的
# 形状不对（该量的是「有没有产出」），把它记下来改判据，别把它加进白名单了事。
#
# 只读。每行一个 key=value（或 `--prometheus` 的暴露格式）。退出码：
#   0 采样成功、没有超过年龄界的静默空转
#   1 采样成功、有
#   3 采不到（读不了 /proc、两次采样之间进程集合完全对不上）——一条序列都不印
#
# 用法：
#   cogneva-host-spin-reading.sh                    # 默认 2 秒窗口（聚合器每分钟跑一遍，窗口就是它的成本）
#   cogneva-host-spin-reading.sh --prometheus       # 暴露格式（诊断走 stderr）
#   COGNEVA_HOST_SPIN_WINDOW=10 cogneva-host-spin-reading.sh
#   COGNEVA_HOST_SPIN_MAX_AGE=600 cogneva-host-spin-reading.sh
set -uo pipefail

mode=keyvalue
case "${1:-}" in
    '' | --key-value) ;;
    --prometheus) mode=prometheus ;;
    -h | --help) awk 'NR > 1 && /^set -uo pipefail/{exit} NR > 1' "${BASH_SOURCE[0]}"; exit 0 ;;
    *) printf 'cogneva-host-spin-reading: 不认识的参数 %s\n' "$1" >&2; exit 2 ;;
esac
# 两条通道一套判据：正文一律写 fd 3，诊断一律写 stderr。裸跑时 fd 3 就是 stdout，
# 所以两种模式的正文逐字相同；暴露模式下 fd 1 改道 stderr，任何一行诊断混进正文都会
# 是一个解析错误、整条抓取判 down——那是「生产者坏了」，不是「这一面红了」，必须不同形。
exec 3>&1
if [ "$mode" = prometheus ]; then exec 1>&2; fi

window="${COGNEVA_HOST_SPIN_WINDOW:-2}"
max_age="${COGNEVA_HOST_SPIN_MAX_AGE:-1800}"
case "$window" in ''|*[!0-9]*|0*) printf 'cogneva-host-spin-reading: 窗口不是正整数：%s\n' "$window" >&2; exit 2 ;; esac
case "$max_age" in ''|*[!0-9]*) printf 'cogneva-host-spin-reading: 年龄界不是整数：%s\n' "$max_age" >&2; exit 2 ;; esac

tick="$(getconf CLK_TCK 2>/dev/null || echo 100)"
case "$tick" in ''|*[!0-9]*|0) tick=100 ;; esac
# 采样根。生产上永远是 `/proc`；`COGNEVA_HOST_SPIN_PROC_ROOT` 只有一个用途：让测试喂一张
# 写死的进程表。判词的输入必须能固定下来——此前夹具是一个真死循环进程，宿主忙时它拿不到
# 半颗核、进不了样本，测试就把「宿主没有余量」读成「判词判错了」，而红挡住的是所有人的提交。
proc_root="${COGNEVA_HOST_SPIN_PROC_ROOT:-/proc}"
uptime_s="$(awk '{printf "%d", $1}' "$proc_root/uptime" 2>/dev/null)"

# 一次快照：pid → "cpu_ticks voluntary faults age_s comm"，用换行分隔。只收用户态进程
# （cmdline 非空），内核线程与僵尸进程没有用户态，按这条判据会全部误报成静默空转。
# 一个进程要读三个文件，一棵树上常驻七百多个进程，而这一拍要拍两次。原来每个文件
# 起一个外部命令（`cat`、`awk`、`tr|head`），也就是每拍六千多次 fork；2026-10-30 在这台
# 二十四核、负载二十上下的宿主上实测整支要 37.7 秒，而聚合器只给每个生产者 30 秒——
# 于是这一面每两拍就有一拍被记成「没跑成」。三个文件都换成本内建的 `read`／`while read`
# 之后一个 fork 都不剩，判法逐字不变。
sample() {
    local p pid line cpu vol comm start age faults l
    for p in "$proc_root"/[0-9]*; do
        [ -d "$p" ] || continue
        pid="${p##*/}"
        line=""
        { IFS= read -r line <"$p/stat"; } 2>/dev/null || [ -n "$line" ] || continue
        [ -n "$line" ] || continue
        # `/proc/<pid>/stat` 的第 1、2 个字段是 pid 与带括号的 comm（comm 里可能有空格，
        # 所以不能用空白直接切）。删掉 `pid (comm) ` 之后剩下的第一组是第 3 个字段 `state`，
        # 于是原编号 N 变成 N-2：utime/stime 是 14/15 → 12/13，starttime 是 22 → 20。
        rest="${line##*) }"
        set -- $rest
        [ $# -ge 20 ] || continue
        cpu=$(( ${12} + ${13} ))
        start=${20}
        faults=$(( ${8} + ${10} ))
        vol=""
        while IFS= read -r l; do
            case "$l" in
                voluntary_ctxt_switches:*) vol="${l#*:}"; vol="${vol//[[:space:]]/}" ;;
            esac
        done 2>/dev/null <"$p/status"
        [ -n "$vol" ] || continue
        # 空 cmdline＝内核线程或僵尸，判据对它们无意义。`read -d ''` 取第一个 NUL 之前的
        # 那一段；读不到（空文件）时变量置空，与原来 `tr '\0' '\n' | head -c 1` 的判定相同。
        comm=""
        { IFS= read -r -d '' comm <"$p/cmdline"; } 2>/dev/null || true
        [ -n "$comm" ] || continue
        comm=""
        { IFS= read -r comm <"$p/comm"; } 2>/dev/null || true
        age=0
        if [ -n "$uptime_s" ]; then age=$(( uptime_s - start / tick )); [ "$age" -ge 0 ] || age=0; fi
        printf '%s %s %s %s %s %s\n' "$pid" "$cpu" "$vol" "$faults" "$age" "$comm"
    done
}

before="$(sample)"
if [ -z "$before" ]; then
    printf 'host_spin_reading=unread (/proc 一个用户态进程都读不到)\n' >&2
    exit 3
fi
sleep "$window"
after="$(sample)"
if [ -z "$after" ]; then
    printf 'host_spin_reading=unread (第二次采样读不到任何用户态进程)\n' >&2
    exit 3
fi

# 两次快照按 pid 对齐。只比两边都在的进程：窗口内新起的进程没有差值可比，
# 用它自己的累计值会把「刚跑起来就满核」的构建误判成空转。
rows="$(
    awk -v win="$window" -v tick="$tick" '
        NR == FNR { cpu[$1]=$2; vol[$1]=$3; flt[$1]=$4; next }
        ($1 in cpu) {
            dcpu = ($2 - cpu[$1]) / tick
            dvol = $3 - vol[$1]
            dflt = $4 - flt[$1]
            if (dcpu < 0) next                      # 计数器倒着走＝pid 被复用，这一对比不了
            pct = dcpu / win * 100
            if (pct < 50) next                      # 不到半颗核，不是这一面要问的事
            # 一生的 CPU 占比：空转的那只是 0.99（醒了就在转），一台服务器是零点几甚至更低。
            # 只看一个窗口的占用率，服务器一次周期性高峰就会被点成「空转」——实测平台主
            # 进程 `/opt/cogneva/cogneva` 在两秒里跑到 73%，而它一生只用了 9% 的核。
            ratio = ($5 > 0) ? ($2 / tick) / $5 : 0
            printf "%s %s %.1f %.3f %d %d %s\n", $1, $5, pct, ratio, dvol, dflt, $6
        }
    ' <(printf '%s\n' "$before") <(printf '%s\n' "$after")
)"

sampled_before=$(printf '%s\n' "$before" | grep -c . || true)
sampled_after=$(printf '%s\n' "$after" | grep -c . || true)

pegged=0; silent=0; oldest=0; oldest_comm=""
detail=""
while read -r pid age pct ratio dvol dflt comm; do
    [ -n "${pid:-}" ] || continue
    pegged=$((pegged + 1))
    # 三件同时成立才算静默：窗口里没挂起过、没缺页、而且**这一生几乎一直在占核**。
    # 第三条是量出来的：少了它，一次周期性高峰就把服务器点成泄漏。
    if [ "$dvol" -le 0 ] && [ "$dflt" -le 0 ] && awk -v r="$ratio" 'BEGIN{exit !(r >= 0.9)}'; then
        class=silent
    else
        class=working
    fi
    detail+="${pid} ${age} ${pct} ${ratio} ${class} ${comm}"$'\n'
    if [ "$class" = silent ]; then
        silent=$((silent + 1))
        if [ "$age" -gt "$oldest" ]; then oldest=$age; oldest_comm="$comm"; fi
    fi
done <<<"$rows"

printf 'host_spin_window_seconds %s\n' "$window" >&3
printf 'host_spin_sampled_processes %s\n' "$(( sampled_before < sampled_after ? sampled_before : sampled_after ))" >&3
printf 'host_spin_pegged_processes %s\n' "$pegged" >&3
printf 'host_spin_silent_processes %s\n' "$silent" >&3
printf 'host_spin_oldest_silent_age_seconds %s\n' "$oldest" >&3

# 逐个点名：只有计数的话，红了也不知道去停谁。「静默」与「在算」分开标，因为两者
# 的处置不同——前者该停，后者只该知道。
while read -r pid age pct ratio class comm; do
    [ -n "${pid:-}" ] || continue
    printf 'host_spin_process{pid="%s",comm="%s",class="%s"} %.1f\n' \
        "$pid" "${comm//\"/}" "$class" "$pct" >&3
    printf 'host_spin_lifetime_cpu_ratio{pid="%s",comm="%s"} %s\n' \
        "$pid" "${comm//\"/}" "$ratio" >&3
done <<<"$detail"

if [ "$silent" -gt 0 ] && [ "$oldest" -ge "$max_age" ]; then
    printf 'host_spin_verdict=red (静默空转 %s 秒：pid 见 host_spin_process{class="silent"}，comm=%s)\n' \
        "$oldest" "$oldest_comm" >&2
    exit 1
fi
printf 'host_spin_verdict=clear (窗口 %s 秒内满核 %s 个，其中静默 %s 个，最老 %s 秒 < %s)\n' \
    "$window" "$pegged" "$silent" "$oldest" "$max_age" >&2
exit 0
