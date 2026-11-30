#!/usr/bin/env bash
# principle: feedback_an_account_no_lawful_action_can_clear_reads_the_same_as_a_stall
# 夹具：clippy 判词那五格读数。
#
# 钉住的是四种状态不许互相冒充：
#   - 文件不在 ⇒ present=0 且红，不许读成「不欠账」；
#   - 部分跑绿 ⇒ 只进 scope="selected"，不许把全量那一格填上；
#   - 欠账 ⇒ pending_revs 数得出，红；
#   - 坏行 ⇒ 只计 unparsable，不许把那几行以外的好读数清零。
#
# 注：本文件在 scripts/host/，不在提交门的 must-green 面，门是「改这份读数的人跑它」。
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
READING="$HERE/cogneva-clippy-verdict-reading.sh"

pass=0; fail=0
ok()  { pass=$((pass + 1)); printf 'ok    - %s\n' "$1"; }
bad() { fail=$((fail + 1)); printf 'FAIL- %s\n' "$1"; [ -n "${2:-}" ] && printf '        期望 %s\n' "$2"; [ -n "${3:-}" ] && printf '        实得 %s\n' "$3"; }
has() { case "$2" in *"$1"*) return 0 ;; *) return 1 ;; esac; }

tmp="$(mktemp -d)" || exit 1
trap 'rm -rf "$tmp"' EXIT
log="$tmp/clippy-verdict.jsonl"

run() { out="$(COGNEVA_CLIPPY_VERDICT_FILE="$log" bash "$READING" "$@" 2>&1)"; rc=$?; }

line() { # $1=rev $2=verdict $3=at [$4=checked] [$5=total]
    if [ "$#" -ge 5 ]; then
        crates="$(python3 -c 'import json,sys; print(json.dumps(["c%d" % i for i in range(int(sys.argv[1]))]))' "$4")"
        printf '{"rev":"%s","verdict":"%s","written_at":%s,"crates":%s,"workspace_crates":%s}\n' \
            "$1" "$2" "$3" "$crates" "$5"
    else
        printf '{"rev":"%s","verdict":"%s","written_at":%s}\n' "$1" "$2" "$3"
    fi
}

# 1) 文件不在：present=0，且红——没有读数不等于没有欠账。
rm -f "$log"
run
[ "$rc" -eq 1 ] && ok "文件不在：退出码 1" || bad "文件不在：退出码 $rc" "1" "$rc"
has "present=0" "$out" && ok "文件不在：present=0" || bad "文件不在：present=0" "present=0" "$out"
has "pending_revs=absent" "$out" && ok "文件不在：欠账那一格缺席，不印 0" || bad "文件不在：欠账缺席" "pending_revs=absent" "$out"
has "observed_timestamp_seconds=absent" "$out" && ok "文件不在：观测时刻缺席，不印 0（0 会被读成 1970 年写过一次）" || bad "文件不在：观测缺席" "absent" "$out"

# 1b) 文件在、但一行都没有：与「文件不在」不同形——present=1、其余缺席、且红。
: >"$log"
run
[ "$rc" -eq 1 ] && ok "空文件：退出码 1（不是绿）" || bad "空文件：退出码 $rc" "1" "$rc"
has "present=1" "$out" && ok "空文件：present=1" || bad "空文件：present=1" "present=1" "$out"
has "pending_revs=absent" "$out" && ok "空文件：欠账缺席，不冒充「都结清了」" || bad "空文件：欠账缺席" "absent" "$out"

# 1c) 文件在、但全是坏行：坏行数得出来，判词那几格仍然缺席。
printf '{not json\n{"rev":"r1","verdict":"maybe","written_at":1}\n' >"$log"
run
has "present=1" "$out" && ok "全坏行：present=1" || bad "全坏行：present=1" "present=1" "$out"
has "unparsable_lines=2" "$out" && ok "全坏行：数出 2 行" || bad "全坏行：数出 2 行" "2" "$out"
has "observed_timestamp_seconds=absent" "$out" && ok "全坏行：观测时刻仍缺席" || bad "全坏行：观测缺席" "absent" "$out"

# 2) 全量绿：唯一一种绿。
{ line r1 green 100 3 3; } >"$log"
run
[ "$rc" -eq 0 ] && ok "全量绿：退出码 0" || bad "全量绿：退出码 $rc" "0" "$rc"
has "present=1" "$out" && ok "全量绿：present=1" || bad "全量绿：present=1" "present=1" "$out"
has "pending_revs=0" "$out" && ok "全量绿：不欠账" || bad "全量绿：不欠账" "pending_revs=0" "$out"
has "last_green_all_timestamp_seconds=100" "$out" && ok "全量绿：填的是 all 那一格" || bad "全量绿：填 all 那一格" "last_green_all=100" "$out"
has "last_green_selected_timestamp_seconds=absent" "$out" && ok "全量绿：selected 那一格缺席，没被顺手填上 0" || bad "全量绿：selected 缺席" "selected=absent" "$out"

# 3) 部分跑绿：只能进 selected。把部分读成全量，会把从没全量验证过的主线说成绿的。
{ line r1 green 100 1 3; } >"$log"
run
[ "$rc" -eq 0 ] && ok "部分跑绿：不欠账" || bad "部分跑绿：退出码 $rc" "0" "$rc"
has "last_green_all_timestamp_seconds=absent" "$out" && ok "部分跑绿：all 那一格缺席，没被当成绿过" || bad "部分跑绿：all 缺席" "all=absent" "$out"
has "last_green_selected_timestamp_seconds=100" "$out" && ok "部分跑绿：记在 selected" || bad "部分跑绿：记在 selected" "selected=100" "$out"

# 4) 没报工作区大小：读作 selected，不读作全量。
{ line r1 green 100; } >"$log"
run
has "last_green_all_timestamp_seconds=absent" "$out" && ok "没报总量：all 缺席" || bad "没报总量：all 缺席" "all=absent" "$out"
has "last_green_selected_timestamp_seconds=100" "$out" && ok "没报总量：selected 有值" || bad "没报总量：selected 有值" "selected=100" "$out"

# 4b) 账上有行、但一次绿都没有：两格 green 都缺席，不印 0。
#     2026-10-20 写侧的第一行真数据就是 `pending`，读侧当时印的是
#     `last_green_all_timestamp_seconds=0`，面板拿 `time() - 0` 会算出五十六年的间隔——
#     「还没绿过」被读成「1970 年绿过」。这条断言是那一幕的墓碑。
{ line r1 pending 300 0 27; } >"$log"
run
has "pending_revs=1" "$out" && ok "只有待跑：欠 1 笔" || bad "只有待跑：欠 1 笔" "pending=1" "$out"
has "last_green_all_timestamp_seconds=absent" "$out" && ok "只有待跑：all 缺席，不印 0" || bad "只有待跑：all 缺席" "all=absent" "$out"
has "last_green_selected_timestamp_seconds=absent" "$out" && ok "只有待跑：selected 缺席，不印 0" || bad "只有待跑：selected 缺席" "selected=absent" "$out"
case "$out" in *"last_green_all_timestamp_seconds=0"*) bad "只有待跑：0 不许出现（会被读成 1970）" "absent" "$out" ;; *) ok "只有待跑：没有把 0 印出来" ;; esac

# 5) 最新一笔绿之后才有红与待跑：两笔都还欠着（红在过去之后，没有更晚的绿接过去）。
{ line r1 green 100 3 3; line r2 red 200 3 3; line r3 pending 300 0 3; } >"$log"
run
[ "$rc" -eq 1 ] && ok "红+待跑：退出码 1" || bad "红+待跑：退出码 $rc" "1" "$rc"
has "pending_revs=2" "$out" && ok "红+待跑：欠 2 笔" || bad "红+待跑：欠 2 笔" "pending_revs=2" "$out"
has "last_green_all_timestamp_seconds=100" "$out" && ok "红+待跑：上次全量绿留在 100" || bad "红+待跑：上次全量绿 100" "all=100" "$out"
has "observed_timestamp_seconds=300" "$out" && ok "红+待跑：观测时刻取最新一行" || bad "红+待跑：观测时刻 300" "observed=300" "$out"

# 6) 同一 rev 多行：最后一行说了算。
{ line r1 pending 100 0 3; line r1 red 200 3 3; } >"$log"
run
has "pending_revs=1" "$out" && ok "同一 rev 两行：以最后一行为准，只欠 1" || bad "同一 rev 两行：欠 1" "pending_revs=1" "$out"
has "observed_timestamp_seconds=200" "$out" && ok "同一 rev 两行：观测时刻跟着最新" || bad "同一 rev 两行：观测 200" "observed=200" "$out"

# 6c) 红的那一行要答「谁没编译过」。`crates` 那一列答不了：它列的是产出过构建产物的
#     那几个，实测一条 red 上写着五个 crate、五个全编译成功，错误全在没列出来的那一个里。
#     取**最新**那条红的失败名单，不是任何一条的。
printf '%s\n' \
    '{"rev":"r1","verdict":"red","written_at":100,"crates":["aa"],"workspace_crates":3,"failed_crates":["old"]}' \
    '{"rev":"r2","verdict":"red","written_at":200,"crates":["aa"],"workspace_crates":3,"failed_crates":["bb","cc"]}' \
    >"$log"
run
has "last_red_failed_crates=bb,cc" "$out" && ok "失败名单：取最新那条红的，点出两个" || bad "失败名单：最新那条" "bb,cc" "$out"
# 老行没有这一格：`absent` 说的是「那一行早于这一格」，不是「没人失败」。
printf '%s\n' \
    '{"rev":"r1","verdict":"red","written_at":100,"crates":["aa"],"workspace_crates":3}' >"$log"
run
has "last_red_failed_crates=absent" "$out" && ok "老行没有这一格：印缺席，不印 0 条" || bad "老行缺席" "absent" "$out"
# 量过且没人失败：空数组印成「-」，与上面那格的缺席分得开。
printf '%s\n' \
    '{"rev":"r1","verdict":"red","written_at":100,"crates":["aa"],"workspace_crates":3,"failed_crates":[]}' >"$log"
run
has "last_red_failed_crates=-" "$out" && ok "空名单：印「-」，与缺席分得开" || bad "空名单" "-" "$out"

# 6b) 红被更晚的一笔绿接过去：那是结了的旧账，不再欠。
#     红的判词不会自己变绿——生产者只重判 `pending` 的尾巴——所以把每一笔红都算成
#     欠账，这一格就永远回不到零，「没人判」与「判了，结论是红」在读数上再也分不开。
#     2026-10-21 实测正是这个形状：11 笔红留在账上，主线此后每笔都判绿，pending_revs
#     仍恒为 11，「三小时不归零」从 10-20 06:11 一直响。
{ line r1 red 100 3 3; line r2 green 200 3 3; } >"$log"
run
[ "$rc" -eq 0 ] && ok "红被绿接过去：退出码 0" || bad "红被绿接过去：退出码 $rc" "0" "$rc"
has "pending_revs=0" "$out" && ok "红被绿接过去：不欠账" || bad "红被绿接过去：不欠账" "pending_revs=0" "$out"
# 但红不能因此从读数里消失：它发生过，读数面要留得住。
has "red_revs=1" "$out" && ok "红被绿接过去：红仍被数出来" || bad "红仍被数出来" "red_revs=1" "$out"
has "red_superseded=1" "$out" && ok "红被绿接过去：标成已被接过去" || bad "标成已被接过去" "red_superseded=1" "$out"
# 反向对照：同一份账，只把红挪到绿之后，就要重新欠着——否则上面那条断言只是«红永不欠»。
{ line r1 green 100 3 3; line r2 red 200 3 3; } >"$log"
run
[ "$rc" -eq 1 ] && ok "红在最新绿之后：仍欠，退出码 1" || bad "红在最新绿之后：退出码 $rc" "1" "$rc"
has "red_superseded=0" "$out" && ok "红在最新绿之后：不算被接过去" || bad "红在最新绿之后：superseded=0" "red_superseded=0" "$out"

# 7) 坏行：只计数，不清零。
{ line r1 green 100 3 3; printf '{not json\n'; printf '{"rev":"r2","verdict":"maybe","written_at":200}\n'; } >"$log"
run
has "unparsable_lines=2" "$out" && ok "坏行：数出 2 行" || bad "坏行：数出 2 行" "unparsable=2" "$out"
has "last_green_all_timestamp_seconds=100" "$out" && ok "坏行：好读数没有被清零" || bad "坏行：好读数还在" "all=100" "$out"

# 8) 空行是正常的结尾，不是损坏。
{ line r1 green 100 3 3; printf '\n\n'; } >"$log"
run
has "unparsable_lines=0" "$out" && ok "空行：不计入损坏" || bad "空行：不计入损坏" "unparsable=0" "$out"

# 8b) 判词是按哪把尺子量的：印最近一行记的那个版本。
#     判词只说绿/红，不说按哪个 linter 版本判断。宿主与 CI 的版本不同时，同一笔可以
#     一绿一红，而两本账都自称有读数——印出尺子，分歧才是一句可核对的话。
{
    printf '{"rev":"r1","verdict":"green","written_at":100,"crates":["c0"],"workspace_crates":1,"toolchain":"1.99.0"}\n'
    printf '{"rev":"r2","verdict":"green","written_at":200,"crates":["c0"],"workspace_crates":1,"toolchain":"1.100.0"}\n'
} >"$log"
run
has "last_toolchain=1.100.0" "$out" && ok "尺子：取最近一行记的那个版本" || bad "尺子：取最近一行的版本" "last_toolchain=1.100.0" "$out"
# 加这个字段之前写的行没有它：说 unrecorded（那时没记），不印空、也不替它猜一个。
{ line r1 green 100 3 3; } >"$log"
run
has "last_toolchain=unrecorded" "$out" && ok "尺子：老行说没记过，不替它猜" || bad "尺子：老行要 unrecorded" "last_toolchain=unrecorded" "$out"

# 9) --prometheus：形状要能被抓取，两个 scope 各一条。
{ line r1 green 100 3 3; } >"$log"
run --prometheus
has 'cogneva_clippy_last_green_timestamp_seconds{scope="all"} 100' "$out" && ok "--prometheus：all 那条带 scope 标签" || bad "--prometheus：all 带 scope" 'scope="all" 100' "$out"
case "$out" in *'scope="selected"'*) bad "--prometheus：没绿过的 scope 不该有序列（0 会被算成 1970）" "不印" "$out" ;; *) ok "--prometheus：没绿过的 scope 一条都不印" ;; esac
has '# TYPE cogneva_clippy_pending_revs gauge' "$out" && ok "--prometheus：带 TYPE" || bad "--prometheus：带 TYPE" '# TYPE … gauge' "$out"

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
