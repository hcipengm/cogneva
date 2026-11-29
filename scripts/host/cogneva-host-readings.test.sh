#!/usr/bin/env bash
# principle: feedback_a_registry_that_only_says_where_a_producer_lives_does_not_judge_whether_it_runs
# principle: feedback_one_ledger_ahead_of_the_chain_holds_the_complete_set
# principle: feedback_the_ledger_check_lives_where_the_full_output_is
# `cogneva-host-readings.sh` 的离线测试：生产者全是临时脚本，不碰集群、不碰宿主单元。
#
# 判的是「把多面并到一个端口」之后有没有丢掉两件东西：
#   1. **每一面的判活**。合成一个端点之后 `up` 只答聚合器还在不在，某一面的生产者死掉时
#      必须有一格点名说它死了——否则它最后一次的值会一直挂在那儿装活着。
#   2. **「读不到」不许被抹平**。某个生产者退 3（输入读不到）时它一条序列都不印，聚合器
#      不许替它补一条 0，也不许因此把整条通道判成死（别的面照常印）。
# 另外两条通道级判词：全死⇒退出 3（端口回 503）、部分死⇒退出 1 但其余照印。
set -uo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
script="${here}/cogneva-host-readings.sh"
[ -f "$script" ] || { echo "FAIL: 聚合器不在：$script" >&2; exit 1; }

pass=0; fail=0
ok()  { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL- %s\n' "$1" >&2; fail=$((fail + 1)); }
ck_rc() { if [ "$2" = "$3" ]; then ok "$1"; else
  printf 'FAIL- %s（期望退出码 %s，实得 %s）\n' "$1" "$2" "$3" >&2; fail=$((fail + 1)); fi; }
ck_has() { if grep -qF -- "$2" < <(printf '%s\n' "$3"); then ok "$1"; else
  printf 'FAIL- %s\n        期望含：%s\n' "$1" "$2" >&2
  printf '%s\n' "$3" | sed 's/^/        实得: /' | head -20 >&2; fail=$((fail + 1)); fi; }
ck_hasnt() { if grep -qF -- "$2" < <(printf '%s\n' "$3"); then
  printf 'FAIL- %s\n        不该含：%s\n' "$1" "$2" >&2
  printf '%s\n' "$3" | sed 's/^/        实得: /' | head -20 >&2; fail=$((fail + 1)); else ok "$1"; fi; }

tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/scripts"
# 每份假生产者：印一条自有序列，按自己那份 rc 文件退出。
producer() { # $1=名字 $2=序列内容 $3=退出码
    printf '#!/usr/bin/env bash\ncat <<SUP\n%s\nSUP\nexit %s\n' "$2" "$3" >"$tmp/scripts/$1.sh"
    chmod +x "$tmp/scripts/$1.sh"
}
table() { # 之后的行由 stdin 给
    cat >"$tmp/table.tsv"
}
# 一拍只**派发**、不等待：第一次调用把生产者发出去，产物要等它们跑完后的下一拍才发布。
# 所以夹具里两个动作分开：`_beat` 跑一次；`run` 跑「派发 → 等夹具里的生产者静下来 → 发布」，
# 返回第二趟的结果。`run_stuck` 不等（用来观察卡住的那一格）。
_beat() {
    COGNEVA_HOST_READINGS_ROOT="$tmp" \
    COGNEVA_HOST_READINGS_TABLE="$tmp/table.tsv" \
    COGNEVA_READINGS_ROSTER_READER="${ROSTER_READER:-$tmp/absent-reader.sh}" \
    COGNEVA_HOST_READINGS_INTERVAL="${BUDGET_INTERVAL:-60}" \
    COGNEVA_HOST_READINGS_STATE_DIR="$tmp/state" \
    COGNEVA_HOST_READINGS_REPO="${REPO:-$tmp/norepo}" \
    CLAUDE_HOME="$tmp/nohome" \
    bash "$script" ${1:-} 2>&1
}
# 夹具的让路：等到状态目录里没有在跑的 pid（上限 10 秒＝夹具自己的耐心，不是产物的界）。
_wait_idle() {
    local i=0 pid
    # 先让刚刚派发的那一批真正起来（它们的 pid 文件是拍发之后才写的）：夹具的让路。
    sleep 0.2
    while [ "$i" -lt 100 ]; do
        local any=0
        for pid in "$tmp/state/runs"/*/pid "$tmp/state"/roster/pid "$tmp/state"/roster/import/pid; do
            [ -f "$pid" ] || continue
            pid_num="$(cat "$pid" 2>/dev/null)"
            if [ -n "$pid_num" ] && kill -0 "$pid_num" 2>/dev/null; then any=1; fi
        done
        [ "$any" -eq 0 ] && break
        sleep 0.1; i=$((i + 1))
    done
    return 0
}
_kill_producers() {
    local pid f
    for f in "$tmp/state/runs"/*/pid; do
        [ -f "$f" ] || continue
        pid="$(cat "$f" 2>/dev/null)"
        [ -n "$pid" ] && kill -9 "$pid" 2>/dev/null
    done
    return 0
}
trap '_kill_producers; rm -rf "$tmp"' EXIT
run() {
    _beat "${1:-}" >/dev/null 2>&1
    _wait_idle
    _beat "${1:-}"
}
run_stuck() {
    _beat "${1:-}" >/dev/null 2>&1
    sleep 1.5
    _beat "${1:-}"
}
# 名册读法的夹具：$1 是要印的四列正文（空 = 读不到），$2 是**读**的退出码，
# $3 是**灌**的退出码（默认 0）。两种模式分开给码，是因为「读不到图」与「灌不进图」
# 在聚合器里走的是同一条兜底分支，若共用一个码就分不清它当时到底想干什么。
# 灌的那一半把 stdin 收到 $tmp/import.in，供测试核对灌进去的是哪几行。
roster_reader() {
    cat >"$tmp/reader.sh" <<ROSTER_EOF
#!/usr/bin/env bash
if [ "\${1:-}" = "--import" ]; then
    cat >"$tmp/import.in"
    echo "imported"
    exit ${3:-0}
fi
cat <<ROWS
$1
ROWS
exit $2
ROSTER_EOF
    chmod +x "$tmp/reader.sh"
}

# 1. 两面都好
producer a '# HELP alpha_v Yes.
# TYPE alpha_v gauge
alpha_v 1' 0
producer b '# HELP beta_v Yes.
# TYPE beta_v gauge
beta_v 1' 1
printf 'a\tscripts/a.sh\ta\talpha_v\012b\tscripts/b.sh\tb\tbeta_v\n' | table
out=$(run --prometheus); rc=$?
ck_rc "1. 两个都跑成 ⇒ 0（各有各的红绿，聚合器不替它们下判词）" 0 "$rc"
ck_has "1. 第一面的序列原样印出" "alpha_v 1" "$out"
ck_has "1. 第二面的序列原样印出" "beta_v 1" "$out"
ck_has "1. a 判活" 'host_reading_producer_up{producer="a"} 1' "$out"
ck_has "1. b 判活" 'host_reading_producer_up{producer="b"} 1' "$out"
ck_hasnt "1. 合计行不许混进序列段" 'host_reading_producer_unreadable{producer="producers' "$out"
# 两段之间不许粘在一起：命令替换吃掉末尾换行，拼错时上一段最后一个数与下一段 `# HELP`
# 会连成 `1#`，Prometheus 把整条抓取判 down（实测 `parsing "1#": invalid syntax`）。
glued=$(printf '%s\n' "$out" | grep -nE '^[^#]*[0-9]#' | head -3)
if [ -z "$glued" ]; then ok "1. 两段之间不粘（没有 1# 这种连写）"; else
  bad "1. 两段粘在一起：$(printf '%s' "$glued" | head -2)"; fi

# 2. 一面读不到：它一条序列都不印，但判活里点名说它读不到
producer c '' 3
printf 'a\tscripts/a.sh\ta\talpha_v\012c\tscripts/c.sh\tc\t\n' | table
out=$(run --prometheus); rc=$?
ck_rc "2. 一面读不到不影响通道 ⇒ 0" 0 "$rc"
ck_has "2. 它跑了" 'host_reading_producer_up{producer="c"} 1' "$out"
ck_has "2. 但它读不到输入" 'host_reading_producer_unreadable{producer="c"} 1' "$out"
ck_has "2. 别的面照常印" "alpha_v 1" "$out"
ck_hasnt "2. 读不到的那一面不许补一条 0" "gamma_v 0" "$out"

# 3. 一面崩了（脚本不在）：退出码 1，判活 0
printf 'a\tscripts/a.sh\ta\talpha_v\012gone\tscripts/nope.sh\tgone\t\n' | table
out=$(run --prometheus); rc=$?
ck_rc "3. 有生产者没跑成 ⇒ 1" 1 "$rc"
ck_has "3. 点名它没跑成" 'host_reading_producer_up{producer="gone"} 0' "$out"
ck_has "3. key=value 里点数得出缺了几个" "missing=1" "$(run)"
ck_has "3. 好的那一面照常印" "alpha_v 1" "$out"
# 3b. **脚本不在** 与 **跑了但崩了** 在 up 那格里同形，修法相反：前者是那一笔还没落，
#     后者是它坏了。缺脚本单独一格印，且每个生产者都有一个值（0 也要印——缺席不许当 0）。
ck_has "3b. 点名脚本不在树上" 'host_reading_producer_missing{producer="gone"} 1' "$out"
ck_has "3b. 在树上的那个读作 0（不是缺席）" 'host_reading_producer_missing{producer="a"} 0' "$out"

# 4. 全死：整条通道死，退出 3（端口回 503），一条序列都不印
printf 'gone\tscripts/nope.sh\tgone\n' | table
out=$(run --prometheus); rc=$?
ck_rc "4. 全死 ⇒ 3" 3 "$rc"
ck_hasnt "4. 全死时不印半张表" "# HELP" "$out"

# 5. 空表：通道没配，也是死
: >"$tmp/table.tsv"
out=$(run); rc=$?
ck_rc "5. 空表 ⇒ 3" 3 "$rc"
ck_has "5. 说清是空表" "unreadable=empty_table" "$out"

# 6. **每段自检**：一段不是以 `# HELP` 开头就算这段坏了，而不是拼完再整体判——
#    整体判能发现「整张表解析不了」，却指不出是哪一段写坏的。
printf '#!/usr/bin/env bash\necho "this is not exposition format"\n' >"$tmp/scripts/bad.sh"
chmod +x "$tmp/scripts/bad.sh"
producer good '# TYPE alpha_v gauge
alpha_v 1' 0
printf 'bad\tscripts/bad.sh\tbad\t\012good\tscripts/good.sh\tgood\talpha_v\n' | table
out=$(run --prometheus); rc=$?
ck_rc "6. 段写坏了 ⇒ 1" 1 "$rc"
ck_has "6. 点名它写坏了" 'host_reading_producer_up{producer="bad"} 0' "$out"
ck_hasnt "6. 写坏的那段不进表" "this is not exposition format" "$out"
ck_has "6. 好的那段照常印" "alpha_v 1" "$out"

# 7. 卡住的生产者不靠界杀掉：这一拍不等它，归因（卡了多久、卡在哪个脚本）后照常收口。
printf '#!/usr/bin/env bash\nsleep 600\n' >"$tmp/scripts/hang.sh"; chmod +x "$tmp/scripts/hang.sh"
producer a2 '# TYPE alpha_v gauge
alpha_v 1' 0
printf 'hang\tscripts/hang.sh\thang\t\012a2\tscripts/a2.sh\ta2\talpha_v\n' | table
out=$(run_stuck --prometheus); rc=$?
ck_rc "7. 卡住的那一面 ⇒ 1（其余照印）" 1 "$rc"
ck_has "7. 卡住算没跑成（这一拍没有它的新产物）" 'host_reading_producer_up{producer="hang"} 0' "$out"
ck_has "7. 没被拖住，另一面照常印" "alpha_v 1" "$out"
stuck_hang="$(printf '%s\n' "$out" | sed -n 's/^host_reading_producer_stuck_seconds{producer="hang"} \([0-9.]*\)$/\1/p')"
if [ -n "$stuck_hang" ] && awk -v v="$stuck_hang" 'BEGIN{exit !(v >= 1)}'; then
    ok "7. 卡了多久印出来（${stuck_hang}s）"
else
    bad "7. 卡住没有印出秒数：$out"
fi
ck_has "7. 归因行点名卡在哪个脚本" "# stuck producer=hang cmd=" "$out"
# 收掉这个故意卡住的夹具，否则后面的等待会一直算上它。
_kill_producers
rm -rf "$tmp/state/runs/hang"
# 没有界就没有「被砍」这一档：这是删除留下的证据，任何一行 capped 都说明界又回来了。
ck_hasnt "7. 没有 capped 这一档（界已删除）" 'producer_capped' "$out"

# 7c. 一个自己退 124 的脚本只是没跑成，与卡住是两回事：卡住有 stuck 秒数与归因行，
#     它没有。把两者混成一格会让「修哪一边」写反。
printf '#!/usr/bin/env bash\nexit 124\n' >"$tmp/scripts/self124.sh"; chmod +x "$tmp/scripts/self124.sh"
printf 'self124\tscripts/self124.sh\tx\t\012a2\tscripts/a2.sh\ta2\talpha_v\n' | table
out=$(run --prometheus); rc=$?
ck_has "7c. 自己退 124 的那一格仍是没跑成" 'host_reading_producer_up{producer="self124"} 0' "$out"
ck_has "7c. 它跑完了（耗时那一格在），与「卡住」分得开" 'host_reading_producer_duration_seconds{producer="self124"}' "$out"

# 7d. 一拍的长度与它自报的周期并排印。规则要判的是「比它自己声明的慢」——把 60 写死在
#     规则里，改周期时那一份不会跟着改，然后静默变成错的。
out=$(run --prometheus)
ck_has "7d. 印出这一拍的长度" "host_reading_beat_seconds " "$out"
ck_has "7d. 印出它自报的周期" "host_reading_beat_period_seconds 60" "$out"

# 7a. **账本对账**：端点上的每一条序列都要能在登记表那一行找到名字。这是聚合器替全表下的
#     唯一一句话，两个方向各自一格——只实现一个方向的写法在另一格会红。
#     对齐：印了 alpha_v、账本也登记了 alpha_v ⇒ 0，且分母是 1。
out=$(run --prometheus); rc=$?
ck_has "7a. 账本对齐 ⇒ undeclared 0" "host_reading_series_undeclared 0" "$out"
ck_has "7a. 分母印出这一拍的序列数" "host_reading_series_total 1" "$out"

# 7b. 印了账本没登记的序列 ⇒ 有名有姓地红（判词，不是值）
producer a3 '# TYPE alpha_v gauge
alpha_v 1
# TYPE sneak_v gauge
sneak_v 1' 0
printf 'a3\tscripts/a3.sh\ta3\talpha_v\n' | table
out=$(run --prometheus); rc=$?
ck_has "7b. 印了没登记的 ⇒ undeclared 1" "host_reading_series_undeclared 1" "$out"
ck_has "7b. Prometheus 正文里点名（注释，不新增序列）" "# undeclared producer=a3 series=sneak_v" "$out"
ck_has "7b. 没登记的那条本身的读数照印（读数面不为账本让路）" "sneak_v 1" "$out"
# 这一格不走 `run`：它要的正是**不带参数**时的输出（key=value 是默认形态）。但名册读器
# 必须显式替掉——不替就真去 Pod 里读图，这一格于是取决于集群这一拍答不答得上来。
outkv=$(COGNEVA_HOST_READINGS_ROOT="$tmp" COGNEVA_HOST_READINGS_TABLE="$tmp/table.tsv" \
        COGNEVA_HOST_READINGS_STATE_DIR="$tmp/state7b" \
        COGNEVA_READINGS_ROSTER_READER="$tmp/absent-reader.sh" \
        COGNEVA_HOST_READINGS_PROM_JSON='{"status":"success","data":{"result":[]}}' \
        CLAUDE_HOME="$tmp/nohome" COGNEVA_HOST_READINGS_REPO="$tmp/norepo" \
        bash "$script" 2>&1)
ck_has "7b. key=value 模式下也点得出是谁" "undeclared" "$outkv"

# 7c. 登记了但这一拍没印 ⇒ not_emitted（值不是判词：只在坏事件才创建的序列本该缺席，
#     但「改名了」与「条件没触发」在读数面上得能分开）
printf 'a3\tscripts/a3.sh\ta3\talpha_v,sneak_v,only_on_failure_v\n' | table
out=$(run --prometheus); rc=$?
ck_has "7c. 登记了没印 ⇒ not_emitted 1" "host_reading_series_declared_not_emitted 1" "$out"
ck_has "7c. undeclared 仍是 0（两个方向不混）" "host_reading_series_undeclared 0" "$out"
ck_has "7c. 点名是哪一条" "# not_emitted producer=a3 series=only_on_failure_v" "$out"

# 7d. 账本里的 `=verdict` 是给判词读者那一面的标记，对账时只切族名
printf 'a3\tscripts/a3.sh\ta3\talpha_v=verdict,sneak_v\n' | table
out=$(run --prometheus); rc=$?
ck_has "7d. =verdict 标记不影响对账" "host_reading_series_undeclared 0" "$out"

# 7f. 「登记了没印」里混着两种东西：只在坏事件才印的（账本标 `=error`，缺席是设计）与
#     每一拍都该印的（缺席＝生产者改名、分支漏了、换了模式）。不分开，那个数就永远大于 0，
#     看的人只能当值看；分开之后剩下那几条是判词 `host_reading_series_vanished`。
printf 'a3\tscripts/a3.sh\ta3\talpha_v,sneak_v,only_on_failure_v=error\n' | table
out=$(run --prometheus); rc=$?
ck_has "7f. =error 那条缺席不算消失" "host_reading_series_vanished 0" "$out"
ck_has "7f. 但它仍然算在 not_emitted 里（名册不丢）" "host_reading_series_declared_not_emitted 1" "$out"

# 7g. 生产者跑成了（退 0/1）却没印账本承诺的那一条 ⇒ 判词亮
producer a3 '# TYPE alpha_v gauge
alpha_v 1' 0
printf 'a3\tscripts/a3.sh\ta3\talpha_v,sneak_v,only_on_failure_v=error\n' | table
out=$(run --prometheus); rc=$?
ck_has "7g. 该印的没印 ⇒ vanished 1" "host_reading_series_vanished 1" "$out"
ck_has "7g. 点名是哪一条" "# vanished producer=a3 series=sneak_v" "$out"
ck_has "7g. =error 那条同名册里只记成 not_emitted" "# not_emitted producer=a3 series=only_on_failure_v" "$out"

# 7h. 生产者退 3（读不到）⇒ 不算消失：那件事已经有 `producer_unreadable` 这条，
#     同一件事红两次只会让人以为坏了两处。
producer a3 'nothing at all' 3
out=$(run --prometheus); rc=$?
ck_has "7h. 读不到的拍 ⇒ vanished 0" "host_reading_series_vanished 0" "$out"
ck_has "7h. 读不到有它自己那一条" 'host_reading_producer_unreadable{producer="a3"} 1' "$out"

# 7i. 第三种缺席：这一拍**没有数据**，不是谁改坏了代码。账本标 `=conditional:<在场序列>`，
#     在场序列印出来了（这里 present_v 0：0 是量出来的 0）⇒ 那一族缺席不进 vanished。
#     不分开，每天没有数据的那几拍都会亮成「有人改名了」，而永远响的判词最后是被跳过。
producer a3 '# TYPE alpha_v gauge
alpha_v 1
# TYPE present_v gauge
present_v 0' 0
printf 'a3\tscripts/a3.sh\ta3\talpha_v,bench_v=conditional:present_v,present_v\n' | table
out=$(run --prometheus); rc=$?
ck_has "7i. 在场序列印了 ⇒ 条件缺席不算消失" "host_reading_series_vanished 0" "$out"
ck_has "7i. 但它仍然算在 not_emitted 里" "host_reading_series_declared_not_emitted 1" "$out"

# 7j. 在场序列自己也没印 ⇒ 这一段根本没跑（分支被删、改名、换了模式），照旧算消失，
#     而且两条都要点名：只报条件那一条，读者会以为数据是空的，实际是代码没了。
producer a3 '# TYPE alpha_v gauge
alpha_v 1' 0
printf 'a3\tscripts/a3.sh\ta3\talpha_v,bench_v=conditional:present_v,present_v\n' | table
out=$(run --prometheus); rc=$?
ck_has "7j. 在场序列也没了 ⇒ vanishing 亮 2" "host_reading_series_vanished 2" "$out"
ck_has "7j. 点名条件那一条" "# vanished producer=a3 series=bench_v" "$out"
ck_has "7j. 点名在场那一条" "# vanished producer=a3 series=present_v" "$out"

# 7k. 标记可以叠：`name=verdict=conditional:witness` 说的是「它是判词，而且这一拍只有
#     witness 印了它才印」。判词与「这一拍没有数据」是两件独立的事。按固定顺序剥一次写完的
#     版本里，`=verdict` 挡在 `=conditional:` 前面，剥出来的名字是 `name=verdict`——于是
#     同一族同时被报成「未登记」与「消失」，而它两条都不是。2026-10-26 端点上
#     `host_reading_series_vanished 3` 就是这条，三根健康的盘让三条被规则读着的判词每拍
#     报自己消失，报警器的静音正是这么积累的。
producer a3 '# TYPE alpha_v gauge
alpha_v 1
# TYPE present_v gauge
present_v 0' 0
printf 'a3\tscripts/a3.sh\ta3\talpha_v=verdict,bv=verdict=conditional:present_v,present_v\n' | table
out=$(run --prometheus); rc=$?
ck_has "7k. 叠了标记的那条，见证在场 ⇒ 不算消失" "host_reading_series_vanished 0" "$out"
ck_has "7k. 名字剥干净了（印的是 bv，不是 bv=verdict）" "# not_emitted producer=a3 series=bv" "$out"
ck_has "7k. 剥干净之后没有「未登记」" "host_reading_series_undeclared 0" "$out"

# 7l. 同一句话的另一头：见证自己也缺席时照旧算消失。少了这一条，这个标记就成了后门——
#     任何一条序列只要标上 `=conditional:x`，x 又恰好不印，它就永远不必为自己消失负责。
producer a3 '# TYPE alpha_v gauge
alpha_v 1' 0
printf 'a3\tscripts/a3.sh\ta3\talpha_v=verdict,bv=verdict=conditional:present_v,present_v\n' | table
out=$(run --prometheus); rc=$?
ck_has "7l. 见证也没了 ⇒ 两条都算消失" "host_reading_series_vanished 2" "$out"
ck_has "7l. 点名叠标记那一条" "# vanished producer=a3 series=bv" "$out"
ck_has "7l. 点名见证那一条" "# vanished producer=a3 series=present_v" "$out"

# 7m. 见证点到一组标签：只有那一组标签在场，缺席才算「这一拍没有数据」。用在这里的是
#     `refusal_redispatch`：拒绝序列是 Prometheus 那边的，agent 一轮没跑过它就不存在，
#     而生产者自己印的 `state{state="idle_no_runs"}` 说明了是哪一种不存在。只写族名的
#     见证会把 `state="not_wired"`（有人接错了线）也一起豁免——那正是这条要拦的。
producer a3 '# TYPE alpha_v gauge
alpha_v 1
# TYPE st_v gauge
st_v{state="idle_no_runs"} 1' 0
printf 'a3\tscripts/a3.sh\ta3\talpha_v,bench_v=conditional:st_v{state="idle_no_runs"},st_v\n' | table
out=$(run --prometheus); rc=$?
ck_has "7m. 见证带着那组标签在场 ⇒ 条件缺席不算消失" "host_reading_series_vanished 0" "$out"
ck_has "7m. 它仍然算在 not_emitted 里" "host_reading_series_declared_not_emitted 1" "$out"

# 7n. 同一句话的反面：见证在，但标签是另一个值 ⇒ 见证不成立，照旧算消失。少了这一格，
#     「点到标签」与「只写族名」就没有区别，7m 也就白写了。
producer a3 '# TYPE alpha_v gauge
alpha_v 1
# TYPE st_v gauge
st_v{state="not_wired"} 1' 0
printf 'a3\tscripts/a3.sh\ta3\talpha_v,bench_v=conditional:st_v{state="idle_no_runs"},st_v\n' | table
out=$(run --prometheus); rc=$?
ck_has "7n. 见证的标签是另一个值 ⇒ 缺席照旧算消失" "host_reading_series_vanished 1" "$out"
ck_has "7n. 点名条件那一条" "# vanished producer=a3 series=bench_v" "$out"

# 7e. 同一张表里同名两行 ⇒ 只跑第一行，第二行算进「账本对不上」。这不是洁癖：两行会印出
#     两条同名不同值的判活序列，Prometheus 读成重复样本、整条抓取判 down——而那读起来
#     像「聚合器坏了」，不像「两个人撞了名字」。2026-10-22 实测过一次：表被折行写坏后
#     端点回的表里出现了两条 `image_wiring`。
producer a4 '# TYPE alpha_v gauge
alpha_v 1' 0
printf 'a4\tscripts/a4.sh\ta4\talpha_v\na4\tscripts/a4.sh\t重复的一行\talpha_v\n' | table
out=$(run --prometheus); rc=$?
ck_rc "7e. 同名两行不算整拍失败 ⇒ 0（第一行照常跑）" 0 "$rc"
ck_has "7e. 算进账本对不上那一个数" "host_reading_series_undeclared 1" "$out"
ck_has "7e. 点名重复的那一行" "# duplicate producer=a4 path=scripts/a4.sh" "$out"
dup_samples=$(printf '%s\n' "$out" | grep -c 'host_reading_producer_up{producer="a4"}')
if [ "$dup_samples" = 1 ]; then ok "7e. 只印一条判活序列（重复样本会让整条抓取判 down）"; else
  bad "7e. 判活序列印了 $dup_samples 条同名样本"; fi
ck_has "7e. 这一拍的序列数仍按去重后的族名算" "host_reading_series_total 1" "$out"

# 8. **登记表里的生产者不许自带服务模式**：暴露的活儿只归聚合器。每个生产者自带一个端口
#    时，端口就是每加一面都要抢一次的稀缺资源（2026-10-20 实测 9465 被两面点名、9464 被
#    兄弟脚本当成默认值）。判据是**行为**不是源码 grep：对真登记表里每一份脚本跑 `--serve`，
#    必须按「用法不对」退 2——退 0 说明它真去开端口了，退别的说明它的参数分支压根没处理。
real_root=$(cd "$here/../.." && pwd)
# 人口是**树上那批自声明**（名册的唯一正本），不是一份手写表。
real_table="$tmp/real-roster.tsv"
bash "$real_root/scripts/host/cogneva-readings-declared.sh" >"$real_table" 2>/dev/null
serve_bad=""
while IFS=$'\t' read -r pname ppath _note; do
  case "$pname" in ''|'#'*) continue ;; esac
  [ -f "$real_root/$ppath" ] || continue
  timeout 10 bash "$real_root/$ppath" --serve >/dev/null 2>&1; prc=$?
  [ "$prc" -eq 2 ] || serve_bad="$serve_bad $pname(rc=$prc)"
done <"$real_table"
if [ -z "$serve_bad" ]; then ok "8. 登记表里没有生产者自带 --serve（端口只归聚合器）"; else
  bad "8. 这些生产者还能自己开端口：$serve_bad"; fi

# 8b. 第 8 格的人口只有**登记表**，所以未登记的脚本逃得掉——而端口不认登记表，谁写谁就抢。
#     2026-10-20 实测：`cogneva-alert-channel-reading.sh` 未跟踪、未登记，照样 `--serve
#     0.0.0.0:9464`，而 9464 正是聚合器此刻占着的端口；第 8 格对它一无所知。
#     判据改成按**形状**扫 `scripts/host/` 下所有脚本（含未跟踪的，那正是要抓的），不是按
#     登记表的人口：除聚合器自己以外，没有脚本可以有一条 `--serve)` 分支。
serve_impl=""
while IFS= read -r f; do
  case "$f" in */cogneva-host-readings.sh) continue ;; esac   # 聚合器是唯一该开端口的那份
  grep -qE '^[[:space:]]*--serve\)' "$f" && serve_impl="$serve_impl ${f##*/}"
done < <(find "$real_root/scripts/host" -maxdepth 1 -type f -name '*.sh' | sort)
if [ -z "$serve_impl" ]; then ok "8b. 除聚合器外没有脚本自带 --serve（含未登记的）"; else
  bad "8b. 这些脚本自带 --serve（端口只归聚合器，登记与否都一样）：$serve_impl"; fi

# 9. **登记表的名字必须是标签值，且不能重名**。两个人同时往表里加行是常态（2026-10-20
#    实测：同一天有五个会话各自登记），而重名不会报错——它会印出两条同名不同值的
#    `host_reading_producer_up{producer="x"}`，Prometheus 读成重复样本、整条抓取判 down，
#    而那读起来像「聚合器坏了」，不像「两个人取了同一个名字」。
#    形状判据只认 `[a-z][a-z0-9_]*`：大写、连字符、空格都能让 PromQL 的选择器写不出来。
dup_names=$(awk -F'\t' '!/^#/ && NF>=2 && $1!="" {print $1}' "$real_table" | sort | uniq -d)
bad_names=$(awk -F'\t' '!/^#/ && NF>=2 && $1!="" && $1 !~ /^[a-z][a-z0-9_]*$/ {print $1}' "$real_table")
if [ -z "$dup_names" ] && [ -z "$bad_names" ]; then
  ok "9. 登记表的 producer 名合法且不重复"
else
  [ -n "$dup_names" ] && bad "9. 登记表里有重名（会变成重复样本，整条抓取判 down）：$dup_names"
  [ -n "$bad_names" ] && bad "9. 这些名字不是合法的标签值（只许 [a-z][a-z0-9_]*）：$bad_names"
fi

# 10. **名册从树上的自声明长出来**。带了 `# reading: producer=…` 头的脚本就是一条读数，
#     不需要第二份表：这一格把两个带头的脚本放进树里，文件表里放一枚不相干的生产者——
#     跑的是谁一眼能分清「读了树」还是「读了文件」。
producer a '# HELP alpha_v Yes.
# TYPE alpha_v gauge
alpha_v 1' 0
producer b '# HELP beta_v Yes.
# TYPE beta_v gauge
beta_v 1' 0
producer zz '# HELP zeta_v Yes.
# TYPE zeta_v gauge
zeta_v 9' 0
# 树上的一条自声明：$1=文件名 $2=头行（可多行） $3=正文
tree_reading() {
    mkdir -p "$tmp/scripts/host"
    { printf '#!/usr/bin/env bash\n%s\n%s\n' "$2" "$3"; } >"$tmp/scripts/host/$1"
    chmod +x "$tmp/scripts/host/$1"
}
row() { printf '%s\t%s\t%s\t%s' "$1" "$2" "$3" "$4"; }
tree_reading alpha-reading.sh '# reading: producer=a
# reading: note=甲
# reading: series=alpha_v' "printf '# HELP alpha_v Yes.\n# TYPE alpha_v gauge\nalpha_v 1\n'"
tree_reading beta-reading.sh '# reading: producer=b
# reading: note=乙
# reading: series=beta_v' "printf '# HELP beta_v Yes.\n# TYPE beta_v gauge\nbeta_v 1\n'"
# 形状对、头不对的脚本不算一条读数：文件名不是身份，头里那句 `producer=` 才是。
tree_reading gamma-reading.sh '# 一条读数' 'echo gamma_v 1'
# 头在 40 行之后：正文里提一句不该让人多出一条读数。
tree_reading late-reading.sh "$(for i in $(seq 1 45); do printf '# filler %s\n' "$i"; done)
# reading: producer=late" 'echo late_v 1'
printf 'zz\tscripts/zz.sh\tz\tzeta_v\n' | table
roster_reader "$(row a scripts/host/alpha-reading.sh 甲 alpha_v)"$'\n'"$(row b scripts/host/beta-reading.sh 乙 beta_v)" 0
out="$(ROSTER_READER="$tmp/reader.sh" run --prometheus)"; rc=$?
ck_rc "10. 自声明的名册照常跑 ⇒ 0" 0 "$rc"
ck_has "10. 带头的那条跑了" "alpha_v 1" "$out"
ck_has "10. 第二条带头的那条也跑了" "beta_v 1" "$out"
ck_hasnt "10. 没有头的不算读数" "gamma_v" "$out"
ck_hasnt "10. 头在正文里的不算读数" "late_v" "$out"
ck_hasnt "10. 文件表那一行不跑" "zeta_v" "$out"
ck_has "10. 来源记成 tree" 'host_reading_roster_source{source="tree"} 1' "$out"
ck_hasnt "10. 这一拍不许同时记成 file" 'host_reading_roster_source{source="file"}' "$out"
ck_has "10. 账与树一致时差 0 行" "host_reading_roster_drift 0" "$out"
ck_has "10. 一致时记成 same" 'host_reading_roster_sync{state="same"} 1' "$out"
ck_hasnt "10. 一致的那一拍不许去灌" "imported" "$(cat "$tmp/import.in" 2>/dev/null)"
ck_has "10. key=value 里也说得出源、差几行、灌没灌" "roster_source=tree roster_drift=0 roster_sync=same" "$(ROSTER_READER="$tmp/reader.sh" run)"

# 11. 树说的与账上写的不一样：灌一次，让图跟上。这一格是「图不是输入、是投影」的那一半——
#     不灌的话图会停在旧行上，别人读到的正本与这一拍跑的不是同一批人。
rm -f "$tmp/import.in"
roster_reader "$(row a scripts/host/alpha-reading.sh 甲 alpha_v)" 0
out="$(ROSTER_READER="$tmp/reader.sh" run --prometheus)"; rc=$?
ck_rc "11. 账跟不上也照常跑 ⇒ 0" 0 "$rc"
ck_has "11. 差几行说得出来" "host_reading_roster_drift 1" "$out"
ck_has "11. 灌平是异步的：这一拍记 pending（下一拍才看得到 same）" 'host_reading_roster_sync{state="import_pending"} 1' "$out"
ck_has "11. 灌进去的是树那两行之一" "alpha-reading.sh" "$(cat "$tmp/import.in" 2>/dev/null)"
ck_has "11. 灌进去的是树那两行之二" "beta-reading.sh" "$(cat "$tmp/import.in" 2>/dev/null)"
ck_hasnt "11. 这一拍不许说成 already same" 'host_reading_roster_sync{state="same"}' "$out"

# 12. 图读不到、也灌不进去：树照跑，但**「账跟没跟上」不许冒充「一致」**——不印 drift 那一格，
#     sync 记成 import_failed。把它印成 0 会让漂移永远看不见。
roster_reader "" 3 3
out="$(ROSTER_READER="$tmp/reader.sh" run --prometheus)"; rc=$?
ck_rc "12. 图读不到时通道照常跑 ⇒ 0" 0 "$rc"
ck_has "12. 树上的照跑" "alpha_v 1" "$out"
ck_hasnt "12. 没比成就别印差几行" "host_reading_roster_drift" "$out"
ck_has "12. 记成没灌平" 'host_reading_roster_sync{state="import_failed"} 1' "$out"

# 13. 老树（还没有自声明）：退回图，再退回文件。两格都要说得出自己看了谁。
rm -f "$tmp/scripts/host/alpha-reading.sh" "$tmp/scripts/host/beta-reading.sh"
rm -f "$tmp/scripts/host/gamma-reading.sh" "$tmp/scripts/host/late-reading.sh"
roster_reader "$(row a scripts/a.sh a alpha_v)" 0
out="$(ROSTER_READER="$tmp/reader.sh" run --prometheus)"; rc=$?
ck_rc "13. 没有自声明时读图 ⇒ 0" 0 "$rc"
ck_has "13. 跑的是图上那一行" "alpha_v 1" "$out"
ck_hasnt "13. 文件表那一行仍然不跑" "zeta_v" "$out"
ck_has "13. 来源记成 graph" 'host_reading_roster_source{source="graph"} 1' "$out"
ck_hasnt "13. 不是 tree" 'host_reading_roster_source{source="tree"}' "$out"

# 14. 图也读不到：退回文件，并把回退与原因说出来。
roster_reader "" 3
out="$(ROSTER_READER="$tmp/reader.sh" run --prometheus)"; rc=$?
ck_rc "14. 退回文件后通道照常跑 ⇒ 0" 0 "$rc"
ck_has "14. 跑的是文件表那行" "zeta_v 9" "$out"
ck_has "14. 来源记成 file" 'host_reading_roster_source{source="file"} 1' "$out"
ck_has "14. 退回时印出原因" "roster_source=file why=rc=3" "$(ROSTER_READER="$tmp/reader.sh" run)"

# 15. **身份不是文件名**：一个不带 `-reading.sh` 后缀、也不在 `scripts/host/` 下的脚本，
#     只要头里自己报了名字，就是一条读数。按文件名圈定会把它漏掉，而漏掉的形状与
#     「这一面被删了」在读数面上一样——都是它那一行不见了。
mkdir -p "$tmp/scripts/principles"
{ printf '#!/usr/bin/env bash\n# reading: producer=odd\n# reading: series=odd_v\n'
  printf "printf '# TYPE odd_v gauge\nodd_v 1\n'\n"; } >"$tmp/scripts/principles/watchdog.sh"
chmod +x "$tmp/scripts/principles/watchdog.sh"
out="$(ROSTER_READER="$tmp/absent-reader.sh" run --roster)"; rc=$?
ck_rc "15. --roster 自声明时退 0" 0 "$rc"
ck_has "15. 名册里认得出它（四列，相对仓库根）" "$(row odd scripts/principles/watchdog.sh '' odd_v)" "$out"
out="$(ROSTER_READER="$tmp/absent-reader.sh" run --prometheus)"; rc=$?
ck_rc "15. 它照常跑 ⇒ 0" 0 "$rc"
ck_has "15. 它印的序列在端点上了" "odd_v 1" "$out"
ck_has "15. 来源记成 tree" 'host_reading_roster_source{source="tree"} 1' "$out"

# 16. 一棵树上一条自声明都没有：`--roster` 不是「零行」而是「问不出来」，退 3 并说清。
#     交一张空名册出去，调用方会算成「没有生产者要跑」——那是绿，不是没量过。
mkdir -p "$tmp/empty"
COGNEVA_HOST_READINGS_ROOT="$tmp/empty" CLAUDE_HOME="$tmp/nohome" \
COGNEVA_HOST_READINGS_REPO="$tmp/norepo" \
bash "$script" --roster >"$tmp/out" 2>"$tmp/err"; rc=$?
ck_rc "16. 没有自声明 ⇒ --roster 退 3" 3 "$rc"
ck_has "16. 说清是一条都没有" "一条自声明都没有" "$(cat "$tmp/err")"
[ -s "$tmp/out" ] && { printf 'FAIL- 16. 问不出来时不许印名册\n' >&2; fail=$((fail + 1)); } || ok "16. 问不出来时不许印名册"

# 17. 树上一个自声明都没有、图也读不到、也没有注入的表 ⇒ 这一拍**没有名册**。
#     手写的那份表 2026-10-29 退役之后，这条路上只剩「没有名册」一种结局：不许拿零个生产者
#     算出「全都跑成了」（`unreadable=empty_table` 说的是「表在、里面是空的」，是另一件事）。
mkdir -p "$tmp/no-roster/scripts"
out=$(COGNEVA_HOST_READINGS_ROOT="$tmp/no-roster" \
      COGNEVA_HOST_READINGS_STATE_DIR="$tmp/state17" \
      COGNEVA_READINGS_ROSTER_READER="$tmp/absent-reader.sh" \
      CLAUDE_HOME="$tmp/nohome" COGNEVA_HOST_READINGS_REPO="$tmp/norepo" \
      bash "$script" 2>&1)
rc=$?
ck_rc "17. 没有名册 ⇒ 3" 3 "$rc"
ck_has "17. 说清是「一条都没有」，不是「表是空的」" "unreadable=no_declaration" "$out"


# 18. **一拍里的生产者并发跑**。串行时一拍 = 各生产者耗时之和，而这条通道的周期是 60 秒、
#     每个生产者的上限是 30 秒：五十个生产者串行实测 2 分 14 秒（2026-10-30 12:46），
#     排在后半段的那些就撞上自己的上限、判活序列记成「没跑成」，下游读数面与告警各自
#     退化成缺席。这里用八个各睡一秒的假生产者量这一点：串行要 8 秒，八路并发一秒多
#     就该回来。判据取「明显快于逐个睡」，不是取某个精确秒数——机器忙时绝对值会漂，
#     而「有没有并发」不会。
#     走**文件表**这一路，所以先把前面那一面树上的自声明挪开：名册有三个来源时树优先，
#     留着它，这一段量到的就是那一个生产者，跟并发无关（第一版正是这么错的，八个断言全绿
#     在一个只跑了一行的名册上）。
rm -rf "$tmp/scripts/principles"
: >"$tmp/table.tsv"
sleeper() { # $1=名字 $2=秒
    printf '#!/usr/bin/env bash\nsleep %s\nprintf "%s_v 1\\n"\n' "$2" "$1" >"$tmp/scripts/$1.sh"
    chmod +x "$tmp/scripts/$1.sh"
}
for i in 1 2 3 4 5 6 7 8; do
    sleeper "slow${i}" 1
    row "slow${i}" "scripts/slow${i}.sh" '' "slow${i}_v" >>"$tmp/table.tsv"
    printf '\n' >>"$tmp/table.tsv"
done
# 量的是**一拍派发＋等它跑完**的墙钟：串行要 8 秒，并发一秒多。`run` 现在是两拍
# （派发→等→发布），把两拍都算进去会把并发读成串行（2026-11-27 实测 7028ms 假红）。
start=$(date +%s%N)
_beat --prometheus >/dev/null 2>&1
_wait_idle
elapsed_ms=$(( ($(date +%s%N) - start) / 1000000 ))
out="$(_beat --prometheus)"; rc=$?
ck_rc "18. 八个生产者都跑成 ⇒ 0" 0 "$rc"
ck_has "18. 名册用的是文件表这一路" "roster_source=file" "$(run)"
ck_has "18. 八个都记成跑成了" "producers=8 failed=0 unreadable=0" "$(run)"
for i in 1 2 3 4 5 6 7 8; do
    ck_has "18. slow${i} 的正文在（并发不丢各自的输出）" "slow${i}_v 1" "$out"
done
if [ "$elapsed_ms" -lt 5000 ]; then
    ok "18. 八个各睡一秒的一拍 ${elapsed_ms}ms（串行至少 8000ms）"
else
    printf 'FAIL- 18. 八个各睡一秒的一拍花了 %sms：生产者是串行跑的\n' "$elapsed_ms" >&2
    fail=$((fail + 1))
fi
# 顺序仍然决定记账：同一批里再放一条重复名字，重复的那行既不再跑一次，也不占一个号。
row slow1 scripts/slow1.sh '' slow1_v >>"$tmp/table.tsv"
printf '\n' >>"$tmp/table.tsv"
out="$(run)"
ck_has "18. 重复名字只跑一次" "producers=8 failed=0" "$out"
ck_has "18. 重复行照样记账" "duplicate=1" "$out"

# 19. 表龄：刷新线程卡住时，唯一还在往前走的那一格读数。
#     「这一拍多慢」不能代替它——卡住时 beat_seconds 停在最后一次好读数上，端点照旧回
#     200 和一份旧表，抓取侧看不出任何差别。表龄是抓取时刻现算的差。
# 卡住的那一处是**生产者**本身：扫树自声明已改成单飞缓存（它卡住不再拖住任何一拍），
# 而「刷新线程卡住时端点照旧回旧表」这条要的是一个真会卡住的刷新，所以让 tick 自己睡。
cat >"$tmp/scripts/tick.sh" <<EOS
#!/usr/bin/env bash
d=\$(cat "$tmp/slow" 2>/dev/null || echo 0)
sleep "\${d:-0}"
printf "tick_v 1\\n"
EOS
chmod +x "$tmp/scripts/tick.sh"
printf 'tick\tscripts/tick.sh\ttick\ttick_v\n' | table
printf '0\n' >"$tmp/slow"
# 名册由树上自声明给：扫描器只印这一行，瞬时返回（它不再可能是卡住的那一处）。
cat >"$tmp/slow-declared.sh" <<EOS
#!/usr/bin/env bash
printf 'tick\tscripts/tick.sh\ttick\ttick_v\\n'
exit 0
EOS
chmod +x "$tmp/slow-declared.sh"
port=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')
# 这一条要的是「刷新线程卡住」：把自报周期放到 120 秒，30 秒的 sleep 就没到这一拍的
# 预算，拍子真的被卡住（预算＝剩下的周期，见 `producer_budget`）。
serve_pid=""
# 这一条起的是两个进程：bash 与它下面的 python3 服务线程。只杀 bash 会把 python 留成孤儿，
# 而孤儿继承了从门外继承来的那把槽文件句柄——**它活着，槽就一直被占着**。2026-10-30 实测：
# 两次跑门留下的两个孤儿把 heavy 池的两个槽全占死，紧接着的提交排队 936 秒全部超时，
# 读起来像「机器很忙」，实际是一个人没放钥匙。所以收尾先杀子进程再杀 bash，并由调用处
# 断言端口真的关了。
cleanup_serve() {
    if [ -n "$serve_pid" ]; then
        local kid
        for kid in $(pgrep -P "$serve_pid" 2>/dev/null); do kill "$kid" 2>/dev/null; done
        kill "$serve_pid" 2>/dev/null
        wait "$serve_pid" 2>/dev/null
        serve_pid=""
    fi
    return 0
}
trap 'cleanup_serve; rm -rf "$tmp"' EXIT
COGNEVA_HOST_READINGS_ROOT="$tmp" \
COGNEVA_HOST_READINGS_TABLE="$tmp/table.tsv" \
COGNEVA_READINGS_DECLARED_READER="$tmp/slow-declared.sh" \
COGNEVA_READINGS_ROSTER_READER="$tmp/absent-reader.sh" \
COGNEVA_HOST_READINGS_TIMEOUT=120 \
COGNEVA_HOST_READINGS_INTERVAL=1 \
COGNEVA_HOST_READINGS_STATE_DIR="$tmp/state19" \
CLAUDE_HOME="$tmp/nohome" \
COGNEVA_HOST_READINGS_REPO="$tmp/norepo" \
COGNEVA_HOST_READINGS_ADDR="127.0.0.1:$port" \
bash "$script" --serve >/dev/null 2>&1 &
serve_pid=$!
for _ in $(seq 1 150); do
    [ "$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$port/metrics" 2>/dev/null)" = 200 ] && break
    sleep 0.2
done
ck_has "19. 第一拍上就有表龄" "host_reading_served_age_seconds" "$(curl -s "http://127.0.0.1:$port/metrics")"
printf '30\n' >"$tmp/slow"   # 从下一拍起刷新线程要卡 30 秒
sleep 5
metrics=$(curl -s "http://127.0.0.1:$port/metrics")
age1=$(printf '%s\n' "$metrics" | sed -n 's/^host_reading_served_age_seconds //p' | head -1)
ck_has "19. 卡住期间端点照旧回那份旧表" "tick_v 1" "$metrics"
ck_has "19. 周期也是它自报的那一个" "host_reading_beat_period_seconds 1" "$metrics"
if awk -v a="${age1:-0}" 'BEGIN{ exit !(a >= 3) }'; then
    ok "19. 卡住 5 秒后表龄 ${age1}s（≥3）：refresh 卡死时这一格仍然往前走"
else
    printf 'FAIL- 19. 卡住 5 秒后表龄只有 %s，这一格没在抓取时刻算\n' "${age1:-空}" >&2
    fail=$((fail + 1))
fi
cleanup_serve
# 孤儿比这条测试本身活得久：它继承了门的槽句柄，所以「收尾干净」不是体面问题，是**别人的
# 提交还能不能排队**的问题。判据取行为：端口上还有人应答，就是没杀干净。
gone=""
for _ in $(seq 1 20); do
    gone="$(curl -s -o /dev/null -w '%{http_code}' --max-time 2 "http://127.0.0.1:$port/metrics" 2>/dev/null)"
    [ "$gone" = "000" ] && break
    sleep 0.25
done
if [ "$gone" = "000" ]; then
    ok "19. 收尾之后端口已关，没留下孤儿（孤儿会把门的槽一起占着）"
else
    bad "19. 收尾之后端口上还有人应答（${gone}）：孤儿活一秒，门的槽就被占一秒"
fi

# 20. **第二棵树上的读数**：公开仓里的脚本也自声明，名册与执行两头都要认它。
#     2026-11-04 实测的反面：评测读数随公开仓那一笔搬走，而名册只扫本树 ⇒ `eval_judged_cases`
#     从 00:49Z 起再没有样本，两个面的首读数印 absent、两条告警连同它们的在场证明
#     （`host_reading_producer_up{producer="eval_evidence"}`）一起变成空集。搬走本身是对的
#     （跑法是能力，不是私有知识），错在名册只认一棵树。
two="$tmp/two"
mkdir -p "$two/root/scripts" "$two/clone/scripts/eval"
{ printf '#!/usr/bin/env bash\n# reading: producer=ext\n# reading: series=ext_v\n'
  printf "printf '# TYPE ext_v gauge\\next_v 7\\n'\n"; } >"$two/clone/scripts/eval/ext.sh"
chmod +x "$two/clone/scripts/eval/ext.sh"
two_run() { # <$1=--roster|--prometheus> [第二个根]
    local mode="${1:---prometheus}" repo="${2:-$two/clone}" rc
    if [ "$mode" = "--roster" ]; then
        COGNEVA_HOST_READINGS_ROOT="$two/root" \
        COGNEVA_HOST_READINGS_REPO="$repo" \
        COGNEVA_HOST_READINGS_TABLE="$tmp/table.tsv" \
        COGNEVA_READINGS_ROSTER_READER="$tmp/absent-reader.sh" \
        COGNEVA_HOST_READINGS_TIMEOUT=10 \
        CLAUDE_HOME="$tmp/nohome" \
        bash "$script" "$mode" 2>&1
        return $?
    fi
    COGNEVA_HOST_READINGS_ROOT="$two/root" \
    COGNEVA_HOST_READINGS_REPO="$repo" \
    COGNEVA_HOST_READINGS_TABLE="$tmp/table.tsv" \
    COGNEVA_READINGS_ROSTER_READER="$tmp/absent-reader.sh" \
    COGNEVA_HOST_READINGS_TIMEOUT=10 \
    COGNEVA_HOST_READINGS_STATE_DIR="$tmp/state" \
    CLAUDE_HOME="$tmp/nohome" \
    bash "$script" "$mode" >/dev/null 2>&1
    _wait_idle
    COGNEVA_HOST_READINGS_ROOT="$two/root" \
    COGNEVA_HOST_READINGS_REPO="$repo" \
    COGNEVA_HOST_READINGS_TABLE="$tmp/table.tsv" \
    COGNEVA_READINGS_ROSTER_READER="$tmp/absent-reader.sh" \
    COGNEVA_HOST_READINGS_TIMEOUT=10 \
    COGNEVA_HOST_READINGS_STATE_DIR="$tmp/state" \
    CLAUDE_HOME="$tmp/nohome" \
    bash "$script" "$mode" 2>&1
}
out=$(two_run --roster); rc=$?
ck_rc "20. 第二棵树上的自声明也进名册 ⇒ 0" 0 "$rc"
ck_has "20. 名册里有它，路径相对它自己那棵树的根" "$(row ext scripts/eval/ext.sh '' ext_v)" "$out"
out=$(two_run --prometheus); rc=$?
ck_rc "20. 它在第二棵树上，跑得起来 ⇒ 0" 0 "$rc"
ck_has "20. 它印的序列端点上看得见" "ext_v 7" "$out"
ck_has "20. 判活为 1（不是「脚本不在」）" 'host_reading_producer_up{producer="ext"} 1' "$out"
ck_has "20. 缺脚本那一格读 0" 'host_reading_producer_missing{producer="ext"} 0' "$out"
# 同一条名册行、第二棵树不给：它是**不在**，不是跑挂了。两格的修法相反（一棵树没接上
# vs 脚本被删），所以这条要单独钉。
printf '#!/usr/bin/env bash\nprintf "# TYPE live_v gauge\\nlive_v 1\\n"\n' >"$two/root/scripts/live.sh"
chmod +x "$two/root/scripts/live.sh"
printf 'ext\tscripts/eval/ext.sh\text\text_v\012live\tscripts/live.sh\tlive\tlive_v\n' | table
out=$(two_run --prometheus "$tmp/norepo"); rc=$?
ck_rc "20b. 第二棵树没配、另一面照常 ⇒ 1" 1 "$rc"
ck_hasnt "20b. 不许把「找不到脚本」印成一条读数" "ext_v 7" "$out"
ck_has "20b. 点名它不在任何一棵树上" 'host_reading_producer_missing{producer="ext"} 1' "$out"
ck_has "20b. 另一面照常印" "live_v 1" "$out"

# 21. 并发路数由实测导出：最近一次跑完的耗时之和 ÷ 周期，向上取整；换输入它就换值。
#     2026-11-29 之前它是一个人拍的 8（`COGNEVA_HOST_READINGS_PAR` 的缺省），而「一拍要在
#     周期内发完多少个」正是这条界唯一说得出来的来源。
printf 'b1\tscripts/b1.sh\tb1\tb1_v\012b2\tscripts/b2.sh\tb2\tb2_v\012b3\tscripts/b3.sh\tb3\tb3_v\n' | table
for p in b1 b2 b3; do
    printf '#!/usr/bin/env bash\nprintf "%s_v 1\\n"\n' "$p" >"$tmp/scripts/$p.sh"
    chmod +x "$tmp/scripts/$p.sh"
done
# 三个生产者各 20 秒（上一跑的量到的耗时），周期 60 秒 ⇒ 一拍要发 ⌈60/60⌉=1 个；
# 改成 3×40=120 秒 ⇒ ⌈120/60⌉=2。两次都只读「已有的 `secs`」，所以先把它们摆好。
mkdir -p "$tmp/state21/runs/b1" "$tmp/state21/runs/b2" "$tmp/state21/runs/b3"
for p in b1 b2 b3; do
    printf '20.0\n' >"$tmp/state21/runs/$p/secs"
done
one=$(COGNEVA_HOST_READINGS_ROOT="$tmp" COGNEVA_HOST_READINGS_TABLE="$tmp/table.tsv" \
      COGNEVA_HOST_READINGS_STATE_DIR="$tmp/state21" \
      COGNEVA_READINGS_ROSTER_READER="$tmp/absent-reader.sh" \
      CLAUDE_HOME="$tmp/nohome" COGNEVA_HOST_READINGS_REPO="$tmp/norepo" \
      COGNEVA_HOST_READINGS_INTERVAL=60 bash "$script" 2>&1 | sed -n 's/^beat_parallelism=//p')
ck_has "21. 20+20+20 秒、周期 60 ⇒ 一拍发 1 个（实测导出）" "measured:1" "$one"
for p in b1 b2 b3; do
    printf '40.0\n' >"$tmp/state21/runs/$p/secs"
done
two=$(COGNEVA_HOST_READINGS_ROOT="$tmp" COGNEVA_HOST_READINGS_TABLE="$tmp/table.tsv" \
      COGNEVA_HOST_READINGS_STATE_DIR="$tmp/state21" \
      COGNEVA_READINGS_ROSTER_READER="$tmp/absent-reader.sh" \
      CLAUDE_HOME="$tmp/nohome" COGNEVA_HOST_READINGS_REPO="$tmp/norepo" \
      COGNEVA_HOST_READINGS_INTERVAL=60 bash "$script" 2>&1 | sed -n 's/^beat_parallelism=//p')
ck_has "21. 耗时翻倍 ⇒ 并发数跟着翻（换输入就换值）" "measured:2" "$two"
# 量不到（一次都没跑完）时如实标 unmeasured，且不按 1 跑：那一格会让 `wait -n` 的槽被
# 第一个卡住的生产者占死，整拍不动。
rm -rf "$tmp/state21/runs"
none=$(COGNEVA_HOST_READINGS_ROOT="$tmp" COGNEVA_HOST_READINGS_TABLE="$tmp/table.tsv" \
      COGNEVA_HOST_READINGS_STATE_DIR="$tmp/state21" \
      COGNEVA_READINGS_ROSTER_READER="$tmp/absent-reader.sh" \
      CLAUDE_HOME="$tmp/nohome" COGNEVA_HOST_READINGS_REPO="$tmp/norepo" \
      COGNEVA_HOST_READINGS_INTERVAL=60 bash "$script" 2>&1 | sed -n 's/^beat_parallelism=//p')
ck_has "21. 一次都没跑完 ⇒ 标 unmeasured（量不到不是量到 1）" "unmeasured:" "$none"
ck_has "21. 冷启动那一拍把名册一次全派出去" "unmeasured:3" "$none"

# 22. 扫树自声明卡住不拖任何一拍：上一跑的名册这一拍照用，归因格说它卡了多久。
cat >"$tmp/stuck-declared.sh" <<EOS
#!/usr/bin/env bash
sleep 5
printf 's1\tscripts/s1.sh\ts1\ts1_v\\n'
exit 0
EOS
chmod +x "$tmp/stuck-declared.sh"
printf '#!/usr/bin/env bash\nprintf "# TYPE s1_v gauge\ns1_v 1\\n"\n' >"$tmp/scripts/s1.sh"
chmod +x "$tmp/scripts/s1.sh"
printf 's1\tscripts/s1.sh\ts1\ts1_v\n' | table
stuck_run() {
    COGNEVA_HOST_READINGS_ROOT="$tmp" \
    COGNEVA_HOST_READINGS_TABLE="$tmp/table.tsv" \
    COGNEVA_READINGS_DECLARED_READER="$tmp/stuck-declared.sh" \
    COGNEVA_READINGS_ROSTER_READER="$tmp/absent-reader.sh" \
    COGNEVA_HOST_READINGS_STATE_DIR="$tmp/state22" \
    CLAUDE_HOME="$tmp/nohome" COGNEVA_HOST_READINGS_REPO="$tmp/norepo" \
    bash "$script" "${1:-}" 2>&1
}
stuck_run >/dev/null          # 冷启动那一拍等它一次（名册是派发的输入）
sleep 1
start=$(date +%s)
second=$(stuck_run --prometheus)   # 这一拍又发起了一次扫描，但它只读上一跑的名册
elapsed=$(( $(date +%s) - start ))
ck_has "22. 卡住的扫树这一拍照常印读数" "s1_v 1" "$second"
if [ "$elapsed" -le 3 ]; then
    ok "22. 没有被扫树拖住（${elapsed}s，而那一跑要 5s）"
else
    bad "22. 这一拍等了 ${elapsed}s：扫树又把拍子拖住了"
fi
# 第三次紧接着跑：上一拍发起的那次扫描还在睡，归因格要说得出它卡了多久，读数照旧。
third=$(stuck_run)
ck_has "22. 归因格说它卡了多久" "roster_scan=stuck:" "$third"
ck_has "22. 卡着的那一拍名册仍来自上一跑" "roster_source=tree" "$third"

# 汇总行与退出判词必须留在**最末**：18、19 两拍原来追加在它们后面，于是这两拍红了也不改
# 退出码——门读的是退出码，读到的一直是绿。加用例请加在这两行**之上**。
printf '\n%s\n' "通过 $pass，失败 $fail"
[ "$fail" -eq 0 ]
