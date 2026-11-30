#!/usr/bin/env bash
# principle: feedback_a_pipe_that_ends_early_turns_a_hit_into_a_red_under_pipefail
# principle: feedback_a_test_whose_input_is_the_live_host_flips_with_load
# principle: feedback_pegging_a_core_is_not_evidence_of_work_look_for_kernel_activity
# 验 `cogneva-host-spin-reading.sh` 的四条口径：
#   - 一个碰不到内核的满核进程被点名成 silent；
#   - 年龄界没到时绿，越界才红——红是「它存在太久了」，不是「它占着核」；
#   - 每条读数带上时间与样本量，`unread` 不冒充 0；
#   - `--prometheus` 下正文只走 stdout，诊断只走 stderr。
#
# 判词的输入是**一张写死的进程表**（`COGNEVA_HOST_SPIN_PROC_ROOT` 指向一棵假 /proc），
# 不是这台机器此刻在跑什么。此前夹具是一个真死循环进程，它的成败取决于宿主有没有余量给
# 它半颗核（读数里 `pct < 50` 的行直接跳过）；宿主上二十多个进程各吃半核、构建槽还压着
# 队列时，刚起一秒的夹具进不了样本，读数一句都不说，测试把它读成「年龄界判错了」。
# 于是测试量的是宿主负载，红又挡住提交：队列越长 → 宿主越忙 → 这一份越容易红 → 队列越长。
# 2026-10-20 从别人三次判红日志里读出来（sampled 671 / pegged 26，失败形状恒为「退 1，实际 0」）。
# 真 /proc 那条路径由第 3、4、5 格继续量：它们只断言「量得出、两条通道分开、参数不猜」，
# 不断言判词，所以与负载无关。
set -uo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
script="$here/cogneva-host-spin-reading.sh"

pass=0
fail=0
ok() { printf 'ok    %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL  %s\n' "$1" >&2; fail=$((fail + 1)); }
assert_has() {
    # here-string 而不是管道：`grep -q` 一匹配就退出，管道写端拿 SIGPIPE，
    # 而 pipefail 把整条管道的状态判成 141——匹配上了却读成败。读数的正文随宿主进程数增长，
    # 超过管道缓冲（64K）就必红，于是一份「宿主越忙越容易红」的假红又回到队列里
    # （2026-10-20 实测：printf=141 grep=0）。
    if grep -qF -- "$2" <<<"$1"; then ok "$3"; else
        bad "$3（要有「$2」）"
        printf '%s\n' "$1" | sed 's/^/        /' >&2
    fi
}
assert_rc() { if [ "$1" -eq "$2" ]; then ok "$3"; else bad "$3（要退 $2，实际 $1）"; fi; }

fake=$(mktemp -d)
trap 'rm -rf "$fake"' EXIT

tick=$(getconf CLK_TCK 2>/dev/null || echo 100)
case "$tick" in '' | *[!0-9]* | 0) tick=100 ;; esac
uptime_s=10000
age_s=100
window=2
# 这一生 92 秒的 CPU 时间摊在 100 秒的年龄上 = 0.92，过得了 `ratio >= 0.9`。
start_ticks=$(((uptime_s - age_s) * tick))
cpu_before=9000

# `stat` 的字段编号按 `/proc/<pid>/stat` 原样摆：读数在删掉 `pid (comm) ` 之后从第 3 个字段
# 开始数，所以 utime/stime 落在 12/13、starttime 落在 20、minflt+majflt 落在 8/10。
# 每个替身文件先写临时名再 `mv`：读端在窗口里会反复读这四个文件，`printf >file` 是截断再写，
# 读得正着就拿到空串（读数是按 volatile 切换数**比两次快照**判的，空一次就少一只进程）。
_publish() { # $1 = 目标路径，正文从 stdin
    local t="$1.tmp.$$"
    cat >"$t" && mv -f "$t" "$1"
}
# `stat` 与 `status` 是 FIFO，不是普通文件：读端每快照 `cat` 一次，喂端写一次就关，
# 于是「第一次快照读到旧值、第二次读到新值」由双方的 open/close 握手保证。
# 为什么不是后台循环改普通文件：读端两次快照间隔 `window` 秒，而「改文件」那一步要抢到
# 调度才发生；宿主一忙（提交门里四路套件并发，实测 load 50+）循环可能整个窗口都没被
# 调度到，差值于是为 0，读数**照实**退 0——判据没错，是夹具没跑成。2026-10-20 实测：
# 同一份字节单跑 24 次全绿、门里连续两笔红在这一格，另一次红在「4343 不算 working」
# ——那是两张表分两次写、快照正好落在两次写之间。FIFO 把这层竞争整个去掉：
# 谁先被调度都不改变「读端第 N 次打开拿到第 N 个值」。
stat_line() { # <pid> <comm> <utime_ticks> ；minflt/majflt 恒 0
    printf '%s (%s) S 1 1 1 0 -1 4194304 0 0 0 0 %s 0 0 0 20 0 1 0 %s 0 0\n' \
        "$1" "$2" "$3" "$start_ticks"
}
status_line() { # <voluntary_ctxt_switches>
    printf 'Name:\tfixture\nvoluntary_ctxt_switches:\t%s\n' "$1"
}
feed_split() { # <路径> <第一次快照的值> <第二次快照的值>
    # 第一次快照读 FIFO 里的那一行；**路径**在 open 一成功就换成装着第二次值的普通
    # 文件，于是第二次 open 走的是新 inode。这样做而不是「写完再等下一次 open」：
    # 后者的喂端会在写完之后立刻重新打开，而读端的 `cat` 可能还没关闭，两次写就被
    # 同一次读吞掉（2026-10-20 实测：读端第二次 open 永远等不到写端，测试挂死）。
    local path=$1
    printf '%s\n' "$3" >"$path.next"
    exec 9>"$path"            # 阻塞到读端第一次 open
    mv -f "$path.next" "$path"
    printf '%s\n' "$2" >&9    # 第一次快照读到的那一行
    exec 9>&-
}

# 4242 是静默空转：窗口里既不挂起也不缺页；4343 在算：窗口里挂起过一次，该被排除在
# 判词之外（它仍算「占着核」，`host_spin_pegged_processes` 记它，只是不记成 silent）。
fake_reset() {
    printf '%s.00 0.00\n' "$uptime_s" >"$fake/uptime"
    rm -rf "$fake/4242" "$fake/4343"   # 上一跑的 FIFO 留着会让新读端撞上旧写端
    mkdir -p "$fake/4242" "$fake/4343"
    # 静态的那三份：判据只看 cmdline 非空、uptime 给出年龄。
    local pid comm
    for pid in 4242 4343; do
        [ "$pid" = 4242 ] && comm=fixture || comm=worker
        printf '%s\0' "/usr/bin/$comm" | _publish "$fake/$pid/cmdline"
        printf '%s\n' "$comm" | _publish "$fake/$pid/comm"
    done
    mkfifo "$fake/4242/stat" "$fake/4242/status" "$fake/4343/stat" "$fake/4343/status"
}

# 两条快照的差值固定为 `window` 秒的满核（pct=100），一辈子占比仍按 age_s 算，
# 所以「谁是 silent」只取决于挂起数，不取决于这一次跑得有多快。
run_fake() { # max_age
    local cpu1="$cpu_before" cpu2=$(( cpu_before + window * tick ))
    local f1 f2 f3 f4
    fake_reset
    # 每条 FIFO 一个独立的喂端：谁先被调度都不影响另一条，读端按什么顺序去开也不会死锁。
    feed_split "$fake/4242/stat"   "$(stat_line 4242 fixture "$cpu1")" "$(stat_line 4242 fixture "$cpu2")" & f1=$!
    feed_split "$fake/4242/status" "$(status_line 0)" "$(status_line 0)" & f2=$!
    feed_split "$fake/4343/stat"   "$(stat_line 4343 worker "$cpu1")" "$(stat_line 4343 worker "$cpu2")" & f3=$!
    feed_split "$fake/4343/status" "$(status_line 0)" "$(status_line 1)" & f4=$!
    COGNEVA_HOST_SPIN_PROC_ROOT="$fake" COGNEVA_HOST_SPIN_WINDOW="$window" \
        COGNEVA_HOST_SPIN_MAX_AGE="$1" bash "$script" >"$fake/out" 2>"$fake/err"
    rc=$?
    # 读端只开两次；它若提前退出，喂端会一直阻塞在第三次之前的那次 open 上。
    kill "$f1" "$f2" "$f3" "$f4" 2>/dev/null
    wait "$f1" "$f2" "$f3" "$f4" 2>/dev/null
    out="$(cat "$fake/out")"
    err="$(cat "$fake/err")"
}

# --- 1. 抓到它，并点名成 silent -------------------------------------------
run_fake 999999999
assert_has "$out" 'host_spin_process{pid="4242",comm="fixture",class="silent"' "点名了这个 pid 并判成 silent"
assert_has "$out" 'host_spin_process{pid="4343",comm="worker",class="working"' "挂起过的那只不算 silent"
if [ "$(printf '%s\n' "$out" | sed -n 's/^host_spin_silent_processes //p')" -eq 1 ]; then
    ok "静默计数恰好 1（表里只有 4242 是静默）"
else
    bad "静默计数不是 1（要有「$out」）"
    printf '%s\n' "$out" | sed 's/^/        /' >&2
fi
assert_rc "$rc" 0 "年龄没越界：退 0（静默不等于红）"

# --- 2. 年龄界是唯一的判词：把界压到 0，同一张表就红 -----------------------
run_fake 0
assert_rc "$rc" 1 "年龄越界：退 1"
assert_has "$err" "host_spin_verdict=red" "名字点出来了才叫红"

# --- 3. 真 /proc：样本量与窗口都在，读数拒绝把没量到写成 0；两条通道分开 ---
# 这一跑要读这台机器上六百多个进程的四个文件，是整份测试最贵的一段，所以只跑一次：
# 暴露格式的正文逐行与 key-value 模式相同，一次就能同时问「样本量是真的」与「通道分开了」。
COGNEVA_HOST_SPIN_WINDOW=2 COGNEVA_HOST_SPIN_MAX_AGE=100000 bash "$script" --prometheus \
    >"$fake/real.out" 2>"$fake/real.err"
real_rc=$?
# 真 /proc 上**只判读数形状，不判这台机器此刻的判词**：这台宿主与别的会话共用，一条
# 长期占核的进程会让判词变成红——那是宿主状态，不是这份读数对不对（本文件开头那句话
# 正是为此写的）。判词的四种口径在假 /proc 的第 1、2 格与下面那张两百个进程的表里判。
# 这里只要求它跑得出一个合法判词（0 或 1），而不是退 2（参数错）或崩掉。
case "$real_rc" in
    0|1) ok "真 /proc：跑出了一个合法判词（rc=$real_rc）" ;;
    *) bad "真 /proc：退出码不是判词（rc=$real_rc）" ;;
esac
out="$(cat "$fake/real.out")"
err="$(cat "$fake/real.err")"
n="$(printf '%s\n' "$out" | sed -n 's/^host_spin_sampled_processes //p')"
# 这一格判的是「真 /proc 上真的量到了」，不是「这台机器此刻有多少进程」：2026-11-16 实测
# 同一份测试空载读到 47 个用户态进程（旧界 50 ⇒ 红），别的会话的进程在跑时读到 60 多个
# （⇒ 绿）——那是宿主状态，不是这份读数对不对。规模由下面那张两百个进程的夹具判（`== 200`
# 加一条 3 秒的界），这里只判非空：把宿主忙不忙写进判词，等于让别的会话决定这一笔红不红。
if [ "${n:-0}" -gt 0 ]; then ok "真 /proc 量到了样本（$n 个用户态进程）"; else bad "样本量取不到：${n:-<空>}"; fi
assert_has "$out" "host_spin_window_seconds 2" "窗口写在读数里"
bad_lines="$(printf '%s\n' "$out" | grep -vE '^host_[a-z_]+\{?[^ ]*\}? [+0-9]' | grep -c . || true)"
if [ "$bad_lines" -eq 0 ]; then ok "暴露模式下每一行都是序列"; else
    bad "暴露模式混进了 $bad_lines 行非序列"
    printf '%s\n' "$out" | grep -vE '^host_[a-z_]+\{?[^ ]*\}? [+0-9]' | sed 's/^/        /' >&2
fi
assert_has "$err" "host_spin_verdict=" "诊断走了 stderr"

# --- 4b. 规模：一拍的成本随进程数**线性摊薄到可以忽略**，不是每个进程几个 fork ---
# 这个生产者的成本全在读 /proc：一棵树上常驻七百多个进程，一拍要拍两次。用外部命令读
# 三个文件（`cat`／`awk`／`tr|head`）时是每拍六千多次 fork，2026-10-30 在这台宿主上
# 实测 37.7 秒，而聚合器只给 30 秒——于是它每两拍就有一拍被记成「没跑成」。换成本内建
# 的 `read` 之后同样的宿主上是 7.7 秒。
# 界为什么放在 3 秒：本内建读两百个进程是几十毫秒的量级，两百个进程各四把 fork 在任何
# 负载下都要四秒以上。它量的是「有没有退回按进程起外部命令」，不是这台机器快不快；
# 宿主再忙，这个界也有两个数量级的余量。
scale="$fake/scale"
rm -rf "$scale"; mkdir -p "$scale"
printf '%s.00 0.00\n' "$uptime_s" >"$scale/uptime"
for pid in $(seq 9000 9199); do
    mkdir -p "$scale/$pid"
    printf '%s (scale) S 1 1 1 0 -1 4194304 0 0 0 0 %s 0 0 0 20 0 1 0 %s 0 0\n' \
        "$pid" "$cpu_before" "$start_ticks" >"$scale/$pid/stat"
    printf 'Name:\tscale\nvoluntary_ctxt_switches:\t%s\n' "$cpu_before" >"$scale/$pid/status"
    printf 'scale\0--flag\0' >"$scale/$pid/cmdline"
    printf 'scale\n' >"$scale/$pid/comm"
done
t0=$(date +%s%N)
COGNEVA_HOST_SPIN_PROC_ROOT="$scale" COGNEVA_HOST_SPIN_WINDOW=1 \
    COGNEVA_HOST_SPIN_MAX_AGE=100000 bash "$script" --prometheus >"$fake/scale.out" 2>/dev/null
scale_ms=$(( ($(date +%s%N) - t0) / 1000000 ))
assert_has "$(cat "$fake/scale.out")" "host_spin_sampled_processes 200" "两百个进程一个不少地进了样本"
if [ "$scale_ms" -lt 3000 ]; then
    ok "两百个进程的一拍 ${scale_ms}ms（每个进程起外部命令时至少四秒）"
else
    bad "两百个进程的一拍花了 ${scale_ms}ms：读 /proc 又退回按进程起外部命令了"
fi

# --- 5. 参数不认识就退 2，不猜 ---------------------------------------------
bash "$script" --nonsense >/dev/null 2>&1
assert_rc "$?" 2 "不认识的参数：退 2"

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
