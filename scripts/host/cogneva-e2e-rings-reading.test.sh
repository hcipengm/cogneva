#!/usr/bin/env bash
# principle: feedback_a_service_without_a_refusal_on_the_same_surface_proves_nothing
# principle: feedback_a_tag_that_carries_no_revision_is_not_a_workload_without_one
# principle: feedback_attribution_needs_two_independent_carriers
# `cogneva-e2e-rings-reading.sh` 的离线测试：所有输入从接缝注入，不碰集群。
#
# 判的是这一面能不能把四种状态分开，而不是「脚本跑完退出 0」：
#   1. 全对齐：有判据的环全 ok、`yes=1`，但因为还有一环（第 10 环）没有判据，退出码仍是 1——
#      「有判据的部分成立」与「这一面可以判绿」是两件事。
#   2. 今天的样子：主线那版没有镜像、部署器落后。第 3、4 环 fail，而第 2、5、6、7、9 环
#      拿各自的尺子量仍然合格——逐环绿而整链死，正是这个面存在的理由。
#      这一格同时要分出「还在路上」（第 3、4、6 环，构建与滚动本来就要花几分钟，
#      给它们立告警会常红）与「滞留的失败」（其余环），后者单独计数。
#   3. 仓库问不到 ⇒ 第 3 环 `unread` 而不是 `fail`：没量到不等于没有。
#   4. 主线读不到 ⇒ 退出 3，`--prometheus` **一条序列也不印**：整条链没有目标，
#      半张表会被读成「其余几环都没问题」。
#   5. 命名空间里躺着跑完/失败的历史 Job Pod ⇒ 不影响第 7 环；真工作负载没就绪 ⇒ fail。
#   6. 滚动到一半（两个版本）⇒ 第 6 环 fail，且不把它读成「已换成某一版」。
#   7. 暴露格式：十环十条样本，缺判据的环是 `-1` 而不是 `0`。
#   8. 第 8 环：库里的 schema_migrations 覆盖该版本要求的迁移才是 ok；缺一条是 fail，
#      库读不到是 unread（没量到不等于断了），且 `068`/`69` 两种写法算同一版。
#   9. 第 6 环认两种 pin 形态：不可变签 `main-<rev>` 看 tag；浮动签 `:local` 看 registry 里
#      这签的内容构建自哪一版（带 `-dirty` 后缀照样读得出 rev），读不出内容时是 unread。
set -uo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
script="${here}/cogneva-e2e-rings-reading.sh"
[ -f "$script" ] || { echo "FAIL: 读数脚本不在：$script" >&2; exit 1; }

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

REV_A=aaaaaaaaaaaa
REV_B=bbbbbbbbbbbb

# 默认把每个输入都显式给出来；某个用例要测「读不到」就把那一格换成空串。
# 注意空串与「没给」在脚本里是两件事（`${VAR+x}`）：空串＝注入了、但读不到。
defaults() {
    export COGNEVA_E2E_MAIN_REV="$REV_A"
    export COGNEVA_E2E_DEPLOYER_REV="$REV_A"
    export COGNEVA_E2E_IMAGES="localhost:30500/cogneva:main-${REV_A}"
    export COGNEVA_E2E_FLOATING_REV="$REV_A"
    export COGNEVA_E2E_TAGS="seed
main-${REV_A}"
    export COGNEVA_E2E_JOBS="cogneva-mainline-${REV_A}  True"
    export COGNEVA_E2E_PODS="cogneva-abc ReplicaSet true Running
cogneva-evo-xyz ReplicaSet true,true Running"
    export COGNEVA_E2E_ENTRY_CODE=200
    export COGNEVA_E2E_MIGRATIONS="068
069"
    export COGNEVA_E2E_APPLIED="68
69"
    # 第 1 环：提交正文里的落地 trailer 与账本回写的 delivered_rev 是同一笔。
    export COGNEVA_E2E_LANDING_TRAILERS="cccccccccccccccccccccccccccccccccccccccc	change-ledger-aaaabbbbccccdddd"
    export COGNEVA_E2E_DELIVERED_REVS="cccccccccccccccccccccccccccccccccccccccc"
    # 第 1 环旁边那一格：窗口里两笔动过 crates/ 的提交，一笔点名了变更且账上有行，
    # 另一笔两边都没有。
    export COGNEVA_E2E_CRATES_COMMITS="cccccccccccccccccccccccccccccccccccccccc 2026-10-21T06:00:00+00:00
dddddddddddddddddddddddddddddddddddddddd 2026-10-20T06:00:00+00:00"
    export COGNEVA_E2E_CLAIMED_REVS="cccccccccccccccccccccccccccccccccccccccc"
    # 第 10 环：同一条受保护端点上「带会话被服务（2xx）」与「不带凭证被拒（401）」都看得见。
    export COGNEVA_E2E_HTTP_COUNTER="/api/v1/agents	1	2	10-21 06:20	true"
}

run() { bash "$script" "$@" 2>&1; }

# 1. 全对齐
defaults
out=$(run); rc=$?
ck_rc "1. 十环都有判据且全 ok ⇒ 0" 0 "$rc"
ck_has "1. 第 2 环 ok" "ring_2  ok" "$out"
ck_has "1. 第 3 环 ok" "ring_3  ok" "$out"
ck_has "1. 第 4 环 ok" "ring_4  ok" "$out"
ck_has "1. 第 7 环 ok" "ring_7  ok" "$out"
ck_has "1. 第 9 环 ok" "ring_9  ok" "$out"
ck_has "1. yes=1" "ring_yes=1" "$out"
ck_has "1. 不再有缺判据的环" "ring_unchecked=0" "$out"
ck_has "1. 第 10 环 ok" "ring_10  ok" "$out"
ck_has "1. 第 8 环有判据且成立" "ring_8  ok" "$out"
ck_has "1. 第 8 环比的是该版本要求的迁移" "required=2 applied=2" "$out"

# 2. 今天的样子：主线换了，镜像与部署器都还在上一版
defaults
export COGNEVA_E2E_MAIN_REV="$REV_B"
out=$(run); rc=$?
ck_rc "2. 断在第 3、4 环 ⇒ 1" 1 "$rc"
ck_has "2. 第 3 环 fail：主线这版没有镜像" "ring_3  fail" "$out"
ck_has "2. 第 3 环点出缺哪个 tag" "没有 tag=main-${REV_B}" "$out"
ck_has "2. 第 4 环 fail：部署器落后" "ring_4  fail" "$out"
ck_has "2. 第 5 环仍 ok：上一版的 Job 确实跑完了" "ring_5  ok" "$out"
ck_has "2. 第 6 环仍 ok：工作负载确实一致（一致地停在上一版）" "ring_6  ok" "$out"
ck_has "2. yes=0" "ring_yes=0" "$out"
ck_has "2. 两条 fail" "ring_failed=2" "$out"
ck_has "2. 但这两条只是构建/部署没跟上，不算滞留的失败" "ring_failed_settled=0" "$out"

# 3. 仓库问不到：unread，不是 fail
defaults
export COGNEVA_E2E_TAGS=""
out=$(run); rc=$?
ck_rc "3. 仓库读不到不影响别的环 ⇒ 1" 1 "$rc"
ck_has "3. 第 3 环 unread" "ring_3  unread" "$out"
ck_hasnt "3. 没量到不许读成 fail" "ring_3  fail" "$out"
ck_has "3. 这一条计入 unread" "ring_unread=1" "$out"
ck_has "3. unread 也压 yes" "ring_yes=0" "$out"

# 4. 主线读不到：整条链没有目标
defaults
export COGNEVA_E2E_MAIN_REV=""
out=$(run --prometheus); rc=$?
ck_rc "4. 主线读不到 ⇒ 3" 3 "$rc"
ck_hasnt "4. 一条序列都不印（连 HELP 都不印）" "# HELP" "$out"
out=$(run); rc=$?
ck_has "4. key-value 说清是哪一格" "unreadable=main" "$out"

# 5. 历史 Job Pod 不算工作负载；真的没就绪要算
defaults
export COGNEVA_E2E_PODS="b4-credential-surface-drill-1727-jkmg2 Job false Failed
b4-backup-verify2-1755-k2mfm Job false Succeeded
cogneva-abc ReplicaSet true Running"
out=$(run)
ck_has "5. 失败的 Job Pod 不进这一环" "ring_7  ok" "$out"
export COGNEVA_E2E_PODS="cogneva-abc ReplicaSet true,false Running
cogneva-evo-xyz ReplicaSet true Running"
out=$(run)
ck_has "5. 工作负载有一个容器没就绪 ⇒ fail" "ring_7  fail" "$out"
ck_has "5. 点出是哪个 Pod" "未就绪=cogneva-abc" "$out"
ck_has "5. 这次不是「还在路上」：它计入滞留失败" "ring_failed_settled=1" "$out"
export COGNEVA_E2E_PODS="cogneva-abc ReplicaSet  Pending"
out=$(run)
ck_has "5. 容器还没起（就绪列为空）也算没就绪" "ring_7  fail" "$out"

# 6. 滚动到一半
defaults
export COGNEVA_E2E_IMAGES="localhost:30500/cogneva:main-${REV_A}
localhost:30500/cogneva:main-${REV_B}"
out=$(run)
ck_has "6. 两版并存 ⇒ 第 6 环 fail" "ring_6  fail" "$out"
ck_has "6. 数得出两版" "workload_revs=2" "$out"
ck_has "6. 滚动到一半也是「还在路上」，不计入滞留失败" "ring_failed_settled=0" "$out"

# 6b. 浮动签 :local：tag 里没有 rev，内容构建自哪一版要问 registry。
#     静态清单与集群内 GitOps apply 写进四个部署的就是这一形态，不认它会读成
#     「workload_revs=0」——把「以浮动签形态收敛」报成「一个版本都没有」。
defaults
export COGNEVA_E2E_IMAGES="localhost:30500/cogneva:local"
export COGNEVA_E2E_FLOATING_REV="$REV_A"
out=$(run)
ck_has "6b. 浮动签内容就是部署器那一版 ⇒ 第 6 环 ok" "ring_6  ok" "$out"
ck_has "6b. 读数里写明是按浮动签内容判的" "浮动签 :local" "$out"
ck_hasnt "6b. 不许读成一个版本都没有" "workload_revs=0" "$out"
export COGNEVA_E2E_FLOATING_REV="${REV_B}-dirty"
out=$(run)
ck_has "6b. 浮动签内容落后 ⇒ 第 6 环 fail" "ring_6  fail" "$out"
ck_has "6b. 点出签里是哪一版" "构建自 ${REV_B}" "$out"
export COGNEVA_E2E_FLOATING_REV=""
out=$(run)
ck_has "6b. 签的内容读不出来 ⇒ unread，不是 fail" "ring_6  unread" "$out"
ck_hasnt "6b. 没量到不许读成断链" "ring_6  fail" "$out"


# 8. schema 环
defaults
export COGNEVA_E2E_APPLIED="68"
out=$(run); rc=$?
ck_rc "8. 少一条迁移 ⇒ 1" 1 "$rc"
ck_has "8. 第 8 环 fail" "ring_8  fail" "$out"
ck_has "8. 点出缺哪一版" "缺=69" "$out"
export COGNEVA_E2E_APPLIED=""
out=$(run)
ck_has "8. 库读不到 ⇒ unread，不是 fail" "ring_8  unread" "$out"
ck_hasnt "8. 没量到不许读成断链" "ring_8  fail" "$out"
defaults
export COGNEVA_E2E_APPLIED="68
69
70"
out=$(run)
ck_has "8. 库比这一版新不算这一环断" "ring_8  ok" "$out"
ck_has "8. 但多出的版本要写在读数里" "库多出 70" "$out"
defaults
export COGNEVA_E2E_DEPLOYER_REV=""
out=$(run)
ck_has "8. 不知道部署了哪一版 ⇒ unread" "ring_8  unread" "$out"

# 7. 暴露格式
defaults
out=$(run --prometheus); rc=$?
ck_rc "7. 十环都对得上 ⇒ 0" 0 "$rc"
ck_has "7. 十环十条样本" "e2e_ten_rings{ring=\"10\"}" "$out"
if [ "$(printf '%s\n' "$out" | grep -c '^e2e_ten_rings{ring=')" = "10" ]; then
    ok "7. 恰好十条环样本"
else
    bad "7. 恰好十条环样本"; printf '%s\n' "$out" | head -12 >&2
fi
ck_has "7. 第 10 环也有判据，读成 1 而不是 -1" 'e2e_ten_rings{ring="10"} 1' "$out"
ck_hasnt "7. 有判据的环不许读成 -1" 'e2e_ten_rings{ring="10"} -1' "$out"
ck_has "7. 有判据的第 8 环读成 1 而不是 -1" 'e2e_ten_rings{ring="08"} 1' "$out"
ck_has "7. 缺判据计数归零" "e2e_ten_rings_unchecked 0" "$out"
ck_has "7. 滞留失败计数也在指标面上" "e2e_ten_rings_failed_settled 0" "$out"
ck_has "7. 有判据全成立" 'e2e_ten_rings_yes{main_rev="'"$REV_A"'",deployer_rev="'"$REV_A"'"} 1' "$out"

# 10. 第 1 环有了判据之后仍要分得开三种情况：两处独立读数对上、只在一边有、一边读不到。
#     「只在一边有」是入口到入账断了——账本没收到那条变更，或落地那笔没点名它。
defaults
out=$(run)
ck_has "10. trailer 与账本对得上 ⇒ 第 1 环 ok" "ring_1  ok" "$out"
ck_hasnt "10. 对得上时不说「断」" "ring_1  fail" "$out"
ck_has "10. 第 1 环的判词点出变更 id" "change-ledger-aaaabbbbccccdddd" "$out"

defaults
export COGNEVA_E2E_DELIVERED_REVS="dddddddddddddddddddddddddddddddddddddddd"
out=$(run); rc=$?
ck_has "10. trailer 指的变更账本没记成它交付的那笔 ⇒ fail" "ring_1  fail" "$out"
ck_rc "10. 有环 fail 时退出码是 1" 1 "$rc"

defaults
export COGNEVA_E2E_LANDING_TRAILERS=""
out=$(run); rc=$?
ck_has "10. 一笔落地 trailer 都没有 ⇒ fail，不是没判据" "ring_1  fail" "$out"
ck_has "10. 没有 trailer 时说清是「一次也没被走过」" "一次也没被走过" "$out"
ck_hasnt "10. 有判据的环不印成 -1（那是缺判据的写法）" 'e2e_ten_rings{ring="01"} -1' "$(bash "$script" --prometheus 2>&1)"

defaults
export COGNEVA_E2E_DELIVERED_REVS=""
out=$(run)
ck_has "10. 账本那一列读不到 ⇒ unread，不是 fail" "ring_1  unread" "$out"

# 11. 第 10 环：判的是「此刻真的能用一次」，所以四条腿各一格——
#     只看 2xx、只看 401、过期、一行都没有，都是不同的空，不许都读成同一种 fail。
defaults
out=$(run)
ck_has "11. 同一面既拒匿名又被服务过 ⇒ 第 10 环 ok" "ring_10  ok" "$out"
ck_has "11. 判词把两个结局都印出来" "2xx 1 条、401 2 条" "$out"

defaults
export COGNEVA_E2E_HTTP_COUNTER="/api/v1/agents	3	0	10-21 06:20	true"
out=$(run)
ck_has "11. 只有 2xx、没有 401 ⇒ fail（判不出是认证挡出来的）" "ring_10  fail" "$out"
ck_has "11. 并点名缺的是哪一条腿" "同一面没有 401" "$out"

defaults
export COGNEVA_E2E_HTTP_COUNTER="/api/v1/agents	0	5	-	false"
out=$(run)
ck_has "11. 只有 401、没有一次真读 ⇒ fail" "ring_10  fail" "$out"
ck_has "11. 并说清还没有带会话的业务读" "没有一次带会话的业务读" "$out"

defaults
export COGNEVA_E2E_HTTP_COUNTER="/api/v1/agents	1	2	09-01 03:00	false"
out=$(run)
ck_has "11. 2xx 超过窗口 ⇒ fail" "ring_10  fail" "$out"
ck_has "11. 并说清这一环问的是「现在还能用」" "现在还能不能用" "$out"

defaults
export COGNEVA_E2E_HTTP_COUNTER=unread
out=$(run)
ck_has "11. 计数读不到 ⇒ unread" "ring_10  unread" "$out"
ck_hasnt "11. 没量到不许读成 fail" "ring_10  fail" "$out"

defaults
export COGNEVA_E2E_HTTP_COUNTER=""
out=$(run)
ck_has "11. 读到了但一条计数都没有 ⇒ fail，不是 unread" "ring_10  fail" "$out"
ck_hasnt "11. 空表不许读成「没量到」" "ring_10  unread" "$out"

# 12. 第 1 环旁边那一格：动过 crates/ 却没有落地 trailer、账上也没有行的提交。
#     四个数分开印，不折比率；它不是环，不改变退出码；读不到时是 `-` 不是 0。
defaults
out=$(run); rc=$?
ck_rc "12. 无账的提交不改变退出码：这一格是读数，不是判据" 0 "$rc"
ck_has "12. 窗口里动过 crates/ 的提交数" "landing_crates_commits=2" "$out"
ck_has "12. 其中点了名的那一笔" "landing_trailered=1" "$out"
ck_has "12. 其中账上有行的那一笔" "landing_claimed=1" "$out"
ck_has "12. 两边都没有的那一笔单列" "landing_unaccounted=1" "$out"
ck_has "12. 并点名它是哪一笔、哪一天" "landing_unaccounted_newest=dddddddddddd 2026-10-20" "$out"

# 管道外落地但声明过的提交不算旁路：账上已经有它那一行。
defaults
export COGNEVA_E2E_CRATES_COMMITS="dddddddddddddddddddddddddddddddddddddddd 2026-10-20T06:00:00+00:00"
export COGNEVA_E2E_LANDING_TRAILERS=""
export COGNEVA_E2E_DELIVERED_REVS="dddddddddddddddddddddddddddddddddddddddd"
export COGNEVA_E2E_CLAIMED_REVS="dddddddddddddddddddddddddddddddddddddddd"
out=$(run)
ck_has "12. 声明过就不算旁路" "landing_unaccounted=0" "$out"
ck_has "12. 而它确实没有 trailer" "landing_trailered=0" "$out"
ck_has "12. 账上有行" "landing_claimed=1" "$out"

# 提交日志读不到：整格 `-`，不是 0——印 0 就是在说「一笔旁路都没有」。
defaults
export COGNEVA_E2E_CRATES_COMMITS=""
out=$(run)
ck_has '12. 读不到提交日志 ⇒ 这一格是 `-`' "landing_crates_commits=-" "$out"
ck_hasnt "12. 没量到不许印成 0" "landing_unaccounted=0" "$out"
out=$(run --prometheus)
ck_hasnt "12. 没量到时 prometheus 一条也不印" "e2e_landing_unaccounted " "$out"

# 账上那一份读成空：分不开「真的一行都没有」与「没读到」，所以无账数不印，
# 但已经读到的两格照印。
defaults
export COGNEVA_E2E_CLAIMED_REVS=""
out=$(run)
ck_has '12. 账本那一份读成空 ⇒ 已收下的数与无账数都是 `-`' "landing_claimed=-" "$out"
ck_has "12. 无账数不拿空集合当 0" "landing_unaccounted=-" "$out"
ck_has "12. 已读到的仍然照印" "landing_trailered=1" "$out"
ck_has "12. 说清空有两种来历" "可能真的一行都没有" "$out"

# 暴露格式：四个数在指标面上各一条。
defaults
out=$(run --prometheus)
ck_has "12. 指标面有 total" "e2e_landing_crates_commits 2" "$out"
ck_has "12. 指标面有 unaccounted" "e2e_landing_unaccounted 1" "$out"

printf '\n%s\n' "通过 $pass，失败 $fail"
[ "$fail" -eq 0 ]
