#!/usr/bin/env bash
# principle: feedback_a_case_pattern_with_empty_quotes_is_a_wildcard_not_an_empty_test
#
# `cogneva-image-wiring-reading.sh` 的离线测试：三个输入全部从接缝注入，不碰集群。
#
# 判的是「落地≠生效」这一面能不能把三种情形分开，不是「脚本跑完退出 0」：
#   1. 现网那版就是主线那头 ⇒ yes=1、落后 0 笔、退出 0。
#   2. 现网那版是主线往前几笔的祖先 ⇒ yes=0、落后笔数数得出来、退出 1。
#   3. 滚动到一半（两个工作负载跑两版）⇒ 只报版本数，**不编一个差**：从两版里任取
#      一版算出来的「落后几笔」是编的。
#   4. 读不到现网那版 ⇒ 退出 3，且 `--prometheus` **一条序列都不印**（连 `# HELP`
#      也不印）：0 是有意义的值（已对齐），「没量到」不许与它同形。
#   5. 读不到主线 ⇒ 同上。
#   6. 部署器状态读不到 ⇒ 照样出值，只把那一格写成 `<none>`：它说的是「部署器以为」，
#      不是「生效」；让它缺席把整条读数拖成 unread，等于让一个旁证否掉两个证。
#   7. `--prometheus` 对齐时印 `image_wiring_yes{...} 1`，且退出码仍是 0。
set -uo pipefail
# 这个用例会 git init 一个临时仓并往里提交——提交就是写索引。外层如果是提交门在跑，
# 它导出的索引变量会让这些提交写进别人那一笔，所以先把它们摘掉。
unset GIT_INDEX_FILE COGNEVA_COMMIT_INDEX GIT_DIR GIT_WORK_TREE GIT_OBJECT_DIRECTORY GIT_COMMON_DIR
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
script="${here}/cogneva-image-wiring-reading.sh"
[ -f "$script" ] || { echo "FAIL: 读数脚本不在：$script" >&2; exit 1; }

pass=0; fail=0
ok()  { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL- %s\n' "$1" >&2; fail=$((fail + 1)); }
ck_rc() { if [ "$2" = "$3" ]; then ok "$1"; else
  printf 'FAIL- %s（期望退出码 %s，实得 %s）\n' "$1" "$2" "$3" >&2; fail=$((fail + 1)); fi; }
ck_has() { if grep -qF -- "$2" < <(printf '%s\n' "$3"); then ok "$1"; else
  printf 'FAIL- %s\n        期望含：%s\n' "$1" "$2" >&2
  printf '%s\n' "$3" | sed 's/^/        实得: /' | head -15 >&2; fail=$((fail + 1)); fi; }
ck_hasnt() { if grep -qF -- "$2" < <(printf '%s\n' "$3"); then
  printf 'FAIL- %s\n        不该含：%s\n' "$1" "$2" >&2
  printf '%s\n' "$3" | sed 's/^/        实得: /' | head -15 >&2; fail=$((fail + 1)); else ok "$1"; fi; }

tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT

# 一个真的 git 仓库：差几笔要靠 `rev-list --count` 数，桩出来的数字测不到这段逻辑。
repo="${tmp}/repo"
git init -q "$repo"
git -C "$repo" config user.email t@example.com
git -C "$repo" config user.name t
for i in 1 2 3; do
  git -C "$repo" commit -q --allow-empty -m "c$i"
done
rev_a=$(git -C "$repo" rev-parse --short=12 HEAD~2)
rev_c=$(git -C "$repo" rev-parse --short=12 HEAD)
gitdir="${repo}/.git"

# 部署器状态显式给：用 `${VAR:-{...}}` 拼 JSON 会被 bash 的 `${}` 配对解析咬掉一个
# 括号，拼出来是坏 JSON，于是「读不到状态」与「状态里没这一格」在测试里同形。
run() { # $1=images $2=tip $3=模式
    COGNEVA_IMAGE_WIRING_IMAGES="$1" \
    COGNEVA_MAINLINE_TIP="$2" \
    COGNEVA_GIT_DIR="$gitdir" \
    COGNEVA_MAINLINE_STATE_JSON="${STATE_JSON-}" \
    bash "$script" ${3:-} 2>&1
}

# 1. 对齐
STATE_JSON="{\"last_good_rev\":\"${rev_c}\"}"
out=$(run "localhost:30500/cogneva:main-${rev_c}" "$rev_c"); rc=$?
ck_rc "1. 对齐 ⇒ 0" 0 "$rc"
ck_has "1. image_wiring_yes=1" "image_wiring_yes=1" "$out"
ck_has "1. 落后 0 笔" "behind_commits=0" "$out"

# 2. 漂移：现网停在 A，主线在 C
STATE_JSON="{\"last_good_rev\":\"${rev_a}\"}"
out=$(run "localhost:30500/cogneva:main-${rev_a}" "$rev_c"); rc=$?
ck_rc "2. 漂移 ⇒ 1" 1 "$rc"
ck_has "2. image_wiring_yes=0" "image_wiring_yes=0" "$out"
ck_has "2. 落后 2 笔" "behind_commits=2" "$out"
ck_has "2. 部署器那版原样印出（它说的是以为，不是生效）" "deployer_rev=${rev_a}" "$out"

# 3. 滚动到一半：两版并存
STATE_JSON="{\"last_good_rev\":\"${rev_a}\"}"
out=$(run "localhost:30500/cogneva:main-${rev_a}
localhost:30500/cogneva:main-${rev_c}" "$rev_c" --prometheus); rc=$?
ck_rc "3. 混合滚动 ⇒ 1" 1 "$rc"
ck_has "3. 数得出两个版本" "image_wiring_workload_revs 2" "$out"
ck_hasnt "3. 不编一个差：混合时落后笔数这条序列不印" "image_wiring_behind_commits{" "$out"
if grep -qE '^image_wiring_yes\{.*\} 0$' < <(printf '%s\n' "$out"); then
    ok "3. 混合时判 0"
else
    bad "3. 混合时判 0"; printf '%s\n' "$out" | head -8 >&2
fi

# 4. 读不到现网那版
out=$(run "" "$rev_c" --prometheus); rc=$?
ck_rc "4. 现网读不到 ⇒ 3" 3 "$rc"
ck_has "4. key-value 说清是哪一格读不到" "unreadable=live" "$(run "" "$rev_c")"
ck_hasnt "4. 读不到时一条序列都不印（连 HELP 都不印）" "# HELP" "$out"
ck_hasnt "4. 读不到时不印 0" " 0" "$out"

# 5. 读不到主线：GIT_DIR 指空 + tip 为空
out=$(COGNEVA_IMAGE_WIRING_IMAGES="localhost:30500/cogneva:main-${rev_a}" \
      COGNEVA_MAINLINE_TIP="" COGNEVA_GIT_DIR="${tmp}/nope" \
      COGNEVA_MAINLINE_STATE_JSON='{}' bash "$script" --prometheus 2>&1); rc=$?
ck_rc "5. 主线读不到 ⇒ 3" 3 "$rc"
ck_hasnt "5. 主线读不到时也不印序列" "image_wiring_yes{" "$out"

# 6. 部署器状态读不到：照样出值（不设 STATE_JSON，走脚本里的 kubectl 回退；
#    这里直接给一个坏 JSON，测的是「解析失败」那一支而不是「命令失败」那一支）
out=$(COGNEVA_IMAGE_WIRING_IMAGES="localhost:30500/cogneva:main-${rev_c}" \
      COGNEVA_MAINLINE_TIP="$rev_c" COGNEVA_GIT_DIR="$gitdir" \
      COGNEVA_MAINLINE_STATE_JSON='not json at all' bash "$script" 2>&1); rc=$?
ck_rc "6. 部署器状态读不到不影响判词 ⇒ 0" 0 "$rc"
ck_has "6. 部署器那格写成 <none>" "deployer_rev=<none>" "$out"
ck_has "6. 判词仍由现网与主线决定" "image_wiring_yes=1" "$out"

# 7. 暴露格式
out=$(run "localhost:30500/cogneva:main-${rev_c}" "$rev_c" --prometheus); rc=$?
ck_rc "7. 对齐时 --prometheus 也退 0" 0 "$rc"
ck_has "7. 印 gauge 1" "image_wiring_yes{" "$out"
ck_has "7. 带着三个 rev 标签" "live_rev=\"${rev_c}\",main_rev=\"${rev_c}\"" "$out"

# 8. 年龄那一格必须说清量的是什么：起算点是提交时刻，不是镜像上市时刻。
#    名字含糊时，「流水线从提交走到上市」的那段滞后会被读成「这一版在现网没动」——
#    2026-10-20 实测：73 分钟的 live_age 里有 19 分 12 秒是提交→上市的滞后。
out=$(run "localhost:30500/cogneva:main-${rev_c}" "$rev_c"); rc=$?
ck_rc "8. 读得到时仍退 0" 0 "$rc"
ck_has "8. 这一格叫提交年龄" "live_commit_age_seconds=" "$out"
ck_hasnt "8. 不再印含糊的 live_age_seconds" "live_age_seconds=" "$out"
age_v="$(printf '%s\n' "$out" | sed -n 's/^live_commit_age_seconds=//p')"
case "$age_v" in
    ''|*[!0-9]*) bad "8. 提交年龄应是一个非负整数，实得：${age_v:-<空>}" ;;
    *) if [ "$age_v" -lt 300 ]; then ok "8. 刚提交的版本，年龄落在秒级"
       else bad "8. 提交年龄应小于 300 秒（这一版是测试里刚提交的），实得：${age_v}"; fi ;;
esac
out=$(run "localhost:30500/cogneva:main-${rev_c}" "$rev_c" --prometheus); rc=$?
ck_has "8. 暴露的指标名也说清是提交年龄" "image_wiring_live_commit_age_seconds{" "$out"
ck_hasnt "8. 暴露面不留含糊的名字" "image_wiring_live_age_seconds" "$out"

# 9. 提交年龄走的是墙钟：同一个 live_rev 连拍两次，增量必须≈两拍的时间差。
#    这一格证明「单拍读数答不了『现网多久没换』」是被夹具钉住的，不只是注释里的一句话——
#    一个量「镜像活了多久」的数在两拍之间只会加同样的秒数吗？会，但它的起点不同；真正要排除的
#    是「根本没在走」（增量 0）与「起点随采样漂」（增量不等于秒差）。
a1=$(run "localhost:30500/cogneva:main-${rev_c}" "$rev_c" | sed -n 's/^live_commit_age_seconds=//p')
sleep 2
a2=$(run "localhost:30500/cogneva:main-${rev_c}" "$rev_c" | sed -n 's/^live_commit_age_seconds=//p')
if [ -z "$a1" ] || [ -z "$a2" ]; then
    bad "9. 两次采样都要读出一个数，实得：${a1:-<空>} / ${a2:-<空>}"
else
    d=$(( a2 - a1 ))
    if [ "$d" -ge 2 ] && [ "$d" -le 6 ]; then ok "9. 两拍之间提交年龄长了 ${d} 秒，是一个在走的墙钟"
    else bad "9. 同一版本两拍之间应长大 2-6 秒，实得：${a1} → ${a2}（差 ${d}）"; fi
fi

printf '\n%s\n' "通过 $pass，失败 $fail"
[ "$fail" -eq 0 ]
