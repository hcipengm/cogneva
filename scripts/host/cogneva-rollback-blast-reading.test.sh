#!/usr/bin/env bash
# principle: feedback_unknown_args_must_exit_2_or_the_probe_reads_as_an_input
# principle: feedback_an_object_that_is_not_there_is_not_a_read_that_failed
# `cogneva-rollback-blast-reading.sh` 的离线测试：两份 release 清单都从文件注入。
#
# 判的是**「回滚会删什么」能不能在动手之前读出来**：
#   1. 当前 revision 只有 1 ⇒ 没有回滚目标，退 1，不是「干净」。
#   2. 目标清单是当前集合的超集 ⇒ 0，verdict=clean。
#   3. 当前有、目标没有的对象 ⇒ 1，逐条 printed deleted=。
#   4. 两边都有的工作负载镜像不同 ⇒ 印 image_change=（回滚换镜像也是后果）。
#   5. 清单读不出来 ⇒ 3，与「不删对象」区分。
#   6. release 读不到 ⇒ 3。
set -uo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
script="${here}/cogneva-rollback-blast-reading.sh"
[ -f "$script" ] || { echo "FAIL: 读数脚本不在：$script" >&2; exit 1; }

tmp="$(mktemp -d)" || exit 1
trap 'rm -rf "$tmp"' EXIT

pass=0; fail=0
ok()  { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL- %s\n' "$1" >&2; fail=$((fail + 1)); }
ck_rc() { if [ "$2" = "$3" ]; then ok "$1"; else
  printf 'FAIL- %s（期望退出码 %s，实得 %s）\n' "$1" "$2" "$3" >&2; fail=$((fail + 1)); fi; }
ck_has() { if grep -qF -- "$2" < <(printf '%s\n' "$3"); then ok "$1"; else
  printf 'FAIL- %s\n        期望含：%s\n' "$1" "$2" >&2
  printf '%s\n' "$3" | sed 's/^/        实得: /' | head -30 >&2; fail=$((fail + 1)); fi; }

cat >"$tmp/target.yaml" <<'YAML'
apiVersion: apps/v1
kind: Deployment
metadata:
  name: cogneva
spec:
  template:
    spec:
      containers:
        - name: cogneva
          image: localhost:30500/cogneva:local
---
apiVersion: v1
kind: Service
metadata:
  name: cogneva
YAML

cat >"$tmp/current.yaml" <<'YAML'
apiVersion: apps/v1
kind: Deployment
metadata:
  name: cogneva
spec:
  template:
    spec:
      containers:
        - name: cogneva
          image: localhost:30500/cogneva:main-be5add5996d6
---
apiVersion: v1
kind: Service
metadata:
  name: cogneva
---
apiVersion: v1
kind: Secret
metadata:
  name: cogneva-secrets-oob
YAML

out=$(COGNEVA_CURRENT_REVISION=1 bash "$script" 2>&1); rc=$?
ck_rc "只有 revision 1 ⇒ 没有回滚目标，退 1" 1 "$rc"
ck_has "点名 no-target" "verdict=no-target" "$out"
ck_has "说明为什么没有目标" "reason=no-earlier-revision" "$out"

out=$(COGNEVA_CURRENT_REVISION=2 COGNEVA_CURRENT_MANIFEST_FILE="$tmp/target.yaml" \
      COGNEVA_TARGET_MANIFEST_FILE="$tmp/target.yaml" bash "$script" 1 2>&1); rc=$?
ck_rc "目标集合相同 ⇒ 0" 0 "$rc"
ck_has "点名 clean" "verdict=clean" "$out"
ck_has "删除数为 0" "deleted_objects=0" "$out"

out=$(COGNEVA_CURRENT_REVISION=2 COGNEVA_CURRENT_MANIFEST_FILE="$tmp/current.yaml" \
      COGNEVA_TARGET_MANIFEST_FILE="$tmp/target.yaml" bash "$script" 1 2>&1); rc=$?
ck_rc "当前多一个对象 ⇒ 1" 1 "$rc"
ck_has "点名 deletes-objects" "verdict=deletes-objects" "$out"
ck_has "点名会被删的对象" "deleted=Secret/cogneva-secrets-oob" "$out"
ck_has "数出删除个数" "deleted_objects=1" "$out"
ck_has "印出镜像会换成目标那份" "image_change=Deployment/cogneva cogneva from=localhost:30500/cogneva:main-be5add5996d6 to=localhost:30500/cogneva:local" "$out"

out=$(COGNEVA_CURRENT_REVISION=2 COGNEVA_CURRENT_MANIFEST_FILE="$tmp/nonexistent.yaml" \
      COGNEVA_TARGET_MANIFEST_FILE="$tmp/target.yaml" bash "$script" 1 2>&1); rc=$?
ck_rc "清单读不到 ⇒ 3" 3 "$rc"
ck_has "读不到也点名 unreadable" "verdict=unreadable" "$out"

# helm 与 kubectl 都读不动 ⇒ 无从判断是「没有 release」还是「读不到」，只能报 unreadable。
# 这一支必须把两个二进制都钉死，否则会落到本机真实的集群上（判词随机器变，测试就不是判据）。
out=$(COGNEVA_HELM=/nonexistent-helm-binary COGNEVA_KUBECTL=/nonexistent-kubectl \
      bash "$script" 2>&1); rc=$?
ck_rc "helm 与 kubectl 都读不动 ⇒ 3" 3 "$rc"
ck_has "点名不是「没有 release」而是无从判断" "reason=no-helm-and-no-kubectl" "$out"

# 「helm 读成功了、名单里就是没有这个 release」（apply 投递的集群）与「读不到」是两件事：
# 2026-10-22 实测 apply 投递的集群上 `helm list -n cogneva -o json` 回 `[]` 且退 0，旧实现
# 把它判成 release-unreadable 退 3，于是 `host_reading_producer_unreadable` 上
# `producer="helm_rollback_blast"` 恒亮——把「这里本来就没有 release」报成「这个读数坏了」。
cat >"$tmp/fake-helm" <<'SH'
#!/usr/bin/env bash
# 只模拟 `list -o json`：回一份空名单、退 0。其余子命令一律失败。
for a in "$@"; do [ "$a" = list ] && { echo '[]'; exit 0; }; done
exit 1
SH
chmod +x "$tmp/fake-helm"
out=$(COGNEVA_HELM="$tmp/fake-helm" bash "$script" 2>&1); rc=$?
ck_rc "没有 release 是可读的事实 ⇒ 退 0" 0 "$rc"
ck_has "判词是 no-release，不是 unreadable" "verdict=no-release" "$out"
if grep -q 'verdict=unreadable' < <(printf '%s\n' "$out"); then
  bad "「没有 release」被读成了 unreadable"
else
  ok "「没有 release」没有冒充 unreadable"
fi
out=$(COGNEVA_HELM="$tmp/fake-helm" bash "$script" --prometheus 2>&1); rc=$?
ck_rc "暴露格式同样退 0" 0 "$rc"
ck_has "暴露格式点名 no-release" 'helm_rollback_blast_asymmetry{state="no-release"} 1' "$out"
if grep -q '^helm_rollback_deleted_objects ' < <(printf '%s\n' "$out"); then
  bad "没有 release 时印了删除数（那是「回滚会删 0 个」，另一件事）"
else
  ok "没有 release 时不印删除数"
fi
# 名单 parse 不动（字节读到了、内容不是 JSON）不能被退化成「没有 release」。
cat >"$tmp/bad-helm" <<'SH'
#!/usr/bin/env bash
for a in "$@"; do [ "$a" = list ] && { echo 'not json'; exit 0; }; done
exit 1
SH
chmod +x "$tmp/bad-helm"
out=$(COGNEVA_HELM="$tmp/bad-helm" bash "$script" 2>&1); rc=$?
ck_rc "名单 parse 不动 ⇒ 3" 3 "$rc"
ck_has "点名名单 parse 不动" "reason=release-list-unparsable" "$out"

# 环境是多变的：release 可能不在这个 namespace 里。`-A` 看得到就说清在哪儿，
# 别把「装到别处去了」读成「这台集群没有 release」——前者是配置走错了地方，后者是没这回事。
cat >"$tmp/helm-elsewhere" <<'SH'
#!/usr/bin/env bash
for a in "$@"; do
    if [ "$a" = -A ]; then
        echo '[{"name":"cogneva","namespace":"default","revision":"3"}]'
        exit 0
    fi
done
for a in "$@"; do [ "$a" = list ] && { echo '[]'; exit 0; }; done
exit 1
SH
chmod +x "$tmp/helm-elsewhere"
out=$(COGNEVA_HELM="$tmp/helm-elsewhere" bash "$script" 2>&1); rc=$?
ck_rc "release 在别的 namespace ⇒ 退 0（本 namespace 里回滚问题不适用）" 0 "$rc"
ck_has "判词是 release-elsewhere" "verdict=release-elsewhere" "$out"
ck_has "点名它装在哪" "release_in=default/rev-3" "$out"
out=$(COGNEVA_HELM="$tmp/helm-elsewhere" bash "$script" --prometheus 2>&1); rc=$?
ck_has "暴露格式也带这个判词" 'helm_rollback_blast_asymmetry{state="release-elsewhere"} 1' "$out"
if grep -q '^helm_rollback_deleted_objects ' < <(printf '%s\n' "$out"); then
  bad "release 在别处时印了删除数（那是另一个 namespace 的后果）"
else
  ok "release 在别处时不印删除数"
fi

# `-A` 读不动（RBAC、老 helm）：本 namespace 之外有没有，老实说不知道，不能猜成「没有」。
cat >"$tmp/helm-no-all" <<'SH'
#!/usr/bin/env bash
for a in "$@"; do [ "$a" = -A ] && exit 1; done
for a in "$@"; do [ "$a" = list ] && { echo '[]'; exit 0; }; done
exit 1
SH
chmod +x "$tmp/helm-no-all"
out=$(COGNEVA_HELM="$tmp/helm-no-all" bash "$script" 2>&1); rc=$?
ck_rc "helm list -A 读不动、本 namespace 里没有 ⇒ 仍然是 0" 0 "$rc"
ck_has "只说本 namespace 里没有" "reason=no-helm-release-in-namespace" "$out"
ck_has "别处有没有标成不知道" "elsewhere=unknown" "$out"

# helm 根本没装 / kubeconfig 读不了：用集群里 helm 自己留的 release Secret 作证。
cat >"$tmp/kube-none" <<'SH'
#!/usr/bin/env bash
echo '{"items":[]}'
SH
cat >"$tmp/kube-release" <<'SH'
#!/usr/bin/env bash
echo '{"items":[{"metadata":{"name":"sh.helm.release.v1.cogneva.v3"}},{"metadata":{"name":"sh.helm.release.v1.cogneva.v2"}}]}'
SH
cat >"$tmp/kube-garbage" <<'SH'
#!/usr/bin/env bash
echo 'Error from server (Forbidden): secrets is forbidden'
SH
chmod +x "$tmp/kube-none" "$tmp/kube-release" "$tmp/kube-garbage"
out=$(COGNEVA_HELM=/nonexistent-helm-binary COGNEVA_KUBECTL="$tmp/kube-none" bash "$script" 2>&1); rc=$?
ck_rc "没有 helm，集群里也没有 release Secret ⇒ 0（真·没有 release）" 0 "$rc"
ck_has "判词仍是 no-release" "verdict=no-release" "$out"
ck_has "说清是靠什么证出来的" "reason=no-helm-and-no-release-secret-in-namespace" "$out"
out=$(COGNEVA_HELM=/nonexistent-helm-binary COGNEVA_KUBECTL="$tmp/kube-release" bash "$script" 2>&1); rc=$?
ck_rc "有 release Secret 却读不动 ⇒ 3（该报的读不到）" 3 "$rc"
ck_has "点名「有 release，只是 helm 用不了」" "reason=helm-unavailable-release-present" "$out"
ck_has "列出能证明它存在的 revision" "release_revisions=2,3" "$out"
out=$(COGNEVA_HELM=/nonexistent-helm-binary COGNEVA_KUBECTL="$tmp/kube-garbage" bash "$script" 2>&1); rc=$?
ck_rc "kubectl 回了不是 JSON 的东西 ⇒ 3" 3 "$rc"
ck_has "不把读失败当成没有 release" "reason=no-helm-and-kubectl-unparsable" "$out"

# 登记进宿主读数通道之后多出来的三种形状：聚合器会对每一行跑一次 `--serve`（要求退 2，
# 端口只归聚合器）、读 `--prometheus` 的暴露格式，并在读不到时不许拿到任何序列。
out=$(bash "$script" --serve 2>&1); rc=$?
ck_rc "未知参数（聚合器拿 --serve 探端口）⇒ 用法错退 2" 2 "$rc"
ck_has "用法错说清可用入口" "usage:" "$out"

out=$(COGNEVA_CURRENT_REVISION=2 COGNEVA_CURRENT_MANIFEST_FILE="$tmp/current.yaml" \
      COGNEVA_TARGET_MANIFEST_FILE="$tmp/target.yaml" bash "$script" --prometheus 2>&1); rc=$?
ck_rc "--prometheus 与 key=value 同一判词 ⇒ 同样退 1" 1 "$rc"
ck_has "暴露格式点名 deletes-objects" 'helm_rollback_blast_asymmetry{state="deletes-objects"} 1' "$out"
ck_has "删除数另立一个 gauge" 'helm_rollback_deleted_objects 1' "$out"
ck_has "镜像变更数另立一个 gauge" 'helm_rollback_image_changes 1' "$out"
if grep -qE '^(current|target)_revision=|^deleted=|^image_change=' < <(printf '%s\n' "$out"); then
  bad "暴露格式里混进了 key=value 旁注（整张表会解析不了）"
else
  ok "暴露格式里没有非样本行"
fi

out=$(COGNEVA_CURRENT_REVISION=2 COGNEVA_CURRENT_MANIFEST_FILE="$tmp/nonexistent.yaml" \
      COGNEVA_TARGET_MANIFEST_FILE="$tmp/target.yaml" bash "$script" --prometheus 2>&1); rc=$?
ck_rc "读不到 ⇒ --prometheus 也退 3" 3 "$rc"
if grep -q 'HELP\|helm_rollback' < <(printf '%s\n' "$out"); then
  bad "读不到时印了序列或 HELP（「刚重启没采到」与「生产者死了」会同形）"
else
  ok "读不到时一条序列都不印"
fi

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
