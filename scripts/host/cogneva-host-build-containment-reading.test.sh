#!/usr/bin/env bash
# principle: feedback_a_criterion_that_fires_on_the_steady_state_is_a_permanent_red
#
# 「这台机器被谁压着」在读数上没有答案，因为闸的水位只数得到闸里的构建。2026-10-28 实测：
# 闸自报「2 发在跑」，宿主上同时有直接起在会话里的 `cargo test`，两边抢同一批核，load1 到 37。
#
# 这份测试钉的是判据的两半：
# 1. 「在闸里」按**闸自己的持有者记录**加**父链**判，不按命令行认字——rustc 的父是 cargo、
#    cargo 的父是持有者的 pid，三级之外也要认出来。
# 2. 判词只在**越界存在且宿主已被压着**时红；越界但机器还有余量是值、不是事故。
# 3. 进程表读不到时退 3 并且只印 `unread`——「没读到」与「没有构建在跑」必须不同形。
#
# 全部离线：假进程表 + 假闸目录，不读真的 /proc 也不碰 /var/lib。
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
READ="$HERE/cogneva-host-build-containment-reading.sh"
pass=0; fail=0
ok()   { pass=$((pass + 1)); printf 'ok    - %s\n' "$1"; }
bad()  { fail=$((fail + 1)); printf 'FAIL- %s\n' "$1"; [ -n "${2:-}" ] && printf '        期望 %s\n' "$2"; [ -n "${3:-}" ] && printf '        实得 %s\n' "$3"; }

tmp="$(mktemp -d)" || exit 1
trap 'rm -rf "$tmp"' EXIT
proc="$tmp/proc"
gate="$tmp/gate"

# 判「饱和」的分母是**这台机器**的核数（读数从 `getconf _NPROCESSORS_ONLN` 取，阈值
# `load1 > cores/2`）。夹具原先把它写成「37.00 于 24 核」「4.00 有富余」，那是写这份
# 测试那台机器的核数；换到 4 核机上 load 4.00 已经过阈，两份「还有富余」的断言当场红，
# 而读数是对的（2026-11-11 实测）。阈值两边都按核数现算，样本就与宿主无关。
cores="$(getconf _NPROCESSORS_ONLN 2>/dev/null)" || cores=""
case "${cores:-}" in '' | *[!0-9]* | 0) cores=1 ;; esac
hot_load="$(awk -v c="$cores" 'BEGIN{printf "%.2f", c * 2}')"
cool_load="$(awk -v c="$cores" 'BEGIN{printf "%.2f", (c / 8 > 0.01) ? c / 8 : 0.01}')"

# 一个进程：pid、comm、ppid。stat 只需前三段之后有一个 ppid，脚本只读这两格。
# 第四个参数可选：它的 cgroup 路径（v2 的 `0::<path>`）。
add_proc() {
    local pid="$1" comm="$2" ppid="$3" cg="${4:-}"
    mkdir -p "$proc/$pid"
    printf '%s\n' "$comm" > "$proc/$pid/comm"
    printf '%s (%s) S %s 0 0 0\n' "$pid" "$comm" "$ppid" > "$proc/$pid/stat"
    [ -z "$cg" ] || printf '0::%s\n' "$cg" > "$proc/$pid/cgroup"
}

build_fixture() {
    rm -rf "$proc" "$gate"; mkdir -p "$proc" "$gate"
    printf "%s 30.00 20.00 1/100 12345\n" "$hot_load" > "$proc/loadavg"
    add_proc 1 systemd 0
    # 闸里的那一发：槽文件记的持有者 pid 是 500，它是 cargo 本身（脚本 exec 进 cargo，pid 不变）。
    printf '500\t1793185000\tcargo test -p cog-core\n' > "$gate/slot-0.lock"
    : > "$gate/builds.claim"
    add_proc 500 cargo 1
    add_proc 501 rustc 500
    # 闸外的那一发：会话里直接敲的 cargo，父链上没有闸的持有者。
    add_proc 700 claude 1
    add_proc 701 bash 700
    add_proc 702 cargo 701
    add_proc 703 rustc 702
}

run() { COGNEVA_BUILD_CONTAINMENT_PROC_ROOT="$1" COGNEVA_BUILD_GATE_LOCK_DIR="$2" COGNEVA_BUILD_CONTAINMENT_CGROUP_ROOT="$tmp/cgroup" bash "$READ" "${@:3}" 2>/dev/null; }

# --- 1. 父链判定 -----------------------------------------------------------
build_fixture
out="$(run "$proc" "$gate")"
check_line() { # 期望行 说明
    if grep -qxF "$1" < <(printf '%s\n' "$out"); then ok "$2"; else bad "$2" "$1" "$(printf '%s\n' "$out" | tr '\n' '|')"; fi
}
check_line 'build_containment_processes{comm="cargo",containment="gate"} 1'   "闸里的 cargo 认出来了"
check_line 'build_containment_processes{comm="rustc",containment="gate"} 1'   "rustc 靠父链认出来（它自己的命令行长什么样无所谓）"
check_line 'build_containment_processes{comm="cargo",containment="outside"} 1' "闸外的 cargo 认出来了"
check_line 'build_containment_processes{comm="rustc",containment="outside"} 1' "闸外 cargo 的子进程也算闸外"
check_line 'build_containment_gate_holdings 1' '闸的持有者记录读出来了'

# --- 2. 判词的两半 ---------------------------------------------------------
if grep -qxF 'build_containment_verdict_state{state="saturated_uncontained"} 1' < <(printf '%s\n' "$out"); then
    ok "越界＋load1 高于 cores/2 ⇒ saturated_uncontained"
else
    bad "越界＋load1 高于 cores/2 ⇒ saturated_uncontained" 'build_containment_verdict=saturated_uncontained' "$(printf '%s\n' "$out" | tr '\n' '|')"
fi
run "$proc" "$gate" >/dev/null; rc=$?
[ "$rc" -eq 1 ] && ok "判词红时退 1" || bad "判词红时退 1" '1' "$rc"

printf "%s 3.00 2.00 1/100 12345\n" "$cool_load" > "$proc/loadavg"
out="$(run "$proc" "$gate")"
if grep -qxF 'build_containment_verdict_state{state="uncontained"} 1' < <(printf '%s\n' "$out"); then
    ok "越界但机器还有余量 ⇒ uncontained（值，不是事故）"
else
    bad "越界但机器还有余量 ⇒ uncontained（值，不是事故）" 'build_containment_verdict=uncontained' "$(printf '%s\n' "$out" | tr '\n' '|')"
fi
run "$proc" "$gate" >/dev/null; rc=$?
[ "$rc" -eq 0 ] && ok "还有余量时不红（退 0）" || bad "还有余量时不红（退 0）" '0' "$rc"

# --- 2b. 配额那一半：闸与宽度都是构建自愿遵守的数，内核侧的 cgroup 不是 --------
# 一个构建在 slice 里、slice 的 cpu.max 是有限值 ⇒ 配额读得出来，判词不红。
build_fixture
printf "%s 3.00 2.00 1/100 12345\n" "$cool_load" > "$proc/loadavg"
add_proc 702 cargo 701 "/user.slice/user-1000.slice/user@1000.service/cogneva-build.slice/run-abc.scope"
add_proc 703 rustc 702 "/user.slice/user-1000.slice/user@1000.service/cogneva-build.slice/run-abc.scope"
mkdir -p "$tmp/cgroup/user.slice/user-1000.slice/user@1000.service/cogneva-build.slice"
printf '1800000 100000\n' > "$tmp/cgroup/user.slice/user-1000.slice/user@1000.service/cogneva-build.slice/cpu.max"
out="$(run "$proc" "$gate")"
check_line 'build_containment_slice_builds 2' '在 slice 里的构建数得出来'
check_line 'build_containment_quota_percent 1800' '配额从 cpu.max 读出来（不读脚本自述）'
check_line 'build_containment_slice_unbounded 0' '有配额 ⇒ 不是无界'
if grep -qxF 'build_containment_verdict_state{state="uncontained"} 1' < <(printf '%s\n' "$out"); then
    ok "有配额时判词仍是「越界」（配额不改变在不在闸里）"
else
    bad "有配额时判词仍是「越界」" 'state="uncontained"' "$(printf '%s\n' "$out" | tr '\n' '|')"
fi

# 同一发，slice 的 cpu.max 换成 max ⇒ 「自称有界、实际不设界」，这是要红的那一格：
# 它比没有界更坏，因为读数与 systemd-cgls 都会指着它说「有界」。
printf 'max 100000\n' > "$tmp/cgroup/user.slice/user-1000.slice/user@1000.service/cogneva-build.slice/cpu.max"
out="$(run "$proc" "$gate")"; rc=$?
check_line 'build_containment_slice_unbounded 1' 'cpu.max 是 max ⇒ 无界'
check_line 'build_containment_verdict_state{state="slice_unbounded"} 1' '无界且有人在里头 ⇒ 判词红在 slice 这一档'
[ "$rc" -eq 1 ] && ok "无界时退 1" || bad "无界时退 1" '1' "$rc"

# 没人在 slice 里 ⇒ 不印配额、也不冒充「有界/无界」的判决以外的数。
build_fixture
out="$(run "$proc" "$gate")"
check_line 'build_containment_slice_builds 0' '没人在 slice 里时数成 0'
check_line 'build_containment_slice_unbounded 0' '没人在 slice 里 ⇒ 不红'

# --- 3. 读不到进程表 -------------------------------------------------------
out="$(run "$tmp/no-such-proc" "$gate")"; rc=$?
[ "$rc" -eq 3 ] && ok "进程表读不到 ⇒ 退 3（不是 0，也不是 1）" || bad "进程表读不到 ⇒ 退 3（不是 0，也不是 1）" '3' "$rc"
if grep -qx 'build_containment_unread 1' < <(printf '%s\n' "$out"); then
    ok "读不到时印 unread，不印「零个构建」"
else
    bad "读不到时印 unread，不印「零个构建」" 'build_containment_unread 1' "$(printf '%s\n' "$out" | tr '\n' '|')"
fi

printf '\n%d ok, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
