#!/usr/bin/env bash
# lane: static
# principle: feedback_a_branch_converges_into_the_trunk_only_after_its_content_is_proven_there
# check-branch-convergence.sh 的定向测试。
#
# 被测的是「一条非 trunk 分支在被删掉之前，它的内容已经在 trunk 上」。治的病是这一句
# 没有依据的话：`git branch -d` 自带「已合并」判据，可 `-D` 没有，而「已合并」在两种
# 情况下都为假——一种是分支上真有 trunk 没有的提交，另一种是提交不同但**补丁早就以另一种
# 写法落到 trunk 上**（2026-10-23 那 8 条里 3 条就是这一档：同一个修复被 rebase 或手抄
# 成另一笔 sha，直接 merge 会在三处冲突）。只判第一种，就会把第二种误报成「还不能删」，
# 于是这道门被人用 `-D` 绕过去——那正是它要防的动作。
#
# 格子：
#   1. 只有 trunk 的仓库 ⇒ 3：零条被判与「全部已收敛」在汇总行上同形；
#   2. 分支停在 trunk 的提交上（ahead=0）⇒ 0，汇总里 `branches=1`（防扫描面缩到零）；
#   3. 一条已收敛、一条有独立提交 ⇒ 1，只点名后者（逐条判，不是整体一个数）；
#   4. 有独立提交但补丁已在 trunk 上（cherry 全 `-`）⇒ 0：这是第二条腿，少了它会误报；
#   5. 不是 git 仓库 ⇒ 3，不是 0；
#   6. trunk 名字不存在 ⇒ 3，不是 0；
#   7. 远端：所有非 trunk 头都是 trunk 的祖先 ⇒ 0；
#   8. 远端：有一个头不是祖先、对象在本地 ⇒ 1；
#   9. 远端：头指向本地没有的对象 ⇒ 3（判不了 ≠ 合格）。
# red-case: 分支上有 trunk 没有的提交 / 补丁以另一种写法已落 trunk → 判不能删并点名
set -uo pipefail
# 夹具里的 git 只该动夹具的仓。外层递下来的 `GIT_DIR` / `GIT_WORK_TREE` /
# `GIT_INDEX_FILE`（提交落地器、提交钩子、快照都这么递）会让 `git -C <夹具>`
# 仍然写调用方的仓——`-C` 换的是工作树起点，不是仓。2026-11-07 实测：带上绝对
# `GIT_DIR` 跑这一份，`newrepo` 的 `config user.name t` 与 `config core.hooksPath
# /dev/null` 写进了调用方的仓（那正是共享 config 被改名、钩子被关掉的来源），
# 而 16 格判的也不是夹具。文件级清一次，下一格新加的调用同样受保护。
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_COMMON_DIR COGNEVA_COMMIT_INDEX

# 下面要 `git init` 好几个夹具仓库。手动在 pre-push 钩子里跑本脚本时，钩子的 git
# 会把 `GIT_DIR` 指向调用方那棵树，`git init --bare` 就落在那棵树上、把它翻成裸库。
# 夹具要的是自己的仓库，所以先摘掉这些定位变量——正常运行时它们本来也不该在。
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY \
      GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_COMMON_DIR GIT_NAMESPACE GIT_PREFIX

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
gate="${repo}/deploy/scripts/check-branch-convergence.sh"
[ -f "$gate" ] || { echo "FAIL: 被测脚本不在：$gate" >&2; exit 1; }

pass=0
fail=0
ok() { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL- %s\n' "$1" >&2; fail=$((fail + 1)); }
ck_rc() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1（期望退出码 $2，实得 $3）"; fi; }
ck_has() {
    if printf '%s\n' "$2" | grep -qF -- "$3"; then ok "$1"; else
        bad "$1（期望含 $3）"
        printf '%s\n' "$2" | sed 's/^/        实得: /' | head -12 >&2
    fi
}
ck_lacks() {
    if printf '%s\n' "$2" | grep -qF -- "$3"; then
        bad "$1（不该含 $3）"
        printf '%s\n' "$2" | sed 's/^/        实得: /' | head -12 >&2
    else ok "$1"; fi
}

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

newrepo() { # $1=目录：一个 main 上只有一笔 base 提交的仓库
    git init -q -b main "$1"
    git -C "$1" config user.name t
    git -C "$1" config user.email t@example.com
    git -C "$1" config commit.gpgsign false
    git -C "$1" config core.hooksPath /dev/null
    printf 'base\n' >"$1/base.txt"
    git -C "$1" add base.txt
    git -C "$1" commit -q -m base
}

add_commit() { # $1=目录 $2=文件名 $3=内容 $4=提交信息
    printf '%s\n' "$3" >"$1/$2"
    git -C "$1" add "$2"
    git -C "$1" commit -q -m "$4"
}

# ---- case 1: 只有 trunk，零条可判 ----
r="$work/only-trunk"; newrepo "$r"
out="$(bash "$gate" "$r" 2>&1)"; rc=$?
ck_rc "只有 trunk ⇒ 3，不是 0" 3 "$rc"
ck_has "零条与干净分开说" "$out" "judged nothing"

# ---- case 2: 分支停在 trunk 的提交上 ----
r="$work/behind"; newrepo "$r"
git -C "$r" branch old
out="$(bash "$gate" "$r" 2>&1)"; rc=$?
ck_rc "ahead=0 的分支算已收敛" 0 "$rc"
ck_has "汇总报出被判的条数" "$out" "branches=1 uncontained=0"
ck_has "逐条说它为什么合格" "$out" "ok    - old"

# ---- case 3: 一条已收敛、一条有独立提交 ----
r="$work/mixed"; newrepo "$r"
git -C "$r" branch old
git -C "$r" checkout -q -b feature
add_commit "$r" feature.txt 'feature' feature
git -C "$r" checkout -q main
out="$(bash "$gate" "$r" 2>&1)"; rc=$?
ck_rc "有独立提交的分支 ⇒ 红" 1 "$rc"
ck_has "判词点名那条分支" "$out" "RED   - feature"
ck_has "汇总数出错的那一条" "$out" "branches=2 uncontained=1"
ck_has "已收敛的那一条仍判合格" "$out" "ok    - old"
ck_has "修法点名 ours 合入" "$out" "-s ours feature"
ck_has "修法点名 -d 而不是 -D" "$out" "git branch -d feature"
ck_lacks "修法里不出现 -D（-D 没有零丢失判据）" "$out" "branch -D"

# ---- case 4: 有独立提交，但补丁已经在 trunk 上 ----
# trunk 必须先往前走一笔，否则 cherry-pick 打到原来的父提交上会重放出**同一个** sha，
# 分支就成了「ahead=0」，测不到第二条腿。
r="$work/rebased"; newrepo "$r"
git -C "$r" checkout -q -b feature
add_commit "$r" feature.txt 'feature' feature
git -C "$r" checkout -q main
add_commit "$r" other.txt 'other' other
git -C "$r" cherry-pick feature >/dev/null 2>&1
out="$(bash "$gate" "$r" 2>&1)"; rc=$?
ck_rc "补丁已在 trunk 上 ⇒ 合格（第二条腿）" 0 "$rc"
ck_has "它被判为合格而不是被判零条" "$out" "branches=1 uncontained=0"
ck_has "判词说出它比 trunk 多几笔却仍合格" "$out" "ahead=1 未上游补丁=0"

# ---- case 5: 不是 git 仓库 ----
mkdir -p "$work/plain"
out="$(bash "$gate" "$work/plain" 2>&1)"; rc=$?
ck_rc "不是 git 仓库 ⇒ 3，不是 0" 3 "$rc"
ck_has "读不动与干净分开说" "$out" "judged nothing"

# ---- case 6: trunk 名字不存在 ----
r="$work/no-trunk"; newrepo "$r"
git -C "$r" branch other
out="$(bash "$gate" "$r" --trunk nope 2>&1)"; rc=$?
ck_rc "trunk 不在 ⇒ 3，不是 0" 3 "$rc"
ck_has "说清是哪条分支不在" "$out" "nope"

# ---- case 7: 远端分支都是 trunk 的祖先 ----
git init -q --bare "$work/origin7.git"
r="$work/remote7"; newrepo "$r"
git -C "$r" remote add origin "$work/origin7.git"
git -C "$r" branch same
git -C "$r" push -q origin main same
out="$(bash "$gate" "$r" --remote origin 2>&1)"; rc=$?
ck_rc "远端的头都是祖先 ⇒ 合格" 0 "$rc"
ck_has "远端那一条也进了判据" "$out" "ok    - same@"
ck_has "汇总里本地与远端都数上了" "$out" "uncontained=0"

# ---- case 8: 远端有一个头不是祖先，对象在本地 ----
git init -q --bare -b main "$work/origin8.git"
seed="$work/seed8"; newrepo "$seed"
git -C "$seed" remote add origin "$work/origin8.git"
git -C "$seed" checkout -q -b ahead8
add_commit "$seed" ahead.txt 'ahead' ahead
git -C "$seed" checkout -q main
git -C "$seed" push -q origin main ahead8
r="$work/clone8"
git clone -q "$work/origin8.git" "$r"
out="$(bash "$gate" "$r" --remote origin 2>&1)"; rc=$?
ck_rc "远端的头不是祖先 ⇒ 红" 1 "$rc"
ck_has "判词点名远端分支" "$out" "RED   - ahead8@"

# ---- case 9: 远端有一个头指向本地没有的对象 ----
git init -q --bare -b main "$work/origin9.git"
seed="$work/seed9"; newrepo "$seed"
git -C "$seed" remote add origin "$work/origin9.git"
git -C "$seed" checkout -q -b ghost9
add_commit "$seed" ghost.txt 'ghost' ghost
git -C "$seed" checkout -q main
git -C "$seed" push -q origin main ghost9
r="$work/clone9"
# `--no-local`：本地路径克隆默认硬链整个对象库，连 ghost9 那些不可达对象也会跟过来，
# 那样这一格就退化成「对象在本地」而不是「判不了」。
git clone -q --no-local --single-branch --branch main "$work/origin9.git" "$r"
out="$(bash "$gate" "$r" --remote origin 2>&1)"; rc=$?
ck_rc "判不了的头 ⇒ 3，不是 0 也不是 1" 3 "$rc"
ck_has "判不了单独记一档" "$out" "UNKNOWN - ghost9@"
ck_has "汇总把判不了与不合格分开数" "$out" "unknown=1"

# ---- case 10: --single 下只有 trunk ⇒ 0（零条在这一档是答案，不是判不了）----
r="$work/single-clean"; newrepo "$r"
out="$(bash "$gate" "$r" --single 2>&1)"; rc=$?
ck_rc "--single：只有 trunk ⇒ 0" 0 "$rc"
ck_has "--single 说清判的是头数" "$out" "single=main heads=0"
ck_lacks "合格时不带 judged nothing" "$out" "judged nothing"

# ---- case 11: --single 下一条内容早已在 trunk 上的分支 ⇒ 1 ----
# 这一格是这一档存在的理由：默认那一问会把它判成合格（内容在 trunk 上），而这条规矩
# 要拦的正是「它已经在了」——存在本身就要有人回答「能不能删」。
r="$work/single-contained"; newrepo "$r"
git -C "$r" branch old
out="$(bash "$gate" "$r" --single 2>&1)"; rc=$?
ck_rc "--single：已收敛的分支也不许在 ⇒ 1" 1 "$rc"
ck_has "判词点名那条分支" "$out" "RED   - old：非 main 分支不许存在（--single）"
ck_has "修法仍是先证内容再删" "$out" "git branch -d old"

# ---- case 12: --single 下远端多一个头 ⇒ 1 ----
git init -q --bare -b main "$work/origin12.git"
r="$work/single-remote"; newrepo "$r"
git -C "$r" remote add origin "$work/origin12.git"
git -C "$r" push -q origin main
git -C "$r" checkout -q -b stray
add_commit "$r" stray.txt 'stray' stray
git -C "$r" push -q origin stray
git -C "$r" checkout -q main
git -C "$r" branch -D stray >/dev/null 2>&1
out="$(bash "$gate" "$r" --single --remote origin 2>&1)"; rc=$?
ck_rc "--single：远端多一个头 ⇒ 1" 1 "$rc"
ck_has "判词点名远端那一头" "$out" "RED   - stray@"
ck_has "汇总把它数进 uncontained" "$out" "uncontained=1"

# ---- case 13: --single --remote 只判远端；本机分支是各会话的工作状态 ----
# 这一格是 --single 在宿主上可用与否的分界：工作树总要站在某条分支上，把本机头算进
# 「远端只许一个」里，这条判据在每台机器上都是红的，红到没人再看它。
git init -q --bare -b main "$work/origin13.git"
r="$work/single-remote-clean"; newrepo "$r"
git -C "$r" remote add origin "$work/origin13.git"
git -C "$r" push -q origin main
git -C "$r" branch local-work
add_commit "$r" local.txt 'local' 'a session branch that was never pushed'
git -C "$r" checkout -q main 2>/dev/null || true
out="$(bash "$gate" "$r" --single --remote origin 2>&1)"; rc=$?
ck_rc "--single --remote：本机有分支、远端干净 ⇒ 0" 0 "$rc"
ck_has "汇总只数远端那一个头" "$out" "single=main heads=0"
ck_lacks "本机那条分支不点名" "$out" "local-work"

# ---- case 14: --single 下 worker/* 与 verify/* 是临时验证分支，允许存在 ----
r="$work/single-verification"; newrepo "$r"
git -C "$r" branch worker/a45
git -C "$r" branch verify/host-b
out="$(bash "$gate" "$r" --single 2>&1)"; rc=$?
ck_rc "--single：worker/verify 验证分支不拦 ⇒ 0" 0 "$rc"
ck_has "判词点名 worker 验证分支" "$out" "ok    - worker/a45：验证分支"
ck_has "判词点名 verify 验证分支" "$out" "ok    - verify/host-b：验证分支"
ck_has "汇总把验证分支单独计数" "$out" "verification=2"

# ---- case 15: --single --remote 下远端 worker/* 也是临时验证分支，允许 ----
git init -q --bare -b main "$work/origin14.git"
r="$work/single-remote-verification"; newrepo "$r"
git -C "$r" remote add origin "$work/origin14.git"
git -C "$r" push -q origin main
git -C "$r" checkout -q -b worker/a45
add_commit "$r" worker.txt 'worker' worker
git -C "$r" push -q origin worker/a45
git -C "$r" checkout -q main
git -C "$r" branch -D worker/a45 >/dev/null 2>&1
out="$(bash "$gate" "$r" --single --remote origin 2>&1)"; rc=$?
ck_rc "--single --remote：远端 worker 验证分支不拦 ⇒ 0" 0 "$rc"
ck_has "远端验证分支被点名" "$out" "ok    - worker/a45@"
ck_has "汇总把远端验证分支单独计数" "$out" "verification=1"

printf '\nbranch-convergence.test: %d passed / %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
