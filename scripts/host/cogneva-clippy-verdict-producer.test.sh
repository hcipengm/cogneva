#!/usr/bin/env bash
# principle: feedback_two_sides_of_a_ratio_must_count_the_same_population
# principle: feedback_a_table_with_a_reader_and_no_writer_publishes_a_stable_zero
# 验 `cogneva-clippy-verdict-producer.sh` 的四条口径：
#   - 先写 pending 再跑：跑到一半死掉留下的是「欠一次跑」，不是一个空档；
#   - 只测新落地的：账上最后一笔录过了就 `nothing_new`，不重跑整条历史；
#   - 没测成留 pending 并退 1，不许记一个「查了 0 个 crate 的绿」；
#   - `workspace_crates` 报的是真查过的：artifact 少于 workspace 成员就是 selected；
#   - target 目录指到仓库自己的 `target/` 就拒人：fresh 论证只对专用目录成立。
#
# 为什么注入 cargo：这份脚本判的是「跑没跑成、记什么」，输入就是 clippy 的 JSONL 与退出码。
# 桩只替掉**从哪儿拿判词**，不替掉任何一条记账规则。真跑一次全量 clippy 要几分钟，而且
# 判词会随主线变，那样的测试红不红取决于今天的主线。
set -uo pipefail
# 夹具里的仓库是这一份测试自己的，索引也得是。外层（提交门）会把
# GIT_INDEX_FILE／COGNEVA_COMMIT_INDEX 导出给整棵子进程，不摘掉的话下面每一次
# `git add`／`git commit` 都写进别人正在判的那一笔。
unset GIT_INDEX_FILE COGNEVA_COMMIT_INDEX
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
script="$here/cogneva-clippy-verdict-producer.sh"
reading="$here/cogneva-clippy-verdict-reading.sh"

pass=0
fail=0
ok() { printf 'ok    %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL  %s\n' "$1" >&2; fail=$((fail + 1)); }
assert_has() { # 输出, 子串, 名字
    # here-string，不用管道：`grep -q` 命中即退出，写端拿 SIGPIPE，pipefail 把整条
    # 管道判成 141，于是命中也会读成失败；正文超过 64K 时必现。
    if grep -qF -- "$2" <<<"$1"; then ok "$3"; else
        bad "$3（要有「$2」）"
        printf '%s\n' "$1" | sed 's/^/        /' >&2
    fi
}
assert_rc() { if [ "$1" -eq "$2" ]; then ok "$3"; else bad "$3（要退 $2，实际 $1）"; fi; }
assert_eq() { if [ "$1" = "$2" ]; then ok "$3"; else bad "$3（要「$2」，实际「$1」）"; fi; }
# 「这一格写的是一次真实时刻」不能断言成某个具体数字：读侧印的是墙钟秒，期望值一旦
# 被钉成当时那一段的前缀（`=1792`），时钟走出那一段的那一天它就红——红的那天与判据
# 无关，而且一红就同时挡住所有会话的提交门。判形状：非零的数字。
assert_epoch() { # 输出, 字段名, 名字
    local v
    v=$(printf '%s\n' "$1" | sed -n "s/^$2=//p")
    if [[ "$v" =~ ^[0-9]+(\.[0-9]+)?$ ]] && [[ ! "$v" =~ ^0(\.0+)?$ ]]; then
        ok "$3"
    else
        bad "$3（$2 要是一次时刻，实际「$v」）"
        printf '%s\n' "$1" | sed 's/^/        /' >&2
    fi
}

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

# --- 桩：一个 cargo，两个子命令 --------------------------------------------
fake="$tmp/bin"
mkdir -p "$fake"
cat >"$fake/cargo" <<'SH'
#!/usr/bin/env bash
case "${1:-}" in
    metadata)
        if [ -n "${FAKE_META:-}" ]; then
            printf '%s\n' "$FAKE_META"
        else
            printf '{"packages":[{"name":"aa"},{"name":"bb"}]}\n'
        fi
        exit 0
        ;;
    clippy)
        # 量这一笔时用的是哪把尺子：生产者应当把被测量那棵树里钉的版本交给 rustup。
        [ -n "${FAKE_RULER:-}" ] && printf '%s\n' "${RUSTUP_TOOLCHAIN:-<unset>}" >"$FAKE_RULER"
        [ -n "${FAKE_ARTIFACTS:-}" ] && cat -- "$FAKE_ARTIFACTS"
        exit "${FAKE_RC:-0}"
        ;;
esac
exit 0
SH
chmod +x "$fake/cargo"

# 一个只做转发、不加锁的包装：构建闸不是这份脚本要测的东西。
cat >"$tmp/wrapper.sh" <<'SH'
#!/usr/bin/env bash
exec "$@"
SH

# 只回答「这个 toolchain 版本在不在」：生产者问它是为了不把一个「版本没装」的失败
# 读成「clippy 报了 warning」。
cat >"$fake/rustup" <<'SH'
#!/usr/bin/env bash
[ "${FAKE_RUSTUP_OK:-1}" = 1 ] || exit 1
exit 0
SH
chmod +x "$fake/rustup"

artifacts_all="$tmp/all.jsonl"
printf '%s\n' \
    '{"reason":"compiler-artifact","package_id":"aa 0.1.0 (path+file:///w/aa)"}' \
    '{"reason":"compiler-artifact","package_id":"bb 0.1.0 (path+file:///w/bb)"}' >"$artifacts_all"
artifacts_one="$tmp/one.jsonl"
printf '%s\n' '{"reason":"compiler-artifact","package_id":"aa 0.1.0 (path+file:///w/aa)"}' >"$artifacts_one"

# --- 夹具仓库：main 上两笔 --------------------------------------------------
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t
repo="$tmp/repo"
mkdir -p "$repo"
git -C "$repo" -c init.defaultBranch=main init -q
# 这一笔的树里钉着一个 linter 版本：生产者要用它量，而不是用宿主默认的那个。
mkdir -p "$repo/.github/workflows"
printf 'jobs:\n  clippy:\n    steps:\n      - uses: dtolnay/rust-toolchain@1.99.0\n' >"$repo/.github/workflows/ci.yml"
printf 'a\n' >"$repo/f"
git -C "$repo" add f .github && git -C "$repo" commit -qm one && first="$(git -C "$repo" rev-parse HEAD)"

ledger="$tmp/verdicts/clippy-verdict.jsonl"
mkdir -p "$(dirname "$ledger")"

run() { # 其余环境由调用方给
    COGNEVA_CLIPPY_REPO="$repo" \
        COGNEVA_CLIPPY_VERDICT_FILE="$ledger" \
        COGNEVA_CLIPPY_CARGO="$fake/cargo" \
        COGNEVA_CLIPPY_RUSTUP="$fake/rustup" \
        COGNEVA_CLIPPY_BUILD_WRAPPER="$tmp/wrapper.sh" \
        COGNEVA_CLIPPY_TARGET_DIR="$tmp/target" \
        "$@" bash "$script" --once 2>&1
}

lines() { grep -c . "$ledger" 2>/dev/null || echo 0; }
last_field() { python3 - "${2:-$ledger}" "$1" <<'PY'
import json, sys
rows = []
for raw in open(sys.argv[1], encoding="utf-8"):
    raw = raw.strip()
    if raw:
        rows.append(json.loads(raw))
print(rows[-1].get(sys.argv[2], ""))
PY
}

# --- 1. 第一趟：账是空的，只测 tip，先 pending 后判词 -----------------------
ruler="$tmp/ruler.txt"
out=$(run env FAKE_RC=0 FAKE_ARTIFACTS="$artifacts_all" FAKE_RULER="$ruler")
rc=$?
assert_has "$out" "history=first-run" "首趟：说出来历史没被覆盖"
assert_has "$out" "measured_rev=$first" "首趟：测的是当前 tip"
assert_rc "$rc" 0 "首趟：退 0"
assert_eq "$(lines)" 2 "首趟：pending 与判词各一行"
assert_eq "$(last_field verdict)" green "首趟：最后一行的判词是 green"
assert_eq "$(last_field workspace_crates)" 2 "首趟：workspace_crates 是 metadata 的数"
# 尺子从被测量那棵树里读：CI 钉 1.99.0，宿主这里也得按 1.99.0 量，否则同一笔在两本
# 账上可以一绿一红，而账上看不出为什么。
assert_eq "$(cat "$ruler")" 1.99.0 "首趟：clippy 是在 workflow 钉的那个版本下跑的"
assert_eq "$(last_field toolchain)" 1.99.0 "首趟：判词里记着量它的那把尺子"
assert_has "$out" "toolchain=1.99.0" "首趟：摘要里也印着尺子"

# 读侧能把它读成 present=1 且不欠账——写侧与读侧的字段是对得上的。
kvv="$(COGNEVA_CLIPPY_VERDICT_FILE="$ledger" bash "$reading" 2>&1)"
assert_has "$kvv" "present=1" "读侧：账本读得到"
assert_has "$kvv" "pending_revs=0" "读侧：没有欠账"

# --- 2. 没有新提交：什么都不写 ---------------------------------------------
before="$(lines)"
out=$(run env FAKE_RC=0 FAKE_ARTIFACTS="$artifacts_all")
rc=$?
assert_has "$out" "nothing_new=1" "没有新提交：说 nothing_new"
assert_rc "$rc" 0 "没有新提交：退 0"
assert_eq "$(lines)" "$before" "没有新提交：账本没有多行"

# --- 3. 只测新落地的那一笔 --------------------------------------------------
# 账上的时刻是整秒，两趟落在同一秒里「谁更新」就没有答案；隔一秒再跑，这一条才测的是
# 判据，不是时钟分辨率。
sleep 1
printf 'b\n' >"$repo/f"
git -C "$repo" add f && git -C "$repo" commit -qm two && second="$(git -C "$repo" rev-parse HEAD)"
out=$(run env FAKE_RC=0 FAKE_ARTIFACTS="$artifacts_one")
assert_has "$out" "measured_rev=$second" "新提交：测的是新的那一笔"
assert_eq "$(last_field rev)" "$second" "新提交：账上最后一行是它"
assert_eq "$(last_field workspace_crates)" 2 "部分跑：workspace_crates 仍是全量"
assert_eq "$(python3 -c 'import json,sys; print(len(json.loads(sys.argv[1]).get("crates",[])))' "$(tail -1 "$ledger")")" 1 "部分跑：crates 只列真查过的"

# 读侧按「部分跑不算全量」把它读成 selected，不冒充全量绿。
kvv="$(COGNEVA_CLIPPY_VERDICT_FILE="$ledger" bash "$reading" 2>&1)"
# 这一笔只查了一个 crate，读侧要把它记成 selected：全量绿那一格不能被它刷新。
assert_epoch "$kvv" last_green_selected_timestamp_seconds "读侧：它进了 selected 那一格"
assert_has "$kvv" "pending_revs=0" "读侧：它不算欠账（绿了，只是不全）"
sel="$(printf '%s\n' "$kvv" | sed -n 's/^last_green_selected_timestamp_seconds=//p')"
all="$(printf '%s\n' "$kvv" | sed -n 's/^last_green_all_timestamp_seconds=//p')"
if awk -v s="$sel" -v a="$all" 'BEGIN { exit !(s + 0 > a + 0) }'; then
    ok "读侧：部分绿比全量绿更新，两格没有混成一条"
else
    bad "读侧：selected 应该比 all 新（实际 selected=$sel all=$all）"
fi

# --- 4. 红：clippy 退非 0 就是 red -----------------------------------------
printf 'c\n' >"$repo/f"
git -C "$repo" add f && git -C "$repo" commit -qm three && third="$(git -C "$repo" rev-parse HEAD)"
out=$(run env FAKE_RC=101 FAKE_ARTIFACTS="$artifacts_all")
rc=$?
assert_rc "$rc" 0 "红：生产者照样退 0（红是读数，不是没跑成）"
assert_eq "$(last_field verdict)" red "红：判词是 red"
assert_eq "$(last_field rev)" "$third" "红：记在那一笔上"

# --- 5. 没测成：留 pending 并退 1 ------------------------------------------
printf 'd\n' >"$repo/f"
git -C "$repo" add f && git -C "$repo" commit -qm four && fourth="$(git -C "$repo" rev-parse HEAD)"
out=$(run env FAKE_RC=124 FAKE_ARTIFACTS="")
rc=$?
assert_rc "$rc" 1 "没测成：退 1"
assert_eq "$(last_field verdict)" pending "没测成：账上留 pending"
assert_eq "$(last_field rev)" "$fourth" "没测成：pending 记在那一笔上"
assert_has "$out" "unmeasurable=1" "没测成：数得出来"

# 下一趟会重测这一笔（pending 不算录过）。
out=$(run env FAKE_RC=0 FAKE_ARTIFACTS="$artifacts_all")
assert_has "$out" "measured_rev=$fourth" "重测：pending 的那一笔被重新排队"
assert_eq "$(last_field verdict)" green "重测：这次判成 green"

# --- 6. dry-run 一个字节都不写 ---------------------------------------------
printf 'e\n' >"$repo/f"
git -C "$repo" add f && git -C "$repo" commit -qm five
before="$(lines)"
out=$(COGNEVA_CLIPPY_REPO="$repo" COGNEVA_CLIPPY_VERDICT_FILE="$ledger" \
    COGNEVA_CLIPPY_CARGO="$fake/cargo" COGNEVA_CLIPPY_BUILD_WRAPPER="$tmp/wrapper.sh" \
    bash "$script" --dry-run 2>&1)
rc=$?
assert_has "$out" "clippy_verdict_producer=dry-run" "dry-run：说出来只演练"
assert_rc "$rc" 0 "dry-run：退 0"
assert_eq "$(lines)" "$before" "dry-run：账本没有多行"

# --- 6b. 依赖的 artifact 不算「查过的 crate」 --------------------------------
# artifact 里既有工作区 crate 也有每个依赖。只按 artifact 数，一次 `-p` 部分跑也会列出
# 几百个依赖、`checked >= workspace_crates` 恒真，读侧就把「只查了一个」读成「全量绿」。
printf 'f\n' >"$repo/f"
git -C "$repo" add f && git -C "$repo" commit -qm six && sixth="$(git -C "$repo" rev-parse HEAD)"
artifacts_dep="$tmp/dep.jsonl"
printf '%s\n' \
    '{"reason":"compiler-artifact","package_id":"aa 0.1.0 (path+file:///w/aa)"}' \
    '{"reason":"compiler-artifact","package_id":"serde 1.0.0 (registry+https://github.com/rust-lang/crates.io-index)"}' \
    '{"reason":"compiler-artifact","package_id":"tokio 1.0.0 (registry+https://github.com/rust-lang/crates.io-index)"}'  \
    '{"reason":"compiler-artifact","package_id":"path+file:///w/bb#0.1.0"}' \
    '{"reason":"compiler-artifact","package_id":"registry+https://github.com/rust-lang/crates.io-index#addr2line@0.24.2"}' >"$artifacts_dep"
all_before="$(COGNEVA_CLIPPY_VERDICT_FILE="$ledger" bash "$reading" 2>&1 |
    sed -n 's/^last_green_all_timestamp_seconds=//p')"
out=$(run env FAKE_RC=0 FAKE_ARTIFACTS="$artifacts_dep" \
    FAKE_META='{"packages":[{"name":"aa"},{"name":"bb"},{"name":"cc"}]}')
assert_eq "$(last_field crates | tr -d "[]\" ")" "'aa','bb'" "依赖被剔掉了：crates 只剩工作区成员（两种 id 形态都认）"
assert_eq "$(last_field workspace_crates)" 3 "workspace_crates 仍是 metadata 的数"
kvv="$(COGNEVA_CLIPPY_VERDICT_FILE="$ledger" bash "$reading" 2>&1)"
assert_epoch "$kvv" last_green_selected_timestamp_seconds "部分跑进 selected 那一格"
all_after="$(printf '%s\n' "$kvv" | sed -n 's/^last_green_all_timestamp_seconds=//p')"
# 这一格之前已经被「全量绿」写过值，所以不能断言它缺席；要断言的是**它没有跟着这一笔走**。
assert_eq "$all_after" "$all_before" "部分跑没有刷新全量绿那一格"

# --- 6c. metadata 读不出工作区成员：欠一次跑，不是 0/0 的全量绿 --------------
before="$(lines)"
printf 'g\n' >"$repo/f"
git -C "$repo" add f && git -C "$repo" commit -qm seven
out=$(run env FAKE_RC=0 FAKE_ARTIFACTS="$artifacts_all" FAKE_META='{"packages":[]}')
rc=$?
assert_rc "$rc" 1 "没有工作区成员：退 1"
assert_has "$out" "unmeasurable=1" "没有工作区成员：数得出来"
assert_eq "$(last_field verdict)" pending "没有工作区成员：记 pending，不记绿"
assert_eq "$(last_field workspace_crates)" 0 "没有工作区成员：0 如实写"

# --- 6d. 树里钉了哪些版本：读得到就用，读不到就如实记下来 --------------------
# 没钉：没有可对齐的尺子，就不给 rustup 指定版本（用宿主默认的），并把这件事写进判词。
# 记成默认版本号是不行的——那会让「宿主拿哪把尺子量的」看起来由这一笔决定。
printf 'jobs:\n  clippy:\n    steps:\n      - run: cargo clippy\n' >"$repo/.github/workflows/ci.yml"
git -C "$repo" add .github && git -C "$repo" commit -qm eight
out=$(run env FAKE_RC=0 FAKE_ARTIFACTS="$artifacts_all" FAKE_RULER="$ruler")
assert_eq "$(cat "$ruler")" "<unset>" "没钉版本：不指定版本，用宿主默认的"
assert_eq "$(last_field toolchain)" "unpinned:no-pin" "没钉版本：判词里照实说量的时候没有那把尺子"
assert_has "$out" "toolchain=unpinned:no-pin" "没钉版本：摘要里也照实印"

# 钉了两个不同版本：不知道该对齐哪一个，同样不猜，把两个都记下来。
printf 'jobs:\n  a:\n    steps:\n      - uses: dtolnay/rust-toolchain@1.98.0\n  b:\n    steps:\n      - uses: dtolnay/rust-toolchain@1.99.0\n' >"$repo/.github/workflows/ci.yml"
git -C "$repo" add .github && git -C "$repo" commit -qm nine
out=$(run env FAKE_RC=0 FAKE_ARTIFACTS="$artifacts_all" FAKE_RULER="$ruler")
assert_eq "$(cat "$ruler")" "<unset>" "两个版本：也不猜一个来跑"
assert_eq "$(last_field toolchain)" "ambiguous:1.98.0,1.99.0" "两个版本：两个都记下来"

# --- 6e. 钉了版本但宿主没装：退回默认，并把「没用上 CI 那把尺子」写进判词 ----
# 直接拿没装的版本去跑，cargo 会以非 0 退出，而判词把非 0 一律读成 red——那是「clippy
# 报了 warning」的假判词。宁可量得不同源并说出来，也不要量出一条假的红。
printf 'jobs:\n  clippy:\n    steps:\n      - uses: dtolnay/rust-toolchain@1.99.0\n' >"$repo/.github/workflows/ci.yml"
git -C "$repo" add .github && git -C "$repo" commit -qm ten
out=$(run env FAKE_RC=0 FAKE_ARTIFACTS="$artifacts_all" FAKE_RULER="$ruler" FAKE_RUSTUP_OK=0)
assert_eq "$(cat "$ruler")" "<unset>" "版本没装：不拿它去跑"
assert_eq "$(last_field verdict)" green "版本没装：仍按宿主默认量出判词"
assert_eq "$(last_field toolchain)" "unpinned:toolchain-missing(1.99.0)" "版本没装：判词说清用的是宿主默认"

# --- 6f. 落后一大截：只测最新 max_revs 笔，跳过的那几笔明说 ------------------
# 这本账答的是「主线**此刻**过不过 clippy」。按最早的往后爬，账会永远停在很久以前
# （实测 2026-10-28：账上最后一笔离主线 2395 笔，每趟 3 笔，而主线一周还有 700 笔）。
# 判据三处：跳过的条数说出来、最后一行是最新那笔、被跳过的那几笔一行都没写。
repo2="$tmp/repo2"
mkdir -p "$repo2"
git -C "$repo2" -c init.defaultBranch=main init -q
for i in 1 2 3 4 5 6 7 8 9; do
    printf '%s\n' "$i" >"$repo2/f"
    git -C "$repo2" add f && git -C "$repo2" commit -qm "c$i"
    printf -v "c$i" '%s' "$(git -C "$repo2" rev-parse HEAD)"
done
ledger2="$tmp/verdicts2/clippy-verdict.jsonl"
mkdir -p "$(dirname "$ledger2")"
printf '{"rev":"%s","verdict":"green","written_at":1,"crates":[],"workspace_crates":2}\n' \
    "$c1" >"$ledger2"
out=$(COGNEVA_CLIPPY_REPO="$repo2" COGNEVA_CLIPPY_VERDICT_FILE="$ledger2" \
    COGNEVA_CLIPPY_CARGO="$fake/cargo" COGNEVA_CLIPPY_RUSTUP="$fake/rustup" \
    COGNEVA_CLIPPY_BUILD_WRAPPER="$tmp/wrapper.sh" COGNEVA_CLIPPY_TARGET_DIR="$tmp/target2" \
    COGNEVA_CLIPPY_VERDICT_MAX=3 \
    bash "$script" --once 2>&1)
assert_has "$out" "skipped=5" "落后 8 笔、每趟 3 笔：跳过 5 笔并且说出来"
assert_eq "$(grep -c . "$ledger2")" 7 "只测最新 3 笔（1 笔旧行 + 3 次 pending + 3 条判词）"
assert_eq "$(last_field rev "$ledger2")" "$c9" "最后一行记的是最新那笔"
if grep -q "\"rev\": \"$c2\"" "$ledger2"; then
    bad "被跳过的那几笔不该有行（$c2 被写了）"
else
    ok "被跳过的那几笔一行都没写"
fi

# --- 6g. 红：点得出是哪个 crate 编不过，而不是只点产出过产物的那几个 ---------
# 只按 artifact 列，红行点的是「产出了构建产物的那几个」，恰恰不含真正失败的那个——
# 实测 4cd943ee 那一行 red 写着五个 crate，五个全编译成功，425 个错误全在第六个里。
artifacts_err="$tmp/err.jsonl"
printf '%s\n' \
    '{"reason":"compiler-artifact","package_id":"aa 0.1.0 (path+file:///w/aa)"}' \
    '{"reason":"compiler-message","package_id":"bb 0.1.0 (path+file:///w/bb)","message":{"level":"error","message":"no"}}' \
    '{"reason":"compiler-message","package_id":"bb 0.1.0 (path+file:///w/bb)","message":{"level":"warning","message":"meh"}}' \
    '{"reason":"compiler-message","package_id":"bb 0.1.0 (path+file:///w/bb)","message":{"level":"error","message":"no again"}}' \
    >"$artifacts_err"
printf 'h\n' >"$repo/f"
git -C "$repo" add f && git -C "$repo" commit -qm eleven
out=$(run env FAKE_RC=101 FAKE_ARTIFACTS="$artifacts_err")
assert_eq "$(last_field verdict)" red "红：判词是 red"
assert_eq "$(last_field crates | tr -d "[]\" ")" "'aa'" "产出过产物的那一列照旧只有 aa"
assert_eq "$(last_field failed_crates | tr -d "[]\" ")" "'bb'" "失败的那一列点出 bb（warning 不算，重复只留一个）"
assert_has "$out" "failed=bb" "摘要里也点出失败的是谁"
# 绿的那一笔写空数组，而不是不写这一格：读的人要能分清「量过、没人失败」与「这一行早于
# 这一格」。缺席与 0 的分别是这本账一直在守的那条线。
printf 'i\n' >"$repo/f"
git -C "$repo" add f && git -C "$repo" commit -qm twelve
out=$(run env FAKE_RC=0 FAKE_ARTIFACTS="$artifacts_all")
assert_eq "$(last_field verdict)" green "再量一笔：判词是 green"
assert_eq "$(last_field failed_crates)" "[]" "绿的那一笔把这一格写成空数组"

# --- 7. 读不到仓库退 3，不写空账 -------------------------------------------
out=$(COGNEVA_CLIPPY_REPO="$tmp/nope" COGNEVA_CLIPPY_VERDICT_FILE="$tmp/v3.jsonl" \
    bash "$script" --once 2>&1)
rc=$?
assert_rc "$rc" 3 "没有仓库：退 3"
if [ ! -e "$tmp/v3.jsonl" ]; then ok "没有仓库：不写空账"; else bad "没有仓库：不该写出账本来"; fi

# --- 8. target 目录指到仓库自己的 target/：退 3，不测 ----------------------
# fresh 论证的前提是「这个 target 只由本生产者写过」。仓库的 target/ 与集群构建共用，
# 那里的 fresh 可能是普通构建留下的——照它记 scope=all 就是把「没查过」报成全量绿。
before="$(lines)"
out=$(COGNEVA_CLIPPY_REPO="$repo" COGNEVA_CLIPPY_VERDICT_FILE="$ledger" \
    COGNEVA_CLIPPY_CARGO="$fake/cargo" COGNEVA_CLIPPY_BUILD_WRAPPER="$tmp/wrapper.sh" \
    COGNEVA_CLIPPY_TARGET_DIR="$repo/target" \
    bash "$script" --once 2>&1)
rc=$?
assert_rc "$rc" 3 "共享 target：退 3"
assert_has "$out" "inside the repository" "共享 target：说出来为什么拒"
assert_eq "$(lines)" "$before" "共享 target：一行都不写"
# 子目录同样拒：`$repo/target/xxx` 一样是那份共享目录。
COGNEVA_CLIPPY_REPO="$repo" COGNEVA_CLIPPY_VERDICT_FILE="$ledger" \
    COGNEVA_CLIPPY_CARGO="$fake/cargo" COGNEVA_CLIPPY_BUILD_WRAPPER="$tmp/wrapper.sh" \
    COGNEVA_CLIPPY_TARGET_DIR="$repo/target/clippy" \
    bash "$script" --once >/dev/null 2>&1
assert_rc "$?" 3 "共享 target 的子目录：也退 3"

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
