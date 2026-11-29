#!/usr/bin/env bash
# principle: feedback_a_registry_that_only_says_where_a_producer_lives_does_not_judge_whether_it_runs
# `cogneva-readings-roster.sh` 的离线测试：假 kubectl，不连集群、不搬凭证。
#
# 判的是换源之后**三种「没有名册」不许同形**：
#   1. 读到了 ⇒ 四列原样出去（聚合器的解析不该跟着换源改）。
#   2. 读不到 ⇒ 退 3 并说「读不到图」。空 stdout 当真名册交出去，聚合器会拿零个生产者
#      算出「全都跑成了」——一个都没配和都很好，在读数面上同形，修法相反。
#   3. 空名册（Pod 退 0 但一行没有）⇒ 同样退 3，理由说清是空名册。全新安装时它确实可能
#      为空，但那时聚合器报绿是最坏的结果：没人会发现读数通道一条都没在跑。
# 另外判注入：kubectl / Pod 里的二进制都换得掉，否则这条读法在测试里跑不起来，
# 而跑不起来的门等于没有。
set -uo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
script="${here}/cogneva-readings-roster.sh"
[ -f "$script" ] || { echo "FAIL: 名册读法不在：$script" >&2; exit 1; }

pass=0; fail=0
ok()  { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
ck_eq() { if [ "$2" = "$3" ]; then ok "$1"; else
  printf 'FAIL- %s\n        期望: %q\n        实得: %q\n' "$1" "$2" "$3" >&2; fail=$((fail + 1)); fi; }
ck_has() { if grep -qF -- "$2" < <(printf '%s\n' "$3"); then ok "$1"; else
  printf 'FAIL- %s\n        期望含：%s\n' "$1" "$2" >&2
  printf '%s\n' "$3" | sed 's/^/        实得: /' | head -10 >&2; fail=$((fail + 1)); fi; }

tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT

# 假 kubectl：把收到的整条命令行记进 $FAKE_ARGV，再把 $FAKE_OUT 印到 stdout、按 $FAKE_RC 退出。
cat >"$tmp/kubectl" <<'SH'
#!/usr/bin/env bash
# `exec -i` 的那一半：把 stdin 存下来，好核对灌进图里的是不是调用方给的那几行字节。
case " $* " in
    *" -i "*)
        if [ -n "${FAKE_STDIN:-}" ]; then cat >"$FAKE_STDIN"; fi
        ;;
esac
printf '%s\n' "$*" >"$FAKE_ARGV"
printf '%s' "$FAKE_OUT"
exit "${FAKE_RC:-0}"
SH
chmod +x "$tmp/kubectl"
run() { # $1=退出码 $2=stdout
    FAKE_RC="$1" FAKE_OUT="$2" FAKE_ARGV="$tmp/argv" COGNEVA_KUBECTL="$tmp/kubectl" \
        bash "$script" >"$tmp/out" 2>"$tmp/err"
    rc=$?
}

ROSTER=$'debt_edge_hook\tscripts/host/cogneva-debt-edge-reading.sh\t依赖边账\tcogneva_debt_edge_verdicts=verdict\nface_symmetry\tscripts/host/cogneva-face-symmetry-reading.sh\t面表对称\t\n'

# 1. 读到了：四列原样出去，不多一个换行、不少一个换行。
run 0 "$ROSTER"
ck_eq "读到了就退 0" 0 "$rc"
# 比的是重定向出来的文件，不是 $(...) ——后者会吃掉结尾换行，那样「字节原样」就测不出来了。
ck_eq "名册字节原样交出" "${ROSTER}x" "$(cat "$tmp/out"; printf x)"
ck_eq "读到了不该往 stderr 嘀咕" "" "$(cat "$tmp/err")"

# 2. 走的必须是「Pod 里的二进制」这条路：不搬凭证，借的是 Pod 自己的连接配置。
ck_has "经 exec 在 Pod 里问图" "exec deploy/cogneva -- /opt/cogneva/cogneva governance readings" "$(cat "$tmp/argv")"

# 3. 读不到：退 3，理由点名「读不到图」，不许把空名册当成功交出去。
run 1 ""
ck_eq "exec 退 1 ⇒ 名册读法退 3" 3 "$rc"
ck_eq "读不到图时不印任何行" "" "$(cat "$tmp/out")"
ck_has "理由说清是读不到图" "读不到图" "$(cat "$tmp/err")"

# 4. 空名册：Pod 说成功但一行没有。
run 0 ""
ck_eq "空名册 ⇒ 退 3" 3 "$rc"
ck_has "空名册的理由点名空" "空名册" "$(cat "$tmp/err")"

# 5. 注入：Pod、命名空间与二进制都换得掉（换 release 名或镜像路径时不必改这个脚本）。
FAKE_RC=0 FAKE_OUT="$ROSTER" FAKE_ARGV="$tmp/argv" \
COGNEVA_NS=blue COGNEVA_KUBECTL="$tmp/kubectl" \
COGNEVA_GOVERNANCE_POD=statefulset/other COGNEVA_GOVERNANCE_BIN=/usr/bin/other \
    bash "$script" >/dev/null 2>&1
ck_has "Pod 与二进制可注入" "-n blue exec statefulset/other -- /usr/bin/other governance readings" "$(cat "$tmp/argv")"

# 6. 灌名册：调用方把树上的自声明从 stdin 交过来，这一半只负责原样送进图。
#    走的是同一支「进 Pod 里问」的路，所以也是 `exec -i`，不是宿主上直连库。
printf '%s' "$ROSTER" | \
FAKE_RC=0 FAKE_OUT=$'debt_edge_hook\t...\n' FAKE_ARGV="$tmp/argv" FAKE_STDIN="$tmp/stdin" \
COGNEVA_KUBECTL="$tmp/kubectl" \
    bash "$script" --import >"$tmp/out" 2>"$tmp/err"
rc=$?
ck_eq "灌进去了就退 0" 0 "$rc"
ck_has "走的是 Pod 里的导入" "exec -i deploy/cogneva -- /opt/cogneva/cogneva governance import-readings --from -" "$(cat "$tmp/argv")"
ck_eq "stdin 上的名册原样到达" "${ROSTER}x" "$(cat "$tmp/stdin"; printf x)"  # 字节级，不是 $(cat) 的行语义
ck_eq "灌成功时不往 stderr 嘀咕" "" "$(cat "$tmp/err")"

# 7. 灌失败：退 3，且理由要说「导入」而不是「读不到图」——一个是写不进去、一个是读不出来，
#    它们修法相反（查写权限 vs 查 Pod/网络），同样的 3 不能配同一句话。
FAKE_RC=1 FAKE_OUT="no space left" FAKE_ARGV="$tmp/argv" COGNEVA_KUBECTL="$tmp/kubectl" \
    bash "$script" --import <<<"$ROSTER" >/dev/null 2>"$tmp/err"
rc=$?
ck_eq "导入退 1 ⇒ 名册写法退 3" 3 "$rc"
ck_has "理由点名是导入" "导入退 1" "$(cat "$tmp/err")"
ck_has "理由带上了 Pod 说的话" "no space left" "$(cat "$tmp/err")"

# 8. 导入超时（timeout 的 124）：同样退 3，但要说清是「没答」而不是「说不行」。
FAKE_RC=124 FAKE_OUT="" FAKE_ARGV="$tmp/argv" COGNEVA_KUBECTL="$tmp/kubectl" \
    bash "$script" --import <<<"$ROSTER" >/dev/null 2>"$tmp/err"
rc=$?
ck_eq "导入超时 ⇒ 退 3" 3 "$rc"
ck_has "理由说清是超时" "没答" "$(cat "$tmp/err")"

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
