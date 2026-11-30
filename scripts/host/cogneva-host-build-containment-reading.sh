#!/usr/bin/env bash
# reading: producer=build_containment
# reading: series=build_containment_builds,build_containment_cores,build_containment_gate_holdings,build_containment_load1=conditional:build_containment_verdict_state,build_containment_outside_names=conditional:build_containment_verdict_state,build_containment_processes,build_containment_quota_percent=conditional:build_containment_slice_builds,build_containment_saturated_uncontained=verdict,build_containment_slice_builds,build_containment_slice_unbounded=verdict=conditional:build_containment_slice_builds,build_containment_unread=error,build_containment_verdict_state
# reading: note=资源管理面·构建面：这一刻宿主上有多少构建在跑、其中几发**不在构建闸里**，以及宿主是不是正被这一批压着。判据是两半同时成立才红——存在闸外的构建 **且** load1 超过核数的一半；只有闸外的构建而机器还有余量是值（人工跑一次 `cargo test` 就是），不是事故。「在闸里」按闸自己的持有者记录加父链判定，不看命令行。盲区：「闸外」是下限（槽文件的持有者记录只留最近一个写者；进程表读不到的构建不计），越界那几发的父链印在 `outside_names` 上。第二半是内核侧的界：`slice_builds` 数在 `cogneva-build.slice` 里的构建，`quota_percent` 从那个 slice 的 `cpu.max` 读（不读脚本自述），判词第三档 `slice_unbounded` 在「有人在里头而 cpu.max 是 max」时红——一个自称有界、实际不设界的属性比没有界更坏，因为读数与 `systemd-cgls` 都会指着它说「有界」。`verdict_state` **不标判词**：它是那两档判词的 one-hot 分类（值恒为 1，从不「红」），读者真读的是 `saturated_uncontained` 与 `slice_unbounded` 两条数值序列，各有一条规则（`CognevaBuildOutsideTheGate`／`CognevaBuildSliceUnbounded`）；再给分类面立一条规则，等于让同一件事被两条规则用两套话说
# 宿主上「这一刻有多少构建在跑、其中几个不在闸里」，以及宿主是不是正被这一批压着。
#
# 为什么需要这一面：构建闸管的是**发数**与**每发多宽**（2026-10-28 之前连宽度都不管），
# 但它只管得住**走 `cogneva-build.sh` 的那些**。会话里直接敲 `cargo test` 的构建不取槽、
# 不受宽度约束，而它和闸里的构建在同一台机器上抢同一批核。2026-10-28 17:5x 实测：load1
# 36（24 核）、clippy-driver 单进程 620%、闸里两个被判的运行各带一个 target 目录——闸自己
# 的账说「2 发在跑」，宿主上真正在烧核的进程数比那个数大，而**没有任何一条读数把这两边
# 放在一起**。闸的水位读数只能看见闸里的，于是「这台机器被谁压着」这个问题在所有读数上
# 都没有答案（同一天早上 load1 161 把一次滚动的 Pod 限到 CFS 0%，也是这个形状）。
#
# 判据的形状与它的盲区：
#   * 「在闸里」的判法不是看命令行，也不看环境变量，而是**看闸自己的账**：槽文件
#     `slot-<n>.lock` 与 `builds.claim` 的第一行是 `<pid>\t<epoch>\t<what>`，pid 是持有者的
#     （`exec` 换掉进程映像但不换 pid，所以那个 pid 就是 cargo 本身）。一个构建进程若它的
#     父链上有任何一个 pid 在这份名单里，它就在闸里。这条判法对 `cargo`→`rustc`/
#     `clippy-driver` 的父子关系天然成立，不需要逐层认命令行。
#   * 盲区一：闸的记录只留**最近一个**持有者（每发覆盖），而一个槽同时只有一个构建——所以
#     「名单里的 pid 已经退出、槽其实空着」会把一个刚接手的构建误判成闸里的。方向是保守的
#     （少数一个越界的），但它意味着本读数的 `outside` 是**下限**。
#   * 盲区二：只认 `cargo`/`rustc`/`clippy-driver` 三种进程名（可用 `COGNEVA_BUILD_CONTAINMENT_COMMS`
#     覆盖）。`sccache`、`cc`、链接器这些同样吃核，但它们多数是那三种的子进程，按父链已经在
#     闸里；不按父链、被别的东西直接拉起的，本读数看不见。
#
# 判词为什么是「有越界的 **且** 宿主已经被压着」：单看「有构建不在闸里」几乎常亮——人工跑
# 一次 `cargo test` 就是。它成为一条判词的那一刻是**这台机器开始不够用**：load1 超过核数的
# 一半（默认阈值，`COGNEVA_BUILD_CONTAINMENT_LOAD_DIVISOR` 可调），而越界的构建还在跑。
# 那时修法是确定的：那几发要么挪进闸，要么等它跑完再起别的；而「闸里两发把机器占满」是
# 另一件事，由闸的宽度与水位的读数回答，不该由这一格报。
#
# 只读。每行一个 key=value（或 `--prometheus` 的暴露格式）。退出码：
#   0 采到、判词没红（可能本来就没有构建在跑）
#   1 采到、判词红了（有构建在闸外，且宿主已被压着）
#   3 采不到（读不了进程表或读不了闸目录）——一条序列都不印，`unread` 单独印 1
#
# 用法：
#   cogneva-host-build-containment-reading.sh                # key=value
#   cogneva-host-build-containment-reading.sh --prometheus
#   COGNEVA_BUILD_CONTAINMENT_PROC_ROOT=/tmp/fake-proc cogneva-host-build-containment-reading.sh
set -uo pipefail

mode=keyvalue
case "${1:-}" in
    '' | --key-value) ;;
    --prometheus) mode=prometheus ;;
    -h | --help) awk 'NR > 1 && /^set -uo pipefail/{exit} NR > 1' "${BASH_SOURCE[0]}"; exit 0 ;;
    *) printf 'cogneva-host-build-containment-reading: 不认识的参数 %s\n' "$1" >&2; exit 2 ;;
esac
# 正文一律写 fd 3，诊断一律写 stderr：裸跑时两者同流，暴露模式下正文搬到 stderr 的对面，
# 一行诊断混进正文就是一次解析失败、整条抓取判 down——那是「生产者坏了」，不是「这一面红了」。
exec 3>&1
if [ "$mode" = prometheus ]; then exec 1>&2; fi

proc_root="${COGNEVA_BUILD_CONTAINMENT_PROC_ROOT:-/proc}"
gate_dir="${COGNEVA_BUILD_GATE_LOCK_DIR:-/var/lib/cogneva-build-gate}"
comms="${COGNEVA_BUILD_CONTAINMENT_COMMS:-cargo rustc clippy-driver}"
divisor="${COGNEVA_BUILD_CONTAINMENT_LOAD_DIVISOR:-2}"
slice_name="${COGNEVA_BUILD_CONTAINMENT_SLICE:-cogneva-build.slice}"
cgroup_root="${COGNEVA_BUILD_CONTAINMENT_CGROUP_ROOT:-/sys/fs/cgroup}"
case "$divisor" in '' | *[!0-9]* | 0*) divisor=2 ;; esac

# 闸的持有者名单：每个能读到的槽文件与 claim 的第一列 pid。读不到不是错——没有闸就没有
# 闸里的构建，那时所有构建都在闸外，这正是本读数要说的。所以「目录不在」与「文件损坏」
# 都只让名单为空，不判 3；判 3 的只有进程表读不到（没有它什么也数不出来）。
holders=" "
if [ -d "$gate_dir" ]; then
    for f in "$gate_dir"/slot-*.lock "$gate_dir"/builds.claim; do
        [ -r "$f" ] || continue
        pid="$(head -c 200 -- "$f" 2>/dev/null | head -n 1 | cut -f1)"
        case "${pid:-}" in '' | *[!0-9]*) continue ;; esac
        holders="${holders}${pid} "
    done
fi

# 进程表：pid 与它的 ppid、comm。读不到 `/proc` 就是 3。
if [ ! -d "$proc_root" ] || [ ! -r "$proc_root" ]; then
    printf 'build_containment_unread 1\n' >&3
    printf 'cogneva-host-build-containment-reading: 进程表读不到：%s\n' "$proc_root" >&2
    exit 3
fi

declare -A ppid_of=() comm_of=()
readable=0
for p in "$proc_root"/[0-9]*; do
    [ -d "$p" ] || continue
    line="$(cat "$p/stat" 2>/dev/null)" || continue
    [ -n "$line" ] || continue
    # `pid (comm) state ppid ...`——comm 里可能有空格与括号，所以从最后一个 `)` 之后切。
    rest="${line##*) }"
    set -- $rest
    [ $# -ge 2 ] || continue
    pid="${p##*/}"
    cmd="$(cat "$p/comm" 2>/dev/null)" || cmd=""
    ppid_of["$pid"]="$2"
    comm_of["$pid"]="$cmd"
    readable=$((readable + 1))
done
if [ "$readable" -eq 0 ]; then
    printf 'build_containment_unread 1\n' >&3
    printf 'cogneva-host-build-containment-reading: %s 下一个进程也读不到\n' "$proc_root" >&2
    exit 3
fi

# 越界那一发的父进程名：从构建进程往上走到底（pid 1 之前那一层），它的 comm 就是「谁起的
# 这一发」。判词红了之后要做的第一件事是找到这个人，所以名字必须能读出来——只印 pid 的话，
# 进程一结束就再也查不到它是谁起的。
top_name() {
    local pid="$1" chain="" hops=0
    while [ -n "${pid:-}" ] && [ "$pid" != "0" ] && [ "$pid" != "1" ] && [ "$hops" -lt 64 ]; do
        [ -n "${comm_of[$pid]:-}" ] && chain="${comm_of[$pid]}${chain:+<}${chain}"
        pid="${ppid_of[$pid]:-}"
        hops=$((hops + 1))
    done
    printf '%s' "${chain:-unknown}"
}

# 一个构建进程在不在闸里：沿父链往上找，遇到名单里的 pid 就算在。深度封顶防环（pid 1 的
# ppid 是 0，正常不会成环，但它是一个不该靠运气的地方）。
in_gate() {
    local pid="$1" hops=0
    while [ -n "${pid:-}" ] && [ "$pid" != "0" ] && [ "$hops" -lt 64 ]; do
        case "$holders" in *" $pid "*) return 0 ;; esac
        pid="${ppid_of[$pid]:-}"
        hops=$((hops + 1))
    done
    return 1
}

under=0
outside=0
outside_names=""
slice_builds=0
quota=""
quota_state=""
for comm in $comms; do
    n_gate=0
    n_out=0
    for pid in "${!comm_of[@]}"; do
        [ "${comm_of[$pid]}" = "$comm" ] || continue
        if in_gate "$pid"; then
            n_gate=$((n_gate + 1))
        else
            n_out=$((n_out + 1))
            top="$(top_name "$pid")"
            case " ${outside_names} " in *" ${top} "*) ;; *) outside_names="${outside_names:+${outside_names},}${top}" ;; esac
        fi
        # 配额那一半：闸与宽度都是构建**自愿**遵守的数，内核侧的 cgroup 不是。所以除了
        # 「在不在闸里」，还要看它在不在那个 slice 里、那个 slice 的 cpu.max 是不是有限值——
        # 只在脚本里写参数不改内核，直接起的 cargo 根本不经过脚本。
        cg="$(cat "$proc_root/$pid/cgroup" 2>/dev/null)" || cg=""
        cgpath="${cg#*::}"
        case "$cgpath" in
            *"/${slice_name}" | *"/${slice_name}/"*)
                slice_builds=$((slice_builds + 1))
                if [ -z "$quota_state" ]; then
                    slice_dir="${cgpath%%/${slice_name}/*}/${slice_name}"
                    maxline="$(cat "${cgroup_root}${slice_dir}/cpu.max" 2>/dev/null)" || maxline=""
                    quota_raw=""; period_raw=""
                    read -r quota_raw period_raw <<<"$maxline" || true
                    case "${quota_raw:-}" in
                        max) quota_state="unlimited" ;;
                        '' | *[!0-9]*) quota_state="" ;;
                        *)
                            case "${period_raw:-}" in
                                '' | *[!0-9]* | 0) quota_state="" ;;
                                *)
                                    quota=$(( quota_raw * 100 / period_raw ))
                                    quota_state="finite"
                                    ;;
                            esac
                            ;;
                    esac
                fi
                ;;
        esac
    done
    under=$((under + n_gate))
    outside=$((outside + n_out))
    printf 'build_containment_processes{comm="%s",containment="gate"} %s\n' "$comm" "$n_gate" >&3
    printf 'build_containment_processes{comm="%s",containment="outside"} %s\n' "$comm" "$n_out" >&3
done

cores="$(getconf _NPROCESSORS_ONLN 2>/dev/null)" || cores=""
case "${cores:-}" in '' | *[!0-9]* | 0) cores="1" ;; esac
load1="$(awk '{printf "%.2f", $1}' "$proc_root/loadavg" 2>/dev/null)"
case "${load1:-}" in '' | *[!0-9.]*) load1="" ;; esac

# 判词三档，顺序就是轻重：先「越界＋宿主被压着」（有人在抢，且机器已经不够），
# 再「构建在这个 slice 里而 slice 没有配额」（一个自称有界、实际不设界的容器属性——
# 它比没有界更坏，因为读数与 `systemd-cgls` 都会指着它说「有界」），最后才是「越界」。
verdict=0
verdict_word="contained"
if [ -n "$load1" ]; then
    hot="$(awk -v l="$load1" -v c="$cores" -v d="$divisor" 'BEGIN{print (l > c/d) ? 1 : 0}')"
    if [ "$outside" -gt 0 ] && [ "$hot" = "1" ]; then
        verdict=1
        verdict_word="saturated_uncontained"
    elif [ "$slice_builds" -gt 0 ] && [ "$quota_state" = "unlimited" ]; then
        verdict=1
        verdict_word="slice_unbounded"
    elif [ "$outside" -gt 0 ]; then
        verdict_word="uncontained"
    fi
else
    verdict_word="load_unreadable"
fi

# 两种通道印同一份正文：两条通道各写一遍，改了一边就分叉，而分叉的那一边是给机器读的。
printf 'build_containment_gate_holdings %s\n' "$(printf '%s' "$holders" | wc -w)" >&3
printf 'build_containment_builds{containment="gate"} %s\n' "$under" >&3
printf 'build_containment_builds{containment="outside"} %s\n' "$outside" >&3
printf 'build_containment_cores %s\n' "$cores" >&3
[ -z "$load1" ] || printf 'build_containment_load1 %s\n' "$load1" >&3
printf 'build_containment_slice_builds %s\n' "$slice_builds" >&3
[ -z "$quota" ] || printf 'build_containment_quota_percent %s\n' "$quota" >&3
# `slice_unbounded` 只在**量到了**的时候印：没有构建在 slice 里或者配额读不到时，印 0
# 是在说「有界」，而那正是这一格要防的谎——没量出来就该长得像没量出来。
case "$quota_state" in
    unlimited) printf 'build_containment_slice_unbounded 1\n' >&3 ;;
    finite) printf 'build_containment_slice_unbounded 0\n' >&3 ;;
esac
if [ "$slice_builds" -eq 0 ]; then
    printf 'build_containment_slice_unbounded 0\n' >&3
fi
printf 'build_containment_saturated_uncontained %s\n' "$verdict" >&3
printf 'build_containment_verdict_state{state="%s"} 1\n' "$verdict_word" >&3
if [ -n "$outside_names" ]; then
    printf 'build_containment_outside_names{procs="%s"} 1\n' "$(printf '%s' "$outside_names" | tr ',' ';')" >&3
fi

if [ "$verdict" -eq 1 ]; then
    case "$verdict_word" in
        slice_unbounded)
            printf 'cogneva-host-build-containment-reading: %s 发构建在 %s 里，而它的 cpu.max 是 max（没有配额）；设配额，或者把 slice 名字改回有界的那一个\n' \
                "$slice_builds" "$slice_name" >&2
            ;;
        *)
            printf 'cogneva-host-build-containment-reading: %s 发构建不在闸里，宿主 load1 %s 已超过 %s 核的一半；越界的父进程：%s\n' \
                "$outside" "$load1" "$cores" "${outside_names:-unknown}" >&2
            ;;
    esac
    exit 1
fi
exit 0
