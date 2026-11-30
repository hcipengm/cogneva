#!/usr/bin/env bash
# principle: feedback_one_fact_published_twice_must_be_recomputed_from_one_side
# `cogneva-upgrade-path-reading.sh` 的离线测试：helm 与 kubectl 的返回都用环境变量注入。
#
# 判的是**「升级路径走没走过」能不能被读出来**，不是「脚本跑完退出 0」：
#   1. release 停在 revision 1、工作负载已滚到 546 ⇒ 1，verdict=never-upgraded。
#   2. release 已升到 5 ⇒ 0，verdict=current。
#   3. 没有 release（apply 投递的集群）⇒ 0，verdict=no-release——与「读不到」不同。
#   4. helm 不存在 ⇒ 3，不冒充「没有 release」。
#   5. 工作负载读不到 ⇒ 3。
#   6. 镜像 tag 的 rev 单独印出来（读者不该自己做字符串切分）。
#   7. rev 2 但 status=failed ⇒ 1，verdict=release-not-deployed——修订号前移不等于升级成功。
#   8. status 字段缺失 ⇒ 3，不落进 current。
set -uo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
script="${here}/cogneva-upgrade-path-reading.sh"
[ -f "$script" ] || { echo "FAIL: 读数脚本不在：$script" >&2; exit 1; }

pass=0; fail=0
ok()  { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL- %s\n' "$1" >&2; fail=$((fail + 1)); }
ck_rc() { if [ "$2" = "$3" ]; then ok "$1"; else
  printf 'FAIL- %s（期望退出码 %s，实得 %s）\n' "$1" "$2" "$3" >&2; fail=$((fail + 1)); fi; }
ck_has() { if grep -qF -- "$2" < <(printf '%s\n' "$3"); then ok "$1"; else
  printf 'FAIL- %s\n        期望含：%s\n' "$1" "$2" >&2
  printf '%s\n' "$3" | sed 's/^/        实得: /' | head -25 >&2; fail=$((fail + 1)); fi; }

live_json='{"metadata":{"annotations":{"deployment.kubernetes.io/revision":"546"},"labels":{"app.kubernetes.io/version":"0.5.8"}},"spec":{"template":{"spec":{"containers":[{"image":"localhost:30500/cogneva:main-b283d55a994f"}]}}}}'
release_v1='[{"name":"cogneva","namespace":"cogneva","revision":"1","updated":"2026-09-23 14:44:01.123456789 +0000 UTC","status":"deployed","chart":"cogneva-0.5.7","app_version":"0.5.7"}]'
release_v5='[{"name":"cogneva","namespace":"cogneva","revision":"5","updated":"2026-10-18 09:00:00.000000000 +0000 UTC","status":"deployed","chart":"cogneva-0.5.8","app_version":"0.5.8"}]'
release_v2_failed='[{"name":"cogneva","namespace":"cogneva","revision":"2","updated":"2026-10-19 10:06:13.536236263 +0000 UTC","status":"failed","chart":"cogneva-0.5.8","app_version":"0.5.8"}]'
release_v5_no_status='[{"name":"cogneva","namespace":"cogneva","revision":"5","updated":"2026-10-18 09:00:00.000000000 +0000 UTC","chart":"cogneva-0.5.8","app_version":"0.5.8"}]'
# 同一时刻的两种写法：helm 在 +0800 主机上印本地时间带偏移，UTC 主机印 +0000。
# 年龄必须相等；旧代码把前 19 个字符当 UTC，二者会差 8 小时（约 0.3 天）。
release_v5_plus8='[{"name":"cogneva","namespace":"cogneva","revision":"5","updated":"2026-10-19 18:06:13.536236263 +0800 CST","status":"deployed","chart":"cogneva-0.5.8","app_version":"0.5.8"}]'
release_v5_utc='[{"name":"cogneva","namespace":"cogneva","revision":"5","updated":"2026-10-19 10:06:13.536236263 +0000 UTC","status":"deployed","chart":"cogneva-0.5.8","app_version":"0.5.8"}]'

out=$(COGNEVA_HELM_LIST_JSON="$release_v1" COGNEVA_LIVE_DEPLOY_JSON="$live_json" bash "$script" 2>&1); rc=$?
ck_rc "release 停在初装、工作负载已滚 ⇒ 1" 1 "$rc"
ck_has "点名 never-upgraded" "verdict=never-upgraded" "$out"
ck_has "印出 release 的安装时间" "release_updated=2026-09-23 14:44:01.123456789 +0000 UTC" "$out"
ck_has "印出现网镜像 tag 里的 rev" "live_image_rev=b283d55a994f" "$out"
ck_has "面表那一格有同名生产者" "helm_release_revision_vs_workload_rev=1/546" "$out"

out=$(COGNEVA_HELM_LIST_JSON="$release_v5" COGNEVA_LIVE_DEPLOY_JSON="$live_json" bash "$script" 2>&1); rc=$?
ck_rc "release 已升过 ⇒ 0" 0 "$rc"
ck_has "点名 current" "verdict=current" "$out"

out=$(COGNEVA_HELM_LIST_JSON="$release_v2_failed" COGNEVA_LIVE_DEPLOY_JSON="$live_json" bash "$script" 2>&1); rc=$?
ck_rc "rev 2 但 status=failed ⇒ 1" 1 "$rc"
ck_has "点名 release-not-deployed" "verdict=release-not-deployed" "$out"
ck_has "印出 release_status=failed" "release_status=failed" "$out"

out=$(COGNEVA_HELM_LIST_JSON="$release_v5_no_status" COGNEVA_LIVE_DEPLOY_JSON="$live_json" bash "$script" 2>&1); rc=$?
ck_rc "status 缺失 ⇒ 3" 3 "$rc"
ck_has "status 缺失不落 current" "verdict=unreadable" "$out"

age_plus8=$(COGNEVA_HELM_LIST_JSON="$release_v5_plus8" COGNEVA_LIVE_DEPLOY_JSON="$live_json" bash "$script" 2>&1 | sed -n 's/^release_age_days=//p')
age_utc=$(COGNEVA_HELM_LIST_JSON="$release_v5_utc" COGNEVA_LIVE_DEPLOY_JSON="$live_json" bash "$script" 2>&1 | sed -n 's/^release_age_days=//p')
if [ -n "$age_plus8" ] && [ "$age_plus8" = "$age_utc" ]; then
  ok "+0800 与等价的 +0000 印同一个年龄（$age_plus8）"
else
  printf 'FAIL- +0800 与等价 UTC 的年龄应相等，实得 plus8=%s utc=%s\n' "$age_plus8" "$age_utc" >&2
  fail=$((fail + 1))
fi

out=$(COGNEVA_HELM_LIST_JSON='[]' COGNEVA_LIVE_DEPLOY_JSON="$live_json" bash "$script" 2>&1); rc=$?
ck_rc "没有 release ⇒ 0" 0 "$rc"
ck_has "点名 no-release" "verdict=no-release" "$out"
ck_has "release 那一行写 none" "release=none" "$out"
ck_has "没有 release 时比较读数印 no-release，不冒充 0" "helm_release_revision_vs_workload_rev=no-release" "$out"

out=$(COGNEVA_HELM=/nonexistent-helm-binary COGNEVA_LIVE_DEPLOY_JSON="$live_json" bash "$script" 2>&1); rc=$?
ck_rc "helm 不在 ⇒ 3" 3 "$rc"
ck_has "不冒充没有 release" "verdict=unreadable" "$out"

out=$(COGNEVA_HELM_LIST_JSON="$release_v1" COGNEVA_LIVE_DEPLOY_JSON='' COGNEVA_KUBECTL=/bin/false bash "$script" 2>&1); rc=$?
ck_rc "工作负载读不到 ⇒ 3" 3 "$rc"
ck_has "读不到也点名 unreadable" "verdict=unreadable" "$out"

# `--prometheus`：宿主读数通道按这个模式取数（名册是树上那批自声明）。判的是暴露表
# 合不合法、以及「没量到」不许印成 0。
release_v546='[{"name":"cogneva","namespace":"cogneva","revision":"546","updated":"2026-10-18 09:00:00.000000000 +0000 UTC","status":"deployed","chart":"cogneva-0.5.8","app_version":"0.5.8"}]'
out=$(COGNEVA_HELM_LIST_JSON="$release_v546" COGNEVA_LIVE_DEPLOY_JSON="$live_json" bash "$script" --prometheus 2>&1); rc=$?
ck_rc "prometheus：同一版且 deployed ⇒ 0" 0 "$rc"
ck_has "prometheus：布尔序列判 1" 'helm_release_revision_vs_workload_rev{release_revision="546",workload_rev="546",status="deployed",state="release",delivery="deployer"} 1' "$out"
ck_has "prometheus：工作负载修订号单独一条" "workload_revision 546" "$out"

out=$(COGNEVA_HELM_LIST_JSON="$release_v2_failed" COGNEVA_LIVE_DEPLOY_JSON="$live_json" bash "$script" --prometheus 2>&1); rc=$?
ck_rc "prometheus：failed 仍按红退 1" 1 "$rc"
ck_has "prometheus：布尔序列判 0 且带出 status" \
  'helm_release_revision_vs_workload_rev{release_revision="2",workload_rev="546",status="failed",state="release",delivery="deployer"} 0' "$out"
if grep -q '^helm_via=' < <(printf '%s\n' "$out"); then
  bad "prometheus：一行不合语法就整张解析不了（helm_via）"
else
  ok "prometheus：没有非样本行"
fi

# 一条 `failed` 的 release 有两种相反的处境，处置也相反；读数要分得出是哪种。
# `deployer`：工作负载跑着 `main-<rev>` 签，Pod 模板是主线部署器写的，release 只是
# 上一次试 helm 留下的记录 ⇒ 处置是删掉那条记录，`helm upgrade` 重跑到天亮也只会再撞
# 一次字段所有权。判据是镜像签，不是 `app.kubernetes.io/managed-by: Helm`——chart 自己
# 就把那个标签写进了渲染产物，apply 上去的对象同样带着它（2026-10-21 本机实测）。
out_d=$(COGNEVA_HELM_LIST_JSON="$release_v2_failed" COGNEVA_LIVE_DEPLOY_JSON="$live_json" bash "$script" --prometheus 2>&1)
ck_has "failed：标出投递路径是 deployer" 'state="release",delivery="deployer"' "$out_d"
live_helm_json='{"metadata":{"annotations":{"deployment.kubernetes.io/revision":"7"},"labels":{"app.kubernetes.io/version":"0.5.8"}},"spec":{"template":{"spec":{"containers":[{"image":"localhost:30500/cogneva:0.5.8"}]}}}}'
out_h=$(COGNEVA_HELM_LIST_JSON="$release_v2_failed" COGNEVA_LIVE_DEPLOY_JSON="$live_helm_json" bash "$script" --prometheus 2>&1); rc_h=$?
ck_rc "failed 且工作负载跑 helm 渲染的签 ⇒ 仍红退 1" 1 "$rc_h"
ck_has "failed：标出投递路径是 helm" 'state="release",delivery="helm"' "$out_h"
out_kv=$(COGNEVA_HELM_LIST_JSON="$release_v2_failed" COGNEVA_LIVE_DEPLOY_JSON="$live_helm_json" bash "$script" 2>&1)
ck_has "key=value 侧也印投递路径" "release_delivery=helm" "$out_kv"

# 整张暴露表逐行合语法：注释行或 `名字{标签} 数值`。
if printf '%s\n' "$out" | grep -v '^#' | grep -vqE '^[a-zA-Z_:][a-zA-Z0-9_:]*(\{[^}]*\})? -?[0-9.eE+-]+$'; then
  bad "prometheus：有不合语法的样本行：$(printf '%s\n' "$out" | grep -v '^#' | grep -vE '^[a-zA-Z_:][a-zA-Z0-9_:]*(\{[^}]*\})? -?[0-9.eE+-]+$' | head -2 | tr '\n' ' ')"
else
  ok "prometheus：每一行样本都合语法"
fi

out=$(COGNEVA_HELM_LIST_JSON='[]' COGNEVA_LIVE_DEPLOY_JSON="$live_json" bash "$script" --prometheus 2>&1); rc=$?
ck_rc "prometheus：没有 release ⇒ 0" 0 "$rc"
ck_has "prometheus：没有 release 时标成 state=no-release（不是失败）" 'state="no-release",delivery="unknown"} 0' "$out"
if grep -q '^helm_release_revision{' < <(printf '%s\n' "$out"); then
  bad "prometheus：no-release 不是数字，不许印成样本"
else
  ok "prometheus：no-release 不印 helm_release_revision 样本"
fi

out=$(COGNEVA_HELM=/nonexistent-helm-binary COGNEVA_LIVE_DEPLOY_JSON="$live_json" bash "$script" --prometheus 2>&1); rc=$?
ck_rc "prometheus：读不到 ⇒ 3" 3 "$rc"
if [ -z "$out" ]; then ok "prometheus：读不到时一条序列都不印（连 HELP 都不印）"; else
  bad "prometheus：读不到时印了正文：$(printf '%s' "$out" | head -2 | tr '\n' ' ')"; fi

# 值与标签不许是两个各自成立的结论：判据读值、人读标签，哪天真分叉了没有东西会红。
# 这里从标签把值重算一遍，要求与印出来的一致；`state` 是适用性开关，按它的分支算期望。
ck_consistent() {
  local out="$1" name="$2" line verdict
  line=$(printf '%s\n' "$out" | grep '^helm_release_revision_vs_workload_rev{')
  verdict=$(printf '%s' "$line" | python3 -c '
import re, sys
s = sys.stdin.read().strip()
m = re.match(r"^[a-zA-Z_:][a-zA-Z0-9_:]*\{([^}]*)\} (-?[0-9.eE+-]+)$", s)
if not m:
    print("unparsable: %r" % s); raise SystemExit
labels = dict(re.findall(r"(\w+)=\"([^\"]*)\"", m.group(1)))
val = float(m.group(2))
state = labels.get("state"); rr = labels.get("release_revision")
wr = labels.get("workload_rev"); st = labels.get("status")
if state == "no-release":
    exp = 0.0
elif state == "release":
    exp = 1.0 if (rr == wr and st == "deployed") else 0.0
else:
    exp = None
print("ok" if exp is not None and val == exp else
      "diverged: val=%s expected=%s labels=%s" % (val, exp, labels))
')
  if [ "$verdict" = ok ]; then ok "$name"; else bad "$name（$verdict）"; fi
}

for fixture in "same|$release_v546" "failed|$release_v2_failed" "older|$release_v1"; do
  case_name="${fixture%%|*}"; fixture_json="${fixture#*|}"
  out=$(COGNEVA_HELM_LIST_JSON="$fixture_json" COGNEVA_LIVE_DEPLOY_JSON="$live_json" bash "$script" --prometheus 2>&1)
  ck_consistent "$out" "prometheus：值与标签一致（$case_name）"
done
out=$(COGNEVA_HELM_LIST_JSON='[]' COGNEVA_LIVE_DEPLOY_JSON="$live_json" bash "$script" --prometheus 2>&1)
ck_consistent "$out" "prometheus：值与标签一致（no-release）"

# 聚合器对登记表里每一行都跑一次 `--serve`，要求按「用法不对」退 2——生产者不许自带
# 服务端口。少了通配分支，`--serve` 会被当成「没给参数」，照常读数并按漂移退 1。
out=$(bash "$script" --serve 2>&1); rc=$?
ck_rc "不认识的参数 ⇒ 2（不冒充一次正常读数）" 2 "$rc"
ck_has "点名是哪个参数" "unknown argument: --serve" "$out"

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
