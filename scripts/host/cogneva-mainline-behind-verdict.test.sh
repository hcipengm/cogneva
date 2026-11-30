#!/usr/bin/env bash
# 夹具：现网到底在不在往前走。
#
# 这一格的三种判词必须分得开，而且判词只有退出码一种读法（0 前进/齐平、1 停滞、3 判不了），
# 因为读它的是 `systemctl --user --failed`、看护者单元与告警——只印在 journal 里的判词
# 等于没人读。
#
# 三个最容易写成「绿」的形状，都在下面钉住：
# - 读数停了：最后一行的值还写着「落后 5 笔」，但已经两小时没更新——旧值不是新鲜值；
# - 单拍落后：只有一行，可能是正在滚，也可能是刚停，判不出就不许说停滞；
# - 判不了的原文：`<not-read>`/`<unjudgeable> (...)`/`<reading-failed rc=N>` 不是 0。
#
# 注：本文件在 scripts/host/，不在提交门的 must-green 面，门是「改这条判词的人跑它」。
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
VERDICT="$HERE/cogneva-mainline-behind-verdict.sh"
NOW=1792464000

pass=0; fail=0
ok()   { pass=$((pass + 1)); printf 'ok    %s\n' "$1"; }
bad()  { fail=$((fail + 1)); printf 'FAIL  %s\n' "$1"; [ -n "${2:-}" ] && printf '%s\n' "$2" | sed 's/^/        /'; return 0; }
has()  { case "$2" in *"$1"*) return 0 ;; *) return 1 ;; esac; }

run() { # $1 = 文件内容（空串＝不建文件）
    tsv="$(mktemp)"
    rm -f "$tsv"
    [ -n "$1" ] && printf '%s\n' "$1" >"$tsv"
    out="$(COGNEVA_MAINLINE_BEHIND_TSV="$tsv" COGNEVA_NOW="$NOW" \
           timeout 30 bash "$VERDICT" 2>&1)"
    rc=$?
    rm -f "$tsv"
}

row() { # $1=时刻 $2=现网rev $3=tip $4=behind $5=年龄 [$6=在飞的版本，缺省＝五列老行]
    if [ "$#" -ge 6 ]; then
        printf '%s\t%s\t%s\t%s\t%s\t%s\n' "$1" "$2" "$3" "$4" "$5" "$6"
    else
        printf '%s\t%s\t%s\t%s\t%s\n' "$1" "$2" "$3" "$4" "$5"
    fi
}

# 1) 文件不在：判不了，不是绿。
run ""
[ "$rc" -eq 3 ] && ok "没有读数：退出码 3" || bad "没有读数：退出码 $rc" "$out"
has "verdict=unjudgeable" "$out" && ok "没有读数：判词是判不了" || bad "没有读数：判词是判不了" "$out"

# 2) 空文件：没有一拍落进来，与「没有文件」分开说，但都不是绿。
run $'\n'
[ "$rc" -eq 3 ] && ok "空文件：退出码 3" || bad "空文件：退出码 $rc" "$out"

# 3) 现网即 tip：0 是唯一允许出现的 0，也是唯一判绿的情形。
run "$(row $((NOW - 60)) d08777ef 8c90ec25 0 60)"
[ "$rc" -eq 0 ] && ok "现网即 tip：退出码 0" || bad "现网即 tip：退出码 $rc" "$out"
has "verdict=healthy" "$out" && ok "现网即 tip：判词健康" || bad "现网即 tip：判词健康" "$out"

# 4) 现网那一版换过了：在前进，不判停滞。
run "$(row $((NOW - 900)) d08777ef 8c90ec25 22 6797)
$(row $((NOW - 60)) eeeeee11 8c90ec25 21 60)"
[ "$rc" -eq 0 ] && ok "在前进：退出码 0" || bad "在前进：退出码 $rc" "$out"
has "stagnation=no" "$out" && ok "在前进：判词说没停" || bad "在前进：判词说没停" "$out"
has "verdict=progressing" "$out" && ok "在前进：判词是在前进，不是健康" || bad "在前进：判词是在前进，不是健康" "$out"

# 4b) 落后笔数变了，但现网那一版没换：**这是停滞，不是前进**。主线往前跑同样会让落后笔数
#     变大——那是掉得更远。2026-10-20 现网就是这个形状（四拍都是 d08777ef592f，tip 一路
#     往前，落后 22→26→28），旧判据读成 progressing，把一次已经 8933s 没换版的停摆说成了
#     「正在推进」。这条断言就是那一格的墓碑。
run "$(row $((NOW - 900)) d08777ef 8c90ec25 22 6797 '<none>')
$(row $((NOW - 60)) d08777ef 108d516f 28 8933 '<none>')"
[ "$rc" -eq 1 ] && ok "只有落后笔数在变：退出码 1（停滞）" || bad "只有落后笔数在变：退出码 $rc" "1" "$rc"
has "verdict=stalled" "$out" && ok "只有落后笔数在变：判词是停滞" || bad "只有落后笔数在变：判词是停滞" "verdict=stalled" "$out"
has "现网没前进" "$out" && ok "只有落后笔数在变：判词点名现网没动" || bad "只有落后笔数在变：判词点名现网没动" "$out"

# 5) 连续两拍 behind 与 tip 都没变、且都没在构建：停滞。
run "$(row $((NOW - 900)) d08777ef 8c90ec25 22 6797 '<none>')
$(row $((NOW - 60)) d08777ef 8c90ec25 22 6857 '<none>')"
[ "$rc" -eq 1 ] && ok "两拍不动：退出码 1" || bad "两拍不动：退出码 $rc" "$out"
has "verdict=stalled" "$out" && ok "两拍不动：判词停滞" || bad "两拍不动：判词停滞" "$out"
has "22" "$out" && ok "两拍不动：判词带出落后笔数" || bad "两拍不动：判词带出落后笔数" "$out"

# 5b) 同样两拍不动，但这一拍有构建在飞：构建要十几分钟，落后不动是正常的，不判停滞。
run "$(row $((NOW - 900)) d08777ef 8c90ec25 22 6797 '<none>')
$(row $((NOW - 60)) d08777ef 8c90ec25 22 6857 'abcdef12:building')"
[ "$rc" -eq 0 ] && ok "有构建在飞：不判停滞" || bad "有构建在飞：退出码 $rc" "$out"
has "verdict=in-flight" "$out" && ok "有构建在飞：判词是在飞" || bad "有构建在飞：判词是在飞" "$out"
has "abcdef12:building" "$out" && ok "有构建在飞：判词点名那个版本" || bad "有构建在飞：判词点名那个版本" "$out"

# 5c) 两拍数字一样但缺第六列（加列之前的老行）：不知道在不在滚，判不出，不按「没在滚」算。
run "$(row $((NOW - 900)) d08777ef 8c90ec25 22 6797)
$(row $((NOW - 60)) d08777ef 8c90ec25 22 6857)"
[ "$rc" -eq 0 ] && ok "老行缺第六列：不判停滞" || bad "老行缺第六列：退出码 $rc" "$out"
has "verdict=not-judged" "$out" && ok "老行缺第六列：判词是判不出" || bad "老行缺第六列：判词是判不出" "$out"
has "in_flight=<unknown>" "$out" && ok "老行缺第六列：读作不知道，不是没在滚" || bad "老行缺第六列：读作不知道，不是没在滚" "$out"

# 5d) 这一拍说没在构建，但上一拍缺那一列（不知道）：仍判不出，不急着说停滞。
run "$(row $((NOW - 900)) d08777ef 8c90ec25 22 6797)
$(row $((NOW - 60)) d08777ef 8c90ec25 22 6857 '<none>')"
[ "$rc" -eq 0 ] && ok "上一拍不知道在不在滚：不判停滞" || bad "上一拍不知道在不在滚：退出码 $rc" "$out"
has "verdict=not-judged" "$out" && ok "上一拍不知道在不在滚：判词是判不出" || bad "上一拍不知道在不在滚：判词是判不出" "$out"

# 5e) 上一拍**有**构建在飞（不是「读不出来」）：两拍不构成「没动」的证据，但原因要如实
#     写「在飞」，不能写成「读不出来」——那会把读者指向一个没坏的读数。2026-10-20 现网
#     实跑撞到过这句：数据是全的，写成「读不出来」等于让修的人去查生产者。
run "$(row $((NOW - 900)) d08777ef 8c90ec25 22 6797 '03b28325:SourceReady')
$(row $((NOW - 60)) d08777ef 8c90ec25 22 6857 '<none>')"
[ "$rc" -eq 0 ] && ok "上一拍有构建在飞：不判停滞" || bad "上一拍有构建在飞：退出码 $rc" "$out"
has "verdict=not-judged" "$out" && ok "上一拍有构建在飞：判不出" || bad "上一拍有构建在飞：判不出" "$out"
has "上一拍有构建在飞（03b28325:SourceReady）" "$out" && ok "上一拍有构建在飞：原因如实写在飞" || bad "上一拍有构建在飞：原因如实写在飞" "上一拍有构建在飞（…）" "$out"

# 5f) 「有构建在飞」没有期限，于是「一直在建、一次也没落地」逐拍读绿。2026-10-26 现网
#     实测：现网 rev 15:31Z 换过之后 3.4 小时没再换，落后 17→24 笔，其间在飞的版本换了
#     三代（8a671c8a6439:SourceReady、052492e665fa:Dispatched、16d8e1cd46c8:SourceReady→
#     Pushed），而这条判词每一拍都有构建在飞 ⇒ 每一拍 in-flight。判据要问结局：现网这一
#     版装上之后，有几个在飞的版本连 Dispatched 都没走到就被下一个 rev 顶掉。
run "$(row $((NOW - 12000)) d08777ef aaaa1111 17 12000 '<none>')
$(row $((NOW - 9000)) d08777ef aaaa1111 17 12000 '8a671c8a6439:SourceReady')
$(row $((NOW - 6000)) d08777ef aaaa1111 18 12000 '052492e665fa:Dispatched')
$(row $((NOW - 3000)) d08777ef aaaa1111 18 12000 '16d8e1cd46c8:SourceReady')
$(row $((NOW - 60)) d08777ef aaaa1111 24 12000 '16d8e1cd46c8:Pushed')"
[ "$rc" -eq 1 ] && ok "一直在建一次没落地：退出码 1（停滞）" || bad "一直在建一次没落地：退出码 $rc" "$out"
has "verdict=stalled" "$out" && ok "一直在建一次没落地：判词是停滞不是 in-flight" || bad "一直在建一次没落地：判词是停滞不是 in-flight" "$out"
has "8a671c8a6439" "$out" && ok "一直在建一次没落地：点名被顶掉的第一个版本" || bad "一直在建一次没落地：点名被顶掉的第一个版本" "$out"
has "16d8e1cd46c8" "$out" && ok "一直在建一次没落地：点名被顶掉的第二个版本" || bad "一直在建一次没落地：点名被顶掉的第二个版本" "$out"
has "052492e665fa" "$out" && bad "一直在建一次没落地：把派出去滚过的版本也算成了被顶掉" "$out" || ok "一直在建一次没落地：派出去滚过的不算被顶掉"

# 5g) 只被顶掉一个：主线在构建期间往前走一次是正常的，不判停滞（上限取 1 的道理）。
run "$(row $((NOW - 3000)) d08777ef aaaa1111 18 12000 '16d8e1cd46c8:SourceReady')
$(row $((NOW - 60)) d08777ef aaaa1111 24 12000 '16d8e1cd46c8:Pushed')"
[ "$rc" -eq 0 ] && ok "只被顶掉一个：不判停滞" || bad "只被顶掉一个：退出码 $rc" "$out"
has "verdict=in-flight" "$out" && ok "只被顶掉一个：判词是在飞" || bad "只被顶掉一个：判词是在飞" "$out"

# 5h) 窗口从现网这一版装上那一刻开始算：它之前被顶掉的构建不算这一版的账。
run "$(row $((NOW - 3600)) eeeeeeee aaaa1111 30 12000 'aaaa1111:SourceReady')
$(row $((NOW - 2700)) eeeeeeee aaaa1111 30 12000 'aaaa1111:Pushed')
$(row $((NOW - 1800)) d08777ef aaaa1111 20 1800 '<none>')
$(row $((NOW - 60)) d08777ef aaaa1111 24 1800 'bbbb2222:Pushed')"
[ "$rc" -eq 0 ] && ok "窗口从装上那一刻起算：不判停滞" || bad "窗口从装上那一刻起算：退出码 $rc" "$out"
has "verdict=in-flight" "$out" && ok "窗口从装上那一刻起算：判词是在飞" || bad "窗口从装上那一刻起算：判词是在飞" "$out"

# 6) 读数停了：值还写着落后 5 笔，但最后一行是两小时前的——旧值不是新鲜值。
run "$(row $((NOW - 7200)) d08777ef 8c90ec25 5 7200)"
[ "$rc" -eq 1 ] && ok "读数停了：退出码 1（不判绿）" || bad "读数停了：退出码 $rc" "$out"
has "读数停了" "$out" && ok "读数停了：判词点名停了" || bad "读数停了：判词点名停了" "$out"

# 7) 静默优先于一切：即使上一拍是 0，停了也判停滞而不是健康。
run "$(row $((NOW - 7200)) d08777ef 8c90ec25 0 7200)"
[ "$rc" -eq 1 ] && ok "齐平但停了：仍判 1" || bad "齐平但停了：退出码 $rc" "$out"

# 8) 静默线正好是两倍拍距：等于不算停（用的是严格大于）。
run "$(row $((NOW - 1800)) d08777ef 8c90ec25 0 1800)"
[ "$rc" -eq 0 ] && ok "正好两倍拍距：不算停" || bad "正好两倍拍距：退出码 $rc" "$out"

# 9) 判不了的原文：原样带进判词，不折算成 0。
run "$(row $((NOW - 60)) d08777ef 8c90ec25 '<not-read>' 60)"
[ "$rc" -eq 3 ] && ok "没连集群：退出码 3" || bad "没连集群：退出码 $rc" "$out"
has "落后笔数这一格不是数" "$out" && ok "没连集群：判词点名" || bad "没连集群：判词点名" "$out"
has "<not-read>" "$out" && ok "没连集群：原文带进判词" || bad "没连集群：原文带进判词" "$out"

run "$(row $((NOW - 60)) d08777ef 8c90ec25 '<unjudgeable> (git 数不出来：a..b)' 60)"
[ "$rc" -eq 3 ] && ok "git 数不出来：退出码 3" || bad "git 数不出来：退出码 $rc" "$out"
has "git 数不出来" "$out" && ok "git 数不出来：原因原文在" || bad "git 数不出来：原因原文在" "$out"

run "$(row $((NOW - 60)) '<unknown>' '<unknown>' '<reading-failed rc=3>' '<unknown>')"
[ "$rc" -eq 3 ] && ok "读数脚本失败：退出码 3" || bad "读数脚本失败：退出码 $rc" "$out"
has "rc=3" "$out" && ok "读数脚本失败：rc 在判词里" || bad "读数脚本失败：rc 在判词里" "$out"

# 10) 只有一拍落后：可能正在滚，可能刚停，判不出就不许说停滞。
run "$(row $((NOW - 60)) d08777ef 8c90ec25 22 60)"
[ "$rc" -eq 0 ] && ok "单拍落后：不判停滞" || bad "单拍落后：退出码 $rc" "$out"
has "只有一拍" "$out" && ok "单拍落后：判词说判不出" || bad "单拍落后：判词说判不出" "$out"
has "verdict=not-judged" "$out" && ok "单拍落后：判词是不知道，不是健康" || bad "单拍落后：判词是不知道，不是健康" "$out"

# 11) 列数不对：判不了，不猜。
run "$(printf '%s\t%s\t%s\n' "$((NOW - 60))" d08777ef 8c90ec25)"
[ "$rc" -eq 3 ] && ok "列数不对：退出码 3" || bad "列数不对：退出码 $rc" "$out"
has "不是五列" "$out" && ok "列数不对：判词点名" || bad "列数不对：判词点名" "$out"

# 12) 时刻在未来：时钟对不上，判不了，不拿它算 negativo 的年龄。
run "$(row $((NOW + 600)) d08777ef 8c90ec25 0 0)"
[ "$rc" -eq 3 ] && ok "时刻在未来：退出码 3" || bad "时刻在未来：退出码 $rc" "$out"

# 13) 发布出去的那三格：判词原来只有 journal 与退出码，统一端口那一拍什么都看不到。
runp() { # 与 run 同形，但走 --prometheus
    tsv="$(mktemp)"
    rm -f "$tsv"
    [ -n "$1" ] && printf '%s\n' "$1" >"$tsv"
    out="$(COGNEVA_MAINLINE_BEHIND_TSV="$tsv" COGNEVA_NOW="$NOW" \
           timeout 30 bash "$VERDICT" --prometheus 2>&1)"
    rc=$?
    rm -f "$tsv"
}

runp "$(row $((NOW - 900)) d08777ef592f 8c90ec25 22 120 '<none>')"$'\n'"$(row $((NOW - 60)) d08777ef592f 531d71e50023 31 9840 '<none>')"
[ "$rc" -eq 1 ] && ok "prom：停滞退出码仍是 1" || bad "prom：退出码 $rc" "$out"
has "cogneva_mainline_behind_verdict_judged 1" "$out" && ok "prom：judged 1" || bad "prom：judged 1" "$out"
has "cogneva_mainline_behind_verdict_stalled 1" "$out" && ok "prom：stalled 1" || bad "prom：stalled 1" "$out"
has 'cogneva_mainline_behind_verdict_state{state="stalled"} 1' "$out" && ok "prom：state=stalled" || bad "prom：state=stalled" "$out"
has "verdict=" "$out" && bad "prom：正文里混进了 key=value 行" "$out" || ok "prom：正文里没有 key=value 行"

# 14) `not-judged` 是「还不知道」，不许用 stalled 0 说成「没停滞」：stalled 与 state 缺席。
runp "$(row $((NOW - 900)) d08777ef592f 8c90ec25 22 120 '03b28325:SourceReady')"$'\n'"$(row $((NOW - 60)) d08777ef592f 531d71e50023 31 9840 '<none>')"
[ "$rc" -eq 0 ] && ok "prom：判不出时退出码仍是 0" || bad "prom：退出码 $rc" "$out"
has "cogneva_mainline_behind_verdict_judged 0" "$out" && ok "prom：judged 0" || bad "prom：judged 0" "$out"
has "cogneva_mainline_behind_verdict_stalled" "$out" && bad "prom：判不出时印了 stalled 这一格" "$out" || ok "prom：判不出时 stalled 缺席"
has 'cogneva_mainline_behind_verdict_state{' "$out" && bad "prom：判不出时印了 state 这一格" "$out" || ok "prom：判不出时 state 缺席"

# 15) 判不了（文件不在）：一条序列都不印，退出码 3 交给聚合器记 unreadable。
runp ""
[ "$rc" -eq 3 ] && ok "prom：读不到时退出码 3" || bad "prom：退出码 $rc" "$out"
has "cogneva_mainline_behind_verdict" "$out" && bad "prom：读不到时印了序列" "$out" || ok "prom：读不到时一条序列都不印"

# 16) 现网即 tip：判定为健康，stalled 是 0——这一格有值，因为真的判了。
runp "$(row $((NOW - 60)) 531d71e5 531d71e5 0 0 '<none>')"
[ "$rc" -eq 0 ] && ok "prom：健康退出码 0" || bad "prom：退出码 $rc" "$out"
has "cogneva_mainline_behind_verdict_stalled 0" "$out" && ok "prom：健康时 stalled 0" || bad "prom：健康时 stalled 0" "$out"
has 'cogneva_mainline_behind_verdict_state{state="healthy"} 1' "$out" && ok "prom：state=healthy" || bad "prom：state=healthy" "$out"

# 17) 不认识的参数：用法退 2，不去读文件、不给一个看起来正常的判词。
out="$(timeout 30 bash "$VERDICT" --serve 2>&1)"; rc=$?
[ "$rc" -eq 2 ] && ok "未知参数：退出码 2" || bad "未知参数：退出码 $rc" "$out"

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
