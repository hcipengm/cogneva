#!/usr/bin/env bash
# `cogneva-ci-green-rate-reading.sh` 的离线测试：单 rev 读数、仓库、缓存目录全部注入。
#
# 判的是**「绿 rev 的到达率」这个数能不能被信任**，不是「脚本退出了 0」：
#   1. tip 绿 ⇒ 退 0，比例算得对，样本里别的红不判。
#   2. tip 红 ⇒ 退 1，并且点名到**具名的 check**——名字里可以带空格（`Code Coverage`），
#      按空白取第一个词会印出一个不存在的 check，而那正是第一版在现网干的事。
#   3. 一笔都判不出来 ⇒ 退 3，**一条序列都不印**。`0/0` 不是「全绿」。
#   4. 查过的落盘：第二拍不再查（`ci_queries_this_run 0`）。
#   5. 还没 conclude 的 rev 不落盘、算 `unjudged`，下一拍再问。
#   6. 一个 check 都没有的 rev 不算绿——GitHub 没跑它就是没判它，算绿会让「没人跑 CI」
#      的那段时间里比例反而上升。
#   7. `--prometheus` 下正文只走 stdout，判词只走 stderr。
#   8. 不认识的参数退 2。
set -uo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
script="$here/cogneva-ci-green-rate-reading.sh"

# 夹具里那个仓库是这一份测试自己的，索引也得是。外层（提交门）会把
# GIT_INDEX_FILE／COGNEVA_COMMIT_INDEX 导出给整棵子进程，不摘掉的话这里的每一次
# `git add`／`git commit` 都写进别人正在判的那一笔。
unset GIT_INDEX_FILE COGNEVA_COMMIT_INDEX

tmp="$(mktemp -d)" || exit 1
trap 'rm -rf "$tmp"' EXIT

pass=0; fail=0
ok() { printf 'ok    %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL  %s\n' "$1" >&2; fail=$((fail + 1)); }
ck_rc() { if [ "$1" -eq "$2" ]; then ok "$3"; else bad "$3（要退 $2，实际 $1）"; fi; }
ck_has() { if grep -qF -- "$2" < <(printf '%s\n' "$1"); then ok "$3"; else bad "$3（要有「$2」）"; printf '%s\n' "$1" | sed 's/^/        /' >&2; fi; }
ck_lacks() { if grep -qF -- "$2" < <(printf '%s\n' "$1"); then bad "$3（不该有「$2」）"; else ok "$3"; fi; }

# 被注入的单 rev 读数：查表，每行 `sha<TAB>rc<TAB>runs<TAB>not_success<TAB>失败名（逗号分隔）`。
reader="$tmp/ci-reading"
cat >"$reader" <<'STUB'
#!/usr/bin/env bash
sha="${1:?}"
row="$(awk -F'\t' -v s="$sha" '$1==s{print; exit}' "$STUB_TABLE")"
[ -n "$row" ] || { echo "gateway=<none>"; exit 2; }
rc=$(printf '%s' "$row" | cut -f2)
runs=$(printf '%s' "$row" | cut -f3)
ns=$(printf '%s' "$row" | cut -f4)
names=$(printf '%s' "$row" | cut -f5)
printf 'sha=%s runs=%s pending=%s not_success=%s\n' "$sha" "$runs" "0" "$ns"
if [ -n "$names" ]; then
  printf '%s' "$names" | tr ',' '\n' | while IFS= read -r n; do
    [ -n "$n" ] || continue
    printf 'NOT-SUCCESS %s failure\n' "$n"
  done
fi
exit "$rc"
STUB
chmod +x "$reader"
table="$tmp/table"; : >"$table"

repo="$tmp/repo"; mkdir -p "$repo"
git -C "$repo" init -q -b main 2>/dev/null || { git -C "$repo" init -q; git -C "$repo" symbolic-ref HEAD refs/heads/main; }
git -C "$repo" config user.email t@t.com
git -C "$repo" config user.name t
for i in 1 2 3; do
  echo "$i" >"$repo/f"
  git -C "$repo" add f
  git -C "$repo" commit -q -m "c$i"
done
mapfile -t shas < <(git -C "$repo" log --format=%H -n 3)
tip="${shas[0]}"; mid="${shas[1]}"; old="${shas[2]}"

run() {
  STUB_TABLE="$table" COGNEVA_CI_READER="$reader" COGNEVA_CI_GREEN_REPO="$repo" \
    COGNEVA_CI_GREEN_REVS=3 COGNEVA_CI_GREEN_MAX_QUERIES=9 \
    COGNEVA_CI_GREEN_STATE_DIR="$tmp/state" bash "$script" 2>&1
}
run_clean() {
  STUB_TABLE="$table" COGNEVA_CI_READER="$reader" COGNEVA_CI_GREEN_REPO="$repo" \
    COGNEVA_CI_GREEN_REVS=3 COGNEVA_CI_GREEN_MAX_QUERIES=9 \
    COGNEVA_CI_GREEN_STATE_DIR="$tmp/state" bash "$script"
}

# --- 1. tip 绿，样本里有一笔红：退 0，比例 2/3，红不判 ----------------------
printf '%s\t0\t9\t1\tCode Coverage\n' "$mid" >>"$table"
printf '%s\t0\t9\t0\t\n' "$tip" >>"$table"
out=$(run); rc=$?
ck_rc "$rc" 0 "tip 绿 ⇒ 退 0"
ck_has "$out" "ci_revs_green 1" "绿 1 笔"
ck_has "$out" "ci_revs_red 1" "红 1 笔（样本里，不判）"
ck_has "$out" "ci_green_ratio 0.500" "比例 1/2"
ck_has "$out" "ci_green_verdict=clear" "判 clear"

# --- 2. tip 红：退 1，点名到带空格的 check 全名 ---------------------------
rm -rf "$tmp/state"; : >"$table"
printf '%s\t0\t9\t1\tCode Coverage,Test\n' "$tip" >>"$table"
printf '%s\t0\t9\t0\t\n' "$mid" >>"$table"
out=$(run); rc=$?
ck_rc "$rc" 1 "tip 红 ⇒ 退 1"
ck_has "$out" "ci_green_verdict=red" "判红"
ck_has "$out" 'ci_blocking_check{check="Code Coverage"} 1' "点名 Code Coverage（带空格）"
ck_lacks "$out" 'check="Code"' "没有把名字嚼成第一个词"

# --- 3. 一笔都判不出来：退 3，且一条序列都不印 ----------------------------
rm -rf "$tmp/state"; : >"$table"
printf '%s\t3\t0\t0\t\n' "$tip" >>"$table"
printf '%s\t3\t0\t0\t\n' "$mid" >>"$table"
printf '%s\t3\t0\t0\t\n' "$old" >>"$table"
out=$(run); rc=$?
ck_rc "$rc" 3 "全都在跑 ⇒ 退 3"
ck_lacks "$out" "ci_green_ratio" "0/0 不印比例"
ck_has "$out" "unread" "说清楚是读不到"

# --- 4. 查过的落盘：第二拍不再查 ------------------------------------------
rm -rf "$tmp/state"; : >"$table"
printf '%s\t0\t9\t0\t\n' "$tip" >>"$table"
printf '%s\t0\t9\t0\t\n' "$mid" >>"$table"
printf '%s\t0\t9\t0\t\n' "$old" >>"$table"
run >/dev/null
out=$(run); rc=$?
ck_rc "$rc" 0 "缓存命中仍判绿"
ck_has "$out" "ci_queries_this_run 0" "第二拍 0 次查询"
ck_has "$out" "ci_revs_judged 3" "样本三笔都判了"

# --- 5. 还是 pending 的 rev 不落盘、算 unjudged，下一拍再问 ----------------
rm -rf "$tmp/state"; : >"$table"
printf '%s\t0\t9\t0\t\n' "$tip" >>"$table"
printf '%s\t3\t0\t0\t\n' "$mid" >>"$table"
out=$(run); rc=$?
ck_rc "$rc" 0 "tip 绿 ⇒ 退 0（别的 rev 在跑不拦）"
# 2 而不是 1：`mid` 在跑，`old` 在表里没有行（网关读不回来）——两者都是「没判」，
# 而这条读数只把**有结论**的算进分母。
ck_has "$out" "ci_revs_unjudged 2" "没结论的两笔都算 unjudged"
# 下一拍它还是 pending：必须**再问一次**——没落盘就是还没判，拿它当结论才是错的那一半。
out=$(run)
# 2 而不是 1：`old` 那一笔在表里根本没有行（rc 2 网关读不回来），它同样不落盘。
ck_has "$out" "ci_queries_this_run 2" "没结论的那两笔下一拍照旧再问"

# --- 6. 一个 check 都没有的 rev 不算绿 ------------------------------------
rm -rf "$tmp/state"; : >"$table"
printf '%s\t0\t0\t0\t\n' "$tip" >>"$table"     # runs=0：没人跑它
printf '%s\t0\t9\t0\t\n' "$mid" >>"$table"
out=$(run); rc=$?
ck_rc "$rc" 0 "tip 无 check 不判红"
ck_has "$out" "ci_revs_without_checks 1" "单独计数"
ck_has "$out" "ci_revs_green 1" "只有真跑过的那笔算绿"

# --- 7. 两条通道 ----------------------------------------------------------
rm -rf "$tmp/state"; : >"$table"
printf '%s\t0\t9\t1\tCode Coverage\n' "$tip" >>"$table"
# 不能用 `run`：它内部把 stderr 并进 stdout（为了断言判词），而这一格要的正是
# 「暴露模式下 stdout 只有序列」。所以要一份不合并的调用。
out=$(STUB_TABLE="$table" COGNEVA_CI_READER="$reader" COGNEVA_CI_GREEN_REPO="$repo" \
      COGNEVA_CI_GREEN_REVS=3 COGNEVA_CI_GREEN_MAX_QUERIES=9 \
      COGNEVA_CI_GREEN_STATE_DIR="$tmp/state" bash "$script" --prometheus 2>/dev/null); rc=$?
body_bad=$(printf '%s\n' "$out" | grep -vE '^ci_[a-z_]+(\{[^}]*\})? [+0-9.-]+$' | grep -c . || true)
if [ "$body_bad" -eq 0 ]; then ok "暴露模式每一行都是序列"; else bad "暴露模式混进 $body_bad 行非序列"; fi
err=$(STUB_TABLE="$table" COGNEVA_CI_READER="$reader" COGNEVA_CI_GREEN_REPO="$repo" \
      COGNEVA_CI_GREEN_REVS=3 COGNEVA_CI_GREEN_MAX_QUERIES=9 \
      COGNEVA_CI_GREEN_STATE_DIR="$tmp/state" bash "$script" --prometheus 2>&1 >/dev/null)
ck_has "$err" "ci_green_verdict=" "判词走 stderr"

# --- 8. 参数 --------------------------------------------------------------
bash "$script" --nonsense >/dev/null 2>&1
ck_rc "$?" 2 "不认识的参数 ⇒ 退 2"

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
