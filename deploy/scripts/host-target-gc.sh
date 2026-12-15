#!/usr/bin/env bash
# Release the host's cargo build caches when the disk is above a trigger, down to
# a floor, cheapest tier first.
#
# Why this exists: cargo never removes the artifacts an earlier revision
# invalidated. An old rlib or test binary stays on disk forever, so a shared
# build cache only grows -- and the tempting remedy (wait until the disk is
# full, then delete the whole target) throws away the dependency artifacts a
# full rebuild needs, which is an order of magnitude more than the invalidated
# ones. Releasing in tiers keeps the expensive part and drops the cheap part.
#
# Tiers, cheapest first; every one of them stops as soon as the floor is met:
#   stale       artifacts older than the window -- nothing that old can still be
#               current unless the source has not moved, and nothing ran
#   incremental cargo's incremental caches: pure acceleration, cargo rebuilds
#               them, the dependency rlibs next to them stay
#   coverage    the llvm-cov profile directory: only the coverage gate pays
#   profile     the profile directory itself: this is the full-rebuild tier and
#               is why it is last
#
# COGNEVA_TARGET_GC_DRY_RUN=1 prints the plan and releases nothing. It answers
# the same way at any water level -- a plan is a question about what a run would
# do, not about whether today is the day -- and it reports `planned` rather than
# `released`, because a reading that cannot tell those apart is worse than none.
#
# What it refuses to do, each refusal a reading rather than a guess:
#   - deletes only directories carrying cargo's own cache tag, so a directory
#     that merely is named `target` is never a candidate -- and never deletes the
#     tag itself, which is the tree's identity rather than cache data. Cargo
#     writes that file once, when it makes the tree, and never writes it again:
#     a run that removed it would leave a cache no later run can judge and no
#     rebuild repairs. The name is not evidence in the other direction either:
#     a tree cargo put at another name (`--target-dir`, `CARGO_TARGET_DIR`) is
#     the same cache and leaves on the same guards, with cargo's layout file
#     required as a second witness because the tag signature is a published
#     convention that fontconfig and man carry as well. A tree that looks like a
#     cache and has no tag is named in the reading, never guessed at -- the tag
#     is the evidence, and a blind spot is a thing the reader has to be able to
#     see;
#   - deletes only on the filesystem the trigger was read from, and only inside
#     a directory carrying that tag: freeing another filesystem would not move
#     the reading that fired, and the tag is what makes a directory cargo's
#     rather than someone's. The configured root names the filesystem to judge,
#     not the set of caches to judge -- a cache it does not happen to sit above
#     is still a cache on that disk. A run may be narrowed to one subtree, and a
#     narrowed run says so: otherwise "no cache here" and "a cache here that
#     this run was not allowed to reach" read the same;
#   - deletes nothing at all while a build may be writing into a tree. A process
#     that builds is recognised by its name and by its owner (the judged caches
#     are ours; a process of another uid cannot be writing them), and the tree
#     it writes is resolved from CARGO_TARGET_DIR, --target-dir or
#     <cwd>/target; any process of ours with a working directory or an open file
#     descriptor inside a tree counts as well. A process of ours whose files
#     cannot be read is not evidence of absence: it fails the whole run closed.
#     And "writing" is not only "a writer is there right now": a gate run that
#     has started but has not reached its first `rustc` yet holds the tree its
#     next step will read, with no cargo process to show for it -- so the slot
#     gate's own `.running` records (live pid) are a fourth leg. Without it, the
#     gap between "nothing is writing" and "the build about to read it" is
#     exactly where a deletion lands: on 2026-11-23 a reclaim in that gap removed
#     `build/ring-*/out`, and the same gate's `rustc` eight seconds later failed
#     while cargo's fingerprints still called the artifacts fresh.
#   - deletes nothing unless the file about to run is exactly the committed
#     version of it. The unit points straight at the checkout, which is what
#     keeps the script from ever going stale -- and the same property means an
#     edit in progress is the code that runs, on the day the disk is full enough
#     to delete. So an identity that cannot be established is a reason not to
#     act: the disk waits for a commit, which is minutes, while a deletion
#     cannot be undone at all. Every run reports the version it ran either way,
#     including the ones that release nothing, because a reading that cannot be
#     tied to a version cannot be reviewed afterwards.
set -euo pipefail

readonly CARGO_CACHE_TAG_SIGNATURE='Signature: 8a477f597d28d172789f06886806bc55'
readonly TIERS='stale generations incremental coverage profile'

work_root="${COGNEVA_HOST_WORK_ROOT:-}"
delete_under="${COGNEVA_TARGET_GC_DELETE_UNDER:-}"
trigger_pct="${COGNEVA_TARGET_GC_TRIGGER_PCT:-70}"
floor_pct="${COGNEVA_TARGET_GC_FLOOR_PCT:-50}"
# The full-rebuild tier does not share the ordinary trigger. What it frees is
# the current artifacts, so the run pays for it with a cold rebuild of every tree
# it touches -- and the rebuild refills the disk at the rate the tree was growing
# anyway, which makes an early firing a recurring cost rather than a one-off.
# Gating it at its own water level separates "keep the disk off the floor" from
# "give up the cache", and each decision gets the reading it deserves.
profile_trigger_pct="${COGNEVA_TARGET_GC_PROFILE_TRIGGER_PCT:-85}"
# Superseded generations: same stem, older metadata hash. Cargo writes one per
# rebuild and never removes the previous one, so they accumulate without bound
# while the newest one is the only generation a build can hit.
generations_keep="${COGNEVA_TARGET_GC_GENERATIONS_KEEP:-1}"
stale_days="${COGNEVA_TARGET_GC_STALE_DAYS:-3}"
dry_run="${COGNEVA_TARGET_GC_DRY_RUN:-0}"
writer_processes="${COGNEVA_TARGET_GC_WRITER_PROCESSES:-cargo rustc rustdoc cc gcc g++ clang clang++ ld lld mold as make ninja cmake}"
# 门的构建槽目录：与 `deploy/scripts/lib/build-slot.sh` 同一个键、同一个默认值。
# 两处各写一个默认值，改过路径的机器上就会一半写进一个目录、一半读另一个目录——
# 那正好是本脚本要防的那种「读的人看不见」的偏差。目录本身是约定（gate 的接口），
# 不是旋钮：它由门的实现定，所以这里只照抄它的名字。
gate_dir="${COGNEVA_BUILD_GATE_LOCK_DIR:-/var/lib/cogneva-build-gate}"
# The reading the whole decision hangs on, and therefore the one thing a test
# has to be able to hand over: a command that prints "<used_kb> <percent>" for
# the path it is given. Left unset it is df. When it is set the run says so,
# because a run that decided on a substitute reading must not look like a run
# that decided on the disk.
disk_reader="${COGNEVA_TARGET_GC_DISK_READER:-}"
# 按速率刹车的读数（可选命令，测试/注入用）：输出
# "<io_some_avg60_pct> <dirty_bytes> <dirty_limit_bytes> <dirty_background_bytes> <write_bytes_per_sec> <dirty_expire_secs>"。
# 界不写死在脚本里：写率界 = (dirty_limit - dirty_background) / dirty_expire_secs，
# 两个水位与期限都来自本机内核设置（由安装期按设备实测吞吐导出），PSI 越界就是满格。
rate_reader="${COGNEVA_TARGET_GC_RATE_READER:-}"
rate_io_pct=""
rate_dirty_bytes=""
rate_dirty_limit_bytes=""
rate_dirty_background_bytes=""
rate_write_bps=""
rate_limit_bps=""
rate_trigger=""
rate_unread=""
triggered_by_rate=0
rate_only=0
rate_braked=0
state_file="${COGNEVA_TARGET_GC_STATE:-${XDG_STATE_HOME:-${HOME:?}/.local/state}/cogneva/target-gc.json}"
# This file is the code that deletes, so it is also the thing whose identity the
# readings carry. Not configured: a path that is passed in could disagree with
# the path that was executed, which is the one fact this has to be right about.
script_path="${BASH_SOURCE[0]}"

log() { printf 'target-gc: %s\n' "$*"; }
die() { printf 'target-gc: %s\n' "$*" >&2; exit 1; }

# The version of the file being executed, as two words: the commit it came from
# (`none` when that cannot be read) and whether the file is exactly that commit's
# version of it (`committed`, or the reason it cannot be said). Run against a
# clean checkout the answer is `<sha> committed`; against an edit in progress it
# is `<sha> modified`. Both are readings; only the first is allowed to delete.
script_identity() {
    local here dir top head rel blob
    if ! here="$(realpath -- "${script_path}" 2>/dev/null)"; then
        printf 'none unreadable\n'
        return 0
    fi
    dir="$(dirname -- "${here}")"
    if ! command -v git >/dev/null 2>&1; then
        printf 'none nogit\n'
        return 0
    fi
    if ! top="$(git -C "${dir}" rev-parse --show-toplevel 2>/dev/null)"; then
        printf 'none norepo\n'
        return 0
    fi
    if ! head="$(git -C "${top}" rev-parse HEAD 2>/dev/null)"; then
        printf 'none nohead\n'
        return 0
    fi
    head="${head:0:12}"
    rel="${here#"${top}"/}"
    if ! blob="$(git -C "${top}" rev-parse "HEAD:${rel}" 2>/dev/null)"; then
        printf '%s notracked\n' "${head}"
        return 0
    fi
    if [ "$(git -C "${top}" hash-object -- "${here}" 2>/dev/null)" = "${blob}" ]; then
        printf '%s committed\n' "${head}"
    else
        printf '%s modified\n' "${head}"
    fi
}

# --- configuration -----------------------------------------------------------

[ -n "${work_root}" ] || die "COGNEVA_HOST_WORK_ROOT is unset: this script never guesses which filesystem to judge"
[ -d "${work_root}" ] || die "COGNEVA_HOST_WORK_ROOT=${work_root} is not a directory"

# 临时工作树的整棵树先放掉：它不承载任何东西（没有进程持有时才动），比这份缓存里的
# 任何一层都便宜，而且它的判据不是水位线（见 host-scratch-gc.sh：空闲 < 它们自己占
# 的空间才动手）。放在这里，半小时那一拍也会同一趟把临时树收掉。
scratch_gc="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/host-scratch-gc.sh"
if [ -x "${scratch_gc}" ]; then
    "${scratch_gc}" || true
fi
# Resolve once so that paths read out of /proc compare against it textually.
work_root="$(cd "${work_root}" && pwd -P)"

case "${trigger_pct}${floor_pct}" in
*[!0-9]*) die "the trigger and the floor are percentages, got trigger=${trigger_pct} floor=${floor_pct}" ;;
esac
[ "${trigger_pct}" -gt "${floor_pct}" ] ||
    die "the trigger (${trigger_pct}%) must sit above the floor (${floor_pct}%): that gap is the hysteresis"
case "${stale_days}" in
*[!0-9]*) die "COGNEVA_TARGET_GC_STALE_DAYS is a whole number of days, got ${stale_days}" ;;
esac
case "${profile_trigger_pct}" in
*[!0-9]*) die "COGNEVA_TARGET_GC_PROFILE_TRIGGER_PCT is a percentage, got ${profile_trigger_pct}" ;;
esac
[ "${profile_trigger_pct}" -ge "${trigger_pct}" ] ||
    die "the profile tier's trigger (${profile_trigger_pct}%) must sit at or above the ordinary trigger (${trigger_pct}%): the tier that costs a full rebuild is the one that needs the higher level, not a lower one"
case "${generations_keep}" in
*[!0-9]*) die "COGNEVA_TARGET_GC_GENERATIONS_KEEP is a whole number of generations, got ${generations_keep}" ;;
esac
[ "${generations_keep}" -ge 1 ] ||
    die "COGNEVA_TARGET_GC_GENERATIONS_KEEP=${generations_keep}: keeping zero generations deletes the artifacts the next build needs, which is the full-rebuild tier wearing a cheaper name"

# --- readings ----------------------------------------------------------------

# Sets disk_used_kb and disk_pct for the filesystem holding a path.
read_disk() {
    local reading
    if [ -n "${disk_reader}" ]; then
        reading="$("${disk_reader}" "$1")" || die "the configured disk reader reported no reading for $1"
    else
        reading="$(df -Pk -- "$1" | awk 'NR==2 { print $3, $5 }')"
    fi
    disk_used_kb="${reading%% *}"
    disk_pct="${reading##* }"
    disk_pct="${disk_pct%\%}"
    case "${disk_used_kb}" in '' | *[!0-9]*) die "the disk reading of $1 is not \"<used_kb> <percent>\": ${reading}" ;; esac
    case "${disk_pct}" in '' | *[!0-9]*) die "the disk reading of $1 is not \"<used_kb> <percent>\": ${reading}" ;; esac
}

# 读速率刹车的原始读数：/proc/pressure/io、/proc/meminfo、/proc/sys/vm 水位数与
# 整盘 /proc/diskstats 的写字节增量。任何一项读不到/非法都输出 "-"（不是 0），
# 由 measure_rate 逐项记成 rate_unread；写率第一次没有上一拍样本也输出 "-"。
read_rate_proc() {
    local mem_kb dirty_kb limit_bytes bg_bytes ratio bg_ratio expire_cs io_some
    local rate_state now bytes old_ts old_bytes dt bps dev name matched disk_ok sector_sum
    local out_io="-" out_dirty="-" out_limit="-" out_bg="-" out_bps="-" out_expire="-"
    if [ -r /proc/pressure/io ]; then
        io_some="$(awk '/^some/ { for (i = 1; i <= NF; i++) if ($i ~ /^avg60=/) { split($i, a, "="); print a[2]; exit } }' /proc/pressure/io)"
        case "${io_some}" in '' | *[!0-9.]* | *.*.*) ;; *) out_io="${io_some}" ;; esac
    fi
    if [ -r /proc/meminfo ]; then
        mem_kb="$(awk '$1 == "MemTotal:" { print $2; exit }' /proc/meminfo)"
        dirty_kb="$(awk '$1 == "Dirty:" { print $2; exit }' /proc/meminfo)"
        case "${dirty_kb}" in '' | *[!0-9]*) ;; *) out_dirty="$((dirty_kb * 1024))" ;; esac
    fi
    limit_bytes="$(cat /proc/sys/vm/dirty_bytes 2>/dev/null || echo '')"
    bg_bytes="$(cat /proc/sys/vm/dirty_background_bytes 2>/dev/null || echo '')"
    ratio="$(cat /proc/sys/vm/dirty_ratio 2>/dev/null || echo '')"
    bg_ratio="$(cat /proc/sys/vm/dirty_background_ratio 2>/dev/null || echo '')"
    expire_cs="$(cat /proc/sys/vm/dirty_expire_centisecs 2>/dev/null || echo '')"
    case "${limit_bytes}" in '' | *[!0-9]*) ;; *)
        if [ "${limit_bytes}" -gt 0 ]; then
            out_limit="${limit_bytes}"
        elif [ -n "${mem_kb:-}" ] && [ -n "${ratio:-}" ]; then
            case "${mem_kb}${ratio}" in *[!0-9]*) ;; *)
                out_limit=$((mem_kb * 1024 * ratio / 100))
                [ "${out_limit}" -gt 0 ] || out_limit="-"
                ;;
            esac
        fi
        ;;
    esac
    case "${bg_bytes}" in '' | *[!0-9]*) ;; *)
        if [ "${bg_bytes}" -gt 0 ]; then
            out_bg="${bg_bytes}"
        elif [ -n "${mem_kb:-}" ] && [ -n "${bg_ratio:-}" ]; then
            case "${mem_kb}${bg_ratio}" in *[!0-9]*) ;; *)
                out_bg=$((mem_kb * 1024 * bg_ratio / 100))
                ;;
            esac
        fi
        ;;
    esac
    case "${expire_cs}" in '' | *[!0-9]*) ;; *)
        if [ "${expire_cs}" -gt 0 ]; then
            out_expire=$((expire_cs / 100))
            [ "${out_expire}" -ge 1 ] || out_expire=1
        fi
        ;;
    esac
    if [ -r /proc/diskstats ] && [ -d /sys/block ]; then
        bytes=0
        matched=0
        disk_ok=1
        for dev in /sys/block/*; do
            [ -e "${dev}" ] || continue
            name="${dev##*/}"
            case "${name}" in loop* | ram* | dm-* | sr* | zram*) continue ;; esac
            case "${name}" in
            '' | *[!A-Za-z0-9_-]*) disk_ok=0; break ;;
            esac
            if ! sector_sum="$(awk -v d="${name}" '$3 == d && NF >= 14 { seen = 1; s += $10 * 512 } END { if (!seen) exit 1; print s + 0 }' /proc/diskstats 2>/dev/null)"; then
                disk_ok=0
                break
            fi
            matched=$((matched + 1))
            bytes=$((bytes + sector_sum))
        done
        if [ "${disk_ok}" = 1 ] && [ "${matched}" -gt 0 ]; then
            rate_state="${state_file}.rate"
            now="$(date +%s)"
            if [ -r "${rate_state}" ]; then
                read -r old_ts old_bytes <"${rate_state}" || true
                case "${old_ts:-}${old_bytes:-}" in
                *[!0-9]* | '') ;;
                *)
                    dt=$((now - old_ts))
                    if [ "${dt}" -gt 0 ] && [ "${bytes}" -ge "${old_bytes}" ]; then
                        out_bps=$(((bytes - old_bytes) / dt))
                    fi
                    ;;
                esac
            fi
            mkdir -p -- "$(dirname -- "${rate_state}")" 2>/dev/null || true
            printf '%s %s\n' "${now}" "${bytes}" >"${rate_state}" 2>/dev/null || true
        fi
    fi
    printf '%s %s %s %s %s %s\n' "${out_io}" "${out_dirty}" "${out_limit}" "${out_bg}" "${out_bps}" "${out_expire}"
}

# 速率刹车的判决：可读的项独立判，读不到的记 rate_unread，不折 0，也不阻断
# 其他已可读的触发。脏页越 watermark 或写率会把整份 dirty 预算在一枚内核回写
# 期限里填满时触发；PSI io 到 100%（满格）也触发——百分比满格是单位约定。
measure_rate() {
    rate_io_pct=""
    rate_dirty_bytes=""
    rate_dirty_limit_bytes=""
    rate_dirty_background_bytes=""
    rate_write_bps=""
    rate_limit_bps=""
    rate_trigger=""
    rate_unread=""
    local reading io dirty limit bg bps expire extra limit_bps unread=""
    if [ -n "${rate_reader}" ]; then
        reading="$("${rate_reader}" 2>/dev/null)" || { rate_unread="reader_failed"; return 0; }
    else
        reading="$(read_rate_proc 2>/dev/null)" || { rate_unread="proc_unreadable"; return 0; }
    fi
    read -r io dirty limit bg bps expire extra <<<"${reading}" || true
    io="${io:-}"; dirty="${dirty:-}"; limit="${limit:-}"; bg="${bg:-}"; bps="${bps:-}"; expire="${expire:-}"; extra="${extra:-}"
    case "${io}" in '' | - | *[!0-9.]* | *.*.* | .* | *.) unread="${unread:+${unread},}io_unread" ;; *) rate_io_pct="${io}" ;; esac
    case "${dirty}" in '' | *[!0-9]*) unread="${unread:+${unread},}dirty_unread" ;; *) rate_dirty_bytes="${dirty}" ;; esac
    case "${limit}" in '' | *[!0-9]*) unread="${unread:+${unread},}limit_unread" ;; *)
        if [ "${limit}" -gt 0 ]; then rate_dirty_limit_bytes="${limit}"; else unread="${unread:+${unread},}limit_unread"; fi
        ;;
    esac
    case "${bg}" in '' | *[!0-9]*) unread="${unread:+${unread},}bg_unread" ;; *) rate_dirty_background_bytes="${bg}" ;; esac
    case "${bps}" in '' | - | *[!0-9]*) unread="${unread:+${unread},}bps_unread" ;; *) rate_write_bps="${bps}" ;; esac
    case "${expire}" in '' | *[!0-9]* | 0*) unread="${unread:+${unread},}expire_unread" ;; esac
    [ -z "${extra}" ] || unread="${unread:+${unread},}extra_fields"
    rate_unread="${unread}"
    if [ -n "${rate_io_pct}" ] && awk -v io="${rate_io_pct}" 'BEGIN { exit !(io + 0 >= 100) }'; then
        rate_trigger="io_stall"
    fi
    if [ -n "${rate_dirty_bytes}" ] && [ -n "${rate_dirty_limit_bytes}" ] &&
        [ "${rate_dirty_bytes}" -ge "${rate_dirty_limit_bytes}" ]; then
        rate_trigger="${rate_trigger:+${rate_trigger},}dirty_watermark"
    fi
    if [ -n "${rate_dirty_limit_bytes}" ] && [ -n "${rate_dirty_background_bytes}" ] &&
        [ -n "${rate_write_bps}" ] && [ -n "${expire}" ] && [ "${expire}" -ge 1 ] 2>/dev/null; then
        if [ "${rate_dirty_limit_bytes}" -gt "${rate_dirty_background_bytes}" ]; then
            limit_bps=$(((rate_dirty_limit_bytes - rate_dirty_background_bytes) / expire))
            rate_limit_bps="${limit_bps}"
            if [ "${limit_bps}" -gt 0 ] && [ "${rate_write_bps}" -ge "${limit_bps}" ]; then
                rate_trigger="${rate_trigger:+${rate_trigger},}write_rate"
            fi
        else
            rate_unread="${rate_unread:+${rate_unread},}watermark_order"
        fi
    fi
}

human_kb() {
    awk -v k="$1" 'BEGIN {
        split("KiB MiB GiB TiB PiB", unit, " ")
        i = 1
        while (k >= 1024 && i < 5) { k /= 1024; i++ }
        printf "%.1f%s", k, unit[i]
    }'
}

# Which filesystem a path is on, as the mount table spells it. A device number
# would be the natural identity, but the number a process is handed for the same
# filesystem is not the same number in every process -- a path compared against
# a path read earlier can differ on a device that never changed. The source and
# the mount point are text, and text compares.
fs_identity() {
    df -P -- "$1" 2>/dev/null | awk 'NR == 2 { print $1 "|" $6 }'
}

# The mount point out of a `source|mountpoint` identity.
fs_mount_point() {
    printf '%s\n' "${1#*|}"
}

# How many path components a path has below one of its ancestors. Used to keep
# the scan's reach equal to what it was when it started somewhere else.
depth_below() { # ancestor, path
    local rel="${2#"${1}"}"
    rel="${rel#/}"
    [ -n "${rel}" ] || {
        printf '0\n'
        return 0
    }
    printf '%s\n' "$(($(printf '%s' "${rel}" | tr -cd '/' | wc -c) + 1))"
}

# The paths a live process of ours sits in or holds open: the working directory
# and every open file descriptor, resolved. `(deleted)` marks a file that is
# already unlinked; the path before it is still the tree it belonged to.
process_paths() {
    find /proc/[0-9]* -user "$(id -u)" -maxdepth 2 \
        \( -path '*/cwd' -o -path '*/fd/*' \) -type l \
        -printf '%p\t%l\n' 2>/dev/null || true
}

# The directory a building process writes into: --target-dir, or
# CARGO_TARGET_DIR, or <cwd>/target. A relative one resolves against its cwd.
build_dir_of() {
    local pid="$1" cwd="$2" dir=""
    local argv=()
    mapfile -d '' -t argv <"/proc/${pid}/cmdline" 2>/dev/null || true
    set -- "${argv[@]+"${argv[@]}"}"
    while [ "$#" -gt 0 ]; do
        case "$1" in
        --target-dir=*) dir="${1#--target-dir=}" ;;
        --target-dir)
            shift
            [ "$#" -gt 0 ] && dir="$1"
            ;;
        esac
        shift
    done
    if [ -z "${dir}" ]; then
        dir="$(tr '\0' '\n' <"/proc/${pid}/environ" 2>/dev/null | sed -n 's/^CARGO_TARGET_DIR=//p' | head -1 || true)"
    fi
    [ -n "${dir}" ] || dir="target"
    case "${dir}" in
    /*) ;;
    *) dir="${cwd}/${dir}" ;;
    esac
    realpath -m -- "${dir}" 2>/dev/null || printf '%s\n' "${dir}"
}

# Every reason to leave a tree alone, as `path<TAB>pid<TAB>reason`. A process of
# ours whose own files cannot be read goes to the second file: that is a failure
# to attribute, which is not the same reading as "nobody is writing there".
#
# The held-open leg is not filtered to any set of directories before it is
# written: the caches are enumerated from the judged filesystem, so which trees
# matter is not known until then, and the membership test is the one
# `busy_reason` performs -- per tree, at the moment it decides. A filter here
# would be a second copy of that test, and a second copy is one that can
# disagree with the first.
collect_process_views() {
    local busy="$1" unattributable="$2"
    local pid cwd dir name state
    local -a writers=()
    read -r -a writers <<<"${writer_processes}"
    : >"${busy}"
    : >"${unattributable}"

    # 一次快照，不按写者名各扫一遍 /proc：14 个 pgrep 的版本在 2026-12-11 让这一格
    # 实测 805 秒（strace 下），而且每个 pgrep 都在扫同一份进程表。`ps` 是同一份
    # 快照的现成读法，按 comm 分桶与 pgrep -x 是同一个匹配口径。
    declare -A writer_set=()
    for name in "${writers[@]}"; do writer_set["${name}"]=1; done
    local snap_pid snap_comm
    while read -r snap_pid snap_comm; do
        [ -n "${snap_pid}" ] || continue
        [ -n "${writer_set[${snap_comm}]:-}" ] || continue
        pid="${snap_pid}"
        name="${snap_comm}"
            [ -n "${pid}" ] || continue
            # A process that exited between the listing and this read is not a
            # failure to attribute.
            [ -d "/proc/${pid}" ] || continue
            if ! cwd="$(readlink "/proc/${pid}/cwd" 2>/dev/null)"; then
                # A process that ended while this pass was reading it is not a
                # failure to attribute. The kernel tears down the address space
                # before the pid is reaped, so `/proc/<pid>/cwd` stops being
                # readable a moment before `/proc/<pid>` disappears -- and a
                # build is processes ending constantly, so an abort here would
                # fire on ordinary churn, on exactly the runs where the disk is
                # full enough to act. The state line is what tells the two
                # apart: `Z` is a process that has ended and is not yet reaped,
                # and a stat line that is gone too is one already reaped. A
                # process that is still there and still unreadable stays a
                # failure, because that is a tree this run cannot attribute.
                state="$(sed -n 's/^[^)]*) \(.\).*/\1/p' "/proc/${pid}/stat" 2>/dev/null || true)"
                if [ -z "${state}" ] || [ "${state}" = Z ]; then
                    continue
                fi
                printf '%s\t%s\tcwd of %s is unreadable\n' "${pid}" "${name}" "${name}" >>"${unattributable}"
                continue
            fi
            dir="$(build_dir_of "${pid}" "${cwd}")"
            printf '%s\t%s\tbuilds (%s)\n' "${dir}" "${pid}" "${name}" >>"${busy}"
    done < <(ps -u "$(id -u)" -o pid=,comm= 2>/dev/null || true)

    process_paths |
        awk -F'\t' '
            {
                path = $2
                sub(/ \(deleted\)$/, "", path)
                split($1, part, "/")
                printf "%s\t%s\tholds it open\n", path, part[3]
            }' >>"${busy}"

    # 第三腿：**已经开跑、还没轮到 `rustc`** 的那一跑。
    #
    # 上面两腿问的都是「此刻有没有写者」，而一次门从开跑到第一个 `rustc` 之间有一段
    # 空档：它已经占住了接下来要读的树，可那一刻没有任何 cargo/rustc 进程。按写者判，
    # 这段空档里的树是可删的——2026-11-23 23:44 就是这么删掉了 `target/debug/build/ring-*/out`
    # （实测 2026-11-23 本机整批 9.2 GiB），八秒后同一道推前门的 `rustc` 报 `could not find native static
    # library ring-core`，而 cargo 的指纹仍把那批产物记成新的，连重构都要先
    # `cargo clean -p`（CC63）。
    #
    # 这一段不是猜的：门的每一次开跑在动手之前就写下 `.running` 记录（见
    # `lib/gate-run-record.sh`），收尾时改名成 `.segments`。记录还在 `.running` 上、
    # 且它指名的那个 pid 还活着，就是「这一跑的下一次 `rustc` 会读这棵树」。pid 已经
    # 没了的那份记录是一条证据（那一跑被杀了），不是一次待办的构建，照旧不挡。
    collect_pending_builds "${busy}"
}

# 开跑了、还没开始编译的那几跑会读的树，按 pid 写进 busy。
#
# pid 是不是「同一跑」的判断只有活着这一条：宿主上 pid 会被复用，复用后读到的是
# 另一个进程的 cwd。最坏的结果是替一棵没人用的树多留一拍——回收器只是推迟，判据
# 不会因此放松，所以这里不为一串十六进制的启动时间再造一份身份。
collect_pending_builds() {
    local busy="$1" rec name pid cwd dir
    [ -d "${gate_dir}/runs" ] || return 0
    for rec in "${gate_dir}"/runs/*.running; do
        [ -f "${rec}" ] || continue
        name="$(basename -- "${rec}")"
        pid="${name%.running}"
        pid="${pid##*-}"
        case "${pid}" in '' | *[!0-9]*) continue ;; esac
        [ -d "/proc/${pid}" ] || continue
        cwd="$(readlink "/proc/${pid}/cwd" 2>/dev/null)" || continue
        dir="$(build_dir_of "${pid}" "${cwd}")"
        printf '%s\t%s\tbuilds (pending gate run %s)\n' "${dir}" "${pid}" "${name}" >>"${busy}"
    done
}

# A reason if anything is using the tree or writing into it, empty otherwise.
busy_reason() {
    awk -F'\t' -v t="$1" '
        # Inside the tree always counts. Containing the tree only counts for a
        # process that builds: it was told to write into that directory, whereas
        # any process sitting in a worktree -- a shell, an editor -- holds the
        # tree only as a parent and must not block its cache forever.
        $1 == t || index($1, t "/") == 1 || ($3 ~ /^builds/ && index(t, $1 "/") == 1) {
            printf "%s %s", $2, $3
            exit
        }
    ' "$2"
}

# --- candidates --------------------------------------------------------------

# A cache is a directory cargo tagged as one: the name is not the evidence.
is_cargo_cache() {
    local tag="$1/CACHEDIR.TAG"
    [ -f "${tag}" ] || return 1
    local signature
    IFS= read -r signature <"${tag}" || true
    [ "${signature}" = "${CARGO_CACHE_TAG_SIGNATURE}" ]
}

# A tree cargo made and did not label. Its own layout file is what says so; the
# tag is missing. This is a reading and never a candidate: accepting another file
# in place of the tag would be judging by evidence this script picked rather than
# by cargo's own statement, and the deletion path is not the place to widen that.
# What it is for is naming the trees no run can reach -- a labelled tree that
# lost its tag stays invisible to every later run, so the only way it can be
# acted on is if a reading says it is there.
looks_like_cargo_cache() {
    [ -f "$1/.rustc_info.json" ]
}

in_bound() {
    [ -n "${bound}" ] || return 0
    case "$1" in
    "${bound}" | "${bound}"/*) return 0 ;;
    esac
    return 1
}

# Sorted order puts an ancestor before everything under it, so one pass with the
# ancestors already kept is enough. A tree inside a candidate is that candidate's
# bytes: the profile tier of the outer one takes the inner one with it, and one
# cache counted twice makes the floor arithmetic believe there are two.
drop_nested() {
    awk '
        { for (i = 1; i <= n; i++) if (index($0, keep[i] "/") == 1) next
          keep[++n] = $0
          print }'
}

find_candidates() { # file to list the cache-like trees that carry no tag
    # Every cargo cache on the filesystem the trigger was read from, not only
    # the ones under one configured directory. A second checkout is a checkout:
    # one living under $HOME rather than beside this one grew to a measured 146 GiB without
    # a single reading naming it, because the enumeration started at a directory
    # someone had named rather than at the file system the water level was read
    # from. Which caches exist is a fact about the disk; which ones someone
    # remembered to configure is not.
    #
    # The same argument applies to the directory's name, which this enumeration
    # used to require as well. Cargo's tag is the statement that a directory is a
    # cache; `target` is only the name it happens to use by default. A checkout
    # built with `--target-dir` or `CARGO_TARGET_DIR` makes the same cache under
    # another name, and on this host a measured 11 such trees (~46 GiB) sat
    # outside a candidate list that asked for the name -- every run read
    # `caches=25` while a measured 46 GiB of the same kind of thing was on the
    # same disk.
    # A release set narrower than the set of caches the run itself can see is a
    # mechanism that stops short of its own reading.
    #
    # What replaces the name as the second witness is cargo's layout file. The
    # tag's signature is the one the CACHEDIR.TAG convention publishes -- font
    # config and man carry it too -- so the tag alone identifies "a directory
    # declaring itself a cache"; `.rustc_info.json` is what says which cache.
    # Named `target` the tag alone still decides, as it always did.
    #
    # `${scan_depth}` is the reach this enumeration always had -- a worktree
    # nested inside a repository -- measured from where it now starts, so
    # widening the start did not narrow the reach. It is measured to the cache
    # directory, and these walks match a file inside it, so they go one level
    # deeper than the depth they promise. `-xdev` keeps the scan on the judged
    # filesystem: a cache on another one cannot move the reading that fired, and
    # freeing it would escalate for nothing.
    #
    # Both walks share the run's scope, so what they read is carried as one
    # coverage note: `0` from a walk that was only allowed to see half the disk
    # must not read like `0` from a walk that saw all of it.
    local rc=0 coverage scan_ok=1
    coverage="${scan_root}:${scan_depth}"
    [ -z "${bound}" ] || coverage="${bound}~bound:${scan_root}:${scan_depth}"
    # One traversal for both witnesses: this walk covers the judged filesystem,
    # and every run makes it, so asking twice costs a whole second pass over
    # every file on the disk.
    find "${scan_root}" -xdev -maxdepth "$((scan_depth + 1))" \
        \( -name CACHEDIR.TAG -o -name .rustc_info.json \) -printf '%f\t%h\n' \
        >"${released_dir}/found" 2>"${released_dir}/found.err" || rc=$?
    awk -F'\t' '$1 == "CACHEDIR.TAG" { print $2 }' "${released_dir}/found" |
        LC_ALL=C sort -u >"${released_dir}/tagged"
    awk -F'\t' '$1 == ".rustc_info.json" { print $2 }' "${released_dir}/found" |
        LC_ALL=C sort -u >"${released_dir}/shaped"
    # The two ways a walk falls short are spelled differently: a walk that could
    # not read some subtrees still returns something (find says 1, which is what
    # walking `/` as this user always says), and a walk that aborted (find >1)
    # returns nothing that may be read as a count.
    if [ "${rc}" -gt 1 ]; then
        coverage="${coverage}!failed(rc=${rc})"
        scan_ok=0
    elif [ "${rc}" -eq 1 ]; then
        coverage="${coverage}~partial"
        scan_ok=0
    fi
    printf '%s\n%s' "${coverage}" "${scan_ok}" >"${released_dir}/scan_coverage"

    {
        while IFS= read -r dir; do
            [ -n "${dir}" ] || continue
            in_bound "${dir}" || continue
            is_cargo_cache "${dir}" || continue
            if [ "${dir##*/}" != target ]; then
                looks_like_cargo_cache "${dir}" || continue
            fi
            printf '%s\n' "${dir}"
        done <"${released_dir}/tagged"
        while IFS= read -r dir; do
            [ -n "${dir}" ] || continue
            in_bound "${dir}" || continue
            is_cargo_cache "${dir}" && continue
            # Off the candidate list and onto a side channel: the list is this
            # function's stdout, and a path that is not a candidate must never
            # be read as one.
            printf '%s\t%s\n' "${dir}" \
                "$(human_kb "$(du -sk -- "${dir}" 2>/dev/null | cut -f1)")" >>"$1"
        done <"${released_dir}/shaped"
    } |
        # Sorted, because the order decides which trees are reached before the
        # floor ends the pass, and readdir order is a property of the filesystem
        # rather than of any decision: two machines in the same state would
        # release different files. The locale is pinned with it so the order is
        # the bytes.
        LC_ALL=C sort -u | drop_nested
}

# --- release -----------------------------------------------------------------

# What a stale pass finds, in one place because the plan and the run have to
# agree on it: a second hand-written copy of the predicate is how the reading a
# plan prints stops being the reading a run produces.
#
# The cache tag is excluded, and that is the whole reason this exists as a
# function rather than as the one-line find it used to be. The tag is written
# once, when cargo makes the tree, so it is the oldest file in every tree and
# the first thing an age filter matches -- deleting it takes the tree off the
# candidate list for good, since cargo does not rewrite a missing tag and no
# rebuild restores it. The cheapest tier would otherwise be the one that blinds
# the mechanism: measured on a fixture, the tag was gone after the first run and
# the tree was invisible to every run after it.
stale_files() { # target, find action...
    local target="$1"
    shift
    local minutes=$((stale_days * 24 * 60))
    find "${target}" -type f ! -name CACHEDIR.TAG -mmin "+${minutes}" "$@"
}

tier_stale() {
    if [ "${dry_run}" = 1 ]; then
        local count size
        # -printf '%s' is bytes, and human_kb takes KiB -- the same unit every
        # other line of this run gets from `du -sk`. Passing bytes straight
        # through made a measured 3.1 GiB scratch tree print as 3.2 TiB, which reads as
        # "this one tier is enough" on a plan that would not have moved the
        # disk at all. The rounding up keeps a non-empty release from reading
        # as zero.
        read -r count size < <(stale_files "$1" -printf '%s\n' 2>/dev/null |
            awk '{ n++; s += $1 } END { print n + 0, s + 0 }')
        log "dry run would release ${count} stale file(s) under $1 ($(human_kb "$(( (size + 1023) / 1024 ))"))"
        return 0
    fi
    stale_files "$1" -delete 2>/dev/null || true
    find "$1" -depth -type d -empty -delete 2>/dev/null || true
}

# Superseded generations: cargo names an artifact <stem>-<16 hex>, where the hex
# is the metadata hash. A rebuild that changes anything upstream of the artifact
# picks a new hash and writes a new file; the old one stays forever and no build
# can hit it again. Keeping the newest `generations_keep` per stem is what makes
# this a release rather than a rebuild: it never touches the generation a build
# would use, only the ones it cannot.
#
# The newest by mtime is what a build most recently produced, and that is the
# only ordering available without reading every fingerprint. Where it disagrees
# with the hash a fingerprint still points at, the cost is a rebuild of that one
# crate -- bounded, and cheaper than leaving the whole set in place.
generation_plan() { # target -> "size<TAB>path" for the files a run would remove
    find "$1" -maxdepth 3 -type d \( -name deps -o -name examples \) -prune -print0 2>/dev/null |
        xargs -0 -r -I{} find {} -maxdepth 1 -type f -printf '%T@\t%s\t%p\n' 2>/dev/null |
        LC_ALL=C awk -F'\t' -v keep="${generations_keep}" '
            # One generation is the hash, not the file: an artifact comes with a
            # `.d` sibling and a `.rlib` (or `.rmeta`, `.so`) of the same hash,
            # and they are the same generation. Ranking files would keep one of
            # them and delete the rest of what the newest generation needs --
            # the opposite of what this tier is for.
            {
                n = split($3, part, "/")
                dir = ""
                for (i = 1; i < n; i++) dir = dir (i > 1 ? "/" : "") part[i]
                base = part[n]
                sub(/\.[^.\/]*$/, "", base)
                at = 0
                for (i = 1; i <= length(base); i++) if (substr(base, i, 1) == "-") at = i
                if (at <= 1) next
                stem = substr(base, 1, at - 1)
                h = substr(base, at + 1)
                if (length(h) != 16 || h ~ /[^0-9a-f]/) next
                gen = dir SUBSEP stem SUBSEP h
                key = dir SUBSEP stem
                if (!(gen in oldest) || $1 > oldest[gen]) oldest[gen] = $1
                genkey[gen] = key
                files[gen, ++count[gen]] = $2 "\t" $3
            }
            END {
                # The newest `keep` generations per stem are the ones the next
                # build can still hit. Everything else in that stem is free.
                # Equal timestamps are broken by hash so two runs over the same
                # tree agree on which one they keep.
                for (gen in oldest) {
                    key = genkey[gen]
                    t = oldest[gen]
                    pos = 0
                    for (i = 1; i <= held[key]; i++)
                        if (t > score[key, i] || (t == score[key, i] && gen > who[key, i])) { pos = i; break }
                    if (pos == 0) pos = held[key] + 1
                    if (pos > keep) continue
                    last = held[key] < keep ? held[key] : keep - 1
                    for (i = last; i >= pos; i--) {
                        score[key, i + 1] = score[key, i]
                        who[key, i + 1] = who[key, i]
                    }
                    score[key, pos] = t
                    who[key, pos] = gen
                    if (held[key] < keep) held[key]++
                    else { delete score[key, keep + 1]; delete who[key, keep + 1] }
                }
                for (gen in oldest) {
                    key = genkey[gen]
                    keeps = 0
                    for (i = 1; i <= held[key]; i++) if (who[key, i] == gen) keeps = 1
                    if (keeps) continue
                    for (i = 1; i <= count[gen]; i++) print files[gen, i]
                }
            }'
}

tier_generations() {
    local target="$1" plan count size
    plan="$(mktemp)"
    generation_plan "${target}" >"${plan}"
    read -r count size < <(awk -F'\t' '{ n++; s += $1 } END { print n + 0, s + 0 }' "${plan}")
    if [ "${count}" -eq 0 ]; then
        rm -f -- "${plan}"
        return 0
    fi
    if [ "${dry_run}" = 1 ]; then
        log "dry run would release ${count} superseded generation file(s) under $1 ($(human_kb "$(( (size + 1023) / 1024 ))"))"
        rm -f -- "${plan}"
        return 0
    fi
    log "releasing $1: ${count} superseded generation file(s) ($(human_kb "$(( (size + 1023) / 1024 ))"))"
    while IFS=$'\t' read -r _ path; do
        [ -n "${path}" ] && rm -f -- "${path}"
    done <"${plan}"
    rm -f -- "${plan}"
    find "$1" -depth -type d -empty -delete 2>/dev/null || true
}

tier_dirs_named() { # target, directory name
    local dir
    while IFS= read -r dir; do
        [ -n "${dir}" ] || continue
        if [ "${dry_run}" = 1 ]; then
            log "dry run would release ${dir}"
        else
            log "releasing $1: ${dir}"
            rm -rf -- "${dir}"
        fi
    done < <(find "$1" -maxdepth 3 -type d -name "$2" -prune -print 2>/dev/null || true)
}

# A profile directory is the one holding deps/: that is the structure cargo
# makes, and it holds for a nested target directory (a triple, llvm-cov) too.
tier_profile() {
    local profile
    while IFS= read -r profile; do
        [ -n "${profile}" ] || continue
        if [ "${dry_run}" = 1 ]; then
            log "dry run would release ${profile} (full rebuild of this tree)"
        else
            log "releasing $1: ${profile} (full rebuild of this tree)"
            rm -rf -- "${profile}"
        fi
    done < <(find "$1" -maxdepth 3 -type d -name deps -prune -printf '%h\n' 2>/dev/null || true)
}

release_tier() { # tier, target
    case "$1" in
    stale) tier_stale "$2" ;;
    generations) tier_generations "$2" ;;
    incremental) tier_dirs_named "$2" incremental ;;
    coverage) tier_dirs_named "$2" llvm-cov-target ;;
    profile) tier_profile "$2" ;;
    *) die "unknown tier $1" ;;
    esac
}

write_state() { # outcome, released_kb, gap_pct, targets, skipped, unreadable, unlabelled, deferred_tier, deferred_need_pct, tag_reached
    mkdir -p -- "$(dirname -- "${state_file}")"
    local tmp
    tmp="$(mktemp "${state_file}.XXXXXX")"
    cat >"${tmp}" <<EOF
{"last_run":"$(date -u +%Y-%m-%dT%H:%M:%SZ)","outcome":"$1","trigger_pct":${trigger_pct},"floor_pct":${floor_pct},"used_pct_before":${before_pct},"used_pct_after":${disk_pct},"released_bytes":$(( $2 * 1024 )),"gap_pct":$3,"targets":$4,"skipped":$5,"unreadable":$6,"unlabelled":$7,"deferred_tier":"$8","deferred_need_pct":${9:-null},"tag_reached":${10:-0},"left_alone":${left_alone:-null},"scan":"${scan_coverage:-}","rate_trigger":"${rate_trigger}","rate_unread":"${rate_unread}","rate_io_pct":$(case "${rate_io_pct}" in ''|-) echo null ;; *) echo "${rate_io_pct}" ;; esac),"rate_dirty_bytes":$(case "${rate_dirty_bytes}" in ''|-) echo null ;; *) echo "${rate_dirty_bytes}" ;; esac),"rate_dirty_limit_bytes":$(case "${rate_dirty_limit_bytes}" in ''|-) echo null ;; *) echo "${rate_dirty_limit_bytes}" ;; esac),"rate_write_bps":$(case "${rate_write_bps}" in ''|-) echo null ;; *) echo "${rate_write_bps}" ;; esac),"rate_limit_bps":$(case "${rate_limit_bps}" in ''|-) echo null ;; *) echo "${rate_limit_bps}" ;; esac),"dry_run":${dry_run},"rev":"${script_rev}","rev_state":"${script_state}","script":"${script_sha}"}
EOF
    mv -f -- "${tmp}" "${state_file}"
}

# One reading per run, whatever it decided: the quantities an operator needs are
# how much was released, where the filesystem ended up, how far from the floor it
# stopped, which tier it held back and what that tier is waiting for, and which
# version of this file produced the reading -- the last one is what makes any of
# the others reviewable later.
report() { # outcome, released_kb, covered, skipped, unreadable, unlabelled, deferred_tier, deferred_need_pct, tag_reached
    local gap=0
    [ "${disk_pct}" -gt "${floor_pct}" ] && gap=$((disk_pct - floor_pct))
    local reached="${9:-0}"
    printf 'target-gc: outcome=%s trigger=%s%% floor=%s%% before=%s%% after=%s%% released=%s gap=%s%% caches=%s skipped=%s left_alone=%s unlabelled=%s unreadable=%s tag_reached=%s scan=%s deferred_tier=%s deferred_need_pct=%s rate_trigger=%s rate_unread=%s rate_io_pct=%s rate_dirty_bytes=%s rate_write_bps=%s rate_limit_bps=%s rev=%s rev_state=%s script=%s\n' \
        "$1" "${trigger_pct}" "${floor_pct}" "${before_pct}" "${disk_pct}" \
        "$(human_kb "$2")" "${gap}" "$3" "$4" "${left_alone:--}" "$6" "$5" "${reached}" \
        "${scan_coverage:-}" "${7:-}" "${8:-}" \
        "${rate_trigger:--}" "${rate_unread:--}" "${rate_io_pct:--}" "${rate_dirty_bytes:--}" "${rate_write_bps:--}" "${rate_limit_bps:--}" \
        "${script_rev}" "${script_state}" "${script_sha}"
    # A plan is not a run, so it does not become the last run. The state file is
    # what the exported reading reports as "what this actor last decided"; a dry
    # run written into it would turn "the reclaimer ran and did nothing" into
    # "the reclaimer planned", and the next timed run would be read against a
    # plan rather than against what happened. The plan still reaches the journal
    # through the line above -- that is where a person reads it.
    if [ "${dry_run}" = 1 ]; then
        log "state left alone: a dry run is a plan, not a run"
    else
        write_state "$1" "$2" "${gap}" "$3" "$4" "$5" "$6" "${7:-}" "${8:-}" "${reached}"
    fi
}

# --- run ---------------------------------------------------------------------

mkdir -p -- "$(dirname -- "${state_file}")"
exec 9>"${state_file}.lock"
flock -n 9 || die "another run holds the lock"

read_disk "${work_root}"
[ -z "${disk_reader}" ] || log "warning: the disk reading comes from ${disk_reader}, not from the filesystem"
measure_rate
[ -z "${rate_reader}" ] || log "warning: the rate reading comes from ${rate_reader}, not from /proc"
before_pct="${disk_pct}"
before_used_kb="${disk_used_kb}"
readonly before_pct before_used_kb
work_fs="$(fs_identity "${work_root}")"
[ -n "${work_fs}" ] || die "cannot read which filesystem ${work_root} is on"
# The configured root still says which filesystem to judge -- the water level is
# read from it -- but it no longer says where to look for caches. The scan
# starts at that filesystem's mount point and reaches as deep as it did when it
# started at the root, so no cache on the judged disk is out of reach.
scan_root="$(fs_mount_point "${work_fs}")"
[ -n "${scan_root}" ] || die "cannot read the mount point of ${work_root}"
scan_depth="$((5 + $(depth_below "${scan_root}" "${work_root}")))"
readonly scan_root scan_depth

# What this run may release. Unset -- the shape a production unit runs in -- it
# is every cargo cache on the judged filesystem, because which caches exist is a
# fact about the disk and a list of directories only ever covers the ones
# somebody remembered to name. Set, it narrows the run to one subtree, and a
# narrowed run says so out loud: a bound that applied silently would make "there
# is no cache here" and "there is one, and this run was not allowed to reach it"
# the same reading.
bound=""
if [ -n "${delete_under}" ]; then
    [ -d "${delete_under}" ] ||
        die "COGNEVA_TARGET_GC_DELETE_UNDER=${delete_under} is not a directory"
    bound="$(cd "${delete_under}" && pwd -P)"
    [ "$(fs_identity "${bound}")" = "${work_fs}" ] ||
        die "COGNEVA_TARGET_GC_DELETE_UNDER=${bound} is not on the filesystem holding ${work_root}"
fi
readonly bound
[ -z "${bound}" ] || log "warning: this run releases only under ${bound}; a cargo cache anywhere else on the judged filesystem is left alone, and an empty result below is a statement about ${bound} rather than about the disk"
if [ -n "${bound}" ]; then
    searched="${bound}"
else
    searched="the filesystem holding ${work_root}"
fi
readonly searched

identity="$(script_identity)"
script_rev="${identity%% *}"
script_state="${identity##* }"
script_sha="$(sha256sum -- "${script_path}" 2>/dev/null | cut -c1-12)"
[ -n "${script_sha}" ] || script_sha="unreadable"
readonly script_rev script_state script_sha

# Nothing is deleted unless the file that would delete it is the committed one.
# The check sits before the candidates are enumerated: a tree edit that broke the
# enumeration itself would otherwise be reported as "the cache is not what is
# filling this filesystem", which reads like a finding about the disk and is
# really a finding about the code. A dry run passes -- it releases nothing, and
# the reading it prints carries the same rev_state for whoever reads the plan.
if [ "${script_state}" != committed ] && [ "${dry_run}" != 1 ]; then
    log "the script about to delete is not the version in the commit (rev=${script_rev} rev_state=${script_state}); releasing nothing in this run"
    report script_unverified 0 0 0 0 0 "" ""
    exit 0
fi

# The unlabelled trees are listed by the enumeration, so the scratch has to exist
# before it runs -- and the process views are written here later.
released_dir="$(mktemp -d)"
trap 'rm -rf -- "${released_dir}"' EXIT

# The candidates are enumerated before the trigger is consulted, so `caches=` is a
# reading on every run instead of a zero written by the runs that never looked.
# "This mechanism can see no cache" and "this mechanism did not look" are two
# different findings about the disk, and the below-trigger runs are most of the
# runs there are: a count that only exists on the days the disk is full cannot
# show a tree that stopped being visible, which is how a cache drifts out of
# reach without anyone noticing.
mapfile -t candidates < <(find_candidates "${released_dir}/unlabelled")
# The scope both walks read, carried to the reading next to `caches=`: a count
# from a walk that could only see part of the disk is still a reading of what it
# covered, but it is not the same statement as a count from a walk that saw it
# all, and only this string tells them apart.
scan_coverage=""
scan_ok=1
if [ -s "${released_dir}/scan_coverage" ]; then
    { read -r scan_coverage; read -r scan_ok; } <"${released_dir}/scan_coverage" || true
fi
readonly scan_coverage scan_ok
skipped=0
covered=0
tag_reached_file="${released_dir}/tag_reached"
: >"${tag_reached_file}"
# Every tree a tier walk refused to touch because a process of ours was building
# into it or holding it open. Without this the two endings below are the same
# line: "the cheap tiers found nothing to release" and "the cheap tiers were
# kept away from the only tree worth releasing" both read as a gap that `gap_pct`
# cannot explain, and the run's own sentence then blames the cache for a disk it
# was never allowed to reclaim.
# Empty, not zero, until the walks have actually run: a run that stops before
# enumerating anything (an uncommitted script, a filesystem it could not read)
# has not found that zero trees were blocked, it has not looked. `${left_alone}`
# stays empty for those and the state carries `null` -- the reading then exports
# nothing, because "every tree was reachable" and "nobody looked" are two
# different statements and only one of them is a measurement.
left_alone_file="${released_dir}/left_alone"
: >"${left_alone_file}"
left_alone=""
for target in "${candidates[@]}"; do
    if [ "$(fs_identity "${target}")" != "${work_fs}" ]; then
        log "skipping ${target}: another filesystem (the trigger was read from ${work_root})"
        skipped=$((skipped + 1))
        continue
    fi
    # Which candidates came in on the tag rather than on the name. Both are
    # releasable; a reader still has to be able to see how much of the release
    # set is outside the conventional name, because that is the part a run of an
    # older version of this script could not see at all.
    if [ "${target##*/}" != target ]; then
        printf '%s\t%s\n' "${target}" \
            "$(human_kb "$(du -sk -- "${target}" 2>/dev/null | cut -f1)")" >>"${tag_reached_file}"
    fi
    covered=$((covered + 1))
done

unlabelled=0
if [ -s "${released_dir}/unlabelled" ]; then
    unlabelled="$(wc -l <"${released_dir}/unlabelled")"
    log "${unlabelled} tree(s) under ${searched} look like cargo caches and carry no CACHEDIR.TAG, so no run can judge them:"
    # The listing is capped and the cap is named, following the busy listing: a
    # count that quietly stops is a wrong count, but an unbounded list is not a
    # reading either.
    head -n 5 "${released_dir}/unlabelled" |
        while IFS=$'\t' read -r path size; do
            log "  ${path}: ${size} on disk, cargo's .rustc_info.json present, no cache tag"
        done
    [ "${unlabelled}" -le 5 ] || log "  (+$((unlabelled - 5)) more)"
fi

# The mirror of the reading above. That one names cache-like trees the
# enumeration saw and could not judge; this one names the candidates that came
# in on the tag rather than on the name. Both are releasable; the split is what
# lets a reader see how much of the release set is outside the conventional
# name, which is exactly the part a run of an older version could not see at
# all.
if [ "${scan_ok}" != 1 ]; then
    log "the enumeration under ${scan_root} did not cover all of it (${scan_coverage}): the counts below describe what it could read"
fi
tag_reached=0
if [ -s "${tag_reached_file}" ]; then
    tag_reached="$(wc -l <"${tag_reached_file}")"
    log "${tag_reached} of ${covered} releasable tree(s) carry cargo's tag at a name other than target (--target-dir trees); they leave on the same guards:"
    head -n 5 "${tag_reached_file}" |
        while IFS=$'\t' read -r path size; do
            log "  ${path}: ${size} on disk, tagged and cargo-shaped"
        done
    [ "${tag_reached}" -le 5 ] || log "  (+$((tag_reached - 5)) more)"
fi

if [ "${disk_pct}" -lt "${trigger_pct}" ]; then
    # A dry run is a question about what the plan would be, not about whether
    # today is the day: it answers the same way at 33% as at 80%. A real run
    # below the trigger releases nothing unless the rate brake trips: disk
    # usage alone is a lagging water level and a write storm can fill the dirty
    # budget before the usage percentage moves.
    if [ -n "${rate_trigger}" ] && [ "${dry_run}" != 1 ]; then
        log "rate brake: disk below trigger (${disk_pct}% < ${trigger_pct}%) but ${rate_trigger} (io=${rate_io_pct}% dirty=${rate_dirty_bytes} write_bps=${rate_write_bps} limit_bps=${rate_limit_bps})"
        triggered_by_rate=1
        rate_only=1
        rate_braked=1
    elif [ -n "${rate_trigger}" ]; then
        log "below trigger: ${disk_pct}% used, trigger ${trigger_pct}%, rate brake would trip: ${rate_trigger} (io=${rate_io_pct}% dirty=${rate_dirty_bytes} write_bps=${rate_write_bps} limit_bps=${rate_limit_bps}) -- this is a dry run, so the plan below is what a run would do on the day the trigger is reached"
    elif [ "${dry_run}" != 1 ]; then
        log "below trigger: ${disk_pct}% used, trigger ${trigger_pct}%$(
            [ -z "${rate_unread}" ] || printf ' (rate_unread=%s)' "${rate_unread}"
        )"
        report below_trigger 0 "${covered}" "${skipped}" 0 "${unlabelled}" "" "" "${tag_reached}"
        exit 0
    else
        log "below trigger: ${disk_pct}% used, trigger ${trigger_pct}%$(
            [ -z "${rate_unread}" ] || printf ' (rate_unread=%s)' "${rate_unread}"
        ) -- this is a dry run, so the plan below is what a run would do on the day the trigger is reached"
    fi
fi

if [ "${covered}" -eq 0 ]; then
    log "nothing to release: ${disk_pct}% used, trigger ${trigger_pct}%, no cargo cache under ${searched} -- the cache is not what is filling this filesystem$(
        [ "${unlabelled}" -eq 0 ] || printf ', and %s tree(s) that look like caches cannot be judged at all' "${unlabelled}"
    )"
    report floor_unreachable 0 "${#candidates[@]}" "${skipped}" 0 "${unlabelled}" "" "" "${tag_reached}"
    exit 0
fi

if [ "${dry_run}" = 1 ]; then
    log "dry run: ${covered} cache(s) under ${searched}, ${disk_pct}% used, trigger ${trigger_pct}%, floor ${floor_pct}% -- nothing is released, so the plan runs to the deepest tier a real run would reach"
    for target in "${candidates[@]}"; do
        log "candidate ${target}: $(human_kb "$(du -sk -- "${target}" 2>/dev/null | cut -f1)") on disk"
    done
fi

outcome="floor_unreachable"
deferred_tier=""
deferred_need_pct=""
for tier in ${TIERS}; do
    # The full-rebuild tier answers to its own water level. Withheld, it is still
    # part of the ending: "the cheap tiers did not reach the floor" and "the cheap
    # tiers did not reach it and the expensive one is waiting for 85%" are
    # different findings, and a reader who sees only `gap_pct` has to guess which
    # one happened.
    #
    # A real run only asks this at or above the trigger. A dry run below it is
    # answering for the day the trigger is reached, so that is the level the
    # question is put at -- otherwise the plan would leave out a tier that the
    # very run it describes would have taken.
    defer_pct="${disk_pct}"
    if [ "${dry_run}" = 1 ] && [ "${disk_pct}" -lt "${trigger_pct}" ]; then
        defer_pct="${trigger_pct}"
    fi
    if [ "${tier}" = profile ] && [ "${defer_pct}" -lt "${profile_trigger_pct}" ]; then
        deferred_tier="profile"
        deferred_need_pct="${profile_trigger_pct}"
        log "deferring the ${tier} tier: ${defer_pct}% used, it needs ${profile_trigger_pct}% -- releasing it deletes the current artifacts and costs a full rebuild of every tree it touches"
        continue
    fi
    collect_process_views "${released_dir}/busy" "${released_dir}/unattributable"
    unreadable="$(wc -l <"${released_dir}/unattributable")"
    if [ "${unreadable}" -gt 0 ]; then
        log "a process of ours is unreadable, so no tree can be cleared:"
        sed 's/^/target-gc:   /' "${released_dir}/unattributable"
        outcome="probe_failed"
        break
    fi

    progressed=0
    for target in "${candidates[@]}"; do
        # A dry run releases nothing, so the reading never moves and the floor
        # can never be reached: it walks every tier and every candidate, which
        # is what makes it a plan rather than a first step.
        if [ "${dry_run}" != 1 ]; then
            [ "${disk_pct}" -gt "${floor_pct}" ] || break
            if [ "${rate_only}" = 1 ] && [ "${triggered_by_rate}" != 1 ]; then
                break
            fi
        fi
        if [ "$(fs_identity "${target}")" != "${work_fs}" ]; then
            continue
        fi
        reason="$(busy_reason "${target}" "${released_dir}/busy")"
        if [ -n "${reason}" ]; then
            log "leaving ${target} alone: pid ${reason}"
            printf '%s\n' "${target}" >>"${left_alone_file}"
            continue
        fi
        progressed=1
        any_progress=1
        release_tier "${tier}" "${target}"
        read_disk "${work_root}"
        if [ "${triggered_by_rate}" = 1 ]; then
            measure_rate
            [ -n "${rate_trigger}" ] || triggered_by_rate=0
        fi
    done

    if [ "${dry_run}" = 1 ]; then
        continue
    fi
    if [ "${disk_pct}" -le "${floor_pct}" ]; then
        outcome="released"
        break
    fi
    if [ "${progressed}" = 0 ]; then
        log "tier ${tier}: every candidate is in use, nothing released in this tier"
    fi
done

released_kb=$((before_used_kb - disk_used_kb))
[ "${released_kb}" -gt 0 ] || released_kb=0
if [ "${dry_run}" = 1 ]; then
    # A dry run releases nothing, so the difference between the two disk readings
    # is the rest of the machine writing, not this run. Reporting it as released
    # bytes would put a number next to a plan that is somebody else's traffic.
    released_kb=0
fi

if [ "${outcome}" != probe_failed ]; then
    if [ "${dry_run}" = 1 ]; then
        # Nothing was released, so "released" and "floor_unreachable" would both
        # be statements about a run that did not happen: the plan is the reading.
        outcome="planned"
    elif [ "${rate_braked}" = 1 ]; then
        outcome="rate_brake"
    elif [ "${disk_pct}" -le "${floor_pct}" ]; then
        outcome="released"
    elif [ "${any_progress:-0}" = 1 ]; then
        outcome="floor_unreachable"
    fi
fi

gap=0
[ "${disk_pct}" -gt "${floor_pct}" ] && gap=$((disk_pct - floor_pct))

# Counted once, after the walks: a tree skipped in three tiers is one tree this
# run never touched, and the ending below is about trees, not about decisions.
# Reaching this line is what makes the zero a measurement.
left_alone=0
if [ -s "${left_alone_file}" ]; then
    left_alone="$(LC_ALL=C sort -u -- "${left_alone_file}" | wc -l | tr -d ' ')"
fi
# The one sentence an operator reads after a run that did not reach the floor has
# to answer "was the cache the reason" -- and a run that never got to touch the
# big trees has not answered it. Saying "the build cache is not what is filling
# this filesystem" while N trees were left alone because somebody was compiling
# is a refusal reported as a finding.
left_alone_clause=""
[ "${left_alone}" -eq 0 ] ||
    left_alone_clause=" -- and ${left_alone} tree(s) were left alone because a process of ours was building into or holding one, so this run's release set was not the whole cache: run again when the trees are idle"

if [ "${outcome}" = floor_unreachable ]; then
    if [ -n "${deferred_tier}" ]; then
        # The cheap tiers ran out and the expensive one was held back on purpose:
        # that is a different ending from "nothing on this filesystem is ours",
        # and only this line tells them apart.
        log "still above the floor after every tier the water level allowed: ${gap} points short, and the ${deferred_tier} tier was deferred -- it waits for ${deferred_need_pct}% and this run had ${disk_pct}%, because releasing it deletes the current artifacts and costs a full rebuild${left_alone_clause}"
    elif [ "${left_alone}" -gt 0 ]; then
        # Every tier ran and every candidate in reach was in use: the gap is not
        # evidence about the cache at all.
        log "still above the trigger after every tier, but this run was kept out of ${left_alone} tree(s) by a process of ours building into or holding one: the gap of ${gap} points says nothing about whether the cache is the reason until a run reaches them"
    else
        log "still above the trigger after every tier: the build cache is not what is filling this filesystem (gap ${gap} points)$(
            [ "${unlabelled}" -eq 0 ] || printf ', and %s cache-like tree(s) no run can judge were never in reach' "${unlabelled}"
        )"
    fi
fi
if [ "${outcome}" = planned ]; then
    log "dry run: nothing was released, so this plan is what a run would do today, not what happened"
fi
# One site prints the reading and writes the state: two of them would be two
# chances for a field to exist in one and not the other.
report "${outcome}" "${released_kb}" "${covered}" "${skipped}" "${unreadable:-0}" "${unlabelled}" \
    "${deferred_tier}" "${deferred_need_pct}" "${tag_reached}"
